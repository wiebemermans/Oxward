//! Draws a snapshot without a window, so tests can check what is on screen.

use std::time::Instant;

use eframe::egui::{self, Color32, Shape, Ui};

use crate::model::{Command, Snapshot};
use crate::settings::Theme;
use crate::textures::Textures;
use crate::{style, window};

/// A few, because egui sizes some things from the frame before.
const FRAMES: usize = 3;
/// egui rounds to whole pixels, so things may be off by half a point.
const ROUNDING: f32 = 0.5;

/// What one frame put on screen, in the order it was painted. What is scrolled
/// out of view may be missing altogether.
#[derive(Clone, Debug, Default)]
pub struct Drawn {
    pub texts: Vec<Text>,
    pub icons: Vec<Icon>,
    /// The round marks, such as a fight on the chart of a game.
    pub dots: Vec<Dot>,
    /// Around each line with corners in it, such as the lead on that chart.
    pub lines: Vec<Place>,
    /// The filled areas, one for each colour in a mesh.
    pub fills: Vec<Dot>,
    /// How many icons were copied into the atlas over all the frames.
    pub uploads: usize,
}

impl Drawn {
    /// What is drawn over something else, or not entirely inside its area. In
    /// a good layout that is nothing.
    pub fn misplaced(&self) -> Vec<String> {
        let texts = self.texts.iter().map(|t| (t.text.as_str(), t.place));
        let icons = self.icons.iter().map(|icon| ("an icon", icon.place));
        let dots = self.dots.iter().map(|dot| ("a dot", dot.place));
        let things: Vec<(&str, Place)> = texts.chain(icons).chain(dots).collect();
        let mut found = Vec::new();
        for (i, (a, at)) in things.iter().enumerate() {
            if !at.inside {
                found.push(format!("{a} is cut off: {at:?}"));
            }
            for (b, other) in things[..i].iter().filter(|(_, other)| at.overlaps(other)) {
                found.push(format!("{a} is over {b}: {at:?}, {other:?}"));
            }
        }
        found
    }
}

/// One piece of text on screen.
#[derive(Clone, Debug)]
pub struct Text {
    /// As shown: cut off text ends in `…`.
    pub text: String,
    /// Around the painted letters.
    pub place: Place,
    /// Red, green, blue and alpha; of the first part, for text in several
    /// colours.
    pub color: [u8; 4],
}

/// The icon of a champion or an item on screen.
#[derive(Clone, Debug)]
pub struct Icon {
    pub place: Place,
    /// Red, green, blue and alpha that the icon is multiplied with; all 255
    /// for an icon at full strength.
    pub tint: [u8; 4],
}

/// One dot on screen, or another area in one colour.
#[derive(Clone, Debug)]
pub struct Dot {
    pub place: Place,
    /// Red, green, blue and alpha.
    pub color: [u8; 4],
}

/// Where something is, in points from the window's top left.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Place {
    pub left: f32,
    pub top: f32,
    pub right: f32,
    pub bottom: f32,
    /// Whether all of it is inside the area it is clipped to.
    pub inside: bool,
}

impl Place {
    fn new(rect: egui::Rect, clip: egui::Rect) -> Self {
        Self {
            left: rect.left(),
            top: rect.top(),
            right: rect.right(),
            bottom: rect.bottom(),
            inside: clip.expand(ROUNDING).contains_rect(rect),
        }
    }

    fn overlaps(&self, other: &Self) -> bool {
        self.left + ROUNDING < other.right
            && other.left + ROUNDING < self.right
            && self.top + ROUNDING < other.bottom
            && other.top + ROUNDING < self.bottom
    }
}

/// Draws `snapshot` the way the window does, in a window of `size` points with
/// `scale` pixels per point, on the dark theme.
pub fn draw(snapshot: &Snapshot, size: [f32; 2], scale: f32) -> Drawn {
    draw_with_mouse(snapshot, size, scale, None)
}

/// [`draw`] with the mouse at some place in the window.
pub fn draw_with_mouse(
    snapshot: &Snapshot,
    size: [f32; 2],
    scale: f32,
    mouse: Option<[f32; 2]>,
) -> Drawn {
    let ctx = egui::Context::default();
    style::apply(&ctx, Theme::Dark);
    let mut textures = Textures::default();
    let now = Instant::now();
    let mut drawn = Drawn::default();
    for _ in 0..FRAMES {
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, size.into());
        let moved = mouse.map(|[x, y]| egui::Event::PointerMoved(egui::pos2(x, y)));
        let mut input = egui::RawInput {
            screen_rect: Some(screen),
            events: moved.into_iter().collect(),
            ..egui::RawInput::default()
        };
        input
            .viewports
            .entry(input.viewport_id)
            .or_default()
            .native_pixels_per_point = Some(scale);
        let output = ctx.run_ui(input, |ui| {
            let no_settings = None::<fn(&mut Ui)>;
            window::contents(ui, snapshot, &mut textures, now, no_settings);
        });
        // An icon is a part of the atlas; the font texture has the default id.
        drawn.uploads += output
            .textures_delta
            .set
            .iter()
            .filter(|(id, _)| **id != egui::TextureId::default())
            .flat_map(|(_, deltas)| deltas.iter())
            .filter(|delta| !delta.is_whole())
            .count();
        drawn.texts.clear();
        drawn.icons.clear();
        drawn.dots.clear();
        drawn.lines.clear();
        drawn.fills.clear();
        for clipped in &output.shapes {
            collect(&clipped.shape, clipped.clip_rect, &mut drawn);
        }
        output.drop_without_applying_deltas();
    }
    drawn
}

