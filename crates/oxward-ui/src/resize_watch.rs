//! Watches the window's size, a permanent diagnostic for the memory spike
//! while resizing (the backlog item "Memory spike while resizing the window"
//! in docs/ROADMAP.md): the log shows how many frames and sizes a drag drew,
//! to compare with the memory that `scripts/measure.ps1 -Csv` samples. Fed
//! once per painted frame with the window's size in pixels and its
//! `pixels_per_point`; it says when either changed and, once a run of changes
//! (a "resize burst") has been quiet for a while, summarises that run. It
//! knows nothing about egui and takes the time as an argument, so the tests
//! can drive it.

use std::collections::HashSet;
use std::fmt;
use std::time::{Duration, Instant};

use tracing::{debug, info};

/// A burst is over when a frame comes after this long without a change.
pub const QUIET: Duration = Duration::from_millis(500);

/// While a burst goes on, a frame is asked for this long after the last one,
/// so there is a frame to close it with after the user lets go. A little more
/// than [`QUIET`], so that frame finds the burst over.
pub const CLOSE_AFTER: Duration = Duration::from_millis(700);

/// The window's inner size in physical pixels.
pub type Size = [u32; 2];

/// Which kind of change a frame saw.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// The first frame: where the window starts, not a resize.
    First,
    /// The first change of a new burst.
    BurstStart,
    /// A change inside a burst that was going on already.
    InBurst,
}

/// A frame that came with another size or another `pixels_per_point`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Change {
    pub size: Size,
    pub pixels_per_point: f32,
    /// Painted frames so far, this one included.
    pub frame: u64,
    pub kind: Kind,
}

/// What one burst came to.
#[derive(Clone, Debug, PartialEq)]
pub struct Summary {
    /// Frames painted from the first change to the last, both included.
    pub frames: u64,
    /// Different sizes the window had, not counting the one it started from
    /// (unless it came back to it).
    pub sizes: usize,
    /// From the first change to the last.
    pub duration: Duration,
    /// The size before the burst, and the one it ended on.
    pub from: Size,
    pub to: Size,
    /// As of the last change.
    pub pixels_per_point: f32,
}

fn px(size: Size) -> String {
    format!("{}x{}", size[0], size[1])
}

impl fmt::Display for Change {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let what = match self.kind {
            Kind::First => "Window starts at",
            Kind::BurstStart => "Resize burst starts, now",
            Kind::InBurst => "Resize to",
        };
        write!(
            f,
            "{what} {} px at {} px/pt (frame {})",
            px(self.size),
            self.pixels_per_point,
            self.frame
        )
    }
}

impl fmt::Display for Summary {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "Resize burst over: {} frames, {} sizes, {:.1} s, {} -> {} px at {} px/pt",
            self.frames,
            self.sizes,
            self.duration.as_secs_f32(),
            px(self.from),
            px(self.to),
            self.pixels_per_point
        )
    }
}

/// What a frame has to report; mostly nothing.
#[derive(Debug, Default, PartialEq)]
pub struct Report {
    pub change: Option<Change>,
    /// A burst that is over. Reported before `change`: a change that comes
    /// long after the last one ends the old burst and starts a new one.
    pub ended: Option<Summary>,
}

impl Report {
    /// The end of a burst goes to the log at info level, so it is in the
    /// default log; every change at debug level.
    pub fn log(&self) {
        if let Some(summary) = &self.ended {
            info!("{summary}");
        }
        if let Some(change) = &self.change {
            debug!("{change}");
        }
    }
}

#[derive(Default)]
pub struct ResizeWatch {
    frames: u64,
    seen: Option<(Size, f32)>,
    burst: Option<Burst>,
    font_atlas: Option<[usize; 2]>,
}

struct Burst {
    first_frame: u64,
    last_frame: u64,
    first_at: Instant,
    last_at: Instant,
    from: Size,
    to: Size,
    pixels_per_point: f32,
    sizes: HashSet<Size>,
}

