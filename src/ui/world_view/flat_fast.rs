//! The flat view's sprite fast path (option f, `RAZDOR_FLAT_FAST`): the standing objects with a picture are drawn from
//! static records (`object_records`: the corner's cell, the corner offset in sprite pixels, the picture of the whole sprite and
//! of its two copies, the sway phase of a tree), one loop per pass. Each quad is computed with the same f32 operations, in the
//! same order, as `draw_object` → `draw_picture_form` → `sharp::draw` (and `draw_leaning` for a tree), so its vertices are the
//! same bytes; it is submitted by `sharp::draw_quad`, as `sharp::draw` submits it.
//!
//! The records follow the map's objects and the atlas; a camera move or a zoom changes no record (the scale enters in the
//! loop; the copy is chosen there). Not on this path, and drawn as before: the hills, an object without a picture, the
//! sun's form shading (`FrameCtx::sun`: the corner colours), the tilted views (`depth_fast`), and every other drawable.
//!
//! Quad cache (`RAZDOR_QUAD_CACHE`, the lab's `quad-cache-off`): the quads of the last frame's key (the static draws' key:
//! the camera, zoom, DPI, animation, light, art, fog and map, and the records and the sprite visibility) are kept, per object,
//! and a repeated key takes them. A tree's quad is rebuilt only when its lean changes (the sway steps). A new key clears the
//! cache, and fills it only from its first repeat on (a moving camera fills nothing). `check` builds the quad again on a hit
//! and compares the vertices. A hit in the normal mode is appended to the run from its slot, its tree's lean read from the
//! pass's table of the 51 leans (`RAZDOR_QUAD_FAST=0`, the lab's `quad-fast-off`: the hit goes through the mesh as before).
//!
//! Runs: the quads are gathered into a run mesh and submitted with one `sharp::draw_quad` per [`RUN_QUADS`] quads, and before
//! anything else draws (an object on the old path, a drawable of another kind, the pass's end). Off with the cache, and with
//! the static draws and the sprite retain, and in the flat check mode: then each quad is submitted as it is made.
//!
//! Modes (`RAZDOR_FLAT_FAST`): the fast path by default; `0` the old path only; `check` the old path runs and its pieces
//! are compared with the fast path's vertices, sprite by sprite, every frame (the output is the old path's).

use std::rc::Rc;

use macroquad::prelude::*;
use razdor::frame_probe;
use razdor::local;
use razdor::rules::map::TileMap;

use super::super::dt_art::{Atlas, DtArt};
use super::super::sharp;
use super::super::static_draw;
use super::object_records::{self, copy_index, plain_quad, tree_quad, tree_span, Records, TreeSpan};
use super::{detail_visibility, sprite_lod_divisor, Camera, FrameCtx, PX, SPRITE_VIS};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    Off,
    On,
    Check,
}

fn mode() -> Mode {
    static MODE: std::sync::OnceLock<Mode> = std::sync::OnceLock::new();
    *MODE.get_or_init(|| match std::env::var("RAZDOR_FLAT_FAST").ok().as_deref().map(str::trim) {
        Some("0") => Mode::Off,
        Some("check") => Mode::Check,
        _ => Mode::On,
    })
}

/// Whether the fast path draws (neither the old path alone nor the check mode).
pub fn on() -> bool {
    mode() == Mode::On
}

/// The quad cache's mode: on by default; `Off` (`RAZDOR_QUAD_CACHE=0`, the lab's `quad-cache-off`) draws each quad as it is
/// made; `Check` builds the quad again on a hit and compares the vertices.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Quads {
    Off,
    On,
    Check,
}

fn quads() -> Quads {
    if razdor::lab::quad_cache_off() {
        return Quads::Off;
    }
    static MODE: std::sync::OnceLock<Quads> = std::sync::OnceLock::new();
    *MODE.get_or_init(|| match std::env::var("RAZDOR_QUAD_CACHE").ok().as_deref().map(str::trim) {
        Some("0") => Quads::Off,
        Some("check") => Quads::Check,
        _ => Quads::On,
    })
}

/// What the pass does with object `i`: nothing (too small to see), a quad in the pass's run, or the old path.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Built {
    Old,
    Skip,
    Quad,
}

