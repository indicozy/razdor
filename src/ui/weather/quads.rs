//! The holiday snow as quads, on the flat view. The old full-screen shader searched 8 cells at every pixel and cost a
//! Pixel 7a about 280 mW, so the flakes are drawn as quads instead. Each depth's flakes are one quad each, placed
//! on the CPU in a window of cells and kept as static geometry. The drift is a uniform (`Shift`), so the geometry
//! is only rebuilt when the window stops covering the screen: about every 12 s. The drift uses the unwrapped
//! time, so a flake does not jump at the 32 s wrap (the old shader does; it stays as the other route).
//!
//! The pure part (the window, the lattice, the route) is tested here; the GPU part is [`draw`].

use std::cell::RefCell;

use macroquad::prelude::*;
use macroquad::StaticGeometry;
use razdor::local;

use super::{Levels, Pass, Projection};
#[cfg(test)]
use super::PERIOD;

/// One depth of flakes: a lattice of `size` px cells, the flakes drifting `vel` px a second.
#[derive(Clone, Copy, Debug)]
pub struct Layer {
    pub size: f64,
    pub vel: [f64; 2],
    pub radius: f32,
    /// The share of cells with a flake at full snow.
    pub density: f32,
    pub seed: f32,
    /// The sway's width in px.
    pub wob: f32,
    pub weight: f32,
}

/// The nearer, bigger depth.
pub const NEAR: Layer = Layer { size: 48.0, vel: [-30.0, 45.0], radius: 2.6, density: 0.50, seed: 0.0, wob: 4.0, weight: 1.0 };
/// The farther, smaller depth.
pub const FAR: Layer = Layer { size: 32.0, vel: [-20.0, 30.0], radius: 1.7, density: 0.60, seed: 11.0, wob: 3.0, weight: 0.9 };

/// The depths drawn: both above 1.5 layers, else the near one alone.
pub fn depths(layers: f32) -> &'static [Layer] {
    if layers > 1.5 {
        &[NEAR, FAR]
    } else {
        &[NEAR]
    }
}

/// The pad round the screen, in px: the flake's reach (radius 6.5 at the largest zoom) and the sway (4).
pub const PAD: f64 = 12.0;
/// The cells a window adds on the side the drift brings flakes in: a rebuild then comes after about 12 cells of drift.
const AHEAD: i64 = 12;
/// The hash repeats every 1024 cells, as the cell index is wrapped before hashing.
const HASH_CELLS: i64 = 1024;
/// The u16 index limit: no more vertices than this (the old route then draws).
const MAX_VERTICES: usize = 65536;
/// The sway's angular speed: one cycle in the period (the shader's `W`).
#[cfg(test)]
const W: f64 = 0.19634954;

/// The cells a window holds: `first` and `n` per axis.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Window {
    pub first: [i64; 2],
    pub n: [i64; 2],
}

/// The cells the rect `[x0, y0, x1, y1]` needs at `time`: `lo..hi` per axis (`hi` exclusive).
pub fn needed(rect: [f64; 4], layer: &Layer, time: f64) -> ([i64; 2], [i64; 2]) {
    let (mut lo, mut hi) = ([0; 2], [0; 2]);
    for k in 0..2 {
        let drift = layer.vel[k] * time;
        lo[k] = ((rect[k] - PAD - drift) / layer.size).floor() as i64;
        hi[k] = ((rect[k + 2] + PAD - drift) / layer.size).floor() as i64 + 1;
    }
    (lo, hi)
}

/// The window holds every cell `lo..hi` on both axes.
pub fn covers(w: &Window, lo: [i64; 2], hi: [i64; 2]) -> bool {
    (0..2).all(|k| w.first[k] <= lo[k] && hi[k] <= w.first[k] + w.n[k])
}

