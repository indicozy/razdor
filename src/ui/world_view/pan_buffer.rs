//! The flat view's pan buffer (on by default; `RAZDOR_PAN_BUFFER=0` and the lab line `pan-buffer-off` turn it off): while the map moves
//! zoomed out, its standing objects (trees, rocks, ...) are drawn from GPU buffers that are only shifted.
//!
//! The buffer holds the quads of every fog-seen standing object of the WHOLE map, made by the fast path's own arithmetic
//! (`flat_fast::Pass::build`) at one camera (the anchor), in the painter's order: the cell's pass key, then the object's
//! index. At one scale another camera moves every quad by the same vector, so a frame draws the rows in view with that
//! shift as the GPU's model matrix, and makes no object list. The rest of the painter's list (buildings, figures, ...) is
//! drawn as before, each at its sorted place: the quads up to its key first.
//!
//! The key is the static draws' key without the camera's place and the drawn rectangle. A new key takes the old way for
//! its first frames, moving or still, and the buffer is built at the end of the [`SETTLE_FRAMES`]th (a walk changes the
//! fog at every step, so a key that changes often never builds). A still camera draws from the buffer once it is made
//! at its place (the shift is then 0): a still frame at another place takes the old way until the camera has rested
//! [`REST_FRAMES`] still frames in a row, then builds it there. A new sway step (the trees' lean) moves the buffer's
//! trees in place inside the frame (`RAZDOR_PAN_PATCH=0`: the whole buffer is built again): the top corners' x, and
//! the geometry of the chunks that hold a tree. The buffer keeps its anchor, so the shift stays.
//! Not used: on a frame whose scale changed or on the first frame, close up ([`MAX_SCALE`]), in the 2.5D view, with the
//! sun's shading, lights or decorations on the map, or with the lab's other ways of keeping the batch.

use std::cell::RefCell;
use std::ops::Range;
use std::time::Instant;

use macroquad::prelude::*;
use macroquad::window::get_internal_gl;
use macroquad::StaticGeometry;
use razdor::local;

use super::super::{sharp, static_draw};
use super::flat_fast::{Built, Pass};
use super::object_records::TreeSpan;
use super::{cell_pass_key, Camera, FrameCtx};

/// The screen pixels a cell takes from which the buffer is not used (close up the old way draws few objects).
const MAX_SCALE: f32 = 12.0;
/// The frames (moving or still) one key must hold before its buffer is built. The key includes the fog, which changes
/// at every step of a walking hero (0.15 s a step by default, 0.4 s at the slowest): a buffer built per step is wasted,
/// so a walk is drawn the old way until the fog stays.
const SETTLE_FRAMES: u32 = 30;
/// The still frames in a row before a buffer anchored elsewhere is rebuilt at the resting place. A slow drag often rests
/// the finger for a frame or two between moves: a rebuild at each rest would redo the whole buffer again and again.
const REST_FRAMES: u32 = 8;
/// The quads of one geometry: four vertices each, and the indices are u16.
const CHUNK_QUADS: usize = 16_384;
/// The column every row's keys start from ([`cell_pass_key`] takes columns from -64 on).
const FIRST_COLUMN: i32 = -64;

/// What the buffer was made for, besides the sway step: the static draws' key without the camera's place
/// (`ObjKey::anywhere`), and the bits of the sprites' visibility and the scale factors.
pub type Stable = (static_draw::Key, [u32; 3]);

struct Buffer {
    stable: Stable,
    step: i64,
    /// The screen place of the world's origin at the build.
    anchor: Vec2,
    /// The seen standing objects with their pass keys, in the painter's order (a rebuild takes them again).
    objects: Vec<(i64, u32)>,
    /// Each quad's pass key, in the buffer's order (sorted).
    keys: Vec<i64>,
    /// The quads' vertices as the chunks hold them (kept for a patch: the trees' x move with the sway).
    verts: Vec<Vertex>,
    /// The trees among the quads: their first vertex, sway phase and span.
    trees: Vec<Tree>,
    chunks: Vec<StaticGeometry>,
    /// The seen hills, in the map's order: they are drawn in a pass of their own.
    hills: Vec<u32>,
}

/// A tree's quad in the buffer: its first vertex (four a quad), its sway phase and its span at the anchor.
struct Tree {
    first: usize,
    phase: i32,
    span: TreeSpan,
}

#[derive(Default)]
struct Stats {
    since: Option<Instant>,
    pan: u32,
    normal: u32,
    draws: u32,
    build_ms: Vec<f32>,
    patch_ms: Vec<f32>,
}

#[derive(Default)]
struct Store {
    buffer: Option<Buffer>,
    /// The last key that cannot be buffered: one of its objects needs the old path.
    refused: Option<Stable>,
    /// The key the last frames (moving or still) wanted, and how many frames it has held.
    waiting: Option<(Stable, u32)>,
    /// The last frame's camera: the screen place of the world's origin, and the scale.
    last: Option<(Vec2, f32)>,
    /// The still frames in a row up to the last frame (see [`count_rest`]).
    rest: u32,
    /// Geometry no draw uses any more, with the submission count at its retirement (as `static_draw`'s).
    retired: Vec<(u64, StaticGeometry)>,
    stats: Stats,
}