/// The quads a run holds before it is submitted.
const RUN_QUADS: usize = 64;

/// Appends a quad (four vertices, two triangles, as `build` makes it) to a run mesh. True when the run is full.
fn push_quad(run: &mut Mesh, quad: &[Vertex]) -> bool {
    let base = run.vertices.len() as u16;
    run.vertices.extend_from_slice(quad);
    run.indices.extend_from_slice(&[base, base + 1, base + 2, base, base + 2, base + 3]);
    run.vertices.len() >= 4 * RUN_QUADS
}

/// What the cache keeps of an object: nothing yet, the old path's, nothing drawn, or the quad with its tree's lean bits
/// (0 for another sprite), the tree's sway phase (None for another sprite) and the sprite's size in screen pixels (its count
/// for `frame_probe`).
#[derive(Clone, Copy)]
enum Entry {
    Empty,
    Old,
    Skip,
    Quad { verts: [Vertex; 4], lean: u32, phase: Option<i32>, sprite: Vec2 },
}

/// The quads of the last key, per object index. `key` holds the static draws' key and the sprite visibility's, the
/// factors' bits; `recs` is the records they were made from (kept, so its address is not reused).
#[derive(Default)]
struct Cache {
    key: Option<(static_draw::Key, [u32; 3])>,
    recs: Option<Records>,
    slots: Vec<Entry>,
    /// Whether `store` wrote a slot since the key last changed: only then is there anything to clear.
    filled: bool,
}

local! {
    /// The flat pass's quad cache, kept across frames: the pass takes it and its `finish` puts it back.
    static QUADS: std::cell::RefCell<Cache> = const { std::cell::RefCell::new(Cache { key: None, recs: None, slots: Vec::new(), filled: false }) };
}

/// Makes `cache` the pass's: a key that differs (its values, the records, the visibility and the factors) clears the slots
/// (their memory is kept) and this frame does not fill them; a repeated key fills them. True when the pass fills.
fn sync(cache: &mut Cache, key: &static_draw::Key, extra: [u32; 3], recs: &Records) -> bool {
    let same = cache.key.as_ref().is_some_and(|(k, e)| k == key && *e == extra) && cache.recs.as_ref().is_some_and(|r| Rc::ptr_eq(r, recs));
    if same {
        return true;
    }
    cache.key = Some((key.clone(), extra));
    cache.recs = Some(recs.clone());
    if cache.filled || cache.slots.len() != recs.len() {
        cache.slots.clear();
        cache.slots.resize(recs.len(), Entry::Empty);
    }
    cache.filled = false;
    false
}

/// Whether a tree's stored quad is out of date: the frame's lean (None for a sprite that does not sway) differs from the
/// lean the quad was built with, as bits. Another sprite is never out of date.
fn lean_changed(stored: u32, lean: Option<f32>) -> bool {
    lean.is_some_and(|l| l.to_bits() != stored)
}

/// The sway steps a tree's lean takes: `tree_sway`'s period in 70 ms steps.
const LEANS: usize = 51;

/// A tree's lean at a clock, as `draw_leaning` takes it: the sway times the zoom and the animation's level.
fn lean_at(clock: i64, phase: i32, zoom: f32, anim: f32) -> f32 {
    razdor::rules::rng::tree_sway(clock, phase) * zoom * anim
}

/// The pass's leans: entry k is the lean at step k (`tree_sway(70 * k, 0)`), with the same operations as [`lean_at`].
fn lean_table(zoom: f32, anim: f32) -> [f32; LEANS] {
    std::array::from_fn(|k| lean_at(70 * k as i64, 0, zoom, anim))
}

/// The table's entry for a tree's phase at a clock: the step `tree_sway` takes for them.
fn lean_slot(clock: i64, phase: i32) -> usize {
    (clock.div_euclid(70) + phase as i64).rem_euclid(LEANS as i64) as usize
}

/// Whether a quad cache hit is appended from its slot: on, unless `RAZDOR_QUAD_FAST=0` or the lab's `quad-fast-off`.
fn fast_hits() -> bool {
    if razdor::lab::quad_fast_off() {
        return false;
    }
    static OFF: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    !*OFF.get_or_init(|| std::env::var("RAZDOR_QUAD_FAST").ok().as_deref().map(str::trim) == Some("0"))
}