/// A window for `lo..hi`: `AHEAD` extra cells on the side the drift brings flakes in, one on the other.
fn build(lo: [i64; 2], hi: [i64; 2], vel: [f64; 2]) -> Window {
    let mut w = Window { first: [0; 2], n: [0; 2] };
    for k in 0..2 {
        let (first, end) = if vel[k] < 0.0 { (lo[k] - 1, hi[k] + AHEAD) } else { (lo[k] - AHEAD, hi[k] + 1) };
        w.first[k] = first;
        w.n[k] = end - first;
    }
    w
}

/// The window to build now, or None when the held one (`have`, with its rect) still covers the rect at `time`.
pub fn next_window(have: Option<(Window, [f64; 4])>, layer: &Layer, rect: [f64; 4], time: f64) -> Option<Window> {
    let (lo, hi) = needed(rect, layer, time);
    match have {
        Some((w, r)) if r == rect && covers(&w, lo, hi) => None,
        _ => Some(build(lo, hi, layer.vel)),
    }
}

fn fract(x: f32) -> f32 {
    x - x.floor()
}

fn hash12(p: [f32; 2]) -> f32 {
    fract((p[0] * 127.1 + p[1] * 311.7).sin() * 43758.547)
}

fn hash22(p: [f32; 2]) -> [f32; 2] {
    [hash12(p), hash12([p[0] + 41.3, p[1] + 17.7])]
}

/// A flake's hashes: `h` decides whether the cell has one (below the density) and its size; `h2` its place in the cell.
pub fn flake_hash(layer: &Layer, c: [i64; 2]) -> (f32, [f32; 2]) {
    let k = [c[0].rem_euclid(HASH_CELLS) as f32, c[1].rem_euclid(HASH_CELLS) as f32];
    let h = hash12([k[0] + layer.seed, k[1] + layer.seed]);
    let h2 = hash22([k[0] + layer.seed + 3.7, k[1] + layer.seed + 3.7]);
    (h, h2)
}

/// Where the flake of cell `c` is drawn at `time` (px, the zoom 1 centre): its cell's place, the drift and the sway.
#[cfg(test)]
pub fn centre(layer: &Layer, c: [i64; 2], time: f64, zoom: f32) -> [f64; 2] {
    let (h, h2) = flake_hash(layer, c);
    let phase = time.rem_euclid(PERIOD as f64);
    let t = ((zoom as f64 - 0.3) / 0.4).clamp(0.0, 1.0);
    let ease = t * t * (3.0 - 2.0 * t);
    let sway = (16.0 * W * phase + h as f64 * 40.0).sin() * layer.wob as f64 * ease;
    [
        (c[0] as f64 + 0.15 + 0.7 * h2[0] as f64) * layer.size + layer.vel[0] * time + sway,
        (c[1] as f64 + 0.15 + 0.7 * h2[1] as f64) * layer.size + layer.vel[1] * time,
    ]
}

/// The window's flakes as quads: four vertices a flake (the corner in `texcoord`), positions relative to the window's
/// `first`. None when they would not fit the u16 indices.
pub fn flakes(layer: &Layer, w: &Window) -> Option<(Vec<Vertex>, Vec<u16>)> {
    const CORNERS: [(f32, f32); 4] = [(-1.0, -1.0), (1.0, -1.0), (1.0, 1.0), (-1.0, 1.0)];
    let size = layer.size as f32;
    let mut vertices = Vec::new();
    let mut indices = Vec::new();
    for y in w.first[1]..w.first[1] + w.n[1] {
        for x in w.first[0]..w.first[0] + w.n[0] {
            let (h, h2) = flake_hash(layer, [x, y]);
            if h > layer.density {
                continue;
            }
            if vertices.len() + 4 > MAX_VERTICES {
                return None;
            }
            let px = ((x - w.first[0]) as f32 + 0.15 + 0.7 * h2[0]) * size;
            let py = ((y - w.first[1]) as f32 + 0.15 + 0.7 * h2[1]) * size;
            let normal = vec4(h, 0.75 + 0.5 * fract(h * 7.31), 0.0, 0.0);
            let base = vertices.len() as u16;
            for (u, v) in CORNERS {
                vertices.push(Vertex { position: vec3(px, py, 0.0), uv: vec2(u, v), color: [255, 255, 255, 255], normal });
            }
            indices.extend([base, base + 1, base + 2, base, base + 2, base + 3]);
        }
    }
    Some((vertices, indices))
}

