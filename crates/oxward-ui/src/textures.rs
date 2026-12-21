//! Champion and item icons as textures. The pixels come ready in the snapshot (the
//! app shell fetched and decoded them); the window only uploads them, the
//! first time each one is drawn, and keeps a texture only while frames keep
//! drawing it. A texture costs far more in Task Manager than its 9 KB of
//! pixels (about 0.1 to 0.2 MB each, measured in phase 3), so the ones for
//! pictures long gone from the screen are freed rather than piling up over a
//! session; uploading 9 KB again is quick.

use std::collections::{HashMap, HashSet};

use eframe::egui::{self, ColorImage, Context, TextureHandle, TextureOptions, load::SizedTexture};

use crate::model::{Icon, Picture};

/// The textures made so far, kept by the window between frames.
#[derive(Default)]
pub struct Textures {
    loaded: HashMap<Picture, TextureHandle>,
    /// The pictures drawn since the last [`end_frame`](Self::end_frame).
    drawn: HashSet<Picture>,
}

impl Textures {
    /// Call at the end of every frame: drops the textures that frame didn't
    /// draw, so only what is on screen takes video memory. Icons for another
    /// champ select, or while the settings are open, are uploaded again when
    /// they are next drawn.
    pub fn end_frame(&mut self) {
        let drawn = std::mem::take(&mut self.drawn);
        self.loaded.retain(|picture, _| drawn.contains(picture));
    }
}

/// What a frame needs to draw icons: the icons in the snapshot, and
/// the textures to add to.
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
    /// `None` when there is no (usable) icon.
    pub fn image(
        &mut self,
        ctx: &Context,
        picture: Picture,
        size: f32,
    ) -> Option<egui::Image<'static>> {
        let icon = self.icons.get(&picture).filter(|icon| usable(icon))?;
        let side = icon.size as usize;
        self.textures.drawn.insert(picture);
        let texture = self.textures.loaded.entry(picture).or_insert_with(|| {
            let pixels = ColorImage::from_rgba_unmultiplied([side, side], &icon.rgba);
            ctx.load_texture(format!("{picture:?}"), pixels, TextureOptions::LINEAR)
        });
        Some(egui::Image::new(SizedTexture::new(
            texture.id(),
            egui::vec2(size, size),
        )))
    }
}

#[cfg(test)]
impl Textures {
    /// How many textures were made, for the tests.
    pub(crate) fn uploaded(&self) -> usize {
        self.loaded.len()
    }
}

/// An icon whose pixels fit its size. egui panics on a mismatch, so anything
/// else is treated as no icon rather than trusted.
fn usable(icon: &Icon) -> bool {
    let side = icon.size as usize;
    side > 0 && icon.rgba.len() == side * side * 4
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;

    use Picture::{Champion, Item};

    fn icon(size: u32, bytes: usize) -> Icon {
        Icon {
            size,
            rgba: Arc::from(vec![200; bytes]),
        }
    }

    #[test]
    fn a_texture_lives_only_as_long_as_frames_keep_drawing_it() {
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

        // The same id twice, but two pictures.
        frame(&[Champion(1), Item(1)], &mut textures);
        assert_eq!(textures.uploaded(), 2);
        // The item is not drawn this time: its texture goes.
        frame(&[Champion(1)], &mut textures);
        assert_eq!(textures.uploaded(), 1);
        // Nothing drawn (another screen): all gone.
        frame(&[], &mut textures);
        assert_eq!(textures.uploaded(), 0);
        // And back when drawn again.
        frame(&[Item(1)], &mut textures);
        assert_eq!(textures.uploaded(), 1);
    }

    #[test]
    fn only_icons_whose_pixels_fit_their_size_can_be_drawn() {
        let icons = HashMap::from([
            (Champion(1), icon(2, 16)),
            // Too few bytes, too many, and no size at all.
            (Champion(2), icon(2, 15)),
            (Champion(3), icon(2, 17)),
            (Champion(4), icon(0, 0)),
        ]);
        let mut textures = Textures::default();
        let mut pictures = Pictures::new(&mut textures, &icons);
        assert!(pictures.has(Champion(1)));
        for unusable in [Champion(2), Champion(3), Champion(4)] {
            assert!(!pictures.has(unusable), "{unusable:?}");
        }
        assert!(!pictures.has(Champion(99)) && !pictures.has(Item(1)));

        let ctx = Context::default();
        assert!(pictures.image(&ctx, Champion(1), 24.0).is_some());
        assert!(pictures.image(&ctx, Champion(2), 24.0).is_none());
        assert!(pictures.image(&ctx, Champion(99), 24.0).is_none());
        // The texture is made once and then reused.
        assert!(pictures.image(&ctx, Champion(1), 18.0).is_some());
        assert_eq!(textures.uploaded(), 1);
    }
}
