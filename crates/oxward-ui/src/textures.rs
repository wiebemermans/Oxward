//! Champion and item icons on one texture, an atlas. The pixels come ready in
//! the snapshot (the app shell fetched and decoded them); the window copies
//! each one into a cell of the atlas the first time it is drawn.
//!
//! Why one texture: each texture costs far more in Task Manager than its
//! pixels (about 0.1 to 0.2 MB each, measured in phase 3), and the window is to
//! show up to ten champion icons and seventy item icons at once. The atlas is
//! 512 by 512 pixels, 1 MB, for up to 100 icons.
//!
//! The atlas is made by the first frame that draws an icon, and goes at the
//! end of a frame that drew none (champ select over, or the settings page), so
//! an idle window pays nothing. Until then icons keep their cells, drawn or
//! not; a cell is only taken over when a new picture needs one and none is
//! free.

use std::collections::HashMap;

use eframe::egui::{
    self, Color32, ColorImage, Context, Rect, TextureHandle, TextureOptions, load::SizedTexture,
};

use crate::model::{Icon, Picture};

/// The largest icon the atlas takes, in pixels per side.
const MAX_ICON: usize = 48;
/// A cell: the largest icon with a border of one pixel on each side.
const CELL: usize = MAX_ICON + 2;
/// Cells in a row, and rows of cells.
const GRID: usize = 10;
const CELLS: usize = GRID * GRID;
/// Side of the atlas in pixels. A power of two, with a few pixels to spare.
const ATLAS: usize = 512;

/// The atlas, kept by the window between frames.
#[derive(Default)]
pub struct Textures {
    atlas: Option<Atlas>,
    /// Counts the frames, to tell which cells this one has drawn.
    frame: u64,
}

impl Textures {
    /// Call at the end of every frame: drops the atlas if that frame drew no
    /// icon, so it takes no video memory while there is nothing to show. The
    /// icons are copied in again when they are next drawn.
    pub fn end_frame(&mut self) {
        let frame = self.frame;
        if self
            .atlas
            .as_ref()
            .is_some_and(|atlas| atlas.slots.iter().all(|slot| slot.drawn != frame))
        {
            self.atlas = None;
        }
        self.frame += 1;
    }
}

/// The texture and what its cells hold.
struct Atlas {
    texture: TextureHandle,
    /// The cells in use, row by row: the first is the top left one.
    slots: Vec<Slot>,
}

/// What one cell holds.
struct Slot {
    picture: Picture,
    /// Side of the icon that was copied in.
    side: usize,
    /// The last frame that drew it.
    drawn: u64,
}

impl Atlas {
    fn new(ctx: &Context) -> Self {
        let empty = ColorImage::filled([ATLAS, ATLAS], Color32::TRANSPARENT);
        Self {
            texture: ctx.load_texture("icons", empty, TextureOptions::LINEAR),
            slots: Vec::new(),
        }
    }

    /// The cell that holds `picture`, copying its icon into one first if need
    /// be. `None` when this frame has drawn every cell.
    ///
    /// A picture keeps the pixels it was first copied in with. The app shell
    /// fetches each icon once per run, so they don't change; if one did, the
    /// old one would show until its cell was taken over or the atlas went.
    fn cell(&mut self, picture: Picture, icon: &Icon, frame: u64) -> Option<usize> {
        if let Some(cell) = self.slots.iter().position(|slot| slot.picture == picture) {
            self.slots[cell].drawn = frame;
            return Some(cell);
        }
        let side = icon.size as usize;
        let slot = Slot {
            picture,
            side,
            drawn: frame,
        };
        let cell = if self.slots.len() < CELLS {
            self.slots.push(slot);
            self.slots.len() - 1
        } else {
            // Take over the cell drawn longest ago, so one that the last frame
            // drew goes only when there is no other. Never one that this frame
            // drew: egui paints after the whole frame is built, so the earlier
            // icon would show the new picture.
            let (cell, _) = self
                .slots
                .iter()
                .enumerate()
                .filter(|(_, slot)| slot.drawn != frame)
                .min_by_key(|(_, slot)| slot.drawn)?;
            self.slots[cell] = slot;
            cell
        };
        self.texture.set_partial(
            corner(cell),
            padded(side, &icon.rgba),
            TextureOptions::LINEAR,
        );
        Some(cell)
    }