local! {
    static STORE: RefCell<Store> = RefCell::new(Store::default());
}

/// How the camera moved since the last frame: `Moved` at the same scale and another place, `Still` at the same scale
/// and place, `Other` at another scale, on the first frame, or with the still switch off.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Motion {
    Other,
    Moved,
    Still,
}

/// The buffer for this frame's key: none, anchored at this frame's place, or anchored elsewhere.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Held {
    Nothing,
    Here,
    Elsewhere,
}

/// The frame's way: the old way, from the buffer, or the old way with the buffer made at this camera.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Way {
    Normal,
    Pan,
    Build,
}

/// How the camera moved: `last` is the last frame's place and scale, `here` this frame's place.
pub fn motion_of(last: Option<(Vec2, f32)>, scale: f32, here: Vec2, still_on: bool) -> Motion {
    match last {
        Some((at, s)) if s == scale && at != here => Motion::Moved,
        Some((at, s)) if s == scale && at == here && still_on => Motion::Still,
        _ => Motion::Other,
    }
}

/// Counts the still frames in a row: a still frame adds one, any other motion starts the count again (also when the
/// frame is not in play). Returns whether this frame is at least the [`REST_FRAMES`]th still one in a row.
fn count_rest(rest: &mut u32, motion: Motion) -> bool {
    *rest = if motion == Motion::Still { rest.saturating_add(1) } else { 0 };
    *rest >= REST_FRAMES
}

/// The frame's way. `eligible`: the switch and the view allow the buffer; `zoomed`: the scale is under [`MAX_SCALE`];
/// `held`: the buffer for this frame's key; `refused`: this key cannot be buffered; `rested`: this frame is at least the
/// [`REST_FRAMES`]th still one in a row. `settled` counts the frame for the key and tells whether it has held
/// [`SETTLE_FRAMES`]: it is asked only for a frame that would build a buffer for a new key.
pub fn decide(eligible: bool, zoomed: bool, motion: Motion, held: Held, refused: bool, rested: bool, settled: impl FnOnce() -> bool) -> Way {
    if !(eligible && zoomed && motion != Motion::Other) {
        return Way::Normal;
    }
    match (held, motion) {
        (Held::Here, _) | (Held::Elsewhere, Motion::Moved) => Way::Pan,
        (Held::Elsewhere, _) if rested => Way::Build,
        (Held::Elsewhere, _) => Way::Normal,
        (Held::Nothing, _) if refused => Way::Normal,
        (Held::Nothing, _) if settled() => Way::Build,
        (Held::Nothing, _) => Way::Normal,
    }
}

/// How this frame draws its objects.
pub enum Frame {
    /// As before.
    Normal,
    /// As before, and the buffer is built at the pass's end ([`build`]).
    Build(Stable),
    /// From the buffer.
    Pan(Drawer),
}

/// The switch is on, and none of the lab's other ways of keeping the batch is.
pub fn enabled() -> bool {
    !razdor::lab::pan_buffer_off() && super::flat_fast::on() && !static_draw::enabled() && !sharp::sprite_retain_enabled() && !razdor::lab::replay_floor()
}

/// The step of the trees' sway: their lean changes with it alone (`rng::tree_sway`), and not at all without animation.
fn sway_step(ctx: &FrameCtx) -> i64 {
    if ctx.anim == 0.0 {
        0
    } else {
        ctx.clock.div_euclid(70)
    }
}

/// Where the world's origin is on the screen: the difference of two cameras of one scale is every point's shift.
fn origin_on_screen(cam: &Camera) -> Vec2 {
    cam.to_screen((0.0, 0.0))
}

/// This frame's way. `eligible`: the switch and the view allow the buffer; `rows`: the drawn rows, `r0..r1`.
pub fn begin(eligible: bool, cam: &Camera, rows: Range<i32>, stable: impl FnOnce() -> Stable) -> Frame {
    let here = origin_on_screen(cam);
    // SAFETY: the frame's draws run on the main thread while macroquad runs, as every draw.
    let gl = unsafe { get_internal_gl() };
    let now = gl.quad_gl.batch_position().flushes;
    let (frame, done) = STORE.with_borrow_mut(|s| {
        let (done, keep): (Vec<_>, Vec<_>) = std::mem::take(&mut s.retired).into_iter().partition(|(at, _)| *at < now);
        s.retired = keep;
        let last = s.last.replace((here, cam.scale));
        let zoomed = cam.scale < MAX_SCALE;
        let motion = motion_of(last, cam.scale, here, !razdor::lab::pan_still_off());
        let rested = count_rest(&mut s.rest, motion);
        if !(eligible && zoomed && motion != Motion::Other) {
            s.stats.normal += 1;
            return (Frame::Normal, done);
        }
        let key = stable();
        let held = match &s.buffer {
            Some(b) if b.stable == key => if b.anchor == here { Held::Here } else { Held::Elsewhere },
            _ => Held::Nothing,
        };
        let refused = s.refused.as_ref() == Some(&key);
        let way = decide(eligible, zoomed, motion, held, refused, rested, || settle(&mut s.waiting, key.clone()).is_some());
        let frame = match (way, &s.buffer) {
            (Way::Pan, Some(b)) => Frame::Pan(Drawer::new(&b.keys, rows, here - b.anchor)),
            (Way::Build, _) => Frame::Build(key),
            _ => Frame::Normal,
        };
        if matches!(frame, Frame::Pan(_)) {
            s.stats.pan += 1;
        } else {
            s.stats.normal += 1;
        }
        (frame, done)
    });
    for (_, g) in done {
        g.delete(gl.quad_context);
    }
    report();
    frame
}