impl ResizeWatch {
    /// Call once per painted frame.
    pub fn frame(&mut self, now: Instant, size: Size, pixels_per_point: f32) -> Report {
        self.frames += 1;
        let frame = self.frames;
        let Some((size_before, scale_before)) = self.seen.replace((size, pixels_per_point)) else {
            return Report {
                change: Some(Change {
                    size,
                    pixels_per_point,
                    frame,
                    kind: Kind::First,
                }),
                ended: None,
            };
        };

        let quiet = self
            .burst
            .as_ref()
            .is_some_and(|burst| now.saturating_duration_since(burst.last_at) >= QUIET);
        let ended = if quiet {
            self.burst.take().map(Burst::summary)
        } else {
            None
        };

        if size == size_before && pixels_per_point == scale_before {
            return Report {
                change: None,
                ended,
            };
        }
        let kind = if self.burst.is_some() {
            Kind::InBurst
        } else {
            Kind::BurstStart
        };
        let burst = self.burst.get_or_insert_with(|| Burst {
            first_frame: frame,
            last_frame: frame,
            first_at: now,
            last_at: now,
            from: size_before,
            to: size,
            pixels_per_point,
            sizes: HashSet::new(),
        });
        burst.last_frame = frame;
        burst.last_at = now;
        burst.to = size;
        burst.pixels_per_point = pixels_per_point;
        burst.sizes.insert(size);
        Report {
            change: Some(Change {
                size,
                pixels_per_point,
                frame,
                kind,
            }),
            ended,
        }
    }

    /// Whether a burst is going on, so a frame should be asked for in
    /// [`CLOSE_AFTER`] to end it.
    pub fn burst_going(&self) -> bool {
        self.burst.is_some()
    }

    /// Logs at debug level when the font atlas (egui's texture of glyphs, in
    /// pixels) has another size than the last time this was called.
    pub fn log_font_atlas(&mut self, size: [usize; 2]) {
        if self.font_atlas_changed(size) {
            debug!(
                "Font atlas is {}x{} px (frame {})",
                size[0], size[1], self.frames
            );
        }
    }

    fn font_atlas_changed(&mut self, size: [usize; 2]) -> bool {
        self.font_atlas.replace(size) != Some(size)
    }
}