/// The route: the quads when the snow is the only weather, the flat view, the switch on and at most two depths.
/// Else the old shader.
pub fn wanted(levels: &Levels, flat: bool, layers: f32, on: bool) -> bool {
    on && flat && layers < 2.5 && levels.snow > 0.01 && [levels.swamp, levels.lowland, levels.heat, levels.ash].iter().all(|&l| l <= 0.01)
}

// The flake: a quad per flake, its corner in `corner`, its mask place in `maskUv` (the same mask lookup as the old
// shader: the flat projection's pixel to the ground, then (p + ½) / MapSize).
const FLAKE_VERTEX: &str = r#"#version 100
attribute vec3 position;
attribute vec2 texcoord;
attribute vec4 normal;
varying highp vec2 corner;
varying highp vec2 maskUv;
uniform mat4 Model;
uniform mat4 Projection;
uniform vec2 Shift;
uniform float Density;
uniform float Radius;
uniform float Wob;
uniform float Phase;
uniform float Zoom;
uniform vec2 HomScale;
uniform vec2 HomOffset;
uniform float RowHeight;
uniform vec2 MapSize;
const float W = 0.19634954;
void main() {
    float h = normal.x;
    float on = h <= Density ? 1.0 : 0.0;
    float r = Radius * Zoom * normal.y * on;
    vec2 c = position.xy + Shift;
    c.x += sin(16.0 * W * Phase + h * 40.0) * Wob * smoothstep(0.3, 0.7, Zoom);
    vec2 pix = c + texcoord * r;
    corner = texcoord;
    vec2 p = pix * HomScale + HomOffset;
    p.y /= RowHeight;
    maskUv = (p + 0.5) / MapSize;
    gl_Position = Projection * Model * vec4(pix, 0.0, 1.0);
}
"#;

const FLAKE_FRAGMENT: &str = r#"#version 100
precision highp float;
varying highp vec2 corner;
varying highp vec2 maskUv;
uniform sampler2D Weather;
uniform sampler2D Fog;
uniform float Weight;
uniform vec3 Tint;
void main() {
    float a = 0.0;
    if (maskUv.x >= 0.0 && maskUv.x <= 1.0 && maskUv.y >= 0.0 && maskUv.y <= 1.0) {
        float d = length(corner);
        a = (1.0 - smoothstep(0.55, 1.0, d)) * Weight * texture2D(Weather, maskUv).r * (1.0 - texture2D(Fog, maskUv).a);
    }
    gl_FragColor = vec4(vec3(0.98, 0.99, 1.0) * Tint, a);
}
"#;

// The haze: the present full quad, one linear tap of the masks at the pixel's ground.
const HAZE_VERTEX: &str = r#"#version 100
attribute vec3 position;
attribute vec2 texcoord;
varying highp vec2 pix;
uniform mat4 Model;
uniform mat4 Projection;
void main() {
    gl_Position = Projection * Model * vec4(position, 1.0);
    pix = position.xy;
}
"#;

const HAZE_FRAGMENT: &str = r#"#version 100
precision highp float;
varying highp vec2 pix;
uniform sampler2D Weather;
uniform sampler2D Fog;
uniform vec2 MapSize;
uniform vec2 HomScale;
uniform vec2 HomOffset;
uniform float RowHeight;
uniform float Snow;
uniform vec3 Tint;
void main() {
    vec2 p = pix * HomScale + HomOffset;
    p.y /= RowHeight;
    vec2 uv = (p + 0.5) / MapSize;
    float a = 0.0;
    if (uv.x >= 0.0 && uv.x <= 1.0 && uv.y >= 0.0 && uv.y <= 1.0) {
        a = 0.07 * Snow * texture2D(Weather, uv).r * (1.0 - texture2D(Fog, uv).a);
    }
    gl_FragColor = vec4(vec3(0.95, 0.96, 1.0) * Tint, a);
}
"#;