/// Counts a frame for its key: the same key as `waiting` counts one more, another key restarts at 1. Returns the
/// key when it has held [`SETTLE_FRAMES`] frames (then `waiting` is clear), else `None`.
fn settle<K: PartialEq>(waiting: &mut Option<(K, u32)>, key: K) -> Option<K> {
    let count = match waiting.take() {
        Some((held, n)) if held == key => n + 1,
        _ => 1,
    };
    if count >= SETTLE_FRAMES {
        Some(key)
    } else {
        *waiting = Some((key, count));
        None
    }
}

/// The buffer's hills, in the map's order.
pub fn hills() -> Vec<u32> {
    STORE.with_borrow(|s| s.buffer.as_ref().map_or(Vec::new(), |b| b.hills.clone()))
}

/// Makes the buffer from the pass's camera. `objects`: the seen standing objects with their pass keys, in the map's
/// order; `hills`: the seen hills. An object the fast path does not take refuses the key.
pub fn build(fp: &mut Pass, ctx: &FrameCtx, cam: &Camera, stable: Stable, mut objects: Vec<(i64, u32)>, hills: Vec<u32>) {
    let start = Instant::now();
    // Stable, as the painter's list is sorted: the objects of one key stay in the map's order.
    objects.sort_by_key(|o| o.0);
    let mut keys = Vec::with_capacity(objects.len());
    let mut vertices: Vec<Vertex> = Vec::with_capacity(4 * objects.len());
    let mut trees = Vec::new();
    for &(key, i) in &objects {
        match fp.build_fresh(i) {
            Built::Quad => {
                if let Some((phase, span)) = fp.tree() {
                    trees.push(Tree { first: vertices.len(), phase, span });
                }
                keys.push(key);
                vertices.extend_from_slice(fp.quad());
            }
            Built::Skip => {}
            Built::Old => {
                razdor::diag!("pan buffer: object {i} needs the old path, no buffer for this view");
                STORE.with_borrow_mut(|s| s.refused = Some(stable));
                return;
            }
        }
    }
    // SAFETY: as in `begin`.
    let gl = unsafe { get_internal_gl() };
    let chunks: Vec<StaticGeometry> = vertices
        .chunks(4 * CHUNK_QUADS)
        .map(|part| StaticGeometry::new(gl.quad_context, part, &chunk_indices(part.len() / 4)))
        .collect();
    let now = gl.quad_gl.batch_position().flushes;
    STORE.with_borrow_mut(|s| {
        if let Some(old) = s.buffer.take() {
            s.retired.extend(old.chunks.into_iter().map(|g| (now, g)));
        }
        s.buffer = Some(Buffer { stable, step: sway_step(ctx), anchor: origin_on_screen(cam), objects, keys, verts: vertices, trees, chunks, hills });
        if logging() {
            s.stats.build_ms.push(start.elapsed().as_secs_f32() * 1000.0);
        }
    });
}

/// The indices of a chunk of `quads` quads (two triangles each, the vertices four a quad).
fn chunk_indices(quads: usize) -> Vec<u16> {
    (0..quads).flat_map(|q| [0, 1, 2, 0, 2, 3].map(|k| (4 * q + k) as u16)).collect()
}

/// Writes each tree's top corners at its lean (`lean_of` its phase): the foot stays. Returns the chunks that hold a tree,
/// each once and in order.
fn patch_trees(verts: &mut [Vertex], trees: &[Tree], lean_of: impl Fn(i32) -> f32) -> Vec<usize> {
    let mut dirty = Vec::new();
    for t in trees {
        let x = t.span.xs(lean_of(t.phase));
        for (v, x) in verts[t.first..t.first + 4].iter_mut().zip(x) {
            v.position.x = x;
        }
        dirty.push(t.first / (4 * CHUNK_QUADS));
    }
    dirty.dedup();
    dirty
}

/// Builds the buffer again when its trees lean as another sway step's, at the frame's camera or, with the patch on,
/// in place at the buffer's anchor. True when it did.
fn refresh(fp: &mut Pass, ctx: &FrameCtx, cam: &Camera) -> bool {
    let step = sway_step(ctx);
    if !STORE.with_borrow(|s| s.buffer.as_ref().is_some_and(|b| b.step != step)) {
        return false;
    }
    if razdor::lab::pan_patch_off() {
        let old = STORE.with_borrow_mut(|s| {
            let b = s.buffer.as_mut()?;
            Some((b.stable.clone(), std::mem::take(&mut b.objects), std::mem::take(&mut b.hills)))
        });
        let Some((stable, objects, hills)) = old else { return false };
        build(fp, ctx, cam, stable, objects, hills);
    } else {
        patch(fp, step);
    }
    true
}