impl Burst {
    fn summary(self) -> Summary {
        Summary {
            frames: self.last_frame - self.first_frame + 1,
            sizes: self.sizes.len(),
            duration: self.last_at.saturating_duration_since(self.first_at),
            from: self.from,
            to: self.to,
            pixels_per_point: self.pixels_per_point,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const START: Size = [760, 1280];

    fn ms(t0: Instant, millis: u64) -> Instant {
        t0 + Duration::from_millis(millis)
    }

    fn change_kind(report: &Report) -> Option<Kind> {
        report.change.map(|change| change.kind)
    }

    #[test]
    fn the_first_frame_is_a_starting_point_not_a_resize() {
        let t0 = Instant::now();
        let mut watch = ResizeWatch::default();
        let report = watch.frame(t0, START, 2.0);
        assert_eq!(
            report.change,
            Some(Change {
                size: START,
                pixels_per_point: 2.0,
                frame: 1,
                kind: Kind::First
            })
        );
        assert_eq!(report.ended, None);
        assert!(!watch.burst_going());
    }

    #[test]
    fn frames_at_the_same_size_report_nothing() {
        let t0 = Instant::now();
        let mut watch = ResizeWatch::default();
        watch.frame(t0, START, 2.0);
        for i in 1..10 {
            assert_eq!(watch.frame(ms(t0, i * 100), START, 2.0), Report::default());
        }
        assert!(!watch.burst_going());
    }

    #[test]
    fn a_run_of_changes_is_one_burst_with_a_summary_when_it_goes_quiet() {
        let t0 = Instant::now();
        let mut watch = ResizeWatch::default();
        watch.frame(t0, START, 2.0);

        let report = watch.frame(ms(t0, 1000), [770, 1280], 2.0);
        assert_eq!(change_kind(&report), Some(Kind::BurstStart));
        assert_eq!(report.change.map(|c| c.frame), Some(2));
        assert!(watch.burst_going());

        // Two more sizes, and a frame in between that changed nothing (the
        // clock of champ select, for example).
        let report = watch.frame(ms(t0, 1020), [780, 1290], 2.0);
        assert_eq!(change_kind(&report), Some(Kind::InBurst));
        assert_eq!(
            watch.frame(ms(t0, 1040), [780, 1290], 2.0),
            Report::default()
        );
        let report = watch.frame(ms(t0, 1060), [790, 1300], 2.0);
        assert_eq!(change_kind(&report), Some(Kind::InBurst));

        // Not quiet long enough yet.
        assert_eq!(
            watch.frame(ms(t0, 1500), [790, 1300], 2.0),
            Report::default()
        );
        assert!(watch.burst_going());

        let report = watch.frame(ms(t0, 1760), [790, 1300], 2.0);
        assert_eq!(report.change, None);
        assert_eq!(
            report.ended,
            Some(Summary {
                // Frames 2 to 5.
                frames: 4,
                sizes: 3,
                duration: Duration::from_millis(60),
                from: START,
                to: [790, 1300],
                pixels_per_point: 2.0,
            })
        );
        assert!(!watch.burst_going());
        // Said once.
        assert_eq!(
            watch.frame(ms(t0, 2000), [790, 1300], 2.0),
            Report::default()
        );
    }

    #[test]
    fn a_size_that_comes_back_counts_once() {
        let t0 = Instant::now();
        let mut watch = ResizeWatch::default();
        watch.frame(t0, START, 2.0);
        watch.frame(ms(t0, 100), [800, 1300], 2.0);
        watch.frame(ms(t0, 120), [810, 1300], 2.0);
        watch.frame(ms(t0, 140), [800, 1300], 2.0);
        let ended = watch.frame(ms(t0, 900), [800, 1300], 2.0).ended;
        assert_eq!(ended.map(|s| (s.frames, s.sizes)), Some((3, 2)));
    }

    #[test]
    fn a_change_of_pixels_per_point_alone_is_a_change() {
        let t0 = Instant::now();
        let mut watch = ResizeWatch::default();
        watch.frame(t0, START, 2.0);
        let report = watch.frame(ms(t0, 100), START, 1.0);
        assert_eq!(
            report.change,
            Some(Change {
                size: START,
                pixels_per_point: 1.0,
                frame: 2,
                kind: Kind::BurstStart
            })
        );
        let ended = watch.frame(ms(t0, 900), START, 1.0).ended;
        assert_eq!(ended.map(|s| s.pixels_per_point), Some(1.0));
    }

    #[test]
    fn a_change_long_after_the_last_ends_that_burst_and_starts_another() {
        let t0 = Instant::now();
        let mut watch = ResizeWatch::default();
        watch.frame(t0, START, 2.0);
        watch.frame(ms(t0, 100), [800, 1300], 2.0);

        // No frame in between, like a mouse held still in the size loop.
        let report = watch.frame(ms(t0, 3000), [900, 1300], 2.0);
        assert_eq!(change_kind(&report), Some(Kind::BurstStart));
        let ended = report.ended.expect("the old burst ends");
        assert_eq!((ended.frames, ended.sizes, ended.to), (1, 1, [800, 1300]));
        assert!(watch.burst_going());

        let ended = watch.frame(ms(t0, 3700), [900, 1300], 2.0).ended;
        assert_eq!(
            ended.map(|s| (s.from, s.to, s.frames)),
            Some(([800, 1300], [900, 1300], 1))
        );
    }

    #[test]
    fn the_log_lines_say_what_the_numbers_are() {
        let t0 = Instant::now();
        let mut watch = ResizeWatch::default();
        let first = watch.frame(t0, START, 2.0);
        assert_eq!(
            first.change.unwrap().to_string(),
            "Window starts at 760x1280 px at 2 px/pt (frame 1)"
        );
        let start = watch.frame(ms(t0, 100), [770, 1280], 2.0);
        assert_eq!(
            start.change.unwrap().to_string(),
            "Resize burst starts, now 770x1280 px at 2 px/pt (frame 2)"
        );
        let next = watch.frame(ms(t0, 400), [780, 1300], 2.0);
        assert_eq!(
            next.change.unwrap().to_string(),
            "Resize to 780x1300 px at 2 px/pt (frame 3)"
        );
        let ended = watch.frame(ms(t0, 1000), [780, 1300], 2.0).ended;
        assert_eq!(
            ended.unwrap().to_string(),
            "Resize burst over: 2 frames, 2 sizes, 0.3 s, 760x1280 -> 780x1300 px at 2 px/pt"
        );
    }

    #[test]
    fn the_close_frame_comes_after_the_quiet_time() {
        assert!(CLOSE_AFTER > QUIET);
    }

    #[test]
    fn the_font_atlas_is_reported_when_its_size_changes() {
        let mut watch = ResizeWatch::default();
        assert!(watch.font_atlas_changed([256, 256]));
        assert!(!watch.font_atlas_changed([256, 256]));
        assert!(watch.font_atlas_changed([256, 512]));
    }
}
