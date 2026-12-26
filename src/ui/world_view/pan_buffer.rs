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
//! its first moving frames, and the buffer is built at the end of the [`SETTLE_FRAMES`]th (a walk changes the fog at
//! every step, so a key that changes often never builds); a new sway step (the trees' lean) rebuilds it inside the
//! moving frame.
//! Not used: on a frame whose camera did not move, close up ([`MAX_SCALE`]), in the 2.5D view, with the sun's shading,
//! lights or decorations on the map, or with the lab's other ways of keeping the batch.

use std::cell::RefCell;
use std::ops::Range;
use std::time::Instant;

use macroquad::prelude::*;
use macroquad::window::get_internal_gl;
use macroquad::StaticGeometry;
use razdor::local;

use super::super::{sharp, static_draw};
use super::flat_fast::{Built, Pass};
use super::{cell_pass_key, Camera, FrameCtx};

/// The screen pixels a cell takes from which the buffer is not used (close up the old way draws few objects).
const MAX_SCALE: f32 = 12.0;
/// The moving frames one key must hold before its buffer is built. The key includes the fog, which changes at every
/// step of a walking hero (0.15 s a step by default, 0.4 s at the slowest): a buffer built per step is wasted, so a
/// walk is drawn the old way until the fog stays.
const SETTLE_FRAMES: u32 = 30;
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
    chunks: Vec<StaticGeometry>,
    /// The seen hills, in the map's order: they are drawn in a pass of their own.
    hills: Vec<u32>,
}

#[derive(Default)]
struct Stats {
    since: Option<Instant>,
    pan: u32,
    normal: u32,
    draws: u32,
    build_ms: Vec<f32>,
}

#[derive(Default)]
struct Store {
    buffer: Option<Buffer>,
    /// The last key that cannot be buffered: one of its objects needs the old path.
    refused: Option<Stable>,
    /// The key the last moving frames wanted, and how many frames it has held.
    waiting: Option<(Stable, u32)>,
    /// The last frame's camera: the screen place of the world's origin, and the scale.
    last: Option<(Vec2, f32)>,
    /// Geometry no draw uses any more, with the submission count at its retirement (as `static_draw`'s).
    retired: Vec<(u64, StaticGeometry)>,
    stats: Stats,
}

local! {
    static STORE: RefCell<Store> = RefCell::new(Store::default());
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
        let moved = last.is_some_and(|(at, scale)| scale == cam.scale && at != here);
        if !(eligible && moved && cam.scale < MAX_SCALE) {
            s.stats.normal += 1;
            return (Frame::Normal, done);
        }
        let stable = stable();
        let frame = match &s.buffer {
            Some(b) if b.stable == stable => Frame::Pan(Drawer::new(&b.keys, rows, here - b.anchor)),
            _ if s.refused.as_ref() == Some(&stable) => Frame::Normal,
            _ => match settle(&mut s.waiting, stable) {
                Some(stable) => Frame::Build(stable),
                None => Frame::Normal,
            },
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

/// Counts a moving frame for its key: the same key as `waiting` counts one more, another key restarts at 1. Returns the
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
    for &(key, i) in &objects {
        match fp.build_fresh(i) {
            Built::Quad => {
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
        .map(|part| {
            let indices: Vec<u16> = (0..part.len() / 4).flat_map(|q| [0, 1, 2, 0, 2, 3].map(|k| (4 * q + k) as u16)).collect();
            StaticGeometry::new(gl.quad_context, part, &indices)
        })
        .collect();
    let now = gl.quad_gl.batch_position().flushes;
    STORE.with_borrow_mut(|s| {
        if let Some(old) = s.buffer.take() {
            s.retired.extend(old.chunks.into_iter().map(|g| (now, g)));
        }
        s.buffer = Some(Buffer { stable, step: sway_step(ctx), anchor: origin_on_screen(cam), objects, keys, chunks, hills });
        if logging() {
            s.stats.build_ms.push(start.elapsed().as_secs_f32() * 1000.0);
        }
    });
}

/// Builds the buffer again when its trees lean as another sway step's. True when it did.
fn refresh(fp: &mut Pass, ctx: &FrameCtx, cam: &Camera) -> bool {
    let old = STORE.with_borrow_mut(|s| {
        let b = s.buffer.as_mut().filter(|b| b.step != sway_step(ctx))?;
        Some((b.stable.clone(), std::mem::take(&mut b.objects), std::mem::take(&mut b.hills)))
    });
    let Some((stable, objects, hills)) = old else { return false };
    build(fp, ctx, cam, stable, objects, hills);
    true
}

/// A moving frame's draws from the buffer: the quads of the rows in view, in order, stopped at each other item.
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
        let mut ms = st.build_ms;
        ms.sort_by(f32::total_cmp);
        razdor::diag!(
            "pan buffer: {} pan frames, {} others, {} builds (ms med {:.1} max {:.1}), {} quads, {:.1} draws a pan frame",
            st.pan,
            st.normal,
            ms.len(),
            ms.get(ms.len() / 2).copied().unwrap_or(0.0),
            ms.last().copied().unwrap_or(0.0),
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

    #[test]
    fn the_key_forgets_the_place_and_keeps_the_fog_and_the_scale() {
        let key = |origin: Vec2, scale: f32, fog: u64, r0: i32| ObjKey::of(1, 10, &camera(origin, scale), (fog, true, 9, 9), [0, 9, r0, 9, 8, 1, 10]).anywhere();
        let a = key(vec2(1.0, 2.0), 8.0, 3, 0);
        assert!(a == key(vec2(70.0, 9.0), 8.0, 3, 4), "another place");
        assert!(a != key(vec2(1.0, 2.0), 8.5, 3, 0), "another scale");
        assert!(a != key(vec2(1.0, 2.0), 8.0, 4, 0), "more fog explored");
    }
}