    /// Where the icon in `cell` is in the texture, without its border, as
    /// fractions of the texture's side.
    fn uv(&self, cell: usize) -> Rect {
        let [x, y] = corner(cell);
        let at = |pixel: usize| pixel as f32 / ATLAS as f32;
        let side = at(self.slots[cell].side);
        Rect::from_min_size(egui::pos2(at(x + 1), at(y + 1)), egui::vec2(side, side))
    }
}

/// The top left pixel of a cell.
fn corner(cell: usize) -> [usize; 2] {
    [cell % GRID * CELL, cell / GRID * CELL]
}

/// The icon with a border of one pixel that repeats its edge. Linear filtering
/// at the edge of an icon reads the pixels next to it, which would otherwise be
/// another icon's, or transparent.
fn padded(side: usize, rgba: &[u8]) -> ColorImage {
    let with_border = side + 2;
    // Which row or column of the icon a row or column of the result copies.
    let source = |at: usize| at.saturating_sub(1).min(side - 1);
    let pixels = (0..with_border * with_border)
        .map(|i| {
            let start = (source(i / with_border) * side + source(i % with_border)) * 4;
            let p = &rgba[start..start + 4];
            Color32::from_rgba_unmultiplied(p[0], p[1], p[2], p[3])
        })
        .collect();
    ColorImage::new([with_border, with_border], pixels)
}

/// What a frame needs to draw icons: the icons in the snapshot, and
/// the atlas to add to.
pub struct Pictures<'a> {
    textures: &'a mut Textures,
    icons: &'a HashMap<Picture, Icon>,
}

impl<'a> Pictures<'a> {
    pub fn new(textures: &'a mut Textures, icons: &'a HashMap<Picture, Icon>) -> Self {
        Self { textures, icons }
    }

    /// Whether `picture` has an icon that can be drawn.
    pub fn has(&self, picture: Picture) -> bool {
        self.icons.get(&picture).is_some_and(usable)
    }

    /// The icon of `picture`, `size` points square, ready to add to a `Ui`;
    /// `None` when there is no (usable) icon, or when this frame has already
    /// drawn as many pictures as the atlas holds.
    pub fn image(
        &mut self,
        ctx: &Context,
        picture: Picture,
        size: f32,
    ) -> Option<egui::Image<'static>> {
        let icon = self.icons.get(&picture).filter(|icon| usable(icon))?;
        let frame = self.textures.frame;
        let atlas = self.textures.atlas.get_or_insert_with(|| Atlas::new(ctx));
        let cell = atlas.cell(picture, icon, frame)?;
        let texture = SizedTexture::new(atlas.texture.id(), egui::vec2(size, size));
        Some(egui::Image::new(texture).uv(atlas.uv(cell)))
    }
}

#[cfg(test)]
impl Textures {
    /// How many pictures hold a cell of the atlas, for the tests.
    pub(crate) fn uploaded(&self) -> usize {
        self.atlas.as_ref().map_or(0, |atlas| atlas.slots.len())
    }
}

