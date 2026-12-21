//! Icons, fetched from the League client as a background task so
//! champ select never waits for them. The window gets ready pixels and makes
//! no calls of its own.
//!
//! The backend says which pictures are on screen over a `watch` channel,
//! together with the client to ask; the icons come back over an `mpsc`
//! channel, one per picture. The client serves them from its own game data
//! (`/lol-game-data/assets`), so no internet request is involved.

use std::collections::HashSet;
use std::io::Cursor;
use std::sync::Arc;

use anyhow::{Context, Result, bail, ensure};
use oxward_lcu::{Credentials, LcuClient};
use oxward_ui::model::{Icon, Picture};
use png::{BitDepth, ColorType, Transformations};
use tokio::sync::{mpsc, watch};
use tokio::task::JoinHandle;
use tracing::debug;

/// The side the icons are kept at. The window draws them at about 24 points;
/// 48 pixels cover a display scaled to 200%.
const ICON_SIZE: u32 = 48;

/// A larger picture is not a champion icon (they are 120 or so), and its
/// pixels would take megabytes to decode.
const MAX_SOURCE_SIDE: u32 = 1024;

/// What the decoder may allocate besides the pixels, such as text chunks.
const DECODER_BYTES: usize = 8 << 20;

/// Which icons to fetch, and from which client.
#[derive(Clone, Debug, Default)]
struct Wanted {
    /// `None` while no client is running.
    client: Option<LcuClient>,
    /// The ones to show first first.
    pictures: Vec<Picture>,
}

/// The icon side of the app: asks for the icons that are wanted and hands
/// back each one once it is decoded.
pub struct Icons {
    wanted: watch::Sender<Wanted>,
    arrived: mpsc::Receiver<(Picture, Icon)>,
    handle: JoinHandle<()>,
}

impl Drop for Icons {
    fn drop(&mut self) {
        self.handle.abort();
    }
}

impl Icons {
    /// Starts the task. Needs a running tokio runtime. It stays idle until
    /// something is wanted.
    pub fn start() -> Self {
        let (wanted_tx, wanted_rx) = watch::channel(Wanted::default());
        let (arrived_tx, arrived_rx) = mpsc::channel(16);
        Self {
            wanted: wanted_tx,
            arrived: arrived_rx,
            handle: tokio::spawn(run(wanted_rx, arrived_tx)),
        }
    }

    /// Asks for these icons from `client`; those already
    /// fetched are skipped. Repeating the same request is free.
    pub fn want(&self, client: Option<&LcuClient>, pictures: Vec<Picture>) {
        self.wanted.send_if_modified(|current| {
            // The same credentials are the same client, even when a dropped
            // socket made the connection manager hand over a new `LcuClient`.
            let same_client = current.client.as_ref().map(LcuClient::credentials)
                == client.map(LcuClient::credentials);
            let same = same_client && current.pictures == pictures;
            if !same {
                *current = Wanted {
                    client: client.cloned(),
                    pictures,
                };
            }
            !same
        });
    }

    /// The next icon, with what it shows. Waits forever when there is
    /// none, so it can sit in a `select!`.
    pub async fn next(&mut self) -> (Picture, Icon) {
        match self.arrived.recv().await {
            Some(icon) => icon,
            // The task ended, which it only does when this side is gone.
            None => std::future::pending().await,
        }
    }
}

/// Fetches what is wanted, one icon at a time (they are small and local).
/// When the wanted set changes, the fetch under way is dropped and a new pass
/// starts; that is safe because nothing is recorded until a fetch is done.
async fn run(mut wanted: watch::Receiver<Wanted>, arrived: mpsc::Sender<(Picture, Icon)>) {
    // Sent to the backend, which keeps them for the whole run: icons change
    // with a patch, and a new champion's icon is a new id.
    let mut sent: HashSet<Picture> = HashSet::new();
    // What this client could not give (no such icon, or it was busy or
    // closing), so it isn't asked again in a loop.
    let mut failed: HashSet<Picture> = HashSet::new();
    let mut failed_for: Option<Credentials> = None;

    'wanted: loop {
        let current = wanted.borrow_and_update().clone();
        // Another client, or no champ select any more: ask again next time.
        let credentials = current.client.as_ref().map(LcuClient::credentials);
        if credentials != failed_for.as_ref() || current.pictures.is_empty() {
            failed.clear();
            failed_for = credentials.cloned();
        }
        if let Some(client) = &current.client {
            let missing: Vec<Picture> = current
                .pictures
                .iter()
                .copied()
                .filter(|picture| !sent.contains(picture) && !failed.contains(picture))
                .collect();
            for picture in missing {
                let fetched = tokio::select! {
                    changed = wanted.changed() => {
                        if changed.is_err() {
                            return;
                        }
                        continue 'wanted;
                    }
                    fetched = fetch(client, picture) => fetched,
                };
                match fetched {
                    Ok(icon) => {
                        if arrived.send((picture, icon)).await.is_err() {
                            return;
                        }
                        sent.insert(picture);
                    }
                    Err(e) => {
                        debug!("no icon for {picture:?}: {e:#}");
                        failed.insert(picture);
                    }
                }
            }
        }
        if wanted.changed().await.is_err() {
            return;
        }
    }
}