/// The sway step's patch: the buffer's trees move in its vertices, and the chunks that hold one are made again. The
/// replaced chunks retire as a rebuild's do; the buffer keeps its anchor.
fn patch(fp: &Pass, step: i64) {
    let start = Instant::now();
    // SAFETY: as in `begin`.
    let gl = unsafe { get_internal_gl() };
    let now = gl.quad_gl.batch_position().flushes;
    STORE.with_borrow_mut(|s| {
        let Some(b) = s.buffer.as_mut() else { return };
        for c in patch_trees(&mut b.verts, &b.trees, |phase| fp.lean_of(phase)) {
            let from = c * 4 * CHUNK_QUADS;
            let part = &b.verts[from..(from + 4 * CHUNK_QUADS).min(b.verts.len())];
            let new = StaticGeometry::new(gl.quad_context, part, &chunk_indices(part.len() / 4));
            s.retired.push((now, std::mem::replace(&mut b.chunks[c], new)));
        }
        b.step = step;
        if logging() {
            s.stats.patch_ms.push(start.elapsed().as_secs_f32() * 1000.0);
        }
    });
}

/// A frame's draws from the buffer: the quads of the rows in view, in order, stopped at each other item.
pub struct Drawer {
    rows: Range<i32>,
    cursor: Cursor,
    shift: Vec2,
}

impl Drawer {
    fn new(keys: &[i64], rows: Range<i32>, shift: Vec2) -> Drawer {
        Drawer { cursor: Cursor::new(keys, &rows), rows, shift }
    }

    /// Before the frame's first draw: a buffer of another sway step is built again, at this frame's camera.
    pub fn start(&mut self, fp: &mut Pass, ctx: &FrameCtx, cam: &Camera) {
        if refresh(fp, ctx, cam) {
            STORE.with_borrow(|s| {
                if let Some(b) = &s.buffer {
                    *self = Drawer::new(&b.keys, self.rows.clone(), origin_on_screen(cam) - b.anchor);
                }
            });
        }
    }

    /// Draws the quads that come before an item of key `key` (an object comes before another item of its key).
    pub fn before(&mut self, fp: &Pass, key: i64) {
        self.draw(fp, |cursor, keys| cursor.up_to(keys, key));
    }

    /// Draws the rest of the rows in view.
    pub fn finish(&mut self, fp: &Pass) {
        self.draw(fp, |cursor, _| cursor.rest());
    }

    fn draw(&mut self, fp: &Pass, take: impl FnOnce(&mut Cursor, &[i64]) -> Range<usize>) {
        STORE.with_borrow_mut(|s| {
            let Some(b) = &s.buffer else { return };
            for (chunk, indices) in split(take(&mut self.cursor, &b.keys)) {
                let (mat, texture, tex_size) = fp.source();
                sharp::draw_static_quads(mat, texture, tex_size, &b.chunks[chunk], indices, self.shift);
                s.stats.draws += 1;
            }
        });
    }
}

/// The next quad to draw and the end of the rows in view, as places in the buffer.
#[derive(Debug, PartialEq)]
struct Cursor {
    at: usize,
    end: usize,
}

impl Cursor {
    fn new(keys: &[i64], rows: &Range<i32>) -> Cursor {
        let first = |row: i32| keys.partition_point(|&k| k < cell_pass_key((FIRST_COLUMN, row), 0));
        let at = first(rows.start);
        Cursor { at, end: first(rows.end).max(at) }
    }

    /// The quads not drawn yet whose key is at most `key`; never past the rows in view, never back.
    fn up_to(&mut self, keys: &[i64], key: i64) -> Range<usize> {
        let to = self.at + keys[self.at..self.end].partition_point(|&k| k <= key);
        std::mem::replace(&mut self.at, to)..to
    }

    fn rest(&mut self) -> Range<usize> {
        std::mem::replace(&mut self.at, self.end)..self.end
    }
}

/// A range of quads as the chunks it lies in, each with its range of indices (six a quad).
fn split(quads: Range<usize>) -> impl Iterator<Item = (usize, Range<usize>)> {
    let chunks = if quads.is_empty() { 0..0 } else { quads.start / CHUNK_QUADS..(quads.end - 1) / CHUNK_QUADS + 1 };
    chunks.map(move |c| {
        let base = c * CHUNK_QUADS;
        let from = quads.start.max(base) - base;
        let to = quads.end.min(base + CHUNK_QUADS) - base;
        (c, 6 * from..6 * to)
    })
}

/// The log gets the buffer's line: `RAZDOR_PAN_BUFFER_LOG=1` (read once), or a performance test is running.
fn logging() -> bool {
    static LOG: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *LOG.get_or_init(|| std::env::var("RAZDOR_PAN_BUFFER_LOG").ok().as_deref().map(str::trim) == Some("1"))
        || super::super::bench::running()
}

