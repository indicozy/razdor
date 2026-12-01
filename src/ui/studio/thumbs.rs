//! The Studio's thumbnails: the install's sprites of map objects, buildings and armies, each cut
//! down to at most [`MAX_SIDE`] pixels and kept as an egui texture for the palettes. Nothing is
//! written to disk.
//!
//! Buildings are cut from the map atlas, which is read from the GPU once per fill and dropped when
//! every building is done. Armies are the 64 × 64 cell of their figure sheet that the map draws.

use std::collections::BTreeMap;

use egui_macroquad::egui;
use macroquad::prelude as mq;
use razdor::pack::compile::{building_code, ARMY_MODELS, BUILDING_NAMES, OBJECT_KINDS};

use crate::ui::dt_art::DtArt;
use crate::ui::world_view::figure_stem;

/// The longest side of a thumbnail, in pixels.
pub const MAX_SIDE: usize = 96;

/// How many new thumbnails a frame makes, so opening the Studio does not stall.
pub const PER_FRAME: usize = 8;

/// The army cell drawn on the map: the figure sheet's row 5, one 64 × 64 frame (canvas `draw_army_figure`).
const ARMY_CELL: (usize, usize, usize, usize) = (0, 5 * 64, 64, 64);

/// The kinds of thumbnail; each name of a group is its key within the group.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Group {
    /// A map object kind (`OBJECT_KINDS`).
    Object,
    /// A building type (`BUILDING_NAMES`), drawn with its default picture (type = kind, variant 0).
    Building,
    /// An army model (`ARMY_MODELS`).
    Army,
}

/// Pixels as RGBA bytes, row by row (`rgba.len() == w * h * 4`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Pixels {
    pub w: usize,
    pub h: usize,
    pub rgba: Vec<u8>,
}

/// Where the sprites come from: the install's art ([`DtArt`]), or a fake one in the tests.
pub trait Source {
    /// An object kind's sprite, by its class and default sprite (`OBJECT_KINDS`).
    fn object(&self, class: u8, sprite: u8) -> Option<Pixels>;
    /// The whole map atlas (objects and buildings in one picture). Read at most once per fill.
    fn atlas(&self) -> Option<Pixels>;
    /// A building's picture box inside the atlas, as `(x, y, w, h)` in texels.
    fn building_rect(&self, picture_type: u8, variant: u8) -> Option<(usize, usize, usize, usize)>;
    /// An army's figure sheet, by its stem ([`figure_stem`]).
    fn figure_sheet(&self, stem: &str) -> Option<Pixels>;
}

fn pixels(tex: &mq::Texture2D) -> Pixels {
    let data = tex.get_texture_data();
    Pixels { w: usize::from(data.width), h: usize::from(data.height), rgba: data.bytes }
}

impl Source for DtArt {
    fn object(&self, class: u8, sprite: u8) -> Option<Pixels> {
        DtArt::object(self, class, sprite).map(|t| pixels(&t))
    }

    fn atlas(&self) -> Option<Pixels> {
        self.map_atlas().map(|a| pixels(&a.texture))
    }

    fn building_rect(&self, picture_type: u8, variant: u8) -> Option<(usize, usize, usize, usize)> {
        let r = self.map_atlas()?.building(picture_type, variant)?.rect;
        Some((r.x.max(0.0) as usize, r.y.max(0.0) as usize, r.w.max(0.0) as usize, r.h.max(0.0) as usize))
    }

    fn figure_sheet(&self, stem: &str) -> Option<Pixels> {
        DtArt::figure_sheet(self, stem).map(|t| pixels(&t))
    }
}

/// The palette thumbnails of every group, made lazily: the egui image of each name (`None` when the
/// install has no sprite for it) and the texture the frame loads from it.
#[derive(Default)]
pub struct Thumbs {
    src: BTreeMap<(Group, String), Option<egui::ColorImage>>,
    tex: BTreeMap<(Group, String), egui::TextureHandle>,
    /// The map atlas while buildings are pending; `atlas_tried` stops a second read after a failure.
    atlas: Option<Pixels>,
    atlas_tried: bool,
}

impl Thumbs {
    /// Makes up to `budget` missing thumbnails from the install's sprites. Without an install
    /// nothing is made (the palettes show their icons).
    pub fn prepare(&mut self, art: Option<&DtArt>, budget: usize) {
        if let Some(art) = art {
            self.fill(art, budget);
        }
    }

    /// The texture of a group's name, loaded from its pixels the first time it is asked for.
    pub fn texture(&mut self, ctx: &egui::Context, group: Group, name: &str) -> Option<egui::TextureHandle> {
        let key = (group, name.to_string());
        if let Some(tex) = self.tex.get(&key) {
            return Some(tex.clone());
        }
        let image = self.src.get(&key)?.clone()?;
        let tex = ctx.load_texture(format!("studio-thumb-{name}"), image, egui::TextureOptions::LINEAR);
        self.tex.insert(key, tex.clone());
        Some(tex)
    }