/// Asks the client for one icon and makes it ready to draw. The decoding is
/// a fraction of a millisecond, so it runs right here.
async fn fetch(client: &LcuClient, picture: Picture) -> Result<Icon> {
    let path = match picture {
        Picture::Champion(id) => format!("/lol-game-data/assets/v1/champion-icons/{id}.png"),
        Picture::Item(_) => bail!("item icons are not fetched yet"),
    };
    let bytes = client.get_bytes(&path).await?;
    decode(&bytes)
}

/// Decodes a PNG of any colour type into square RGBA pixels, shrunk to
/// [`ICON_SIZE`] (smaller pictures are kept as they are).
fn decode(png_bytes: &[u8]) -> Result<Icon> {
    let limits = png::Limits {
        bytes: DECODER_BYTES,
    };
    let mut decoder = png::Decoder::new_with_limits(Cursor::new(png_bytes), limits);
    // Palettes, small grey depths and transparency colours become plain 8-bit
    // grey, RGB or RGBA; 16-bit samples become 8-bit.
    decoder.set_transformations(Transformations::normalize_to_color8());
    let mut reader = decoder.read_info().context("not a PNG")?;
    let (width, height) = reader.info().size();
    ensure!(width == height, "not square ({width}x{height})");
    ensure!(width <= MAX_SOURCE_SIDE, "too large ({width}x{height})");

    let mut pixels = vec![0; reader.output_buffer_size().context("too large")?];
    let frame = reader.next_frame(&mut pixels).context("could not decode")?;
    ensure!(frame.bit_depth == BitDepth::Eight, "not 8 bits");
    let rgba = to_rgba(&pixels[..frame.buffer_size()], frame.color_type)?;

    let side = width as usize;
    let (size, rgba) = if width > ICON_SIZE {
        (ICON_SIZE, shrink(&rgba, side, ICON_SIZE as usize))
    } else {
        (width, rgba)
    };
    Ok(Icon {
        size,
        rgba: Arc::from(rgba),
    })
}

/// 8-bit pixels of any colour type as RGBA. `Indexed` can't come out of the
/// decoder once palettes are expanded.
fn to_rgba(pixels: &[u8], color: ColorType) -> Result<Vec<u8>> {
    Ok(match color {
        ColorType::Rgba => pixels.to_vec(),
        ColorType::Rgb => pixels
            .as_chunks::<3>()
            .0
            .iter()
            .flat_map(|&[r, g, b]| [r, g, b, 255])
            .collect(),
        ColorType::Grayscale => pixels.iter().flat_map(|&g| [g, g, g, 255]).collect(),
        ColorType::GrayscaleAlpha => pixels
            .as_chunks::<2>()
            .0
            .iter()
            .flat_map(|&[grey, alpha]| [grey, grey, grey, alpha])
            .collect(),
        ColorType::Indexed => bail!("the palette was not expanded"),
    })
}