/// The log's line, every five seconds while [`logging`] says so (the counts are kept only then).
fn report() {
    STORE.with_borrow_mut(|s| {
        if !logging() {
            s.stats = Stats::default();
            return;
        }
        let since = *s.stats.since.get_or_insert_with(Instant::now);
        if since.elapsed().as_secs_f32() < 5.0 {
            return;
        }
        let st = std::mem::take(&mut s.stats);
        let (mut ms, mut patch_ms) = (st.build_ms, st.patch_ms);
        ms.sort_by(f32::total_cmp);
        patch_ms.sort_by(f32::total_cmp);
        razdor::diag!(
            "pan buffer: {} pan frames, {} others, {} builds (ms med {:.1} max {:.1}), {} patches (ms med {:.2} max {:.2}), {} quads, {:.1} draws a pan frame",
            st.pan,
            st.normal,
            ms.len(),
            ms.get(ms.len() / 2).copied().unwrap_or(0.0),
            ms.last().copied().unwrap_or(0.0),
            patch_ms.len(),
            patch_ms.get(patch_ms.len() / 2).copied().unwrap_or(0.0),
            patch_ms.last().copied().unwrap_or(0.0),
            s.buffer.as_ref().map_or(0, |b| b.keys.len()),
            st.draws as f32 / st.pan.max(1) as f32
        );
    });
}

#[cfg(test)]
mod tests {
    use super::super::{ObjKey, LAYERS, LAYER_FIGURE};
    use super::*;
    use razdor::rules::map::Grid;
    use razdor::rules::rng::tree_sway;
    use super::super::object_records::{plain_quad, tree_quad, tree_span, Shape};

    fn camera(origin: Vec2, scale: f32) -> Camera {
        let view = Rect::new(0.0, 24.0, 1080.0, 2000.0);
        Camera { origin, view, draw: view, scale, grid: Grid::Square8, tilt: None }
    }

    #[test]
    fn at_one_scale_every_cell_moves_by_one_vector() {
        let (a, b) = (camera(vec2(100.0, 40.0), 8.5), camera(vec2(733.0, 512.0), 8.5));
        let shift = origin_on_screen(&b) - origin_on_screen(&a);
        assert_eq!(shift, vec2(-633.0, -472.0));
        for x in (0..200).step_by(7) {
            for y in (0..300).step_by(11) {
                let p = (x as f32 + 0.5, y as f32 * 0.5);
                assert!((b.to_screen(p) - a.to_screen(p) - shift).length() < 0.001, "cell {x},{y}");
            }
        }
    }