/// A quad cache hit on the normal mode, read from its slot by reference: a stored quad is appended to `run` (a tree's with
/// the lean of `leans` at `clock`), an old or skipped object is answered. None when the slot is empty or a tree's quad is
/// stale: the cached route takes those. No record is read.
fn take_hit(run: &mut Mesh, slot: &Entry, leans: &[f32; LEANS], clock: i64) -> Option<Built> {
    match slot {
        Entry::Empty => None,
        Entry::Old => Some(Built::Old),
        Entry::Skip => Some(Built::Skip),
        Entry::Quad { verts, lean, phase, sprite } => {
            match phase {
                Some(p) => {
                    if lean_changed(*lean, Some(leans[lean_slot(clock, *p)])) {
                        return None;
                    }
                }
                // The sprite's count, as `build` counts it (a tree's quad is not counted).
                None => frame_probe::sprite(sprite.x, sprite.y),
            }
            push_quad(run, verts);
            Some(Built::Quad)
        }
    }
}

/// The flat pass's sprite state, read once for the pass (`FrameCtx`, the scale factors, the session's material).
pub struct Pass<'a> {
    cam: &'a Camera,
    recs: Records,
    mode: Mode,
    quads: Quads,
    cache: Cache,
    /// The pass fills the cache (the key repeats).
    fill: bool,
    mat: Material,
    tex: Texture2D,
    tex_size: Vec2,
    /// `cam.scale / PX`: the sprites' screen pixels per sprite pixel.
    zoom: f32,
    dpi: f32,
    night: bool,
    clock: i64,
    anim: f32,
    divisor: Option<u32>,
    /// The standing sprites' visibility outside a fade (`SPRITE_VIS` at the pass's start).
    vis: f32,
    /// `draw_scale`'s perspective and raster factors.
    factors: (f32, f32),
    /// The quad of the current object; its indices and texture are set once.
    mesh: Mesh,
    /// The run being gathered (its texture set once); submitted by [`Pass::flush`].
    run: Mesh,
    /// The sprite size and the lean bits of the quad `build` made last.
    sprite_px: Vec2,
    lean_bits: u32,
    /// A tree's lean for each of the pass's sway steps (see [`lean_table`]).
    leans: [f32; LEANS],
    /// A quad cache hit is appended from its slot (the normal mode, and not `RAZDOR_QUAD_FAST=0`).
    quad_hits: bool,
    /// The tree the quad `build` made last: its sway phase and its span (`pan_buffer`'s patch).
    tree: Option<(i32, TreeSpan)>,
    checked: u32,
    differ: u32,
    quad_checked: u32,
    quad_differ: u32,
}