/// Shrinks a square RGBA picture from `from` to `to` pixels a side (`to` no
/// larger than `from`) by averaging: each new pixel is the mean of the
/// stretch of old pixels it covers, the edge ones counted by how much of
/// them it covers. Colours are weighted by their alpha, so a transparent
/// pixel doesn't tint its neighbours.
fn shrink(rgba: &[u8], from: usize, to: usize) -> Vec<u8> {
    let scale = from as f32 / to as f32;
    let mut out = Vec::with_capacity(to * to * 4);
    for dy in 0..to {
        let (y0, y1) = (dy as f32 * scale, (dy + 1) as f32 * scale);
        for dx in 0..to {
            let (x0, x1) = (dx as f32 * scale, (dx + 1) as f32 * scale);
            // Sums of colour * alpha, of alpha, and of area, all weighted
            // by how much of the old pixel is covered.
            let mut color = [0.0_f32; 3];
            let (mut alpha, mut area) = (0.0_f32, 0.0_f32);
            for sy in y0 as usize..(y1.ceil() as usize).min(from) {
                let weight_y = overlap(sy, y0, y1);
                for sx in x0 as usize..(x1.ceil() as usize).min(from) {
                    let weight = weight_y * overlap(sx, x0, x1);
                    let pixel = &rgba[(sy * from + sx) * 4..][..4];
                    let covered_alpha = f32::from(pixel[3]) * weight;
                    for (sum, &value) in color.iter_mut().zip(pixel) {
                        *sum += f32::from(value) * covered_alpha;
                    }
                    alpha += covered_alpha;
                    area += weight;
                }
            }
            for sum in color {
                out.push(if alpha > 0.0 { to_byte(sum / alpha) } else { 0 });
            }
            out.push(if area > 0.0 { to_byte(alpha / area) } else { 0 });
        }
    }
    out
}

/// How much of the pixel `index` (which spans `index..index + 1`) lies
/// within `from..to`.
fn overlap(index: usize, from: f32, to: f32) -> f32 {
    (((index + 1) as f32).min(to) - (index as f32).max(from)).max(0.0)
}