/// Adds what there is to see in `shape` to `drawn`.
fn collect(shape: &Shape, clip: egui::Rect, drawn: &mut Drawn) {
    match shape {
        Shape::Vec(shapes) => {
            for shape in shapes {
                collect(shape, clip, drawn);
            }
        }
        // egui paints an image as a rectangle filled with a texture.
        Shape::Rect(shape) if shape.brush.is_some() => drawn.icons.push(Icon {
            place: Place::new(shape.rect, clip),
            tint: shape.fill.to_array(),
        }),
        Shape::Rect(shape) => drawn.fills.push(Dot {
            place: Place::new(shape.rect, clip),
            color: shape.fill.to_array(),
        }),
        Shape::Mesh(mesh) => {
            let mut around: Vec<(Color32, egui::Rect)> = Vec::new();
            for corner in &mesh.vertices {
                match around.iter_mut().find(|(color, _)| *color == corner.color) {
                    Some((_, rect)) => rect.extend_with(corner.pos),
                    None => around.push((corner.color, egui::Rect::from_pos(corner.pos))),
                }
            }
            drawn
                .fills
                .extend(around.into_iter().map(|(color, rect)| Dot {
                    place: Place::new(rect, clip),
                    color: color.to_array(),
                }));
        }
        Shape::Circle(circle) => drawn.dots.push(Dot {
            place: Place::new(circle.visual_bounding_rect(), clip),
            color: circle.fill.to_array(),
        }),
        Shape::Path(path) if !path.closed => {
            drawn
                .lines
                .push(Place::new(path.visual_bounding_rect(), clip));
        }
        Shape::Text(shape) => {
            let galley = &shape.galley;
            let text: String = galley
                .rows
                .iter()
                .flat_map(|row| row.glyphs.iter().map(|glyph| glyph.chr))
                .collect();
            if text.is_empty() {
                return;
            }
            let color = shape.override_text_color.unwrap_or_else(|| {
                let section = galley.job.sections.first();
                section
                    .map(|section| section.format.color)
                    .filter(|&color| color != Color32::PLACEHOLDER)
                    .unwrap_or(shape.fallback_color)
            });
            drawn.texts.push(Text {
                text,
                place: Place::new(shape.visual_bounding_rect(), clip),
                color: color.to_array(),
            });
        }
        _ => {}
    }
}

/// What clicking on the text `on` asks the app shell to do, in a window of
/// `size` points.
pub fn click(snapshot: &Snapshot, size: [f32; 2], on: &str) -> Option<Command> {
    click_nth(snapshot, size, on, 0)
}

/// [`click`] on one of several texts that are the same, from the top.
pub fn click_nth(snapshot: &Snapshot, size: [f32; 2], on: &str, nth: usize) -> Option<Command> {
    let press = |pressed| {
        move |pos| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::default(),
        }
    };
    point_at(snapshot, size, on, nth, &[&press(true), &press(false)]).0
}

/// The texts on screen while the pointer is on the text `on`.
pub fn hover(snapshot: &Snapshot, size: [f32; 2], on: &str) -> Vec<String> {
    // The tooltip takes a few frames.
    let stay: &dyn Fn(egui::Pos2) -> egui::Event = &|pos| egui::Event::PointerMoved(pos);
    point_at(snapshot, size, on, 0, &[stay; 3]).1
}

/// Moves the pointer to the `nth` text that says `on`, and then does `events`
/// there, one per frame. Returns what that asks the app shell to do, and the
/// texts on screen at the end.
fn point_at(
    snapshot: &Snapshot,
    size: [f32; 2],
    on: &str,
    nth: usize,
    events: &[&dyn Fn(egui::Pos2) -> egui::Event],
) -> (Option<Command>, Vec<String>) {
    let mut places: Vec<_> = draw(snapshot, size, 1.0)
        .texts
        .into_iter()
        .filter(|t| t.text == on)
        .map(|t| t.place)
        .collect();
    places.sort_by(|a, b| a.top.total_cmp(&b.top));
    let place = *places.get(nth).unwrap_or_else(|| panic!("{on} {nth}"));
    let pos = egui::pos2(
        f32::midpoint(place.left, place.right),
        f32::midpoint(place.top, place.bottom),
    );
    let ctx = egui::Context::default();
    style::apply(&ctx, Theme::Dark);
    ctx.all_styles_mut(|style| {
        style.interaction.tooltip_delay = 0.0;
        style.interaction.show_tooltips_only_when_still = false;
    });
    let mut textures = Textures::default();
    let mut asked = None;
    let mut drawn = Drawn::default();
    // The first frames lay everything out.
    let frames = [vec![], vec![], vec![egui::Event::PointerMoved(pos)]]
        .into_iter()
        .chain(events.iter().map(|event| vec![event(pos)]));
    for (time, events) in (0..).zip(frames) {
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, size.into())),
            // A button held for most of a second isn't clicked.
            time: Some(f64::from(time) * 0.1),
            events,
            ..egui::RawInput::default()
        };
        let output = ctx.run_ui(input, |ui| {
            let no_settings = None::<fn(&mut Ui)>;
            let clicks = window::contents(ui, snapshot, &mut textures, Instant::now(), no_settings);
            asked = asked.or(clicks.command);
        });
        drawn.texts.clear();
        for clipped in &output.shapes {
            collect(&clipped.shape, clipped.clip_rect, &mut drawn);
        }
        output.drop_without_applying_deltas();
    }
    (asked, drawn.texts.into_iter().map(|t| t.text).collect())
}
