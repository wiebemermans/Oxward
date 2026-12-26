//! Champion and item icons and item prices, fetched from the League client as
//! a background task so the screen never waits for them. The window gets ready
//! pixels and makes no calls of its own.
//!
//! The backend says which pictures are on screen over a `watch` channel,
//! together with the client to ask; the icons come back over an `mpsc`
//! channel, one per picture. The client serves them from its own game data
//! (`/lol-game-data/assets`), so no internet request is involved.
//!
//! A champion's icon has a path that follows from its id. An item's doesn't,
//! so the first item wanted from a client loads its item list for the paths.
//! The list also says what each item costs and which ones are boots, so that
//! is sent over the same channel as soon as it is in, without a second download.

use std::collections::{HashMap, HashSet};
use std::io::Cursor;
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, Result, bail, ensure};
use oxward_lcu::{Credentials, LcuClient, items};
use oxward_ui::model::{Icon, Picture};
use png::{BitDepth, ColorType, Transformations};
use tokio::sync::{mpsc, watch};
use tokio::task::JoinHandle;
use tokio::time::Instant;
use tracing::debug;

/// The side champion icons are kept at. The window draws them at about 24
/// points; 48 pixels cover a display scaled to 200%.
pub(crate) const CHAMPION_ICON_SIZE: u32 = 48;

/// The same for item icons, which are drawn at 22 points; 44 pixels cover a
/// display scaled to 200%.
pub(crate) const ITEM_ICON_SIZE: u32 = 44;

/// The client's item list is large (some 680 KB) but local. A client that
/// takes longer than this is hanging.
const ITEM_LIST_TIMEOUT: Duration = Duration::from_secs(10);

/// How often to ask for the item list before giving up. It is first needed
/// while the game is starting, when the PC is at its busiest, and without it
/// the whole game has no item icons and no item values.
const ITEM_LIST_TRIES: u32 = 4;

/// The pause between two tries, so that a busy client isn't kept busy.
const ITEM_LIST_PAUSE: Duration = Duration::from_secs(30);

/// A larger picture is not an icon (champions' are 120 or so, items' 64), and
/// its pixels would take megabytes to decode.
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

/// What the task hands back.
#[derive(Debug)]
pub enum Arrived {
    /// A wanted icon, with what it shows.
    Icon(Picture, Icon),
    /// What this client's item list says. Sent once per list, before its
    /// first item icon.
    Shop(Shop),
}

/// What the item list says about the items besides their icons.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Shop {
    /// Item id → what it costs, with the items it is built from. Only the
    /// items with a known price.
    pub prices: HashMap<i64, u32>,
    /// The ids of all boots.
    pub boots: HashSet<i64>,
}

/// The icon side of the app: asks for the icons that are wanted and hands
/// back each one once it is decoded, and the [`Shop`] once it is known.
pub struct Icons {
    wanted: watch::Sender<Wanted>,
    arrived: mpsc::Receiver<Arrived>,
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

    /// The next icon, or the shop. Waits forever when there is none, so it
    /// can sit in a `select!`.
    pub async fn next(&mut self) -> Arrived {
        match self.arrived.recv().await {
            Some(arrived) => arrived,
            // The task ended, which it only does when this side is gone.
            None => std::future::pending().await,
        }
    }
}

/// What is known about where the current client keeps its item icons.
enum ItemPaths {
    /// Not asked for yet.
    NotLoaded,
    /// Item id to icon path.
    Loaded(HashMap<i64, String>),
    /// The list didn't load, this many times in a row. It is asked again at
    /// `retry`; `None` after the last try, until failures are forgotten.
    Failed { tries: u32, retry: Option<Instant> },
}

impl ItemPaths {
    /// The state after one more failure.
    fn failed_again(&self) -> Self {
        let tries = match self {
            Self::Failed { tries, .. } => tries + 1,
            Self::NotLoaded | Self::Loaded(_) => 1,
        };
        let retry = (tries < ITEM_LIST_TRIES).then(|| Instant::now() + ITEM_LIST_PAUSE);
        Self::Failed { tries, retry }
    }