/// An icon whose pixels fit its size, and whose size fits a cell. egui panics
/// on a mismatch, so anything else is treated as no icon rather than trusted.
fn usable(icon: &Icon) -> bool {
    let side = icon.size as usize;
    (1..=MAX_ICON).contains(&side) && icon.rgba.len() == side * side * 4
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use eframe::egui::epaint::ImageDelta;

    use super::*;

    use Picture::{Champion, Item};

    fn icon(size: u32, bytes: usize) -> Icon {
        Icon {
            size,
            rgba: Arc::from(vec![200; bytes]),
        }
    }

    /// Small icons for the items `0..count`.
    fn items(count: i64) -> HashMap<Picture, Icon> {
        (0..count).map(|id| (Item(id), icon(2, 16))).collect()
    }

    /// Draws these items in one frame and returns where in the atlas each one
    /// is, or `None` for one that was refused.
    fn frame(
        ctx: &Context,
        textures: &mut Textures,
        icons: &HashMap<Picture, Icon>,
        ids: impl IntoIterator<Item = i64>,
    ) -> Vec<Option<Rect>> {
        let mut pictures = Pictures::new(textures, icons);
        let uvs = ids
            .into_iter()
            .map(|id| {
                let image = pictures.image(ctx, Item(id), 24.0);
                image.map(|image| image.image_options().uv)
            })
            .collect();
        textures.end_frame();
        uvs
    }

    /// The uploads to textures since the last call, one list for each texture.
    /// egui's own font texture, the default id, is left out.
    fn uploads(ctx: &Context) -> Vec<Vec<ImageDelta>> {
        let mut delta = ctx.tex_manager().write().take_delta();
        let uploads = delta
            .set
            .iter()
            .filter(|(id, _)| **id != egui::TextureId::default())
            .map(|(_, deltas)| deltas.to_vec())
            .collect();
        // egui insists that a delta is dealt with before it is dropped.
        delta.clear();
        uploads
    }

    /// Textures alive, without egui's font texture.
    fn textures_alive(ctx: &Context) -> usize {
        ctx.tex_manager().read().num_allocated() - 1
    }

    #[test]
    fn the_border_of_a_cell_repeats_the_edge_of_the_icon() {
        // Every pixel different (opaque, so the colour is stored as it is).
        let pixel = |x: usize, y: usize| Color32::from_rgb(x as u8, y as u8, 7);
        for side in [1, 32, MAX_ICON] {
            let rgba: Vec<u8> = (0..side * side)
                .flat_map(|i| pixel(i % side, i / side).to_array())
                .collect();
            let image = padded(side, &rgba);
            assert_eq!(image.resolution(), [side + 2, side + 2]);
            let at = |x: usize, y: usize| image.pixels()[y * (side + 2) + x];
            let (last, end) = (side - 1, side + 1);

            // The corners.
            assert_eq!(at(0, 0), pixel(0, 0));
            assert_eq!(at(end, 0), pixel(last, 0));
            assert_eq!(at(0, end), pixel(0, last));
            assert_eq!(at(end, end), pixel(last, last));
            for i in 0..side {
                // The four edges.
                assert_eq!(at(i + 1, 0), pixel(i, 0));
                assert_eq!(at(i + 1, end), pixel(i, last));
                assert_eq!(at(0, i + 1), pixel(0, i));
                assert_eq!(at(end, i + 1), pixel(last, i));
                // And the icon itself, one pixel in from each side.
                for j in 0..side {
                    assert_eq!(at(i + 1, j + 1), pixel(i, j));
                }
            }
        }
    }

    /// An upload of a part of the atlas: where, and its size and pixels.
    fn part(delta: &ImageDelta) -> ([usize; 2], [usize; 2], Vec<Color32>) {
        let egui::ImageData::Color(image) = &delta.image;
        let at = delta.pos.expect("a part of the atlas");
        (at, image.resolution(), image.pixels().to_vec())
    }

    #[test]
    fn each_icon_is_copied_into_its_own_cell() {
        // Every icon its own colour, more than a row of them.
        let colour = |id: i64| [id as u8, 1, 2, 255];
        let icons: HashMap<_, _> = (0..=CELLS as i64)
            .map(|id| {
                let rgba = colour(id).repeat(4);
                let icon = Icon {
                    size: 2,
                    rgba: Arc::from(rgba),
                };
                (Item(id), icon)
            })
            .collect();
        let pixels = |id: i64| {
            let [r, g, b, a] = colour(id);
            vec![Color32::from_rgba_premultiplied(r, g, b, a); 16]
        };
        let mut textures = Textures::default();
        let ctx = Context::default();
        uploads(&ctx);

        frame(&ctx, &mut textures, &icons, 0..12);
        let made = uploads(&ctx);
        for (id, delta) in made[0][1..].iter().enumerate() {
            let at = [id % 10 * 50, id / 10 * 50];
            assert_eq!(part(delta), (at, [4, 4], pixels(id as i64)), "item {id}");
        }
        assert_eq!(made[0].len(), 13);

        // A cell that is taken over gets the new pixels, in its own place.
        frame(&ctx, &mut textures, &icons, 0..CELLS as i64);
        frame(
            &ctx,
            &mut textures,
            &icons,
            (0..CELLS as i64).filter(|&id| id != 23),
        );
        uploads(&ctx);
        frame(&ctx, &mut textures, &icons, [CELLS as i64]);
        assert_eq!(
            part(&uploads(&ctx)[0][0]),
            ([150, 100], [4, 4], pixels(CELLS as i64))
        );
    }

    #[test]
    fn a_see_through_icon_stays_see_through() {
        // Clear, half and solid: stored with the colour times the alpha.
        let rgba = [
            [200, 100, 50, 0],
            [200, 100, 0, 128],
            [0, 200, 100, 128],
            [200, 100, 50, 255],
        ];
        let icon = Icon {
            size: 2,
            rgba: Arc::from(rgba.concat()),
        };
        let icons = HashMap::from([(Item(0), icon)]);
        let mut textures = Textures::default();
        let ctx = Context::default();
        uploads(&ctx);
        frame(&ctx, &mut textures, &icons, [0]);

        let (_, _, pixels) = part(&uploads(&ctx)[0][1]);
        let stored = Color32::from_rgba_premultiplied;
        let clear = Color32::TRANSPARENT;
        let half = stored(100, 50, 0, 128);
        let other = stored(0, 100, 50, 128);
        let solid = stored(200, 100, 50, 255);
        #[rustfmt::skip]
        assert_eq!(pixels, [
            clear, clear, half, half,
            clear, clear, half, half,
            other, other, solid, solid,
            other, other, solid, solid,
        ]);
    }

    #[test]
    fn many_icons_share_one_texture_and_are_uploaded_once() {
        let icons = items(80);
        let mut textures = Textures::default();
        let ctx = Context::default();
        uploads(&ctx);

        let first = frame(&ctx, &mut textures, &icons, 0..80);
        assert_eq!(textures_alive(&ctx), 1);
        let made = uploads(&ctx);
        assert_eq!(made.len(), 1);
        // The empty atlas, then one cell for each icon.
        assert_eq!(made[0].len(), 81);
        assert!(made[0][0].is_whole());
        assert_eq!(made[0][0].image.width(), ATLAS);
        assert_eq!(made[0][0].image.height(), ATLAS);
        assert!(made[0][1..].iter().all(|delta| !delta.is_whole()));

        // The same icons again, then only some, then all: every picture stays
        // where it is, and nothing is uploaded.
        assert_eq!(frame(&ctx, &mut textures, &icons, 0..80), first);
        assert_eq!(frame(&ctx, &mut textures, &icons, 40..80), first[40..]);
        assert_eq!(frame(&ctx, &mut textures, &icons, 0..80), first);
        assert!(uploads(&ctx).is_empty());
        assert_eq!(textures.uploaded(), 80);
    }

    #[test]
    fn a_full_atlas_reuses_the_cell_drawn_longest_ago() {
        let icons = items(103);
        let mut textures = Textures::default();
        let ctx = Context::default();
        let first = frame(&ctx, &mut textures, &icons, 0..100);
        // Item 7 is not drawn from here on, item 5 not from one frame later.
        frame(&ctx, &mut textures, &icons, (0..100).filter(|&id| id != 7));
        let shown = || (0..100).filter(|&id| id != 5 && id != 7);
        frame(&ctx, &mut textures, &icons, shown());
        uploads(&ctx);

        // Item 7's cell is the older one, then item 5's.
        let new = frame(&ctx, &mut textures, &icons, shown().chain([100]));
        assert_eq!(new.last(), Some(&first[7]));
        // One upload for the new picture.
        assert_eq!(uploads(&ctx)[0].len(), 1);
        let new = frame(&ctx, &mut textures, &icons, shown().chain([100, 101]));
        assert_eq!(new.last(), Some(&first[5]));
        assert_eq!(textures.uploaded(), CELLS);

        // Once the last frame hasn't drawn 100 and 101, a new picture takes one
        // of their cells even when it is drawn before all the others.
        frame(&ctx, &mut textures, &icons, shown());
        let new = frame(
            &ctx,
            &mut textures,
            &icons,
            [102].into_iter().chain(shown()),
        );
        assert!(new[0] == first[5] || new[0] == first[7]);
        for (uv, id) in new[1..].iter().zip(shown()) {
            assert_eq!(*uv, first[id as usize], "item {id}");
        }
    }

    #[test]
    fn a_frame_cannot_draw_more_pictures_than_there_are_cells() {
        let icons = items(101);
        let mut textures = Textures::default();
        let ctx = Context::default();
        uploads(&ctx);

        let uvs = frame(&ctx, &mut textures, &icons, (0..101).chain(0..100));
        assert!(uvs[..100].iter().all(Option::is_some));
        assert_eq!(uvs[100], None);
        // Nothing moved, and nothing was uploaded for the refused one.
        assert_eq!(uvs[101..], uvs[..100]);
        assert_eq!(uploads(&ctx)[0].len(), 101);
        // All cells are different.
        for (i, uv) in uvs[..100].iter().enumerate() {
            assert!(!uvs[..i].contains(uv), "item {i}");
        }
        // In the next frame it can have a cell.
        assert!(frame(&ctx, &mut textures, &icons, [100])[0].is_some());
    }

    #[test]
    fn the_atlas_goes_after_a_frame_without_icons() {
        let icons = HashMap::from([(Champion(1), icon(2, 16)), (Item(1), icon(2, 16))]);
        let mut textures = Textures::default();
        let ctx = Context::default();
        let frame = |shown: &[Picture], textures: &mut Textures| {
            let mut pictures = Pictures::new(textures, &icons);
            for &picture in shown {
                assert!(pictures.image(&ctx, picture, 24.0).is_some());
            }
            textures.end_frame();
        };

        // No icons, no texture.
        frame(&[], &mut textures);
        assert_eq!(textures_alive(&ctx), 0);
        // The same id twice, but two pictures, on one texture.
        frame(&[Champion(1), Item(1)], &mut textures);
        assert_eq!((textures.uploaded(), textures_alive(&ctx)), (2, 1));
        // The item is not drawn this time: it keeps its cell.
        frame(&[Champion(1)], &mut textures);
        assert_eq!((textures.uploaded(), textures_alive(&ctx)), (2, 1));
        // Nothing drawn (another screen): all gone.
        frame(&[], &mut textures);
        assert_eq!((textures.uploaded(), textures_alive(&ctx)), (0, 0));
        uploads(&ctx);
        // And back when drawn again, uploaded anew.
        frame(&[Item(1)], &mut textures);
        assert_eq!((textures.uploaded(), textures_alive(&ctx)), (1, 1));
        assert_eq!(uploads(&ctx)[0].len(), 2);
    }

    #[test]
    fn the_image_shows_the_pixels_of_the_icon_and_not_its_border() {
        let icons: HashMap<_, _> = (0..12)
            .map(|id| {
                let side: u32 = if id % 2 == 0 { 48 } else { 32 };
                (Item(id), icon(side, (side * side * 4) as usize))
            })
            .collect();
        let mut textures = Textures::default();
        let ctx = Context::default();
        let uvs = frame(&ctx, &mut textures, &icons, 0..12);
        let pixels = |x: f32, y: f32, side: f32| {
            let min = egui::pos2(x, y) / ATLAS as f32;
            Some(Rect::from_min_size(
                min,
                egui::vec2(side, side) / ATLAS as f32,
            ))
        };

        // Cells are 50 pixels apart, ten to a row, with the icon 1 pixel in.
        assert_eq!(uvs[0], pixels(1.0, 1.0, 48.0));
        assert_eq!(uvs[1], pixels(51.0, 1.0, 32.0));
        assert_eq!(uvs[9], pixels(451.0, 1.0, 32.0));
        assert_eq!(uvs[10], pixels(1.0, 51.0, 48.0));
        assert_eq!(uvs[11], pixels(51.0, 51.0, 32.0));
    }

    #[test]
    fn only_icons_whose_pixels_fit_their_size_can_be_drawn() {
        let icons = HashMap::from([
            (Champion(1), icon(2, 16)),
            // Too few bytes, too many, no size at all, and larger than a cell.
            (Champion(2), icon(2, 15)),
            (Champion(3), icon(2, 17)),
            (Champion(4), icon(0, 0)),
            (Champion(5), icon(49, 49 * 49 * 4)),
            (Champion(6), icon(48, 48 * 48 * 4)),
        ]);
        let mut textures = Textures::default();
        let ctx = Context::default();
        let mut pictures = Pictures::new(&mut textures, &icons);
        assert!(pictures.has(Champion(1)) && pictures.has(Champion(6)));
        for unusable in [Champion(2), Champion(3), Champion(4), Champion(5)] {
            assert!(!pictures.has(unusable), "{unusable:?}");
            assert!(pictures.image(&ctx, unusable, 24.0).is_none());
        }
        assert!(!pictures.has(Champion(99)) && !pictures.has(Item(1)));
        assert!(pictures.image(&ctx, Champion(99), 24.0).is_none());
        // Nothing usable was asked for yet: no atlas.
        assert_eq!(textures_alive(&ctx), 0);

        let mut pictures = Pictures::new(&mut textures, &icons);
        assert!(pictures.image(&ctx, Champion(1), 24.0).is_some());
        // The icon is copied in once and then reused, at any size.
        assert!(pictures.image(&ctx, Champion(1), 18.0).is_some());
        assert_eq!(textures.uploaded(), 1);
    }
}