struct Mats {
    flakes: Material,
    haze: Material,
}

local! {
    /// The materials, loaded at the first draw (None when a shader does not compile: the old route).
    static MATS: RefCell<Option<Option<Mats>>> = RefCell::new(None);
    /// The built windows per depth, and the geometry no draw uses any more (kept until the next flush, as `pan_buffer`).
    static STORE: RefCell<Store> = RefCell::new(Store::default());
}

#[derive(Default)]
struct Store {
    built: [Option<Built>; 2],
    retired: Vec<(u64, StaticGeometry)>,
}

struct Built {
    window: Window,
    rect: [f64; 4],
    geometry: StaticGeometry,
    count: usize,
}

fn material(vertex: &str, fragment: &str, uniforms: &[(&str, UniformType)], textures: &[&str]) -> Option<Material> {
    let params = MaterialParams {
        uniforms: uniforms.iter().map(|(n, t)| UniformDesc::new(n, *t)).collect(),
        textures: textures.iter().map(|t| t.to_string()).collect(),
        pipeline_params: crate::ui::sharp::alpha_pipeline(),
    };
    match load_material(ShaderSource::Glsl { vertex, fragment }, params) {
        Ok(m) => Some(m),
        Err(e) => {
            razdor::diag::log(&format!("weather quads: the shader does not compile: {e}"));
            None
        }
    }
}

fn load_mats() -> Option<Mats> {
    let flakes = material(
        FLAKE_VERTEX,
        FLAKE_FRAGMENT,
        &[
            ("Shift", UniformType::Float2),
            ("Density", UniformType::Float1),
            ("Radius", UniformType::Float1),
            ("Wob", UniformType::Float1),
            ("Phase", UniformType::Float1),
            ("Zoom", UniformType::Float1),
            ("HomScale", UniformType::Float2),
            ("HomOffset", UniformType::Float2),
            ("RowHeight", UniformType::Float1),
            ("MapSize", UniformType::Float2),
            ("Weight", UniformType::Float1),
            ("Tint", UniformType::Float3),
        ],
        &["Weather", "Fog"],
    )?;
    let haze = material(
        HAZE_VERTEX,
        HAZE_FRAGMENT,
        &[
            ("MapSize", UniformType::Float2),
            ("HomScale", UniformType::Float2),
            ("HomOffset", UniformType::Float2),
            ("RowHeight", UniformType::Float1),
            ("Snow", UniformType::Float1),
            ("Tint", UniformType::Float3),
        ],
        &["Weather", "Fog"],
    )?;
    Some(Mats { flakes, haze })
}