    /// Whether it is time to ask for the list.
    fn is_due(&self) -> bool {
        match self {
            Self::NotLoaded => true,
            Self::Loaded(_) => false,
            Self::Failed { retry, .. } => retry.is_some_and(|at| at <= Instant::now()),
        }
    }
}

/// Fetches what is wanted, one icon at a time (they are small and local).
/// When the wanted set changes, the icon fetch under way is dropped and a new
/// pass starts; that is safe because nothing is recorded until a fetch is done.
async fn run(mut wanted: watch::Receiver<Wanted>, arrived: mpsc::Sender<Arrived>) {
    // Sent to the backend, which keeps them for the whole run: icons change
    // with a patch, and a new champion's or item's icon is a new id.
    let mut sent: HashSet<Picture> = HashSet::new();
    // What this client could not give (no such icon, or it was busy or
    // closing), so it isn't asked again in a loop.
    let mut failed: HashSet<Picture> = HashSet::new();
    let mut item_paths = ItemPaths::NotLoaded;
    // The client `failed` and `item_paths` belong to.
    let mut asked: Option<Credentials> = None;

    'wanted: loop {
        let current = wanted.borrow_and_update().clone();
        // Another client, or nothing on screen any more: ask again next time.
        // The item list itself stays good for as long as the client does.
        let credentials = current.client.as_ref().map(LcuClient::credentials);
        let other_client = credentials != asked.as_ref();
        if other_client || current.pictures.is_empty() {
            failed.clear();
            if other_client || matches!(item_paths, ItemPaths::Failed { .. }) {
                item_paths = ItemPaths::NotLoaded;
            }
            asked = credentials.cloned();
        }
        let items = current.pictures.iter().any(is_item);
        if let Some(client) = &current.client {
            let mut missing: Vec<Picture> = current
                .pictures
                .iter()
                .copied()
                .filter(|picture| !sent.contains(picture) && !failed.contains(picture))
                .collect();
            // Champions first, so that they never wait for the item list.
            missing.sort_by_key(is_item);
            for picture in missing {
                let (path, size) = match picture {
                    Picture::Champion(id) => (
                        format!("/lol-game-data/assets/v1/champion-icons/{id}.png"),
                        CHAMPION_ICON_SIZE,
                    ),
                    Picture::Item(id) => match &item_paths {
                        // Only items are left, and the list comes after the
                        // champions, below.
                        ItemPaths::NotLoaded | ItemPaths::Failed { .. } => break,
                        ItemPaths::Loaded(paths) => match paths.get(&id) {
                            Some(path) => (path.clone(), ITEM_ICON_SIZE),
                            None => {
                                debug!("no icon for {picture:?}: not in the item list");
                                failed.insert(picture);
                                continue;
                            }
                        },
                    },
                };
                let fetched = tokio::select! {
                    changed = wanted.changed() => {
                        if changed.is_err() {
                            return;
                        }
                        continue 'wanted;
                    }
                    fetched = fetch(client, &path, size) => fetched,
                };
                match fetched {
                    Ok(icon) => {
                        if arrived.send(Arrived::Icon(picture, icon)).await.is_err() {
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
            // Also when every icon is here already: they may be from before
            // the client was updated, and prices change with a patch.
            if items && item_paths.is_due() {
                // Not dropped when the wanted set changes: in a game that can
                // be every few seconds, and a load that starts over each time
                // might never finish.
                item_paths = match load_items(client).await {
                    Ok((paths, shop)) => {
                        if arrived.send(Arrived::Shop(shop)).await.is_err() {
                            return;
                        }
                        ItemPaths::Loaded(paths)
                    }
                    Err(e) => {
                        debug!("no item icons or prices: {e:#}");
                        item_paths.failed_again()
                    }
                };
                // Now the items, and the set may have changed meanwhile.
                continue 'wanted;
            }
        }
        let retry = match item_paths {
            ItemPaths::Failed { retry, .. } if items => retry,
            _ => None,
        };
        tokio::select! {
            changed = wanted.changed() => if changed.is_err() {
                return;
            },
            () = sleep_until(retry) => {}
        }
    }
}

/// Waits forever without a time.
async fn sleep_until(at: Option<Instant>) {
    match at {
        Some(at) => tokio::time::sleep_until(at).await,
        None => std::future::pending().await,
    }
}

fn is_item(picture: &Picture) -> bool {
    matches!(picture, Picture::Item(_))
}

/// The client's item list, as the icon paths the task keeps and the shop it
/// passes on.
async fn load_items(client: &LcuClient) -> Result<(HashMap<i64, String>, Shop)> {
    let items = tokio::time::timeout(ITEM_LIST_TIMEOUT, items::fetch(client))
        .await
        .context("the item list took too long")?
        .context("the item list didn't load")?;
    let mut paths = HashMap::new();
    let mut shop = Shop::default();
    for (id, item) in items {
        if let Some(path) = item.icon_path {
            paths.insert(id, path);
        }
        if let Some(price) = item.price {
            shop.prices.insert(id, price);
        }
        if item.boots {
            shop.boots.insert(id);
        }
    }
    Ok((paths, shop))
}

/// Asks the client for one icon and makes it ready to draw. The decoding is
/// a fraction of a millisecond, so it runs right here.
async fn fetch(client: &LcuClient, path: &str, size: u32) -> Result<Icon> {
    let bytes = client.get_bytes(path).await?;
    decode(&bytes, size)
}

/// Decodes a PNG of any colour type into square RGBA pixels, shrunk to
/// `target` a side (smaller pictures are kept as they are).
fn decode(png_bytes: &[u8], target: u32) -> Result<Icon> {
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
    let (size, rgba) = if width > target {
        (target, shrink(&rgba, side, target as usize))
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
    use oxward_lcu::items::ITEMS_PATH;
    use serde_json::{Value, json};
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    use super::*;

    use Picture::{Champion, Item};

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
        let icon = decode(&bytes, CHAMPION_ICON_SIZE).unwrap();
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
        assert_eq!(
            &decode(&rgba, CHAMPION_ICON_SIZE).unwrap().rgba[..],
            [1, 2, 3, 128]
        );

        let grey = png_of(1, ColorType::Grayscale, BitDepth::Eight, None, &[77]);
        assert_eq!(
            &decode(&grey, CHAMPION_ICON_SIZE).unwrap().rgba[..],
            [77, 77, 77, 255]
        );

        let grey_alpha = png_of(
            1,
            ColorType::GrayscaleAlpha,
            BitDepth::Eight,
            None,
            &[77, 9],
        );
        assert_eq!(
            &decode(&grey_alpha, CHAMPION_ICON_SIZE).unwrap().rgba[..],
            [77, 77, 77, 9]
        );

        // 16 bits a sample: the high byte is kept.
        let wide = png_of(
            1,
            ColorType::Rgb,
            BitDepth::Sixteen,
            None,
            &[0x12, 0x34, 0x56, 0x78, 0x9a, 0xbc],
        );
        assert_eq!(
            &decode(&wide, CHAMPION_ICON_SIZE).unwrap().rgba[..],
            [0x12, 0x56, 0x9a, 255]
        );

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
            &decode(&indexed, CHAMPION_ICON_SIZE).unwrap().rgba[..],
            [
                255, 0, 0, 255, 9, 8, 7, 255, //
                9, 8, 7, 255, 255, 0, 0, 255
            ]
        );
    }

    #[test]
    fn shrinks_a_large_icon_to_the_icon_size() {
        let icon = decode(&rgb_png(120, [200, 100, 50]), CHAMPION_ICON_SIZE).unwrap();
        assert_eq!(icon.size, CHAMPION_ICON_SIZE);
        assert_eq!(
            icon.rgba.len(),
            (CHAMPION_ICON_SIZE * CHAMPION_ICON_SIZE * 4) as usize
        );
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
        let e = decode(&wide, CHAMPION_ICON_SIZE).unwrap_err();
        assert!(format!("{e:#}").contains("not square"), "{e:#}");

        let big = png_of(
            MAX_SOURCE_SIDE + 1,
            ColorType::Grayscale,
            BitDepth::Eight,
            None,
            &vec![0; ((MAX_SOURCE_SIDE + 1) * (MAX_SOURCE_SIDE + 1)) as usize],
        );
        let e = decode(&big, CHAMPION_ICON_SIZE).unwrap_err();
        assert!(format!("{e:#}").contains("too large"), "{e:#}");

        assert!(decode(b"definitely not a PNG", CHAMPION_ICON_SIZE).is_err());
        assert!(decode(&[], CHAMPION_ICON_SIZE).is_err());
        // Cut off in the middle of the pixels.
        let cut = rgb_png(8, [1, 2, 3]);
        assert!(decode(&cut[..cut.len() - 20], CHAMPION_ICON_SIZE).is_err());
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

    async fn next_arrives(icons: &mut Icons) -> Arrived {
        tokio::time::timeout(Duration::from_secs(5), icons.next())
            .await
            .expect("an icon or prices")
    }

    /// The next icon, whatever prices come before it.
    async fn icon_arrives(icons: &mut Icons) -> (Picture, Icon) {
        loop {
            if let Arrived::Icon(picture, icon) = next_arrives(icons).await {
                return (picture, icon);
            }
        }
    }

    async fn prices_arrive(icons: &mut Icons) -> HashMap<i64, u32> {
        match next_arrives(icons).await {
            Arrived::Shop(shop) => shop.prices,
            other => panic!("expected prices, got {other:?}"),
        }
    }

    /// An icon, not prices: nothing is allowed to come before it.
    async fn only_an_icon_arrives(icons: &mut Icons) -> Picture {
        match next_arrives(icons).await {
            Arrived::Icon(picture, _) => picture,
            other => panic!("expected an icon, got {other:?}"),
        }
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
        assert_eq!((first, icon.size), (Champion(266), CHAMPION_ICON_SIZE));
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

    fn item_icon_path(id: i64) -> String {
        format!("/lol-game-data/assets/ASSETS/Items/Icons2D/{id}_Icon.png")
    }

    /// The item list as the client shapes it, with fields Oxward ignores.
    fn item_list(ids: &[i64]) -> ResponseTemplate {
        let entries: Vec<Value> = ids
            .iter()
            .map(|&id| json!({"id": id, "name": "Boots", "iconPath": item_icon_path(id)}))
            .collect();
        ResponseTemplate::new(200).set_body_json(entries)
    }

    /// Serves `body` at `at`, and checks that it is asked for `times`.
    async fn serve(server: &MockServer, at: &str, body: ResponseTemplate, times: u64) {
        Mock::given(method("GET"))
            .and(path(at))
            .respond_with(body)
            .expect(times)
            .mount(server)
            .await;
    }

    fn image(side: u32) -> ResponseTemplate {
        ResponseTemplate::new(200).set_body_bytes(rgb_png(side, [10, 20, 30]))
    }

    #[tokio::test]
    async fn item_icons_are_kept_smaller_than_champion_icons() {
        let server = MockServer::start().await;
        serve(&server, ITEMS_PATH, item_list(&[1001]), 1).await;
        serve(&server, &item_icon_path(1001), image(64), 1).await;
        serve(&server, &icon_path(266), image(120), 1).await;
        let client = client_for(&server);
        let mut icons = Icons::start();

        icons.want(Some(&client), vec![Item(1001), Champion(266)]);
        // The champion goes first: it doesn't need the item list.
        let (first, icon) = icon_arrives(&mut icons).await;
        assert_eq!((first, icon.size), (Champion(266), CHAMPION_ICON_SIZE));
        let (second, icon) = icon_arrives(&mut icons).await;
        assert_eq!((second, icon.size), (Item(1001), ITEM_ICON_SIZE));
        assert_eq!(
            icon.rgba.len(),
            (ITEM_ICON_SIZE * ITEM_ICON_SIZE * 4) as usize
        );
    }

    #[tokio::test]
    async fn the_item_list_is_asked_once_a_client() {
        let first = MockServer::start().await;
        serve(&first, ITEMS_PATH, item_list(&[1, 2, 3]), 1).await;
        for id in [1, 2, 3] {
            serve(&first, &item_icon_path(id), image(64), 1).await;
        }
        let second = MockServer::start().await;
        serve(&second, ITEMS_PATH, item_list(&[4]), 1).await;
        serve(&second, &item_icon_path(4), image(64), 1).await;
        let mut icons = Icons::start();

        let client = client_for(&first);
        icons.want(Some(&client), vec![Item(1), Item(2)]);
        assert_eq!(icon_arrives(&mut icons).await.0, Item(1));
        assert_eq!(icon_arrives(&mut icons).await.0, Item(2));
        // Nothing wanted in between doesn't drop a list that loaded.
        icons.want(Some(&client), vec![]);
        tokio::time::sleep(Duration::from_millis(50)).await;
        icons.want(Some(&client), vec![Item(3)]);
        assert_eq!(icon_arrives(&mut icons).await.0, Item(3));

        icons.want(Some(&client_for(&second)), vec![Item(4)]);
        assert_eq!(icon_arrives(&mut icons).await.0, Item(4));
    }

    /// Fails this many requests for the item list, and serves it after that.
    async fn serve_list_after_failures(server: &MockServer, failures: u64, list: ResponseTemplate) {
        Mock::given(method("GET"))
            .and(path(ITEMS_PATH))
            .respond_with(ResponseTemplate::new(500))
            .up_to_n_times(failures)
            .expect(failures)
            .mount(server)
            .await;
        serve(server, ITEMS_PATH, list, 1).await;
    }

    /// Skips the clock ahead. Not a test that runs on paused time: that skips
    /// ahead by itself whenever the task waits for the server.
    async fn time_passes(duration: Duration) {
        tokio::time::pause();
        tokio::time::advance(duration).await;
        tokio::time::resume();
    }

    #[tokio::test]
    async fn a_failed_item_list_is_asked_again_after_a_pause() {
        let server = MockServer::start().await;
        serve_list_after_failures(&server, 2, priced_list(&[(1, Some(300))])).await;
        serve(&server, &item_icon_path(1), image(64), 1).await;
        serve(&server, &icon_path(5), image(48), 1).await;
        serve(&server, &icon_path(6), image(48), 1).await;
        let client = client_for(&server);
        let mut icons = Icons::start();

        icons.want(Some(&client), vec![Item(1), Item(2), Champion(5)]);
        assert_eq!(only_an_icon_arrives(&mut icons).await, Champion(5));
        // A failed list sends no prices either.
        nothing_arrives(&mut icons).await;
        // What changes on screen in the meantime doesn't bring the next try
        // closer, and doesn't put it off.
        time_passes(ITEM_LIST_PAUSE / 2).await;
        icons.want(Some(&client), vec![Item(1), Item(3), Champion(6)]);
        assert_eq!(only_an_icon_arrives(&mut icons).await, Champion(6));
        nothing_arrives(&mut icons).await;

        // The second try fails too, and the third gives everything, for an
        // item that was wanted all along.
        time_passes(ITEM_LIST_PAUSE / 2).await;
        nothing_arrives(&mut icons).await;
        time_passes(ITEM_LIST_PAUSE).await;
        assert_eq!(prices_arrive(&mut icons).await, HashMap::from([(1, 300)]));
        assert_eq!(only_an_icon_arrives(&mut icons).await, Item(1));
        time_passes(ITEM_LIST_PAUSE * 10).await;
        nothing_arrives(&mut icons).await;
    }

    #[tokio::test]
    async fn a_list_that_keeps_failing_is_left_alone_until_nothing_was_wanted() {
        let server = MockServer::start().await;
        let tries = u64::from(ITEM_LIST_TRIES);
        serve_list_after_failures(&server, tries, item_list(&[1])).await;
        serve(&server, &item_icon_path(1), image(64), 1).await;
        let client = client_for(&server);
        let mut icons = Icons::start();

        // The last rounds ask nothing any more.
        icons.want(Some(&client), vec![Item(1)]);
        for _ in 0..ITEM_LIST_TRIES + 2 {
            nothing_arrives(&mut icons).await;
            time_passes(ITEM_LIST_PAUSE).await;
        }
        icons.want(Some(&client), vec![Item(1), Item(2)]);
        nothing_arrives(&mut icons).await;
        let asked = server.received_requests().await.unwrap().len();
        assert_eq!(asked as u64, tries);

        icons.want(Some(&client), vec![]);
        tokio::time::sleep(Duration::from_millis(50)).await;
        icons.want(Some(&client), vec![Item(1)]);
        assert_eq!(icon_arrives(&mut icons).await.0, Item(1));
    }

    /// Between two games nobody needs the list, so nothing wakes up for it.
    #[tokio::test]
    async fn a_failed_item_list_is_not_asked_again_without_items_on_screen() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path(ITEMS_PATH))
            .respond_with(ResponseTemplate::new(500))
            .expect(1)
            .mount(&server)
            .await;
        serve(&server, &icon_path(5), image(48), 1).await;
        let client = client_for(&server);
        let mut icons = Icons::start();

        icons.want(Some(&client), vec![Item(1)]);
        nothing_arrives(&mut icons).await;
        icons.want(Some(&client), vec![Champion(5)]);
        assert_eq!(only_an_icon_arrives(&mut icons).await, Champion(5));
        time_passes(ITEM_LIST_PAUSE * 2).await;
        nothing_arrives(&mut icons).await;
    }

    #[tokio::test]
    async fn an_unknown_item_and_a_path_outside_the_assets_are_not_requested() {
        let server = MockServer::start().await;
        let list = json!([
            {"id": 1, "iconPath": "/lol-summoner/v1/current-summoner"},
            {"id": 2, "iconPath": null},
            {"name": "no id"},
            {"id": 3, "iconPath": item_icon_path(3)},
        ]);
        let list = ResponseTemplate::new(200).set_body_json(list);
        serve(&server, ITEMS_PATH, list, 1).await;
        serve(&server, &item_icon_path(3), image(64), 1).await;
        let client = client_for(&server);
        let mut icons = Icons::start();

        icons.want(Some(&client), vec![Item(9), Item(1), Item(2), Item(3)]);
        assert_eq!(icon_arrives(&mut icons).await.0, Item(3));
        nothing_arrives(&mut icons).await;
        // The list and the one good icon, nothing else.
        assert_eq!(server.received_requests().await.unwrap().len(), 2);
    }

    /// The item list with a price per item, or none.
    fn priced_list(entries: &[(i64, Option<u32>)]) -> ResponseTemplate {
        let entries: Vec<Value> = entries
            .iter()
            .map(|&(id, price)| {
                json!({"id": id, "iconPath": item_icon_path(id), "priceTotal": price})
            })
            .collect();
        ResponseTemplate::new(200).set_body_json(entries)
    }

    #[tokio::test]
    async fn prices_come_once_a_client_and_before_its_first_item_icon() {
        let first = MockServer::start().await;
        let list = priced_list(&[(1, Some(300)), (2, Some(0)), (3, None)]);
        serve(&first, ITEMS_PATH, list, 1).await;
        for id in [1, 2, 3] {
            serve(&first, &item_icon_path(id), image(64), 1).await;
        }
        serve(&first, &icon_path(5), image(48), 1).await;
        let second = MockServer::start().await;
        serve(&second, ITEMS_PATH, priced_list(&[(4, Some(900))]), 1).await;
        serve(&second, &item_icon_path(4), image(64), 1).await;
        let mut icons = Icons::start();

        let client = client_for(&first);
        icons.want(Some(&client), vec![Item(1), Champion(5), Item(2)]);
        assert_eq!(only_an_icon_arrives(&mut icons).await, Champion(5));
        // The item without a price is not in the map.
        let prices = prices_arrive(&mut icons).await;
        assert_eq!(prices, HashMap::from([(1, 300), (2, 0)]));
        assert_eq!(only_an_icon_arrives(&mut icons).await, Item(1));
        assert_eq!(only_an_icon_arrives(&mut icons).await, Item(2));
        nothing_arrives(&mut icons).await;
        icons.want(Some(&client), vec![]);
        tokio::time::sleep(Duration::from_millis(50)).await;
        icons.want(Some(&client), vec![Item(3)]);
        assert_eq!(only_an_icon_arrives(&mut icons).await, Item(3));
        nothing_arrives(&mut icons).await;

        icons.want(Some(&client_for(&second)), vec![Item(4)]);
        assert_eq!(prices_arrive(&mut icons).await, HashMap::from([(4, 900)]));
        assert_eq!(only_an_icon_arrives(&mut icons).await, Item(4));
    }

    #[tokio::test]
    async fn the_shop_knows_the_boots() {
        let server = MockServer::start().await;
        let list = json!([
            {"id": 1001, "categories": ["Boots"], "priceTotal": 300},
            {"id": 1042, "categories": ["AttackSpeed"], "priceTotal": 250},
            // Boots count without a price too.
            {"id": 3006, "categories": ["Boots"]},
        ]);
        let list = ResponseTemplate::new(200).set_body_json(list);
        serve(&server, ITEMS_PATH, list, 1).await;
        let client = client_for(&server);
        let mut icons = Icons::start();

        icons.want(Some(&client), vec![Item(1001)]);
        let Arrived::Shop(shop) = next_arrives(&mut icons).await else {
            panic!("expected the shop");
        };
        let expected = Shop {
            prices: HashMap::from([(1001, 300), (1042, 250)]),
            boots: HashSet::from([1001, 3006]),
        };
        assert_eq!(shop, expected);
    }

    #[tokio::test]
    async fn another_client_sends_its_prices_even_when_every_icon_is_known() {
        let before = MockServer::start().await;
        serve(&before, ITEMS_PATH, priced_list(&[(1, Some(300))]), 1).await;
        serve(&before, &item_icon_path(1), image(64), 1).await;
        // The same client after a patch: another price, and no need to ask for
        // the icon again.
        let after = MockServer::start().await;
        serve(&after, ITEMS_PATH, priced_list(&[(1, Some(350))]), 1).await;
        serve(&after, &item_icon_path(1), image(64), 0).await;
        let mut icons = Icons::start();

        icons.want(Some(&client_for(&before)), vec![Item(1)]);
        assert_eq!(prices_arrive(&mut icons).await, HashMap::from([(1, 300)]));
        assert_eq!(only_an_icon_arrives(&mut icons).await, Item(1));
        // It closes, and starts again.
        icons.want(None, vec![]);
        tokio::time::sleep(Duration::from_millis(50)).await;
        icons.want(Some(&client_for(&after)), vec![Item(1)]);
        assert_eq!(prices_arrive(&mut icons).await, HashMap::from([(1, 350)]));
        nothing_arrives(&mut icons).await;
    }

    #[tokio::test]
    async fn champions_alone_never_load_the_item_list() {
        let server = MockServer::start().await;
        serve(&server, ITEMS_PATH, item_list(&[1]), 0).await;
        serve(&server, &icon_path(5), image(48), 1).await;
        let client = client_for(&server);
        let mut icons = Icons::start();

        icons.want(Some(&client), vec![Champion(5)]);
        assert_eq!(only_an_icon_arrives(&mut icons).await, Champion(5));
        // No list, so no prices.
        nothing_arrives(&mut icons).await;
    }

    #[tokio::test]
    async fn a_changed_set_does_not_drop_the_item_list_load() {
        let server = MockServer::start().await;
        let slow = item_list(&[1, 2]).set_delay(Duration::from_millis(200));
        serve(&server, ITEMS_PATH, slow, 1).await;
        serve(&server, &item_icon_path(2), image(64), 1).await;
        let client = client_for(&server);
        let mut icons = Icons::start();

        icons.want(Some(&client), vec![Item(1)]);
        tokio::time::sleep(Duration::from_millis(50)).await;
        // Item 1 is gone from the screen before the list is in.
        icons.want(Some(&client), vec![Item(2)]);
        assert_eq!(icon_arrives(&mut icons).await.0, Item(2));
        nothing_arrives(&mut icons).await;
    }
}