    fn fill<S: Source + ?Sized>(&mut self, source: &S, mut budget: usize) {
        for (group, name) in all_names() {
            let key = (group, name.to_string());
            if self.src.contains_key(&key) {
                continue;
            }
            if budget == 0 {
                return;
            }
            budget -= 1;
            let image = self.make(source, group, name);
            self.src.insert(key, image);
        }
        // Every name is made: the atlas is not needed any more.
        self.atlas = None;
    }

    fn make<S: Source + ?Sized>(&mut self, source: &S, group: Group, name: &str) -> Option<egui::ColorImage> {
        let cut = match group {
            Group::Object => {
                let &(_, class, sprite) = OBJECT_KINDS.iter().find(|k| k.0 == name)?;
                source.object(class, sprite)
            }
            Group::Building => {
                let (picture_type, variant) = (building_code(name)?, 0);
                let (x, y, w, h) = source.building_rect(picture_type, variant)?;
                if !self.atlas_tried {
                    self.atlas_tried = true;
                    self.atlas = source.atlas();
                }
                crop(self.atlas.as_ref()?, x, y, w, h)
            }
            Group::Army => {
                let &(_, code, _) = ARMY_MODELS.iter().find(|m| m.0 == name)?;
                let sheet = source.figure_sheet(figure_stem(code))?;
                let (x, y, w, h) = ARMY_CELL;
                crop(&sheet, x, y, w, h)
            }
        }?;
        to_image(&cut)
    }
}

/// Every group's names, in the order the palettes list them.
fn all_names() -> impl Iterator<Item = (Group, &'static str)> {
    OBJECT_KINDS
        .iter()
        .map(|k| (Group::Object, k.0))
        .chain(BUILDING_NAMES.iter().map(|n| (Group::Building, *n)))
        .chain(ARMY_MODELS.iter().map(|m| (Group::Army, m.0)))
}

/// The size of a picture scaled to fit `max` pixels on its longest side, keeping the aspect. A
/// picture that already fits is not scaled up.
pub fn fit(w: usize, h: usize, max: usize) -> (usize, usize) {
    let max = max.max(1);
    if w <= max && h <= max {
        return (w, h);
    }
    let scale = max as f64 / w.max(h) as f64;
    let nw = ((w as f64 * scale).round() as usize).clamp(1, max);
    let nh = ((h as f64 * scale).round() as usize).clamp(1, max);
    (nw, nh)
}

/// Box-filters an RGBA picture of `w` × `h` down to `nw` × `nh`. Colours are averaged weighted by
/// alpha, so a transparent texel does not darken its neighbours.
pub fn shrink(src: &[u8], w: usize, h: usize, nw: usize, nh: usize) -> Vec<u8> {
    if w == 0 || h == 0 || nw == 0 || nh == 0 {
        return Vec::new();
    }
    let mut out = Vec::with_capacity(nw * nh * 4);
    for y in 0..nh {
        let (y0, y1) = (y * h / nh, ((y + 1) * h / nh).max(y * h / nh + 1));
        for x in 0..nw {
            let (x0, x1) = (x * w / nw, ((x + 1) * w / nw).max(x * w / nw + 1));
            let (mut rgb, mut alpha, mut count) = ([0u64; 3], 0u64, 0u64);
            for sy in y0..y1 {
                for sx in x0..x1 {
                    let i = (sy * w + sx) * 4;
                    let a = u64::from(src[i + 3]);
                    for c in 0..3 {
                        rgb[c] += u64::from(src[i + c]) * a;
                    }
                    alpha += a;
                    count += 1;
                }
            }
            let colour = |sum: u64| if alpha == 0 { 0 } else { ((sum + alpha / 2) / alpha) as u8 };
            out.extend([colour(rgb[0]), colour(rgb[1]), colour(rgb[2]), ((alpha + count / 2) / count) as u8]);
        }
    }
    out
}

/// The `w` × `h` box at `(x, y)` of a picture, or `None` when it does not lie inside.
fn crop(p: &Pixels, x: usize, y: usize, w: usize, h: usize) -> Option<Pixels> {
    if p.rgba.len() != p.w * p.h * 4 || w == 0 || h == 0 || x + w > p.w || y + h > p.h {
        return None;
    }
    let mut rgba = Vec::with_capacity(w * h * 4);
    for row in y..y + h {
        let start = (row * p.w + x) * 4;
        rgba.extend_from_slice(&p.rgba[start..start + w * 4]);
    }
    // An empty cell (palace and obelisk: no original map uses them, so the atlas holds no picture)
    // is no picture: the palette shows its fallback instead of a blank tile.
    if rgba.chunks_exact(4).all(|px| px[3] == 0) {
        return None;
    }
    Some(Pixels { w, h, rgba })
}