fn to_byte(value: f32) -> u8 {
    value.round().clamp(0.0, 255.0) as u8
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    use super::*;

    use Picture::Champion;

    /// A PNG of `side` x `side` pixels in the given colour type and depth.
    fn png_of(
        side: u32,
        color: ColorType,
        depth: BitDepth,
        palette: Option<Vec<u8>>,
        data: &[u8],
    ) -> Vec<u8> {
        let mut bytes = Vec::new();
        let mut encoder = png::Encoder::new(&mut bytes, side, side);
        encoder.set_color(color);
        encoder.set_depth(depth);
        if let Some(palette) = palette {
            encoder.set_palette(palette);
        }
        let mut writer = encoder.write_header().unwrap();
        writer.write_image_data(data).unwrap();
        writer.finish().unwrap();
        bytes
    }

    fn rgb_png(side: u32, pixel: [u8; 3]) -> Vec<u8> {
        let data = pixel.repeat((side * side) as usize);
        png_of(side, ColorType::Rgb, BitDepth::Eight, None, &data)
    }

    #[test]
    fn decodes_rgb_and_keeps_a_small_icon_as_it_is() {
        let bytes = png_of(
            2,
            ColorType::Rgb,
            BitDepth::Eight,
            None,
            &[10, 20, 30, 40, 50, 60, 70, 80, 90, 100, 110, 120],
        );
        let icon = decode(&bytes).unwrap();
        assert_eq!(icon.size, 2);
        assert_eq!(
            &icon.rgba[..],
            [
                10, 20, 30, 255, 40, 50, 60, 255, 70, 80, 90, 255, 100, 110, 120, 255
            ]
        );
    }

    #[test]
    fn decodes_every_colour_type_to_rgba() {
        let rgba = png_of(1, ColorType::Rgba, BitDepth::Eight, None, &[1, 2, 3, 128]);
        assert_eq!(&decode(&rgba).unwrap().rgba[..], [1, 2, 3, 128]);

        let grey = png_of(1, ColorType::Grayscale, BitDepth::Eight, None, &[77]);
        assert_eq!(&decode(&grey).unwrap().rgba[..], [77, 77, 77, 255]);

        let grey_alpha = png_of(
            1,
            ColorType::GrayscaleAlpha,
            BitDepth::Eight,
            None,
            &[77, 9],
        );
        assert_eq!(&decode(&grey_alpha).unwrap().rgba[..], [77, 77, 77, 9]);

        // 16 bits a sample: the high byte is kept.
        let wide = png_of(
            1,
            ColorType::Rgb,
            BitDepth::Sixteen,
            None,
            &[0x12, 0x34, 0x56, 0x78, 0x9a, 0xbc],
        );
        assert_eq!(&decode(&wide).unwrap().rgba[..], [0x12, 0x56, 0x9a, 255]);

        // A 2-bit palette: indexes 0 and 3 of four colours.
        let palette = vec![255, 0, 0, 0, 255, 0, 0, 0, 255, 9, 8, 7];
        let indexed = png_of(
            2,
            ColorType::Indexed,
            BitDepth::Two,
            Some(palette),
            // Two rows of two pixels, each row padded to a byte.
            &[0b0011_0000, 0b1100_0000],
        );
        assert_eq!(
            &decode(&indexed).unwrap().rgba[..],
            [
                255, 0, 0, 255, 9, 8, 7, 255, //
                9, 8, 7, 255, 255, 0, 0, 255
            ]
        );
    }

    #[test]
    fn shrinks_a_large_icon_to_the_icon_size() {
        let icon = decode(&rgb_png(120, [200, 100, 50])).unwrap();
        assert_eq!(icon.size, ICON_SIZE);
        assert_eq!(icon.rgba.len(), (ICON_SIZE * ICON_SIZE * 4) as usize);
        // An even picture stays even: every pixel is the same colour.
        assert!(icon.rgba.chunks(4).all(|p| p == [200, 100, 50, 255]));
    }

    #[test]
    fn turns_down_what_is_not_a_square_icon() {
        let mut wide = Vec::new();
        let mut encoder = png::Encoder::new(&mut wide, 4, 2);
        encoder.set_color(ColorType::Grayscale);
        encoder.set_depth(BitDepth::Eight);
        let mut writer = encoder.write_header().unwrap();
        writer.write_image_data(&[0; 8]).unwrap();
        writer.finish().unwrap();
        let e = decode(&wide).unwrap_err();
        assert!(format!("{e:#}").contains("not square"), "{e:#}");

        let big = png_of(
            MAX_SOURCE_SIDE + 1,
            ColorType::Grayscale,
            BitDepth::Eight,
            None,
            &vec![0; ((MAX_SOURCE_SIDE + 1) * (MAX_SOURCE_SIDE + 1)) as usize],
        );
        let e = decode(&big).unwrap_err();
        assert!(format!("{e:#}").contains("too large"), "{e:#}");

        assert!(decode(b"definitely not a PNG").is_err());
        assert!(decode(&[]).is_err());
        // Cut off in the middle of the pixels.
        let cut = rgb_png(8, [1, 2, 3]);
        assert!(decode(&cut[..cut.len() - 20]).is_err());
    }

    /// Opaque grey pixels as RGBA.
    fn grey(values: &[u8]) -> Vec<u8> {
        values.iter().flat_map(|&v| [v, v, v, 255]).collect()
    }

    #[test]
    fn shrinking_averages_the_pixels_each_new_one_covers() {
        // 4 x 4 to 2 x 2: each new pixel is the mean of a 2 x 2 block.
        #[rustfmt::skip]
        let source = grey(&[
            0, 40, 100, 100,
            80, 120, 100, 100,
            200, 200, 0, 0,
            200, 200, 0, 40,
        ]);
        let small = shrink(&source, 4, 2);
        assert_eq!(small, grey(&[60, 100, 200, 10]));
    }

    #[test]
    fn shrinking_weighs_the_edge_pixels_by_the_part_they_cover() {
        // 3 x 3 to 2 x 2: a new pixel covers 1.5 old ones a side, so the
        // middle pixel is shared by all four.
        let mut source = vec![0; 9];
        source[4] = 255;
        let small = shrink(&grey(&source), 3, 2);
        // The middle pixel's quarter of a 2.25 area: 255 * 0.25 / 2.25.
        assert_eq!(small, grey(&[28, 28, 28, 28]));

        // The corner pixel is covered by one new pixel only, in full.
        let mut source = vec![0; 9];
        source[0] = 255;
        let small = shrink(&grey(&source), 3, 2);
        assert_eq!(small, grey(&[113, 0, 0, 0]));
    }

    #[test]
    fn shrinking_does_not_tint_with_transparent_pixels() {
        // 2 x 2 to 1 x 1: two opaque red pixels and two see-through blue ones.
        let source = [
            255, 0, 0, 255, 0, 0, 255, 0, //
            255, 0, 0, 255, 0, 0, 255, 0,
        ];
        // Pure red, at half the opacity.
        assert_eq!(shrink(&source, 2, 1), [255, 0, 0, 128]);
        // Nothing but see-through pixels stays see-through.
        assert_eq!(shrink(&[9, 9, 9, 0].repeat(4), 2, 1), [0, 0, 0, 0]);
    }

    fn client_for(server: &MockServer) -> LcuClient {
        let port = server.address().port();
        let credentials = Credentials::parse(&format!("LeagueClient:1:{port}:pw:http")).unwrap();
        LcuClient::new(credentials).unwrap()
    }

    async fn icon_arrives(icons: &mut Icons) -> (Picture, Icon) {
        tokio::time::timeout(Duration::from_secs(5), icons.next())
            .await
            .expect("an icon")
    }

    async fn nothing_arrives(icons: &mut Icons) {
        let wait = Duration::from_millis(300);
        assert!(tokio::time::timeout(wait, icons.next()).await.is_err());
    }

    fn icon_path(id: i64) -> String {
        format!("/lol-game-data/assets/v1/champion-icons/{id}.png")
    }

    #[tokio::test]
    async fn fetches_each_wanted_icon_once_and_does_not_retry_a_failure() {
        let server = MockServer::start().await;
        let image = rgb_png(120, [10, 20, 30]);
        // Exactly one request each, over the whole test.
        for id in [266, 103] {
            Mock::given(method("GET"))
                .and(path(icon_path(id)))
                .respond_with(ResponseTemplate::new(200).set_body_bytes(image.clone()))
                .expect(1)
                .mount(&server)
                .await;
        }
        Mock::given(method("GET"))
            .and(path(icon_path(999)))
            .respond_with(ResponseTemplate::new(404))
            .expect(1)
            .mount(&server)
            .await;
        let client = client_for(&server);
        let mut icons = Icons::start();

        // The broken one in the middle doesn't hold up the next one.
        icons.want(
            Some(&client),
            vec![Champion(266), Champion(999), Champion(103)],
        );
        let (first, icon) = icon_arrives(&mut icons).await;
        assert_eq!((first, icon.size), (Champion(266), ICON_SIZE));
        assert_eq!(icon_arrives(&mut icons).await.0, Champion(103));
        nothing_arrives(&mut icons).await;

        // The same request again, and a new request that includes the same
        // champions: nothing is fetched twice, the failure included.
        icons.want(
            Some(&client),
            vec![Champion(266), Champion(999), Champion(103)],
        );
        icons.want(
            Some(&client),
            vec![Champion(103), Champion(999), Champion(266)],
        );
        nothing_arrives(&mut icons).await;
        // `server` checks the request counts when it is dropped.
    }

    #[tokio::test]
    async fn a_failure_is_asked_again_after_the_champ_select_ends() {
        let server = MockServer::start().await;
        // Missing for the first request, there for the second.
        Mock::given(method("GET"))
            .and(path(icon_path(7)))
            .respond_with(ResponseTemplate::new(404))
            .up_to_n_times(1)
            .expect(1)
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path(icon_path(7)))
            .respond_with(ResponseTemplate::new(200).set_body_bytes(rgb_png(48, [1, 1, 1])))
            .expect(1)
            .mount(&server)
            .await;
        let client = client_for(&server);
        let mut icons = Icons::start();

        icons.want(Some(&client), vec![Champion(7)]);
        nothing_arrives(&mut icons).await;
        // Nothing is wanted between two champ selects; the task needs a
        // moment to notice, or the two requests merge into one.
        icons.want(Some(&client), vec![]);
        tokio::time::sleep(Duration::from_millis(50)).await;
        icons.want(Some(&client), vec![Champion(7)]);
        assert_eq!(icon_arrives(&mut icons).await.0, Champion(7));
    }

    #[tokio::test]
    async fn nothing_is_fetched_without_a_client() {
        let mut icons = Icons::start();
        icons.want(None, vec![Champion(1), Champion(2), Champion(3)]);
        nothing_arrives(&mut icons).await;
    }

    #[tokio::test]
    async fn asking_for_the_same_thing_again_changes_nothing() {
        let icons = Icons::start();
        let mut changes = icons.wanted.subscribe();
        icons.want(None, vec![]);
        assert!(!changes.has_changed().unwrap());
        icons.want(None, vec![Champion(1)]);
        assert!(changes.has_changed().unwrap());
        changes.borrow_and_update();
        icons.want(None, vec![Champion(1)]);
        assert!(!changes.has_changed().unwrap());
    }
}