    /// The buffer's ranges and the items between them give the painter's stable sort: the objects pushed first.
    #[test]
    fn the_ranges_and_the_items_keep_the_painters_order() {
        let mut seed = 7u32;
        let mut next = |n: u32| {
            seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12_345);
            (seed >> 16) % n
        };
        for round in 0..50 {
            let rows = 5..5 + next(20) as i32;
            let mut objects: Vec<(i64, u32)> = (0..400).map(|i| (cell_pass_key((next(12) as i32, next(40) as i32), i64::from(next(2))), i)).collect();
            objects.sort_by_key(|o| o.0);
            // Items on the objects' own keys too (a building's layer never equals one, a tie is still the object's first).
            let mut items: Vec<(i64, u32)> = (0..30).map(|i| (cell_pass_key((next(12) as i32, next(40) as i32), i64::from(next(LAYER_FIGURE as u32 + 1))), 1000 + i)).collect();
            items.push((i64::MIN / 2 + cell_pass_key((3, 3), 0), 2000));
            items.sort_by_key(|i| i.0);
            let in_rows = |k: i64| rows.contains(&((k / LAYERS / 65536) as i32 - 64));
            let mut want: Vec<(i64, u32)> = objects.iter().filter(|o| in_rows(o.0)).chain(&items).copied().collect();
            want.sort_by_key(|o| o.0);

            let keys: Vec<i64> = objects.iter().map(|o| o.0).collect();
            let mut cursor = Cursor::new(&keys, &rows);
            let mut got = Vec::new();
            for item in &items {
                got.extend_from_slice(&objects[cursor.up_to(&keys, item.0)]);
                got.push(*item);
            }
            got.extend_from_slice(&objects[cursor.rest()]);
            assert_eq!(got, want, "round {round}, rows {rows:?}");
        }
    }

    #[test]
    fn a_range_is_split_at_the_chunks() {
        let parts = |r| split(r).collect::<Vec<_>>();
        assert_eq!(parts(3..3), []);
        assert_eq!(parts(2..5), [(0, 12..30)]);
        assert_eq!(parts(CHUNK_QUADS - 1..CHUNK_QUADS + 2), [(0, 6 * (CHUNK_QUADS - 1)..6 * CHUNK_QUADS), (1, 0..12)]);
        assert_eq!(parts(0..CHUNK_QUADS), [(0, 0..6 * CHUNK_QUADS)]);
    }

    #[test]
    fn a_key_builds_on_its_settle_frame() {
        let mut waiting = None;
        for frame in 1..=SETTLE_FRAMES {
            let built = settle(&mut waiting, 'a');
            assert_eq!(built.is_some(), frame == SETTLE_FRAMES, "frame {frame}");
        }
        assert!(waiting.is_none(), "cleared at the build");
    }

    #[test]
    fn a_new_key_restarts_the_count() {
        let mut waiting = None;
        for _ in 1..SETTLE_FRAMES {
            assert!(settle(&mut waiting, 'a').is_none());
        }
        assert!(settle(&mut waiting, 'b').is_none(), "the new key counts from 1");
        for _ in 2..SETTLE_FRAMES {
            assert!(settle(&mut waiting, 'b').is_none());
        }
        assert_eq!(settle(&mut waiting, 'b'), Some('b'));
    }

    #[test]
    fn keys_that_change_every_24_frames_never_build() {
        let mut waiting = None;
        for block in 0..20 {
            for _ in 0..24 {
                assert!(settle(&mut waiting, block % 2).is_none(), "block {block}");
            }
        }
    }

    /// The way for each row of (eligible, zoomed, motion, buffer, refused, settled), and whether `settled` is asked.
    #[test]
    fn the_way_table() {
        use Held::*;
        use Motion::*;
        use Way::*;
        let rows = [
            (false, true, Moved, Nothing, false, true, false, Normal, false),
            (true, false, Moved, Nothing, false, true, false, Normal, false),
            (true, true, Other, Nothing, false, true, false, Normal, false),
            (true, true, Other, Here, false, true, false, Normal, false),
            (true, false, Still, Elsewhere, false, true, true, Normal, false),
            (false, true, Still, Elsewhere, false, true, true, Normal, false),
            (true, true, Moved, Here, false, false, false, Pan, false),
            (true, true, Still, Here, false, false, false, Pan, false),
            (true, true, Moved, Elsewhere, false, false, false, Pan, false),
            (true, true, Still, Elsewhere, false, false, true, Build, false),
            (true, true, Still, Elsewhere, false, false, false, Normal, false),
            (true, true, Still, Elsewhere, false, true, false, Normal, false),
            (true, true, Moved, Nothing, true, true, false, Normal, false),
            (true, true, Still, Nothing, true, true, true, Normal, false),
            (true, true, Moved, Nothing, false, true, false, Build, true),
            (true, true, Still, Nothing, false, true, false, Build, true),
            (true, true, Moved, Nothing, false, false, false, Normal, true),
            (true, true, Still, Nothing, false, false, false, Normal, true),
        ];
        for (eligible, zoomed, motion, held, refused, settled, rested, want, asked) in rows {
            let mut calls = 0;
            let got = decide(eligible, zoomed, motion, held, refused, rested, || {
                calls += 1;
                settled
            });
            let row = format!("{eligible} {zoomed} {motion:?} {held:?} refused {refused} settled {settled} rested {rested}");
            assert_eq!(got, want, "{row}");
            assert_eq!(calls == 1, asked, "settle asked: {row}");
        }
        // Whatever the inputs: a Pan needs a buffer for the key, a Build never has one anchored here.
        for eligible in [false, true] {
            for zoomed in [false, true] {
                for motion in [Other, Moved, Still] {
                    for held in [Nothing, Here, Elsewhere] {
                        for refused in [false, true] {
                            for rested in [false, true] {
                                let way = decide(eligible, zoomed, motion, held, refused, rested, || true);
                                assert!(way != Pan || held != Nothing, "Pan without a buffer");
                                assert!(way != Build || held != Here, "Build over a buffer at this place");
                            }
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn the_motion_is_moved_still_or_other() {
        let here = vec2(10.0, 20.0);
        assert_eq!(motion_of(None, 8.0, here, true), Motion::Other, "the first frame");
        assert_eq!(motion_of(Some((vec2(1.0, 1.0), 8.0)), 8.0, here, true), Motion::Moved);
        assert_eq!(motion_of(Some((here, 8.0)), 8.0, here, true), Motion::Still);
        assert_eq!(motion_of(Some((here, 8.0)), 8.5, here, true), Motion::Other, "another scale");
        assert_eq!(motion_of(Some((vec2(1.0, 1.0), 8.5)), 8.0, here, true), Motion::Other, "another scale, moved");
        assert_eq!(motion_of(Some((here, 8.0)), 8.0, here, false), Motion::Other, "still off: the old way");
        assert_eq!(motion_of(Some((vec2(1.0, 1.0), 8.0)), 8.0, here, false), Motion::Moved, "still off: a move stays");
    }

    /// The frames of a run as `begin` would decide them, at one scale: each frame's place and key. The buffer is
    /// (key, anchor) once built; a Build anchors it at the frame's place, as the pass's build does.
    fn run(frames: &[(Vec2, u32)]) -> Vec<Way> {
        run_from(None, frames)
    }

    /// As [`run`], from a buffer that is already made (its key and anchor).
    fn run_from(mut buffer: Option<(u32, Vec2)>, frames: &[(Vec2, u32)]) -> Vec<Way> {
        let (mut last, mut waiting, mut rest) = (None, None, 0);
        let mut ways = Vec::new();
        for &(here, key) in frames {
            let motion = motion_of(last, 8.0, here, true);
            last = Some((here, 8.0));
            let rested = count_rest(&mut rest, motion);
            let held = match buffer {
                Some((k, at)) if k == key => if at == here { Held::Here } else { Held::Elsewhere },
                _ => Held::Nothing,
            };
            let way = decide(true, true, motion, held, false, rested, || settle(&mut waiting, key).is_some());
            if way == Way::Build {
                buffer = Some((key, here));
            }
            ways.push(way);
        }
        ways
    }

    /// Pan, stop, stay: one build (on the settle frame, at the place it stopped at), then a pan, a stay and a pan
    /// again draw from the buffer on every frame.
    #[test]
    fn pan_stop_stay_builds_once_then_draws_from_the_buffer() {
        let stop = vec2(95.0, 0.0);
        let mut frames: Vec<(Vec2, u32)> = (0..20).map(|i| (vec2(i as f32 * 5.0, 0.0), 1)).collect();
        frames.extend((0..40).map(|_| (stop, 1)));
        frames.extend((1..=10).map(|i| (stop + vec2(i as f32 * 5.0, 0.0), 1)));
        let ways = run(&frames);
        assert_eq!(ways.iter().filter(|w| **w == Way::Build).count(), 1, "exactly one build");
        assert_eq!(ways[SETTLE_FRAMES as usize], Way::Build, "on the settle frame");
        assert!(ways[..SETTLE_FRAMES as usize].iter().all(|w| *w == Way::Normal), "the old way until then");
        assert!(ways[SETTLE_FRAMES as usize + 1..].iter().all(|w| *w == Way::Pan), "then a pan on every frame");
    }

    /// Pan, stop, stay on a buffer made earlier at the origin: the stop is the old way for 7 still frames, the 8th
    /// builds at the stop, and the stay and the next pan draw from the buffer.
    #[test]
    fn pan_stop_stay_on_an_old_buffer_builds_on_the_8th_still_frame() {
        let stop = vec2(95.0, 0.0);
        let mut frames: Vec<(Vec2, u32)> = (0..20).map(|i| (vec2(i as f32 * 5.0, 0.0), 1)).collect();
        frames.extend((0..40).map(|_| (stop, 1)));
        frames.extend((1..=10).map(|i| (stop + vec2(i as f32 * 5.0, 0.0), 1)));
        let ways = run_from(Some((1, vec2(0.0, 0.0))), &frames);
        assert_eq!(ways[0], Way::Normal, "the first frame has no last place");
        assert!(ways[1..20].iter().all(|w| *w == Way::Pan), "the pan draws from the old buffer");
        assert!(ways[20..27].iter().all(|w| *w == Way::Normal), "the first 7 still frames are the old way");
        assert_eq!(ways[27], Way::Build, "the 8th still frame builds");
        assert_eq!(ways.iter().filter(|w| **w == Way::Build).count(), 1, "exactly one build");
        assert!(ways[28..].iter().all(|w| *w == Way::Pan), "then a pan on every frame");
    }

    /// A slow drag over a buffer made earlier: a move, then the finger rests 1 to 3 frames, 200 times. No rest is long
    /// enough to rebuild, and every moving frame pans.
    #[test]
    fn a_slow_drag_with_short_rests_never_builds() {
        let mut frames: Vec<(Vec2, u32)> = Vec::new();
        let mut x = 0.0;
        for n in 0..200 {
            x += 2.0;
            frames.push((vec2(x, 0.0), 1));
            frames.extend((0..1 + n % 3).map(|_| (vec2(x, 0.0), 1)));
        }
        let ways = run_from(Some((1, vec2(0.0, 0.0))), &frames);
        assert!(ways.iter().all(|w| *w != Way::Build), "a rest of 1 to 3 frames never builds");
        for i in 1..frames.len() {
            if frames[i].0 != frames[i - 1].0 {
                assert_eq!(ways[i], Way::Pan, "a moving frame at {i} pans");
            }
        }
    }

    #[test]
    fn the_rest_counts_still_frames_in_a_row() {
        let mut rest = 0;
        for _ in 0..REST_FRAMES - 1 {
            assert!(!count_rest(&mut rest, Motion::Still));
        }
        assert!(count_rest(&mut rest, Motion::Still), "the 8th still frame is rested");
        assert!(count_rest(&mut rest, Motion::Still), "and the ones after it");
        assert!(!count_rest(&mut rest, Motion::Moved), "a move starts the count again");
        assert!(!count_rest(&mut rest, Motion::Still), "one still frame after a move");
        assert!(!count_rest(&mut rest, Motion::Other), "another scale starts it again");
    }

    /// A walk: the key changes every 10 frames and the camera moves each frame; nothing is ever built.
    #[test]
    fn a_walk_never_builds() {
        let frames: Vec<(Vec2, u32)> = (0..300).map(|i| (vec2(i as f32 * 3.0, 0.0), i / 10)).collect();
        let ways = run(&frames);
        assert!(ways.iter().all(|w| *w == Way::Normal), "a walk is drawn the old way");
    }

    #[test]
    fn the_key_forgets_the_place_and_keeps_the_fog_and_the_scale() {
        let key = |origin: Vec2, scale: f32, fog: u64, r0: i32| ObjKey::of(1, 10, &camera(origin, scale), (fog, true, 9, 9), [0, 9, r0, 9, 8, 1, 10]).anywhere();
        let a = key(vec2(1.0, 2.0), 8.0, 3, 0);
        assert!(a == key(vec2(70.0, 9.0), 8.0, 3, 4), "another place");
        assert!(a != key(vec2(1.0, 2.0), 8.5, 3, 0), "another scale");
        assert!(a != key(vec2(1.0, 2.0), 8.0, 4, 0), "more fog explored");
    }

    /// Trees' and a rock's shape (the box's `off` and `size`, the sprite's `full`) as the tests' pictures.
    fn shape(off: Vec2, size: Vec2, full: Vec2) -> Shape {
        let slot = super::super::super::dt_art::Slot { rect: Rect::new(3.0, 5.0, 40.0, 60.0), off, size, base: vec2(1.0, 2.0), full, tex: full };
        Shape { slot, uv: [0.1, 0.2, 0.7, 0.9] }
    }

    const ZOOM: f32 = 3.7;
    const ANIM: f32 = 0.8;

    /// A tree's lean at a sway step, as `Pass::lean_of` takes it (the clock is the step's first millisecond).
    fn lean_at(step: i64, phase: i32) -> f32 {
        tree_sway(70 * step, phase) * ZOOM * ANIM
    }

    /// The vertices of the trees and the rock built fresh at `step`, from the anchor (`off` is each object's origin's shift).
    fn fresh(step: i64, anchor: Vec2, trees: &[(Vec2, i32, Shape)], rock: &(Vec2, Shape)) -> Vec<Vertex> {
        let mut mesh = Mesh { vertices: Vec::new(), indices: Vec::new(), texture: None };
        let mut verts = Vec::new();
        for (off, phase, sh) in trees {
            tree_quad(&mut mesh, sh, anchor + *off, ZOOM, lean_at(step, *phase), WHITE, Vec2::ZERO);
            verts.extend_from_slice(&mesh.vertices);
        }
        plain_quad(&mut mesh, &rock.1, anchor + rock.0, ZOOM, WHITE, Vec2::ZERO, (1.0, 1.0));
        verts.extend_from_slice(&mesh.vertices);
        verts
    }

    type VertexBits = ([u32; 3], [u32; 2], [u8; 4], [u32; 4]);

    /// The vertices' bits: a patched vertex must equal a fresh one in every bit, not only in value.
    fn bits(v: &[Vertex]) -> Vec<VertexBits> {
        v.iter().map(|v| (v.position.to_array().map(f32::to_bits), v.uv.to_array().map(f32::to_bits), v.color, v.normal.to_array().map(f32::to_bits))).collect()
    }

    /// The patch, step after step over the whole cycle of 51 steps, equals a fresh build at each step, bit for bit: three
    /// trees of three shapes and a rock, at an anchor that is not a whole number.
    #[test]
    fn a_patched_tree_is_a_fresh_one_at_every_sway_step() {
        let anchor = vec2(412.37, 255.81);
        let trees = [
            (vec2(0.0, 0.0), 0, shape(vec2(4.0, 6.0), vec2(30.0, 44.0), vec2(38.0, 56.0))),
            (vec2(37.3, 11.1), 17, shape(vec2(1.0, 0.0), vec2(20.0, 50.5), vec2(22.0, 50.5))),
            (vec2(-64.9, 80.6), -5, shape(vec2(7.0, 12.5), vec2(11.0, 13.0), vec2(25.0, 30.0))),
        ];
        let rock = (vec2(12.5, 3.25), shape(vec2(2.0, 1.0), vec2(9.0, 7.0), vec2(9.0, 7.0)));
        let spans: Vec<Tree> = trees
            .iter()
            .enumerate()
            .map(|(i, (off, phase, sh))| Tree { first: 4 * i, phase: *phase, span: tree_span(sh, anchor + *off, ZOOM) })
            .collect();
        let mut patched = fresh(0, anchor, &trees, &rock);
        assert!(bits(&fresh(0, anchor, &trees, &rock)) != bits(&fresh(10, anchor, &trees, &rock)), "the lean moves");
        for step in 1..=51 {
            patch_trees(&mut patched, &spans, |phase| lean_at(step, phase));
            assert_eq!(bits(&patched), bits(&fresh(step, anchor, &trees, &rock)), "step {step}");
        }
    }

    /// A patch marks each chunk that holds a tree once, in order.
    #[test]
    fn a_patch_marks_each_chunk_with_a_tree_once() {
        let span = tree_span(&shape(vec2(4.0, 6.0), vec2(30.0, 44.0), vec2(38.0, 56.0)), Vec2::ZERO, 1.0);
        let at = |first: usize| Tree { first, phase: 0, span };
        let mut verts: Vec<Vertex> = (0..4 * (CHUNK_QUADS + 2)).map(|_| Vertex { position: Vec3::ZERO, uv: Vec2::ZERO, color: [0; 4], normal: Vec4::ZERO }).collect();
        let dirty = patch_trees(&mut verts, &[at(0), at(4), at(4 * CHUNK_QUADS), at(4 * CHUNK_QUADS + 4)], |_| 0.0);
        assert_eq!(dirty, [0, 1]);
    }
}