/// A picture cut to [`MAX_SIDE`] as an egui image.
fn to_image(p: &Pixels) -> Option<egui::ColorImage> {
    if p.w == 0 || p.h == 0 || p.rgba.len() != p.w * p.h * 4 {
        return None;
    }
    let (nw, nh) = fit(p.w, p.h, MAX_SIDE);
    let rgba = shrink(&p.rgba, p.w, p.h, nw, nh);
    Some(egui::ColorImage::from_rgba_unmultiplied([nw, nh], &rgba))
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;

    use super::*;

    fn solid(w: usize, h: usize, colour: [u8; 4]) -> Pixels {
        Pixels { w, h, rgba: colour.iter().copied().cycle().take(w * h * 4).collect() }
    }

    /// A source with a hill, a castle (type 3) and every army's sheet; counts the atlas reads.
    #[derive(Default)]
    struct Fake {
        atlas_reads: Cell<usize>,
    }

    impl Source for Fake {
        fn object(&self, class: u8, _sprite: u8) -> Option<Pixels> {
            (class == 1).then(|| solid(8, 4, [255, 0, 0, 255]))
        }

        fn atlas(&self) -> Option<Pixels> {
            self.atlas_reads.set(self.atlas_reads.get() + 1);
            Some(solid(100, 100, [0, 255, 0, 255]))
        }

        fn building_rect(&self, picture_type: u8, _variant: u8) -> Option<(usize, usize, usize, usize)> {
            (picture_type == 3).then_some((10, 10, 20, 30))
        }

        fn figure_sheet(&self, _stem: &str) -> Option<Pixels> {
            Some(solid(64, 384, [0, 0, 255, 255]))
        }
    }

    #[test]
    fn fit_keeps_the_aspect_and_never_upscales() {
        assert_eq!(fit(200, 100, 96), (96, 48));
        assert_eq!(fit(100, 300, 96), (32, 96));
        assert_eq!(fit(50, 30, 96), (50, 30));
        assert_eq!(fit(96, 96, 96), (96, 96));
        assert_eq!(fit(1, 1000, 96), (1, 96));
    }

    #[test]
    fn shrink_of_one_colour_keeps_the_colour() {
        let p = solid(4, 4, [10, 200, 30, 255]);
        let out = shrink(&p.rgba, 4, 4, 2, 2);
        assert_eq!(out, [10, 200, 30, 255].repeat(4));
        let half = solid(4, 4, [10, 200, 30, 128]);
        assert_eq!(shrink(&half.rgba, 4, 4, 1, 1), [10, 200, 30, 128]);
    }

    #[test]
    fn shrink_weights_colour_by_alpha() {
        // Two texels: opaque red and fully transparent blue: the result is red, half transparent.
        let src = [255, 0, 0, 255, 0, 0, 255, 0];
        assert_eq!(shrink(&src, 2, 1, 1, 1), [255, 0, 0, 128]);
    }

    #[test]
    fn prepare_without_an_install_stores_nothing() {
        let mut thumbs = Thumbs::default();
        thumbs.prepare(None, PER_FRAME);
        assert!(thumbs.src.is_empty());
    }

    #[test]
    fn fill_respects_the_budget_and_reads_the_atlas_once() {
        let fake = Fake::default();
        let mut thumbs = Thumbs::default();
        thumbs.fill(&fake, 3);
        assert_eq!(thumbs.src.len(), 3, "exactly the budget is made");
        thumbs.fill(&fake, 100);
        assert_eq!(thumbs.src.len(), OBJECT_KINDS.len() + BUILDING_NAMES.len() + ARMY_MODELS.len());
        assert_eq!(fake.atlas_reads.get(), 1, "the atlas is read once, however many buildings");
        assert!(thumbs.atlas.is_none(), "the atlas is dropped when every name is made");
    }

    #[test]
    fn kinds_without_a_sprite_store_none_and_sprites_are_cut() {
        let mut thumbs = Thumbs::default();
        thumbs.fill(&Fake::default(), 100);
        let size = |g: Group, n: &str| thumbs.src[&(g, n.to_string())].as_ref().map(|i| i.size);
        assert_eq!(size(Group::Object, "hills"), Some([8, 4]));
        assert_eq!(size(Group::Object, "trees"), None);
        assert_eq!(size(Group::Building, "castle"), Some([20, 30]));
        assert_eq!(size(Group::Building, "town"), None);
        assert_eq!(size(Group::Army, "feudal"), Some([64, 64]));
    }
}