impl<'a> Pass<'a> {
    /// The pass for the flat view's objects, or None where the old path draws them all: the mode is off, the view is tilted,
    /// the sun's shading takes corner colours, a fog cell is set, or the session has no material (no sharp material).
    /// `key` is the frame's static draws' key (`static_draw_key`), which the quad cache is kept by.
    pub fn begin(map: &TileMap, art: Option<&DtArt>, cam: &'a Camera, ctx: &FrameCtx, key: &static_draw::Key) -> Option<Pass<'a>> {
        let mode = mode();
        if mode == Mode::Off || cam.tilt.is_some() || ctx.sun.is_some() || !sharp::fog_cell_is_zero() {
            return None;
        }
        let atlas: &Atlas = art?.map_atlas()?;
        let mat = sharp::pass_quad_material()?;
        let tex = atlas.texture.clone();
        let tex_size = sharp::texels(&tex);
        let recs = object_records::records(map, atlas, cam, tex_size);
        let vis = SPRITE_VIS.with(std::cell::Cell::get);
        let factors = sharp::pass_factors();
        // The check mode, the static draws and the sprite retain keep the old submits: no runs and no cache.
        let quads = if mode == Mode::Check || static_draw::enabled() || sharp::sprite_retain_enabled() { Quads::Off } else { quads() };
        let zoom = cam.scale / PX;
        let (cache, fill) = if quads == Quads::Off {
            (Cache::default(), false)
        } else {
            let mut cache = QUADS.with_borrow_mut(std::mem::take);
            let fill = sync(&mut cache, key, [vis.to_bits(), factors.0.to_bits(), factors.1.to_bits()], &recs);
            (cache, fill)
        };
        Some(Pass {
            cam,
            recs,
            mode,
            quads,
            cache,
            fill,
            mat,
            tex: tex.clone(),
            tex_size,
            zoom,
            dpi: ctx.dpi,
            night: ctx.night,
            clock: ctx.clock,
            anim: ctx.anim,
            divisor: sprite_lod_divisor(cam.scale),
            vis,
            factors,
            mesh: Mesh { vertices: Vec::with_capacity(4), indices: vec![0, 1, 2, 0, 2, 3], texture: Some(tex.clone()) },
            run: Mesh { vertices: Vec::with_capacity(4 * RUN_QUADS), indices: Vec::with_capacity(6 * RUN_QUADS), texture: Some(tex) },
            sprite_px: Vec2::ZERO,
            lean_bits: 0,
            leans: lean_table(zoom, ctx.anim),
            quad_hits: quads == Quads::On && fast_hits(),
            tree: None,
            checked: 0,
            differ: 0,
            quad_checked: 0,
            quad_differ: 0,
        })
    }

    /// Whether the pass runs the check mode (the caller draws the object the old way and passes its pieces to [`Pass::check`]).
    pub fn checking(&self) -> bool {
        self.mode == Mode::Check
    }

    /// Draws object `i` on the fast path. False when the old path must draw it (the run is submitted first).
    pub fn draw(&mut self, i: u32) -> bool {
        if self.quad_hits {
            match self.hit(i as usize) {
                Some(Built::Old) => {
                    self.flush();
                    return false;
                }
                Some(Built::Skip) => return true,
                Some(Built::Quad) => {
                    if self.run.vertices.len() >= 4 * RUN_QUADS {
                        self.flush();
                    }
                    return true;
                }
                None => {}
            }
        }
        let built = if self.quads == Quads::Off { self.build(i) } else { self.build_cached(i) };
        match built {
            Built::Old => {
                self.flush();
                false
            }
            Built::Skip => true,
            Built::Quad => {
                if self.quads == Quads::Off {
                    sharp::draw_quad(&self.mat, &self.mesh, self.tex_size);
                } else if push_quad(&mut self.run, &self.mesh.vertices) {
                    self.flush();
                }
                true
            }
        }
    }

    /// A quad cache hit on the normal mode, from the slot (see [`take_hit`]); None when the cached route takes object `idx`.
    fn hit(&mut self, idx: usize) -> Option<Built> {
        let slot = self.cache.slots.get(idx)?;
        take_hit(&mut self.run, slot, &self.leans, self.clock)
    }

    /// Submits the run gathered so far (one `draw_quad`), before anything else draws.
    pub fn flush(&mut self) {
        if !self.run.vertices.is_empty() {
            sharp::draw_quad(&self.mat, &self.run, self.tex_size);
            self.run.vertices.clear();
            self.run.indices.clear();
        }
    }

    /// The check mode: compares object `i`'s fast quad with the `old` pieces the old path made for it (one piece, or none
    /// when it is not drawn), byte for byte.
    pub fn check(&mut self, i: u32, old: &[sharp::Piece]) {
        let same = match self.build(i) {
            Built::Old => return,
            Built::Skip => old.is_empty(),
            Built::Quad => old.len() == 1 && sharp::same_piece(&old[0], &self.mesh),
        };
        self.checked += 1;
        if !same {
            self.differ += 1;
            if self.differ <= 3 {
                razdor::diag!("flat fast check: object {i} differs (old pieces {}, fast {})", old.len(), self.mesh.vertices.len());
            }
        }
    }

    /// Ends the pass: its run is submitted, the cache is kept for the next frame, and the check modes log their counts.
    pub fn finish(mut self) {
        self.flush();
        if self.mode == Mode::Check {
            razdor::diag!("flat fast check: {} sprites, {} differ (zoom {:.4}, copy divisor {:?})", self.checked, self.differ, self.zoom, self.divisor);
        }
        if self.quads == Quads::Check {
            razdor::diag!("quad cache check: {} hits, {} differ (zoom {:.4}, copy divisor {:?})", self.quad_checked, self.quad_differ, self.zoom, self.divisor);
        }
        if self.quads != Quads::Off {
            let cache = std::mem::take(&mut self.cache);
            QUADS.with_borrow_mut(|c| *c = cache);
        }
    }

    /// The quad of object `i` through the cache: a stored one is taken (a tree's again when its lean changed), an object not
    /// stored is built, and kept when the pass fills the cache. The check mode builds it too and compares.
    fn build_cached(&mut self, i: u32) -> Built {
        let idx = i as usize;
        let entry = self.cache.slots.get(idx).copied().unwrap_or(Entry::Empty);
        let phase = self.recs.get(idx).and_then(|r| r.as_ref()).and_then(|r| r.tree);
        // A tree whose lean moved is rebuilt, not compared: its stored quad is out of date by design.
        let stale = matches!(entry, Entry::Quad { lean, .. } if lean_changed(lean, phase.map(|p| self.lean_of(p))));
        if self.quads == Quads::Check && !matches!(entry, Entry::Empty) && !stale {
            let fresh = self.build(i);
            let same = match (entry, fresh) {
                (Entry::Old, Built::Old) | (Entry::Skip, Built::Skip) => true,
                (Entry::Quad { verts, .. }, Built::Quad) => sharp::same_vertices(&verts, &self.mesh.vertices),
                _ => false,
            };
            self.quad_checked += 1;
            if !same {
                self.quad_differ += 1;
                if self.quad_differ <= 3 {
                    razdor::diag!("quad cache check: object {i} differs (cached {}, fresh {})", !matches!(entry, Entry::Old | Entry::Skip), fresh == Built::Quad);
                }
            }
            return fresh;
        }
        match entry {
            Entry::Empty => {
                let built = self.build(i);
                if self.fill {
                    self.store(idx, built);
                }
                built
            }
            Entry::Old => Built::Old,
            Entry::Skip => Built::Skip,
            Entry::Quad { verts, lean, sprite, .. } => {
                let lean_now = phase.map(|p| self.lean_of(p));
                if lean_changed(lean, lean_now) {
                    let built = self.build(i);
                    if self.fill {
                        self.store(idx, built);
                    }
                    return built;
                }
                // The sprite's count, as `build` counts it (a tree's quad is not counted).
                if phase.is_none() {
                    frame_probe::sprite(sprite.x, sprite.y);
                }
                self.mesh.vertices.clear();
                self.mesh.vertices.extend_from_slice(&verts);
                Built::Quad
            }
        }
    }

    /// Keeps what `build` made for object `idx` (the quad's vertices from `mesh`).
    fn store(&mut self, idx: usize, built: Built) {
        let entry = match built {
            Built::Old => Entry::Old,
            Built::Skip => Entry::Skip,
            Built::Quad => {
                let Ok(verts) = <[Vertex; 4]>::try_from(self.mesh.vertices.as_slice()) else { return };
                let phase = self.recs.get(idx).and_then(|r| r.as_ref()).and_then(|r| r.tree);
                Entry::Quad { verts, lean: self.lean_bits, phase, sprite: self.sprite_px }
            }
        };
        if let Some(slot) = self.cache.slots.get_mut(idx) {
            *slot = entry;
            self.cache.filled = true;
        }
    }

    /// The quad of object `i` past the cache (the pan buffer's build); its vertices are in [`Pass::quad`].
    pub fn build_fresh(&mut self, i: u32) -> Built {
        self.build(i)
    }

    /// The vertices of the quad built last.
    pub fn quad(&self) -> &[Vertex] {
        &self.mesh.vertices
    }

    /// The tree the quad built last is (its sway phase and span), or None for another object.
    pub fn tree(&self) -> Option<(i32, TreeSpan)> {
        self.tree
    }

    /// What the pass's quads are drawn with: the session's material, the atlas and its texel size.
    pub fn source(&self) -> (&Material, &Texture2D, Vec2) {
        (&self.mat, &self.tex, self.tex_size)
    }

    /// A tree's lean at this frame (`draw_leaning`'s: the sway times the zoom and the animation's level).
    pub(super) fn lean_of(&self, phase: i32) -> f32 {
        lean_at(self.clock, phase, self.zoom, self.anim)
    }

    /// The quad of object `i` (the arithmetic of `draw_object`, `draw_picture_form` and `sharp::draw`, in their order).
    fn build(&mut self, i: u32) -> Built {
        // Borrowed fields only (the record is large): `recs` and `mesh` are disjoint fields.
        let Some(Some(rec)) = self.recs.get(i as usize) else { return Built::Old };
        let zoom = self.zoom;
        self.lean_bits = 0;
        self.tree = None;
        // `object_picture` and `draw_object`: the corner, the origin of the whole sprite, its picture and fade.
        let origin = self.cam.to_screen(rec.corner) + rec.offset * zoom;
        let full = rec.pics[0].plain.slot.full;
        let picture = Rect::new(origin.x, origin.y, full.x * zoom, full.y * zoom);
        let detail = detail_visibility(picture, self.dpi);
        // `!(detail > 0.0)` of the old path: a NaN is not drawn either.
        if detail.is_nan() || detail <= 0.0 {
            return Built::Skip;
        }
        let vis = if detail < 1.0 { detail } else { self.vis };
        let pic = &rec.pics[copy_index(self.divisor)];
        // `faded(WHITE)`: the colour kept, the alpha times the visibility.
        let color = Color::new(WHITE.r, WHITE.g, WHITE.b, WHITE.a * vis);
        if let Some(phase) = rec.tree {
            // `draw_leaning`: the top corners lean by the sway, the bottom stays; drawn by `draw_mesh_sharp`.
            let lean = self.lean_of(phase);
            self.lean_bits = lean.to_bits();
            self.tree = Some((phase, tree_span(&pic.tree, origin, zoom)));
            // The flat view's sprites take no fog: the normals' fog cell is zero.
            tree_quad(&mut self.mesh, &pic.tree, origin, zoom, lean, color, Vec2::ZERO);
            return Built::Quad;
        }
        // `draw_picture_form` (no sun: `sharp::draw` of the picture), then `sharp::draw`'s quad (`fill_sprite_mesh`).
        let shape = if self.night { &pic.lit } else { &pic.plain };
        self.sprite_px = vec2(shape.slot.size.x * zoom, shape.slot.size.y * zoom);
        frame_probe::sprite(self.sprite_px.x, self.sprite_px.y);
        plain_quad(&mut self.mesh, shape, origin, zoom, color, Vec2::ZERO, self.factors);
        Built::Quad
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(bits: &[u64]) -> static_draw::Key {
        static_draw::Key { bits: bits.to_vec(), grid: razdor::rules::map::Grid::Square8 }
    }

    fn records(n: usize) -> Records {
        Rc::new(vec![None; n])
    }

    fn quad(x: f32) -> [Vertex; 4] {
        let v = |px: f32| Vertex::new(px, 0.0, 0.0, 0.0, 0.0, WHITE);
        [v(x), v(x + 1.0), v(x + 2.0), v(x + 3.0)]
    }

    #[test]
    fn a_key_change_invalidates_and_a_repeat_fills() {
        let mut cache = Cache::default();
        let recs = records(3);
        let k = key(&[1, 2, 3]);
        assert!(!sync(&mut cache, &k, [0, 0, 0], &recs), "the first frame of a key does not fill");
        cache.slots[1] = Entry::Skip;
        cache.filled = true;
        assert!(sync(&mut cache, &k, [0, 0, 0], &recs), "a repeated key fills from now on");
        assert!(matches!(cache.slots[1], Entry::Skip), "a repeated key keeps the stored entries");
        assert!(!sync(&mut cache, &key(&[1, 2, 4]), [0, 0, 0], &recs), "a changed key does not fill this frame");
        assert!(cache.slots.iter().all(|e| matches!(e, Entry::Empty)), "a new key clears the slots");
        assert!(!cache.filled, "the clear resets the filled flag");
        assert!(!sync(&mut cache, &k, [0, 0, 0], &recs), "the key changed back: the records are the same but the key is not");
        assert!(!sync(&mut cache, &k, [0, 0, 0], &records(3)), "other records are another key");
        assert!(!sync(&mut cache, &k, [0, 0, 1], &records(3)), "a changed visibility is another key");
    }

    #[test]
    fn a_key_change_after_a_store_empties_the_slots() {
        let mut cache = Cache::default();
        let recs = records(3);
        assert!(!sync(&mut cache, &key(&[1]), [0, 0, 0], &recs));
        cache.slots[0] = Entry::Skip;
        cache.filled = true;
        assert!(!sync(&mut cache, &key(&[2]), [0, 0, 0], &recs), "a changed key does not fill this frame");
        assert!(cache.slots.iter().all(|e| matches!(e, Entry::Empty)), "a key change after a store empties the slots");
        assert!(!cache.filled);
    }

    #[test]
    fn a_key_change_with_nothing_stored_leaves_the_slots_alone() {
        let mut cache = Cache::default();
        let recs = records(3);
        assert!(!sync(&mut cache, &key(&[1]), [0, 0, 0], &recs));
        let before = cache.slots.as_ptr();
        assert!(!sync(&mut cache, &key(&[2]), [0, 0, 0], &recs));
        assert!(cache.slots.iter().all(|e| matches!(e, Entry::Empty)), "the empty slots stay empty");
        assert_eq!(cache.slots.as_ptr(), before, "nothing is cleared or reallocated when nothing was stored");
    }

    #[test]
    fn a_different_record_count_resizes_the_slots() {
        let mut cache = Cache::default();
        assert!(!sync(&mut cache, &key(&[1]), [0, 0, 0], &records(3)));
        assert!(!sync(&mut cache, &key(&[2]), [0, 0, 0], &records(5)));
        assert_eq!(cache.slots.len(), 5, "a different record count resizes the slots");
        assert!(cache.slots.iter().all(|e| matches!(e, Entry::Empty)));
    }

    #[test]
    fn a_lean_change_rebuilds_only_a_tree() {
        let bits = 0.5_f32.to_bits();
        assert!(!lean_changed(bits, None), "a sprite that does not sway is never rebuilt for its lean");
        assert!(!lean_changed(bits, Some(0.5)), "the same lean keeps the stored quad");
        assert!(lean_changed(bits, Some(0.25)), "a tree whose lean moved is rebuilt");
    }

    #[test]
    fn runs_keep_the_order_and_the_count() {
        let mut run = Mesh { vertices: Vec::new(), indices: Vec::new(), texture: None };
        let mut submitted: Vec<Vec<f32>> = Vec::new();
        let mut full_at = Vec::new();
        for n in 0..150u32 {
            if push_quad(&mut run, &quad(n as f32)) {
                full_at.push(n);
                submitted.push(run.vertices.iter().map(|v| v.position.x).collect());
                run.vertices.clear();
                run.indices.clear();
            }
        }
        assert_eq!(full_at, vec![63, 127], "a run is full at 64 quads");
        assert_eq!(submitted.len(), 2);
        assert_eq!(submitted[0].len(), 4 * RUN_QUADS);
        for (q, chunk) in submitted[1].chunks(4).enumerate() {
            assert_eq!(chunk[0], (64 + q) as f32, "the quads keep their order");
        }
        assert_eq!(run.vertices.len(), 4 * (150 - 128), "the rest is still in the run");
        assert_eq!(run.indices.len(), 6 * (150 - 128));
        assert_eq!(&run.indices[..6], &[0, 1, 2, 0, 2, 3], "the indices restart at each quad's own four vertices");
        assert_eq!(&run.indices[6..12], &[4, 5, 6, 4, 6, 7]);
    }

    /// Clocks for the lean tests: negative and positive, around the steps, and far apart.
    fn clocks() -> Vec<i64> {
        let mut v: Vec<i64> = (-3000i64..3000).step_by(17).collect();
        v.extend([-9_999_999i64, -71, -70, -1, 0, 1, 69, 70, 3569, 3570, 3571, 123_456_789]);
        v
    }

    #[test]
    fn the_lean_table_has_the_bits_of_lean_at() {
        for zoom in [0.5f32, 1.0, 1.7] {
            for anim in [0.0f32, 0.3, 1.0] {
                let table = lean_table(zoom, anim);
                for clock in clocks() {
                    for phase in (-2..=60).chain([-120, 500]) {
                        let want = lean_at(clock, phase, zoom, anim).to_bits();
                        assert_eq!(table[lean_slot(clock, phase)].to_bits(), want, "clock {clock}, phase {phase}, zoom {zoom}, anim {anim}");
                    }
                }
            }
        }
    }

    fn shape() -> super::super::object_records::Shape {
        let slot = crate::ui::dt_art::Slot {
            rect: Rect::new(0.0, 0.0, 40.0, 60.0),
            off: vec2(3.0, 5.0),
            size: vec2(20.0, 30.0),
            base: vec2(0.0, 0.0),
            full: vec2(30.0, 50.0),
            tex: vec2(256.0, 256.0),
        };
        super::super::object_records::Shape { slot, uv: [0.0, 0.0, 0.5, 0.5] }
    }

    fn empty_mesh() -> Mesh {
        Mesh { vertices: Vec::new(), indices: Vec::new(), texture: None }
    }

    fn stored(mesh: &Mesh) -> [Vertex; 4] {
        <[Vertex; 4]>::try_from(mesh.vertices.as_slice()).expect("four vertices")
    }

    #[test]
    fn a_tree_hit_appends_what_a_fresh_tree_quad_makes() {
        let sh = shape();
        let (origin, zoom, anim, phase) = (vec2(40.0, 30.0), 1.5f32, 0.8f32, 7);
        let color = WHITE;
        let leans = lean_table(zoom, anim);
        for clock in clocks() {
            let lean = lean_at(clock, phase, zoom, anim);
            let mut built = empty_mesh();
            tree_quad(&mut built, &sh, origin, zoom, lean, color, Vec2::ZERO);
            let slot = Entry::Quad { verts: stored(&built), lean: lean.to_bits(), phase: Some(phase), sprite: Vec2::ZERO };
            // The same step at a clock 51 steps later: the stored quad is still right.
            for at in [clock, clock + 70 * 51 * 3] {
                let mut run = empty_mesh();
                assert_eq!(take_hit(&mut run, &slot, &leans, at), Some(Built::Quad));
                let mut fresh = empty_mesh();
                tree_quad(&mut fresh, &sh, origin, zoom, lean_at(at, phase, zoom, anim), color, Vec2::ZERO);
                assert!(sharp::same_vertices(&run.vertices, &fresh.vertices), "clock {at}: the hit is the fresh quad");
                assert_eq!(run.vertices.len(), 4);
            }
        }
    }

    #[test]
    fn a_rock_hit_appends_what_a_fresh_plain_quad_makes() {
        let sh = shape();
        let (origin, zoom) = (vec2(12.0, 9.0), 2.0f32);
        let factors = (1.0f32, 1.0f32);
        let mut built = empty_mesh();
        plain_quad(&mut built, &sh, origin, zoom, WHITE, Vec2::ZERO, factors);
        let slot = Entry::Quad { verts: stored(&built), lean: 0, phase: None, sprite: vec2(20.0 * zoom, 30.0 * zoom) };
        let mut run = empty_mesh();
        assert_eq!(take_hit(&mut run, &slot, &[0.0; LEANS], 0), Some(Built::Quad));
        let mut fresh = empty_mesh();
        plain_quad(&mut fresh, &sh, origin, zoom, WHITE, Vec2::ZERO, factors);
        assert!(sharp::same_vertices(&run.vertices, &fresh.vertices));
    }

    #[test]
    fn a_stale_tree_and_an_empty_slot_take_the_cached_route() {
        let sh = shape();
        let leans = lean_table(1.0, 1.0);
        let mut built = empty_mesh();
        tree_quad(&mut built, &sh, vec2(0.0, 0.0), 1.0, lean_at(0, 7, 1.0, 1.0), WHITE, Vec2::ZERO);
        let slot = Entry::Quad { verts: stored(&built), lean: lean_at(0, 7, 1.0, 1.0).to_bits(), phase: Some(7), sprite: Vec2::ZERO };
        let mut run = empty_mesh();
        // A step later the tree's lean moved: the stored quad is out of date and nothing is appended.
        assert_eq!(take_hit(&mut run, &slot, &leans, 70), None);
        assert!(run.vertices.is_empty());
        assert_eq!(take_hit(&mut run, &Entry::Empty, &leans, 0), None);
        assert_eq!(take_hit(&mut run, &Entry::Old, &leans, 0), Some(Built::Old));
        assert_eq!(take_hit(&mut run, &Entry::Skip, &leans, 0), Some(Built::Skip));
        assert!(run.vertices.is_empty());
    }
}