/// Draws the snow of `pass` as quads (haze, then each depth) inside `cut`, when the route takes it. False when it
/// does not (the route, a shader that does not compile, or geometry that does not fit): nothing is drawn then.
pub fn draw(pass: &Pass, cut: Option<(i32, i32, i32, i32)>) -> bool {
    let flat = matches!(pass.projection, Projection::Flat { .. });
    if !wanted(&pass.levels, flat, pass.layers, !razdor::lab::snow_quads_off()) {
        return false;
    }
    let d = pass.draw;
    let rect = [d[0] as f64, d[1] as f64, (d[0] + d[2]) as f64, (d[1] + d[3]) as f64];
    let time = pass.time;
    let depths = depths(pass.layers);
    // SAFETY: the frame's draws run on the main thread while macroquad runs, as every draw.
    let gl = unsafe { get_internal_gl() };
    let now = gl.quad_gl.batch_position().flushes;
    let ready = STORE.with_borrow_mut(|s| {
        s.retired.retain(|(at, _)| *at >= now);
        for (i, layer) in depths.iter().enumerate() {
            let have = s.built[i].as_ref().map(|b| (b.window, b.rect));
            let Some(window) = next_window(have, layer, rect, time) else { continue };
            let Some((vertices, indices)) = flakes(layer, &window) else { return false };
            // SAFETY: as above.
            let gl = unsafe { get_internal_gl() };
            let geometry = StaticGeometry::new(gl.quad_context, &vertices, &indices);
            let built = Built { window, rect, geometry, count: indices.len() };
            if let Some(old) = s.built[i].replace(built) {
                s.retired.push((now, old.geometry));
            }
        }
        true
    });
    if !ready {
        return false;
    }
    let rows = pass.projection.matrix();
    let (hom_scale, hom_offset) = (vec2(rows[0][0], rows[1][1]), vec2(rows[0][2], rows[1][2]));
    let fog = pass.fog.cloned().unwrap_or_else(|| super::NO_FOG.with(|t| t.clone()));
    let biome = pass.biome.clone();
    MATS.with(|cell| {
        let mut cell = cell.borrow_mut();
        let Some(m) = cell.get_or_insert_with(load_mats).as_ref() else { return false };
        let one = super::ONE.with(|t| t.clone());
        if let Some(c) = cut {
            // The same call the old route and the pan use for their clips (macroquad's main thread).
            crate::ui::render_cache::scissor(Some(c));
        }
        // The haze.
        gl_use_material(&m.haze);
        m.haze.set_texture("Weather", biome.clone());
        m.haze.set_texture("Fog", fog.clone());
        m.haze.set_uniform("MapSize", vec2(pass.map[0], pass.map[1]));
        m.haze.set_uniform("HomScale", hom_scale);
        m.haze.set_uniform("HomOffset", hom_offset);
        m.haze.set_uniform("RowHeight", pass.row_height);
        m.haze.set_uniform("Snow", pass.levels.snow);
        m.haze.set_uniform("Tint", vec3(pass.tint[0], pass.tint[1], pass.tint[2]));
        draw_texture_ex(&one, d[0], d[1], WHITE, DrawTextureParams { dest_size: Some(vec2(d[2], d[3])), ..Default::default() });
        // The flakes, near first; each depth's shift is its window's, copied into its draw call.
        gl_use_material(&m.flakes);
        m.flakes.set_texture("Weather", biome);
        m.flakes.set_texture("Fog", fog);
        m.flakes.set_uniform("MapSize", vec2(pass.map[0], pass.map[1]));
        m.flakes.set_uniform("HomScale", hom_scale);
        m.flakes.set_uniform("HomOffset", hom_offset);
        m.flakes.set_uniform("RowHeight", pass.row_height);
        m.flakes.set_uniform("Phase", pass.phase);
        m.flakes.set_uniform("Zoom", pass.zoom);
        m.flakes.set_uniform("Tint", vec3(pass.tint[0], pass.tint[1], pass.tint[2]));
        STORE.with_borrow(|s| {
            for (i, layer) in depths.iter().enumerate() {
                let Some(b) = s.built[i].as_ref() else { continue };
                let shift = [b.window.first[0] as f64 * layer.size + layer.vel[0] * time, b.window.first[1] as f64 * layer.size + layer.vel[1] * time];
                m.flakes.set_uniform("Shift", vec2(shift[0] as f32, shift[1] as f32));
                m.flakes.set_uniform("Density", layer.density * pass.levels.snow);
                m.flakes.set_uniform("Radius", layer.radius);
                m.flakes.set_uniform("Wob", layer.wob);
                m.flakes.set_uniform("Weight", layer.weight);
                // SAFETY: as above.
                let gl = unsafe { get_internal_gl() };
                gl.quad_gl.texture(None);
                gl.quad_gl.draw_static(&b.geometry, 0..b.count);
            }
        });
        gl_use_default_material();
        if cut.is_some() {
            // The frame's own clip again (the pan's cut above the bar, or none).
            crate::ui::pan::restore_scissor();
        }
        true
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const SCREENS: [[f64; 4]; 3] = [[0.0, 0.0, 1080.0, 2337.0], [0.0, 0.0, 2337.0, 1080.0], [0.0, 0.0, 2560.0, 1600.0]];

    #[test]
    fn the_route_is_the_table() {
        let snow = Levels { snow: 0.5, ..Default::default() };
        let cases: [(Levels, bool, f32, bool, bool); 9] = [
            (snow, true, 2.0, true, true),
            (snow, true, 1.0, true, true),
            (snow, true, 3.0, true, false),
            (snow, true, 2.5, true, false),
            (Levels { snow: 0.01, ..Default::default() }, true, 2.0, true, false),
            (Levels { snow: 0.5, swamp: 0.02, ..Default::default() }, true, 2.0, true, false),
            (Levels { snow: 0.5, swamp: 0.01, lowland: 0.01, heat: 0.01, ash: 0.01 }, true, 2.0, true, true),
            (snow, false, 2.0, true, false),
            (snow, true, 2.0, false, false),
        ];
        for (i, (levels, flat, layers, on, want)) in cases.iter().enumerate() {
            assert_eq!(wanted(levels, *flat, *layers, *on), *want, "case {i}");
        }
    }

    #[test]
    fn the_window_covers_the_screen_over_100_s_with_a_rebuild_each_10_s_at_most() {
        for layer in [NEAR, FAR] {
            for rect in SCREENS {
                let mut have: Option<(Window, [f64; 4])> = None;
                let mut builds = Vec::new();
                let mut t = 0.0;
                while t <= 100.0 {
                    if let Some(w) = next_window(have, &layer, rect, t) {
                        builds.push(t);
                        have = Some((w, rect));
                    }
                    let (w, _) = have.unwrap();
                    // Every cell a flake can show in: its centre is within the screen plus the pad.
                    for k in 0..2 {
                        let drift = layer.vel[k] * t;
                        for c in -4000..4000i64 {
                            let c = c + (-drift / layer.size).floor() as i64;
                            let lo = (c as f64 + 0.85) * layer.size + drift >= rect[k] - PAD;
                            let hi = (c as f64 + 0.15) * layer.size + drift <= rect[k + 2] + PAD;
                            if lo && hi {
                                assert!(w.first[k] <= c && c < w.first[k] + w.n[k], "axis {k} cell {c} at {t}: {w:?}");
                            }
                        }
                    }
                    t += 0.1;
                }
                for pair in builds.windows(2) {
                    assert!(pair[1] - pair[0] >= 10.0, "rebuilds at {} and {} on {rect:?}", pair[0], pair[1]);
                }
            }
        }
    }

    #[test]
    fn a_flakes_place_is_continuous_over_the_wrap() {
        for layer in [NEAR, FAR] {
            for c in [[0, 0], [3, -7], [1000, 2000], [-5000, 17]] {
                for k in 1..5 {
                    let t = PERIOD as f64 * k as f64;
                    let before = centre(&layer, c, t - 0.001, 1.5);
                    let after = centre(&layer, c, t + 0.001, 1.5);
                    assert!((before[0] - after[0]).abs() < 0.2 && (before[1] - after[1]).abs() < 0.2, "{c:?} at {t}: {before:?} {after:?}");
                }
            }
        }
    }

    #[test]
    fn the_share_of_cells_with_a_flake_is_the_density() {
        for layer in [NEAR, FAR] {
            let mut with = 0usize;
            for y in 0..256i64 {
                for x in 0..256i64 {
                    if flake_hash(&layer, [x, y]).0 <= layer.density {
                        with += 1;
                    }
                }
            }
            let share = with as f64 / (256.0 * 256.0);
            let want = layer.density as f64;
            assert!((share - want).abs() <= 0.05 * want, "share {share} against density {want}");
        }
    }

    #[test]
    fn the_quads_fit_the_index_limit_on_every_screen() {
        for layer in [NEAR, FAR] {
            for rect in SCREENS {
                let (w, _) = (next_window(None, &layer, rect, 0.0).unwrap(), ());
                let (vertices, indices) = flakes(&layer, &w).expect("fits");
                assert_eq!(indices.len() * 4, vertices.len() * 6);
                assert!(vertices.len() <= MAX_VERTICES && !indices.is_empty());
            }
        }
    }
}
