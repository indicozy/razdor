//! Blended terrain: the original draws its ground with soft transitions between surfaces
//! (the gameplay video: grass fades into fields, roads and sand over about one cell), not
//! square cells. Here one shader draws the visible map in a single quad: every pixel mixes
//! the textures of the four nearest cell centres by bilinear weights. Texture space is world
//! space, so each texture tiles seamlessly across the map.
//!
//! The 16 terrain textures sit in one atlas (4×4 slots, each padded with a wrapped border so
//! linear filtering never bleeds between slots); the map's surface codes are a small texture
//! with one texel per cell, and a second one (the neighbours, [`neighbour_texels`]) holds each
//! cell's four codes, so the shader reads one texel instead of four.
//!
//! Water (codes 0–2) is animated as the original's (0x4c8864): a second texture stage holds
//! water frame `(t div 100) mod 32` (0x4c8db2) and is multiplied into the ground twice over
//! (D3D MODULATE2X), with its own coordinates of ⅓ texture per cell, so a 64×64 frame spans
//! 3×3 cells. The original applies it on the water cells' own quads only, not on the soft
//! edges a water cell lays over its neighbours; here it goes with each water code's share of
//! the blend.
//!
//! Profiling switches (read once, [`options`]; Android: a file in the app folder, desktop: an
//! environment variable). Options 1 (the neighbours shader) and 2 (the ground cache) are on by
//! default, 4 too on Android; 3 is off: 1 `profile-terrain-old` / `RAZDOR_TERRAIN_OLD=1` turns option 1 OFF
//! (the old four-fetch shader); 2 `profile-terrain-nocache` / `RAZDOR_TERRAIN_NOCACHE=1` turns
//! the ground cache OFF; 3 `profile-terrain-vrs` / `RAZDOR_TERRAIN_VRS=1` Adreno's 2×2 shading
//! rate (desktop: a no-op); 4 mediump colour maths: on by default on Android (phone GPUs run
//! mediump at up to twice the rate; `profile-terrain-highp` turns it OFF there), off on the desktop
//! (`RAZDOR_TERRAIN_MEDIUMP=1` turns it on). The map lines of the frame probe name the active set (`opt=1+2`).
//! A/B builds: a build with `RAZDOR_TERRAIN_AB=A|B|C|D` set at compile time fixes the set
//! ([`ab_options`]) and ignores the switches above (option 3 stays off): A = 1+2+4 (today's Android
//! default), B = 1+2, C = 1+4, D = none (the 1.4.1 path). Unset, nothing changes.

use std::cell::RefCell;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::OnceLock;

use macroquad::prelude::*;

use macroquad::miniquad::{BlendFactor, BlendState, BlendValue, Equation, PipelineParams, TextureWrap};
use razdor::dt::gfx::{water_frame, Image, WATER_FRAMES};
use razdor::rules::map::{is_water, Surface};
use super::{daylight, sharp, water};

// The winding paths' distance bake (pure, tested). The shader step that reads it is not wired yet.
#[allow(dead_code)]
mod road_bake;

/// The holiday look's water clock as a share of the real time (the flow, ripples and foam run at a quarter speed).
const HOLIDAY_WATER_CLOCK: f32 = 0.25;

/// The period of the `Clock` uniform (the water clock, seconds): 6400 = 64 × 100. Every drift in the
/// shaders moves its noise by whole lattice periods (64 cells) over it, and every sine has a whole
/// number of cycles in it, so the wrap is invisible. Keep the shader constants in step with the tests.
pub const CLOCK_PERIOD: f32 = 6400.0;

const VERTEX: &str = r#"#version 100
attribute vec3 position;
attribute vec2 texcoord;
varying highp vec2 uv;
uniform mat4 Model;
uniform mat4 Projection;
void main() {
    gl_Position = Projection * Model * vec4(position, 1.0);
    uv = texcoord;
}
"#;

// The old shader (option 1 off): four code fetches per pixel. `// @SHARP_UV@` is replaced by
// `sharp::SHARP_UV_GLSL` when the material is made.
const FRAGMENT: &str = r#"#version 100
precision highp float;
varying highp vec2 uv;
uniform sampler2D Cells;
uniform sampler2D Atlas;
uniform sampler2D Water;
// 1.0 when Water holds the current water frame.
uniform float WaterOn;
// The part of the map under the quad, in cells (cell centres at integers): x0, y0, x1, y1.
uniform vec4 View;
uniform vec2 MapSize;
// Texture pixels per cell.
uniform vec2 CellPx;
// Size of one terrain texture, and of its padded atlas slot.
uniform vec2 Tile;
uniform vec2 Slot;
uniform vec2 AtlasSize;
// Screen pixels per texel of the atlas and of the water frame (sharp sampling).
uniform vec2 AtlasScale;
uniform vec2 WaterSize;
uniform vec2 WaterScale;
// x: 1.0 when the ground goes on past the map's edges (Razdor's «Продолжать карту за краем»),
// else 0.0; yzw: the fog's colour there (the war fog's black). Ramp: the cells where the fog
// thickens to solid (x) and where it is solid (y), counted from the border. Clock: seconds.
uniform vec4 Edge;
uniform vec2 Ramp;
uniform float Clock;
// The holiday look (`holiday.glsl`): Holiday and HolidayCheap are 0 or 1; SnowByCode is the snow share of each code.
uniform float Holiday;
uniform float HolidayCheap;
uniform sampler2D SnowByCode;
// @SHARP_UV@

// Soft value noise (cheap, drifts with Clock): a hashed lattice, smoothly interpolated.
float hash2(vec2 q) {
    return fract(sin(dot(q, vec2(127.1, 311.7))) * 43758.5453);
}

// The lattice repeats every 64 cells, so a drift that moves the noise by a whole number of periods
// over CLOCK_PERIOD comes back to itself: the Clock's wrap is seamless (see the tests).
float vnoise(vec2 q) {
    vec2 i = floor(q);
    vec2 f = fract(q);
    vec2 u = f * f * (3.0 - 2.0 * f);
    vec2 a = mod(i, 64.0);
    vec2 b = mod(i + 1.0, 64.0);
    return mix(mix(hash2(a), hash2(vec2(b.x, a.y)), u.x), mix(hash2(vec2(a.x, b.y)), hash2(b), u.x), u.y);
}

float code_at(vec2 c) {
    // Past the border the cell index is clamped: the edge's own row or column continues outward.
    c = clamp(c, vec2(0.0), MapSize - 1.0);
    return floor(texture2D(Cells, (c + 0.5) / MapSize).r * 15.0 + 0.5);
}

// @HOLIDAY@

vec3 ground(float code, vec2 px, vec3 water) {
    vec2 slot = vec2(mod(code, 4.0), floor(code / 4.0));
    vec2 t = mod(px, Tile);
    vec2 atlas_uv = (slot * Slot + (Slot - Tile) * 0.5 + t) / AtlasSize;
    vec3 c = texture2D(Atlas, sharp_uv(atlas_uv, AtlasSize, AtlasScale)).rgb;
    return code < 2.5 && WaterOn > 0.5 ? min(c * water * 2.0, 1.0) : c;
}

void main() {
    vec2 p = mix(View.xy, View.zw, uv);
    vec2 i = floor(p);
    vec2 f = p - i;
    vec2 px = p * CellPx;
    // The water stage's coordinates: 1/3 per cell from the corner of the cell before map cell 0
    // (the original's terrain has a 1-cell border); the frame texture repeats.
    vec3 w = texture2D(Water, sharp_uv((p + 1.5) / 3.0, WaterSize, WaterScale)).rgb;
    vec4 k = vec4(code_at(i), code_at(i + vec2(1.0, 0.0)), code_at(i + vec2(0.0, 1.0)), code_at(i + vec2(1.0, 1.0)));
    vec3 top = mix(ground(k.x, px, w), ground(k.y, px, w), f.x);
    vec3 bottom = mix(ground(k.z, px, w), ground(k.w, px, w), f.x);
    vec3 col = mix(top, bottom, f.y);
    // The holiday look: the snow over the ground, the ice over the water (`holiday.glsl`).
    col = holiday_ground(col, k, f.x, f.y, p, 0.0);
    if (Holiday > 0.5 && WaterOn > 0.5) {
        col = holiday_ice(col, water_blend(k, f.x, f.y));
    }
    if (Edge.x > 0.5) {
        // Past the border (p in cell units, the border at -0.5 and MapSize - 0.5): the war fog's
        // own colour, its opacity rising from the border (thin wisps, darker and lighter with two
        // noise layers at different scales drifting in different directions), thickening to solid
        // from Ramp.x and solid at Ramp.y. Solid is the same black as the unexplored war fog, so
        // the two meet with no seam.
        vec2 gap = max(max(vec2(-0.5) - p, p - (MapSize - 0.5)), vec2(0.0));
        float d = length(gap);
        if (d > 0.0) {
            float n = 0.6 * vnoise(p * 0.11 + Clock * vec2(0.05, 0.02)) + 0.4 * vnoise(p * 0.27 + Clock * vec2(-0.08, 0.05));
            float o = smoothstep(0.0, Ramp.y, d) * (0.35 + 0.65 * n);
            o = mix(o, 1.0, smoothstep(Ramp.x, Ramp.y, d));
            col = mix(col, Edge.yzw, clamp(o, 0.0, 1.0));
        }
    }
    gl_FragColor = vec4(col, 1.0);
}
"#;

// The neighbours shader: `terrain/neighbours.glsl`, one source for every variant (`variant_text`).
const NEW_FRAGMENT: &str = include_str!("terrain/neighbours.glsl");

// The holiday look's snow and ice, the same text in both shaders (`holiday.glsl`).
const HOLIDAY_GLSL: &str = include_str!("terrain/holiday.glsl");

/// The cache's composite: the cached ground at each pixel of the quad, read by the pixel's
/// window position (`gl_FragCoord`), so the quad's own geometry decides the coverage, as the
/// terrain's own draw does.
const COMPOSITE_FRAGMENT: &str = r#"#version 100
precision highp float;
varying highp vec2 uv;
uniform sampler2D Ground;
uniform vec2 ScreenSize;
uniform vec2 Shift;
void main() {
    gl_FragColor = texture2D(Ground, (gl_FragCoord.xy + Shift) / ScreenSize);
}
"#;

/// The uniforms every terrain shader declares (the old one leaves `Overlay` out of its code).
const UNIFORMS: [(&str, UniformType); 33] = [
    ("View", UniformType::Float4),
    ("MapSize", UniformType::Float2),
    ("CellPx", UniformType::Float2),
    ("Tile", UniformType::Float2),
    ("Slot", UniformType::Float2),
    ("AtlasSize", UniformType::Float2),
    ("WaterOn", UniformType::Float1),
    ("AtlasScale", UniformType::Float2),
    ("WaterSize", UniformType::Float2),
    ("WaterScale", UniformType::Float2),
    ("Edge", UniformType::Float4),
    ("Ramp", UniformType::Float2),
    ("Clock", UniformType::Float1),
    ("Overlay", UniformType::Float1),
    ("LiveWater", UniformType::Float1),
    ("Sky", UniformType::Float3),
    ("Detail", UniformType::Float1),
    ("Glint", UniformType::Float4),
    // The natural look's tuning («Улучшенная земля», `natural_look`).
    ("NatS", UniformType::Float1),
    ("NatShore", UniformType::Float1),
    ("NatFreq", UniformType::Float1),
    ("NatH", UniformType::Float1),
    ("NatTone", UniformType::Float1),
    ("NatTonePeriod", UniformType::Float1),
    // The winding paths' tuning and the view's screen pixels per cell (`natural_look`, `draw_layer`).
    ("NatPathW", UniformType::Float1),
    ("NatPathSoft", UniformType::Float1),
    ("PathPx", UniformType::Float1),
    ("NatWarp", UniformType::Float1),
    ("NatWarpFreq", UniformType::Float1),
    ("DetAmp", UniformType::Float1),
    ("DetScale", UniformType::Float1),
    // The holiday look («Новогодний вид», `holiday.rs`): the snow and the ice, and the cheap ground's flat mix.
    ("Holiday", UniformType::Float1),
    ("HolidayCheap", UniformType::Float1),
];

/// Wrapped border around each atlas slot, in pixels.
const PAD: u32 = 2;

/// The fog thickens into solid from this many cells past the border.
pub const EDGE_SOLID: f32 = 5.0;
/// The fog is solid (the war fog's black) this many cells past the border, and beyond.
pub const EDGE_FULL: f32 = 7.0;

/// The edge fog's colour: the war fog's own (`minimap::FOG_RGB`), not a guess; with the mist on
/// («Туман вместо черноты»), the mist's, so the two meet with no seam.
pub fn edge_fog_colour() -> [f32; 3] {
    edge_fog_colour_for(crate::ui::mist::on())
}

/// [`edge_fog_colour`] for the mist setting `mist`.
pub fn edge_fog_colour_for(mist: bool) -> [f32; 3] {
    if mist {
        // The mist's colour matched to the ground (`mist::matched`), as the mist draws it.
        return crate::ui::mist::matched(crate::ui::mist::MIST_RGB, crate::ui::mist::ground_luma());
    }
    let c = crate::ui::minimap::FOG_RGB;
    [c[0] as f32 / 255.0, c[1] as f32 / 255.0, c[2] as f32 / 255.0]
}

/// The cell the ground shows at cell `c` of a map `n` cells long: the border's own cell, clamped
/// (the shader's `clamp`). Past the border it continues the edge's row or column.
pub fn edge_cell(c: i32, n: i32) -> i32 {
    if n <= 0 {
        0
    } else {
        c.clamp(0, n - 1)
    }
}

/// Whether the cache's overlay pass can draw anything over `view` (cell units, as [`TerrainLayer::draw`]). The
/// overlay's shader keeps a pixel only when it is wet (its cell or the next one to the east or south is water,
/// codes 0–2, clamped to the map as the shader's neighbours are) or in the border's mist (`edge`); every other
/// pixel is discarded. So with no water in the cells the view shows (one cell each side, the border's clamped
/// codes included) and no mist, the pass writes nothing and is skipped. Byte-identical output (backlog 1618).
pub fn overlay_can_draw(codes: &[u8], (w, h): (u32, u32), view: Vec4, edge: bool) -> bool {
    if edge {
        return true;
    }
    if !view.is_finite() || w == 0 || h == 0 || codes.len() != (w * h) as usize {
        return true;
    }
    let (wi, hi) = (w as i32, h as i32);
    let x0 = edge_cell(view.x.floor() as i32 - 1, wi);
    let x1 = edge_cell(view.z.ceil() as i32 + 1, wi);
    let y0 = edge_cell(view.y.floor() as i32 - 1, hi);
    let y1 = edge_cell(view.w.ceil() as i32 + 1, hi);
    (y0..=y1).any(|y| (x0..=x1).any(|x| (codes[(y * wi + x) as usize] & 15) < 3))
}

/// The fog's opacity at `d` cells past the border, without the wisps (the noise at its brightest):
/// the shader's `smoothstep` from the border to `EDGE_FULL`, solid (1) from `EDGE_SOLID` on, so it
/// is continuous at the thickening and at the full distance.
#[allow(dead_code)] // The shader's formula in Rust, pinned by the tests.
pub fn fog_opacity(d: f32) -> f32 {
    let base = smoothstep01(0.0, EDGE_FULL, d);
    let solid = smoothstep01(EDGE_SOLID, EDGE_FULL, d);
    base + (1.0 - base) * solid
}

/// GLSL's smoothstep (clamped, Hermite).
#[allow(dead_code)] // Used by `fog_opacity` only, which the tests pin.
fn smoothstep01(e0: f32, e1: f32, x: f32) -> f32 {
    let t = ((x - e0) / (e1 - e0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// The holiday look's ground snow by `.DTm` terrain code (`gfx::TERRAIN_TEXTURES`): the share of the ground the snow
/// covers, 0 bare to 1 white.
///
/// | code | texture | snow |
/// |---|---|---|
/// | 0, 1, 2 | Shallow, Water, DeepWater | 0 (water: iced by the shader, not snowed) |
/// | 3 | FlameLand | 0 (fire land) |
/// | 4 | Road | 0 (roads stay readable) |
/// | 5, 6, 7 | LowLand, land, plain | 1.0 (open land) |
/// | 8, 9 | Swamp, DeepSwamp | 0.6 |
/// | 10 | Desert | 0.5 |
/// | 11 | Badground | 0 (scorched ground) |
/// | 12 | Rock | 0.5 (stony soil) |
/// | 13 | Dust | 0.5 |
/// | 14, 15 | Snow, Ice | 0 (already white) |
/// | 16 and up | none (a mod's code past the table) | 0 |
///
/// The design's forest floor has no code in DT's standard table, so it has no share here.
pub fn snow_amount(code: u8) -> f32 {
    match code {
        5..=7 => 1.0,
        8 | 9 => 0.6,
        10 | 12 | 13 => 0.5,
        _ => 0.0,
    }
}

/// The terrain profiling switches (see the module doc), as they are in effect.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Options {
    /// Option 1: the neighbours shader (off: the old four-fetch shader).
    pub new_shader: bool,
    /// Option 2: the ground cache (only with the new shader).
    pub cache: bool,
    /// Option 3: Adreno's 2×2 shading rate on the terrain's ground draws.
    pub vrs: bool,
    /// Option 4: mediump colour maths (only with the new shader).
    pub mediump: bool,
    /// Option 5: the cheap ground, the nearest cell's code (`RAZDOR_TERRAIN_CHEAP=1`; only with the new shader).
    pub cheap: bool,
}

impl Options {
    /// The active set for the frame probe's lines: `opt=1+2`, or `opt=none`.
    pub fn label(&self) -> String {
        let mut on = Vec::new();
        if self.new_shader {
            on.push("1");
        }
        if self.cache {
            on.push("2");
        }
        if self.vrs {
            on.push("3");
        }
        if self.mediump {
            on.push("4");
        }
        if self.cheap {
            on.push("5");
        }
        if on.is_empty() {
            "opt=none".into()
        } else {
            format!("opt={}", on.join("+"))
        }
    }
}

/// A switch: on Android the file in the app folder, on desktop the environment variable.
fn switch(file: &str, env: &str) -> bool {
    if cfg!(target_os = "android") {
        razdor::platform::app_dir().is_some_and(|d| d.join(file).is_file())
    } else {
        std::env::var(env).is_ok_and(|v| v == "1")
    }
}

/// The option set of an A/B build (`RAZDOR_TERRAIN_AB`, see the module doc), or `None` for any
/// other letter. Option 3 (VRS) stays off.
pub fn ab_options(v: &str) -> Option<Options> {
    let (new_shader, cache, mediump) = match v {
        "A" => (true, true, true),
        "B" => (true, true, false),
        "C" => (true, false, true),
        "D" => (false, false, false),
        _ => return None,
    };
    Some(Options { new_shader, cache, vrs: false, mediump, cheap: false })
}

/// «Улучшенная земля» (`Settings::map_natural_ground`): the look of the field edges, shores and roads, and the
/// meadows' tone. Off by default. The shader's blocks: `NAT_EDGES` (Soft, Strong) and `NAT_TONE` (Strong only).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum NaturalGround {
    /// «Выкл»: the ground as it always was.
    #[default]
    Off,
    /// «Мягко»: the natural edges, the ramp's half-width 0.5, the bend 0.30 on land and 0.15 at a shore, and the land
    /// textures' anti-tiling block (`NAT_DETAIL`), whose phase offset is off (`NatTune::warp`).
    Soft,
    /// «Сильно»: the «Мягко» look with the shore's bend at 0.25, the meadows' tone (0.15, period 12 cells) and the fine
    /// grain (0.15, features of about 1.5 cells).
    Strong,
}

/// The natural look's tuning, the values the shader's uniforms take (see [`NatLook`]).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct NatTune {
    /// The bend's amplitude on land, in cells (`NatS`): 0.30.
    pub s: f32,
    /// The bend's amplitude at a passable/blocked border, in cells (`NatShore`): 0.15, or 0.25 in «Сильно».
    pub shore: f32,
    /// The noise's cycles per cell (`NatFreq`): 0.45.
    pub freq: f32,
    /// The ramp's half-width (`NatH`): 0.5.
    pub h: f32,
    /// The meadow tone's amplitude (`NatTone`): 0.15.
    pub tone: f32,
    /// The meadow tone's period, in cells (`NatTonePeriod`): 12.
    pub tone_period: f32,
    /// The winding path's half-width, in cells (`NatPathW`): 0.55.
    pub path_w: f32,
    /// The winding path's edge softness, in cells (`NatPathSoft`): 0.45.
    pub path_soft: f32,
    /// The anti-tiling offset's amplitude, in tiles (`NatWarp`): 0.0, off. A phase that changes from cell to cell stretches
    /// the texture: at 1.5 the grass smeared into swirls. The dev switch `RAZDOR_NAT_DETAIL_WARP` sets it back.
    pub warp: f32,
    /// The anti-tiling offset's noise, cycles per cell (`NatWarpFreq`): 0.10 (features of about 10 cells).
    pub warp_freq: f32,
    /// The fine grain's brightness amplitude (`DetAmp`): 0 in «Мягко», 0.15 in «Сильно»; 0 draws no grain.
    pub fine: f32,
    /// The fine grain's noise, cycles per cell (`DetScale`): 0.7 (features of about 1.5 cells).
    pub fine_scale: f32,
}

/// What the natural look draws now: the two blocks' flags and the tuning.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct NatLook {
    /// The natural edges (`NAT_EDGES`).
    pub edges: bool,
    /// The meadow tone (`NAT_TONE`).
    pub tone: bool,
    /// The winding paths (`NAT_PATHS`).
    pub paths: bool,
    /// The land textures' block (`NAT_DETAIL`): the fine grain (Strong) and the phase offset, off by default.
    pub detail: bool,
    /// The tuning (`NatTune`).
    pub tune: NatTune,
}

impl NaturalGround {
    /// The look of this level. Off draws nothing, and keeps the «Мягко» tuning, so a dev switch that turns the
    /// edges on alone uses the same values.
    pub fn look(self) -> NatLook {
        let soft = NatTune { s: 0.30, shore: 0.15, freq: 0.45, h: 0.5, tone: 0.15, tone_period: 12.0, path_w: 0.55, path_soft: 0.45, warp: 0.0, warp_freq: 0.10, fine: 0.0, fine_scale: 0.7 };
        match self {
            NaturalGround::Off => NatLook { edges: false, tone: false, paths: false, detail: false, tune: soft },
            NaturalGround::Soft => NatLook { edges: true, tone: false, paths: false, detail: true, tune: soft },
            NaturalGround::Strong => NatLook { edges: true, tone: true, paths: true, detail: true, tune: NatTune { shore: 0.25, fine: 0.15, ..soft } },
        }
    }
}

/// The setting level as the settings last pushed it (`display::follow_settings`, every frame): `NaturalGround`'s
/// discriminant (Off 0, Soft 1, Strong 2).
static NATURAL: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);

/// Takes the setting «Улучшенная земля» in (every frame, from `display::follow_settings`).
pub fn set_natural(level: NaturalGround) {
    NATURAL.store(level as u8, std::sync::atomic::Ordering::Relaxed);
}

/// The dev switches, read once. They win over the setting: `RAZDOR_NATURAL=off|soft|strong` sets the level, or
/// `RAZDOR_NATURAL=edges,tone,detail` sets the blocks alone; `RAZDOR_NAT_S`, `RAZDOR_NAT_S_SHORE`, `RAZDOR_NAT_FREQ`,
/// `RAZDOR_NAT_H`, `RAZDOR_NAT_TONE` and `RAZDOR_NAT_TONE_PERIOD` set the tuning (each clamped to its range), and
/// `RAZDOR_NAT_DETAIL_WARP`, `RAZDOR_NAT_DETAIL_WARP_FREQ`, `RAZDOR_NAT_DETAIL_AMP` and `RAZDOR_NAT_DETAIL_SCALE` the
/// phase offset (off by default) and the fine grain.
#[derive(Default)]
struct NatEnv {
    level: Option<NaturalGround>,
    edges: Option<bool>,
    tone: Option<bool>,
    paths: Option<bool>,
    path_w: Option<f32>,
    path_soft: Option<f32>,
    detail: Option<bool>,
    s: Option<f32>,
    shore: Option<f32>,
    freq: Option<f32>,
    h: Option<f32>,
    tone_amp: Option<f32>,
    tone_period: Option<f32>,
    warp: Option<f32>,
    warp_freq: Option<f32>,
    fine: Option<f32>,
    fine_scale: Option<f32>,
}

fn natural_env() -> &'static NatEnv {
    static ENV: OnceLock<NatEnv> = OnceLock::new();
    ENV.get_or_init(|| {
        let mut e = NatEnv::default();
        let natural = std::env::var("RAZDOR_NATURAL").unwrap_or_default().trim().to_ascii_lowercase();
        match natural.as_str() {
            "" => {}
            "off" => e.level = Some(NaturalGround::Off),
            "soft" => e.level = Some(NaturalGround::Soft),
            "strong" => e.level = Some(NaturalGround::Strong),
            list => {
                let has = |name: &str| list.split(',').any(|s| s.trim() == name);
                e.edges = Some(has("edges"));
                e.tone = Some(has("tone"));
                e.paths = Some(has("paths"));
                e.detail = Some(has("detail"));
            }
        }
        let num = |name: &str| std::env::var(name).ok().and_then(|v| v.trim().parse::<f32>().ok()).filter(|v| v.is_finite());
        e.s = num("RAZDOR_NAT_S");
        e.shore = num("RAZDOR_NAT_S_SHORE");
        e.freq = num("RAZDOR_NAT_FREQ");
        e.h = num("RAZDOR_NAT_H");
        e.tone_amp = num("RAZDOR_NAT_TONE");
        e.tone_period = num("RAZDOR_NAT_TONE_PERIOD");
        e.path_w = num("RAZDOR_NAT_PATH_W");
        e.path_soft = num("RAZDOR_NAT_PATH_SOFT");
        e.warp = num("RAZDOR_NAT_DETAIL_WARP");
        e.warp_freq = num("RAZDOR_NAT_DETAIL_WARP_FREQ");
        e.fine = num("RAZDOR_NAT_DETAIL_AMP");
        e.fine_scale = num("RAZDOR_NAT_DETAIL_SCALE");
        e
    })
}

/// The natural look in effect: the dev switches over the setting's level (see [`NatEnv`]).
pub fn natural_look() -> NatLook {
    let env = natural_env();
    let level = env.level.unwrap_or(match NATURAL.load(std::sync::atomic::Ordering::Relaxed) {
        1 => NaturalGround::Soft,
        2 => NaturalGround::Strong,
        _ => NaturalGround::Off,
    });
    let mut look = level.look();
    look.edges = env.edges.unwrap_or(look.edges);
    look.tone = env.tone.unwrap_or(look.tone);
    look.paths = env.paths.unwrap_or(look.paths);
    look.detail = env.detail.unwrap_or(look.detail);
    let t = &mut look.tune;
    if let Some(v) = env.path_w {
        t.path_w = v.clamp(0.05, 0.5);
    }
    if let Some(v) = env.path_soft {
        t.path_soft = v.clamp(0.01, 0.3);
    }
    if let Some(v) = env.s {
        t.s = v.clamp(0.0, 0.45);
    }
    if let Some(v) = env.shore {
        t.shore = v.clamp(0.0, 0.45);
    }
    if let Some(v) = env.freq {
        t.freq = v.max(0.0);
    }
    if let Some(v) = env.h {
        t.h = v.clamp(0.01, 0.5);
    }
    if let Some(v) = env.tone_amp {
        t.tone = v.clamp(0.0, 0.5);
    }
    if let Some(v) = env.tone_period {
        t.tone_period = v.max(0.5);
    }
    if let Some(v) = env.warp {
        t.warp = v.clamp(0.0, 2.0);
    }
    if let Some(v) = env.warp_freq {
        t.warp_freq = v.max(0.0);
    }
    if let Some(v) = env.fine {
        t.fine = v.clamp(0.0, 0.5);
    }
    if let Some(v) = env.fine_scale {
        t.fine_scale = v.clamp(0.05, 4.0);
    }
    look
}

/// The «Смешивание земли» setting as the settings last pushed it (`display::follow_settings`, every frame). On by default.
static GROUND_BLEND: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);

/// Takes the setting «Смешивание земли» in (every frame, from `display::follow_settings`).
pub fn set_blend(on: bool) {
    GROUND_BLEND.store(on, std::sync::atomic::Ordering::Relaxed);
}

/// Whether the ground blends its cells (the setting, `Settings::map_ground_blend`).
pub fn blend_on() -> bool {
    GROUND_BLEND.load(std::sync::atomic::Ordering::Relaxed)
}

/// Whether the cheap ground (option 5) draws: with the new shader, when the dev switch `RAZDOR_TERRAIN_CHEAP=1` is set
/// (`env_cheap`) or the setting «Смешивание земли» is off (`blend` false). The dev switch wins over the setting being on.
pub fn cheap_path(new_shader: bool, env_cheap: bool, blend: bool) -> bool {
    new_shader && (env_cheap || !blend)
}

/// The terrain options, read once. Sets the frame probe's label and logs the set.
pub fn options() -> Options {
    static OPTS: OnceLock<Options> = OnceLock::new();
    *OPTS.get_or_init(|| {
        // A/B build: the variant wins over the file switches (compile-time, see the module doc).
        let ab = option_env!("RAZDOR_TERRAIN_AB");
        let o = ab.and_then(ab_options).unwrap_or_else(|| {
            let new_shader = !switch("profile-terrain-old", "RAZDOR_TERRAIN_OLD");
            Options {
                new_shader,
                cache: new_shader && !switch("profile-terrain-nocache", "RAZDOR_TERRAIN_NOCACHE"),
                vrs: switch("profile-terrain-vrs", "RAZDOR_TERRAIN_VRS"),
                // Android: on unless `profile-terrain-highp`; the desktop: off unless `RAZDOR_TERRAIN_MEDIUMP=1`.
                cheap: new_shader && switch("profile-terrain-cheap", "RAZDOR_TERRAIN_CHEAP"),
                mediump: new_shader
                    && if cfg!(target_os = "android") { !switch("profile-terrain-highp", "") } else { switch("", "RAZDOR_TERRAIN_MEDIUMP") },
            }
        });
        let label = o.label();
        razdor::frame_probe::set_map_options(&label);
        let vrs_note = if o.vrs && !cfg!(target_os = "android") { " (VRS: Android only, no-op here)" } else { "" };
        let ab_note = match ab {
            Some(v) if ab_options(v).is_some() => format!(" (A/B build {v})"),
            Some(v) => format!(" (RAZDOR_TERRAIN_AB={v} is not A, B, C or D: ignored)"),
            None => String::new(),
        };
        razdor::diag::log(&format!("terrain options: {label}{vrs_note}{ab_note}"));
        o
    })
}

/// The cell texture's texel for a surface code (red = code / 15).
fn code_texel(code: u8) -> [u8; 4] {
    [(code & 15) * 17, 0, 0, 255]
}

/// The neighbours texture of a `w`×`h` map, as RGBA8 bytes: one texel per cell, plus a ring of one
/// cell around the map, so the shader's clamp past the border is a plain lookup. Texel (x, y)
/// holds the cell (x − 1, y − 1), clamped to the ring: red = code(c), green = code(c + (1, 0)),
/// blue = code(c + (0, 1)), alpha = code(c + (1, 1)), each code clamped to the map as
/// [`edge_cell`] does, in the cell texel's encoding ([`code_texel`]).
pub fn neighbour_texels(codes: &[u8], w: u32, h: u32) -> Vec<u8> {
    neighbour_texels_in(codes, w, h, (0, 0, w as i32 + 1, h as i32 + 1))
}

/// [`neighbour_texels`] for the texels `x0..=x1` × `y0..=y1` only (texel coordinates, the ring included), row by row.
pub fn neighbour_texels_in(codes: &[u8], w: u32, h: u32, (x0, y0, x1, y1): (i32, i32, i32, i32)) -> Vec<u8> {
    let (wi, hi) = (w as i32, h as i32);
    let code = |x: i32, y: i32| codes[(edge_cell(y, hi) * wi + edge_cell(x, wi)) as usize];
    let mut out = Vec::with_capacity(((x1 - x0 + 1).max(0) * (y1 - y0 + 1).max(0) * 4) as usize);
    for ty in y0..=y1 {
        for tx in x0..=x1 {
            let (cx, cy) = (tx - 1, ty - 1);
            for (dx, dy) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
                out.push(code_texel(code(cx + dx, cy + dy))[0]);
            }
        }
    }
    out
}

/// The cell texture's texels for the cells `x0..=x1` × `y0..=y1` only, row by row ([`code_texel`]).
fn code_texels_in(codes: &[u8], w: u32, (x0, y0, x1, y1): (i32, i32, i32, i32)) -> Vec<u8> {
    let mut out = Vec::with_capacity(((x1 - x0 + 1).max(0) * (y1 - y0 + 1).max(0) * 4) as usize);
    for y in y0..=y1 {
        for x in x0..=x1 {
            out.extend_from_slice(&code_texel(codes[(y as u32 * w + x as u32) as usize]));
        }
    }
    out
}

/// An inclusive rectangle of texels or cells: `x0, y0, x1, y1`.
type Rect4 = (i32, i32, i32, i32);

/// The textures a change of `changed` cells (on a `w`×`h` map) touches, as inclusive rectangles: the cell texture's
/// cells (the changed ones and one cell around) and the neighbours texture's texels (a change of cell `c` is read by
/// the texels around it, see [`neighbour_texels`], so two around). `None` when no cell is on the map.
pub fn patch_rects(changed: &[(u32, u32)], w: u32, h: u32) -> Option<(Rect4, Rect4)> {
    let (wi, hi) = (w as i32, h as i32);
    let inside = changed.iter().filter(|&&(x, y)| x < w && y < h).map(|&(x, y)| (x as i32, y as i32));
    let (x0, y0, x1, y1) = inside.fold((i32::MAX, i32::MAX, i32::MIN, i32::MIN), |(a, b, c, d), (x, y)| (a.min(x), b.min(y), c.max(x), d.max(y)));
    if x0 > x1 {
        return None;
    }
    let cells = ((x0 - 1).max(0), (y0 - 1).max(0), (x1 + 1).min(wi - 1), (y1 + 1).min(hi - 1));
    let texels = ((x0 - 1).max(0), (y0 - 1).max(0), (x1 + 2).min(wi + 1), (y1 + 2).min(hi + 1));
    Some((cells, texels))
}

/// Uploads the RGBA8 bytes of the inclusive rectangle `(x0, y0, x1, y1)` into `tex` (`patch_codes`).
fn upload_rect(tex: &Texture2D, bytes: Vec<u8>, (x0, y0, x1, y1): (i32, i32, i32, i32)) {
    let (w, h) = (x1 - x0 + 1, y1 - y0 + 1);
    let image = macroquad::texture::Image { bytes, width: w as u16, height: h as u16 };
    tex.update_part(&image, x0, y0, w, h);
}

/// The textures one map's draws bind (clones share the texture).
#[derive(Clone)]
struct MapTextures {
    cells: Texture2D,
    neighbours: Texture2D,
    /// The live water's per-cell texture (`flow_texels`): flow, drift speed and the water mask.
    flow: Texture2D,
    /// The live water's shore (`bank_texels`): the distance from the bank, and the wide water.
    bank: Texture2D,
    /// The winding paths' distance (`paths_texels`); a single zero texel when the map has no bake (`paths_baked` false).
    paths: Texture2D,
    paths_baked: bool,
    /// Razdor's weather masks (`weather::mask_texels`): snow, swamp rain, heat and ash; the lowland rain.
    weather: Texture2D,
    lowland: Texture2D,
    /// The masks' boxes per effect (`weather::mask_boxes`), made with the textures.
    weather_boxes: super::weather::Boxes,
    /// The map's weather seed (`weather::map_seed`).
    weather_seed: u64,
}

/// The weather's masks of a map, from the cache (see [`TerrainLayer::weather_masks`]).
pub struct WeatherMasks {
    /// One texel per cell: red snow, green swamp rain, blue heat, alpha ash (nearest, clamped).
    pub biome: Texture2D,
    /// One texel per cell: red lowland rain (nearest, clamped).
    pub lowland: Texture2D,
    /// The cells each effect's mask can drive (`weather::mask_boxes`).
    pub boxes: super::weather::Boxes,
    pub seed: u64,
}

/// A map's surface codes, their flow, their textures and their size, kept while they stay the same.
struct CellTextures {
    /// The codes and the flow the textures were made from, compared on each call (`gen` is `None`).
    codes: Vec<u8>,
    flow: Vec<(f32, f32)>,
    /// The map's surface generation the textures were made for (`TileMap::surface_generation`), when the caller
    /// keys them by it: no compare of the codes and the flow (the flow's length tells whether it is in use).
    gen: Option<u64>,
    flow_len: usize,
    size: (u32, u32),
    /// Whether the holiday look was on when the masks were made (its snow weights differ).
    holiday: bool,
    tex: MapTextures,
}

/// One cell's flow component as a `Flow` texel byte: 128 + 127 · v (so zero is exactly 128).
fn flow_byte(v: f32) -> u8 {
    (128.0 + 127.0 * v.clamp(-1.0, 1.0)).round() as u8
}

/// The live water's per-cell texture as RGBA8 bytes, one texel per cell (row by row), baked once per map
/// (`TerrainLayer::cells`): red and green are the rivers' flow as [`flow_byte`] (still water and land are
/// 128, zero); blue is the river's drift speed (`water::river_speed`, 0 to 255); alpha is the water mask
/// (255 on the water cells, `map::is_water`, 0 on land), linear so the shore is a soft edge. The flow and
/// speed are zero where `flow` is empty (no field: still water everywhere).
pub fn flow_texels(codes: &[u8], flow: &[(f32, f32)], speed: &[f32]) -> Vec<u8> {
    codes
        .iter()
        .enumerate()
        .flat_map(|(i, &c)| {
            let (x, y) = flow.get(i).copied().unwrap_or((0.0, 0.0));
            let s = speed.get(i).copied().unwrap_or(0.0);
            let wet = Surface::from_code(c).is_some_and(is_water);
            [flow_byte(x), flow_byte(y), (s.clamp(0.0, 1.0) * 255.0).round() as u8, if wet { 255 } else { 0 }]
        })
        .collect()
}

/// The live water's shore as RGBA8 bytes, one texel per cell (row by row), baked once per map: red is the cell's
/// distance from the bank in steps (`water::bank_distance`, up to 8: 255 is 8 or more), green 255 on the wide water
/// (`water::wide_water`, a lake or the sea) and 0 elsewhere; linear, so the waves run soft. Blue is `safe` (255 where
/// no cell of the 3×3 block is blocked, `road_bake::safe_cells`): the winding paths narrow only there.
pub fn bank_texels(bank: &[u32], wide: &[bool], safe: &[u8]) -> Vec<u8> {
    bank.iter()
        .zip(wide)
        .zip(safe)
        .flat_map(|((&d, &w), &sf)| [((d.min(8) as f32) / 8.0 * 255.0).round() as u8, if w { 255 } else { 0 }, sf, 255])
        .collect()
}

/// The winding paths' distance as RGBA8 bytes (`road_bake::bake_for_map`): red the distance, one texel per texel of the
/// bake (row by row), linear. Managed RGBA, as the other per-map textures (the single-channel formats are not managed).
pub fn paths_texels(dist: &[u8]) -> Vec<u8> {
    // Written in place: the alpha is 255 from the start, and the colour is the distance (2.56 million texels here).
    let mut out = vec![255u8; 4 * dist.len()];
    for (px, &d) in out.chunks_exact_mut(4).zip(dist) {
        px[..3].fill(d);
    }
    out
}

/// Whether cell `i` (row by row) lies on the map's outer ring.
fn is_map_edge(i: usize, w: u32, h: u32) -> bool {
    let (x, y) = (i as u32 % w, i as u32 / w);
    x == 0 || y == 0 || x + 1 == w || y + 1 == h
}

/// How a terrain draw is made.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    /// The whole terrain in one pass: ground, water and the border's fog.
    Full,
    /// The ground only (water and the fog left out), drawn into the cache.
    Ground,
    /// The cache's ground, copied over the quad.
    Cached,
    /// Water and the border's fog over the cached ground: the pixels with neither are discarded.
    Overlay,
    /// The water's picture: the water drawn into its target at the picture's size (`water_picture_prepare`).
    Picture,
}

/// The ground cache: two screen-sized targets (a scroll copies the cached ground from one to the other), which of them
/// holds the ground (`cur`), the key of the view it was drawn for (without the camera's origin), the whole-pixel origin
/// (physical pixels) it was drawn at, and the key and origin of the last frame. A camera that moved and cannot scroll
/// the cache draws the ground without it (`GroundStep::Moving`).
#[derive(Default)]
struct GroundCache {
    targets: [Option<RenderTarget>; 2],
    cur: usize,
    /// The composite's shift (physical pixels, screen-down): the camera's origin less the whole-pixel origin the cache holds.
    shift: Vec2,
    key: Option<u64>,
    at: (i32, i32),
    last: Option<(u64, Option<(i32, i32)>)>,
    /// The water frame the cache's overlay was drawn for (`None`: no overlay in the cache).
    wkey: Option<usize>,
    /// Whether the cached ground was drawn with the cheap ground (`cheap_path`): a change of «Смешивание земли» redraws it.
    cheap: bool,
    /// The natural look (`natural_look`: the blocks and the tuning) the cached ground was drawn with: a change redraws it.
    nat: NatLook,
    /// The holiday look (on, cheap) the cached ground was drawn with: a change redraws it.
    holiday: (bool, bool),
}

/// The ground cache's steps taken so far, by kind (`Moving`, `Fill`, `Scroll`): the performance test's pan cells read
/// their measure's counts (`bench::Motion`). Counting costs one relaxed add a frame; nothing draws from it.
static GROUND_MOVING: AtomicU64 = AtomicU64::new(0);
static GROUND_FILLS: AtomicU64 = AtomicU64::new(0);
static GROUND_SCROLLS: AtomicU64 = AtomicU64::new(0);

/// The counts of the ground cache's steps so far: (moving, fills, scrolls).
pub fn ground_steps() -> (u64, u64, u64) {
    (GROUND_MOVING.load(Ordering::Relaxed), GROUND_FILLS.load(Ordering::Relaxed), GROUND_SCROLLS.load(Ordering::Relaxed))
}

/// What the ground draw does this frame (`TerrainLayer::ground_target`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GroundStep {
    /// The camera moved since the last frame and the cache cannot follow it: the ground is drawn once, straight to the
    /// screen (`Mode::Full`), and the cache is left alone. Three passes of a moving frame (fill, copy, overlay) become one.
    Moving,
    /// The camera stopped: the cache is filled with the ground for this camera (the first still frame).
    Fill,
    /// The cache holds the ground for this camera, and the water's frame changed: the overlay (the water) is drawn again
    /// into the cache over the ground (the dry pixels keep it), then copied. Ten times a second, not every frame.
    Refresh,
    /// The cache holds the ground for this camera: it is copied.
    Copy,
    /// The camera moved by whole pixels: the cache is copied to the new target shifted by `shift` (physical pixels, from
    /// `GroundFrame::prev`), and only the `strips` it leaves uncovered (x, y, w, h in physical pixels) are drawn.
    /// `refresh`: the water's frame changed too, so the overlay is drawn over the whole screen after the strips.
    Scroll { shift: (i32, i32), strips: [Option<[i32; 4]>; 4], refresh: bool },
}

/// The frame's ground cache from `TerrainLayer::ground_target`: the target to draw into, the target to copy from
/// (`Scroll` only) and what the frame does.
pub struct GroundFrame {
    pub target: RenderTarget,
    pub prev: Option<RenderTarget>,
    pub step: GroundStep,
}

/// The strips a `w`×`h` screen (physical pixels) leaves uncovered when its content moves by `shift`: the copy of the
/// old screen lands at `shift`, and the left, right, top and bottom parts outside it are returned as `[x, y, w, h]`,
/// None where empty. A shift no smaller than the screen copies nothing.
pub fn exposed_strips((sx, sy): (i32, i32), (w, h): (i32, i32)) -> [Option<[i32; 4]>; 4] {
    let (cx0, cx1) = (sx.clamp(0, w), (w + sx).clamp(0, w));
    let (cy0, cy1) = (sy.clamp(0, h), (h + sy).clamp(0, h));
    let rect = |x: i32, y: i32, rw: i32, rh: i32| (rw > 0 && rh > 0).then_some([x, y, rw, rh]);
    [rect(0, 0, cx0, h), rect(cx1, 0, w - cx1, h), rect(cx0, 0, cx1 - cx0, cy0), rect(cx0, cy1, cx1 - cx0, h - cy1)]
}

/// «Живая вода» as a picture (`water_picture_prepare`): two drawings of the water, the newer being `cur`, with
/// their water times and the age of the newer one in frames, and the key of the view they were drawn for.
#[derive(Default)]
struct WaterPictures {
    targets: [Option<RenderTarget>; 2],
    cur: usize,
    size: (u32, u32),
    key: u64,
    valid: bool,
    has_prev: bool,
    age: u32,
    t_prev: f64,
    t_cur: f64,
    /// The water time of this frame, and whether this frame uses the pictures (else the water is drawn at once).
    t_now: f64,
    active: bool,
    /// The share of the screen the picture is drawn at.
    scale: f32,
}

/// The water picture's composite: the two drawings blended by `Mix` (0 the older, 1 the newer), read at each
/// pixel's window position as the ground's composite is. The water's alpha is 1 where it is drawn, else 0.
const WATER_COMPOSITE_FRAGMENT: &str = r#"#version 100
precision highp float;
varying highp vec2 uv;
uniform sampler2D Prev;
uniform sampler2D Cur;
uniform vec2 ScreenSize;
uniform float Mix;
uniform vec2 Shift;
void main() {
    vec2 at = (gl_FragCoord.xy + Shift) / ScreenSize;
    gl_FragColor = mix(texture2D(Prev, at), texture2D(Cur, at), Mix);
}
"#;

/// The blending shader, the terrain atlas and the current map's surface codes.
pub struct TerrainLayer {
    /// The old shader, when option 1 is off.
    old: Option<Material>,
    /// The neighbours shader's variants (`Variant::key`, the material or None when it does not compile, and the real
    /// frame it was last used in), made on their first draw. See `material` and `variants_to_evict`.
    variants: RefCell<Vec<(u16, Option<Material>, u64)>>,
    /// The cache's copy, when option 2 is on.
    composite: Option<Material>,
    /// The options in effect for this layer (a shader that fails to compile turns its options off).
    opts: Options,
    atlas: Texture2D,
    tile: Vec2,
    slot: Vec2,
    /// The water frames ([`WATER_FRAMES`] or none, then water is still).
    water: Vec<Texture2D>,
    /// The live water's noise (`water::noise_texels`), read by the neighbours shader's `wnoise`.
    noise: Texture2D,
    /// The holiday look's snow share by code (`snow_amount`): a 16×1 texture, red the share.
    snow: Texture2D,
    /// Surface codes and size of the map in `cells`, to rebuild it when the map changes.
    cells: RefCell<Option<CellTextures>>,
    ground: RefCell<GroundCache>,
    /// The live water as a picture (`water_picture_prepare`), and its composite (the neighbours shader's option only).
    pictures: RefCell<WaterPictures>,
    water_composite: Option<Material>,
}

/// Packs the terrain textures (by surface code) into a 4×4 atlas of padded slots. Every
/// texture is repeated into a slot of the first one's size; a missing texture is `fill[code]`.
pub fn pack_terrain_atlas(textures: &[Option<Image>; 16], fill: &[[u8; 4]; 16]) -> Option<(Image, (u32, u32))> {
    let first = textures.iter().flatten().next()?;
    let (tw, th) = (first.width, first.height);
    let (sw, sh) = (tw + 2 * PAD, th + 2 * PAD);
    let (aw, ah) = (sw * 4, sh * 4);
    let mut rgba = vec![0u8; (aw * ah * 4) as usize];
    for (code, tex) in textures.iter().enumerate() {
        let (ox, oy) = ((code as u32 % 4) * sw, (code as u32 / 4) * sh);
        for y in 0..sh {
            for x in 0..sw {
                // Slot pixel (x, y) shows texture pixel (x − PAD, y − PAD), wrapped.
                let px = match tex {
                    Some(t) if t.width > 0 && t.height > 0 => {
                        let u = (x + tw - PAD) % tw % t.width;
                        let v = (y + th - PAD) % th % t.height;
                        let [r, g, b, _] = t.pixel(u, v);
                        [r, g, b, 255]
                    }
                    _ => fill[code],
                };
                let i = (((oy + y) * aw + ox + x) * 4) as usize;
                rgba[i..i + 4].copy_from_slice(&px);
            }
        }
    }
    Some((Image { width: aw, height: ah, rgba }, (tw, th)))
}

/// A water frame's texture: linear and repeating, as the frame tiles every 3 cells.
fn water_texture(img: &Image) -> Texture2D {
    let tex = Texture2D::from_rgba8(img.width as u16, img.height as u16, &img.rgba);
    tex.set_filter(FilterMode::Linear);
    // SAFETY: called on the main thread while macroquad runs, as every texture upload.
    let gl = unsafe { get_internal_gl() };
    gl.quad_context.texture_set_wrap(tex.raw_miniquad_id(), TextureWrap::Repeat, TextureWrap::Repeat);
    tex
}

/// The water's noise texture (`water::noise_texels`): wrapped and linear, so the shader's lookup is a
/// smooth value noise with the lattice's period.
fn noise_texture() -> Texture2D {
    let n = water::NOISE_SIZE as u16;
    let tex = Texture2D::from_rgba8(n, n, &water::noise_texels().iter().flat_map(|&v| [v, v, v, 255]).collect::<Vec<u8>>());
    tex.set_filter(FilterMode::Linear);
    // SAFETY: called on the main thread while macroquad runs, as every texture upload.
    let gl = unsafe { get_internal_gl() };
    gl.quad_context.texture_set_wrap(tex.raw_miniquad_id(), TextureWrap::Repeat, TextureWrap::Repeat);
    tex
}

/// The holiday look's snow table as a texture (`snow_amount` by code, nearest: one texel per code).
fn snow_texture() -> Texture2D {
    let bytes: Vec<u8> = (0..16u8).flat_map(|c| {
        let v = (snow_amount(c) * 255.0).round() as u8;
        [v, v, v, 255]
    }).collect();
    let tex = Texture2D::from_rgba8(16, 1, &bytes);
    tex.set_filter(FilterMode::Nearest);
    tex
}

/// A material of `fragment` with the uniforms and textures it declares.
fn make_material(fragment: &str, uniforms: &[(&str, UniformType)], textures: &[&str]) -> Result<Material, String> {
    let params = MaterialParams {
        uniforms: uniforms.iter().map(|(n, t)| UniformDesc::new(n, *t)).collect(),
        textures: textures.iter().map(|t| t.to_string()).collect(),
        ..Default::default()
    };
    load_material(ShaderSource::Glsl { vertex: VERTEX, fragment }, params).map_err(|e| e.to_string())
}

/// The water picture composite's colour factors (source, destination): premultiplied alpha. The picture is cleared to
/// (0, 0, 0, 0) and its water pixels are opaque, so its colours are premultiplied; where the linear filter of a
/// smaller picture (water quality «Низкое») mixes a water texel with a cleared one, the plain alpha blend
/// (`SourceAlpha`, `OneMinusSourceAlpha`) counted the cleared black twice and darkened the water's edge: thin dark lines
/// along the cells round the water (a player's report, 2026-11-21, Windows 1.5.4).
const WATER_COMPOSITE_FACTORS: (BlendFactor, BlendFactor) = (BlendFactor::One, BlendFactor::OneMinusValue(BlendValue::SourceAlpha));

/// A material of `fragment` drawn over what is under it with premultiplied alpha ([`WATER_COMPOSITE_FACTORS`]). The
/// default pipeline blends nothing, so the water picture's composite (its transparent pixels show the ground) needs this.
fn make_blended_material(fragment: &str, uniforms: &[(&str, UniformType)], textures: &[&str]) -> Result<Material, String> {
    let pipeline_params = PipelineParams {
        color_blend: Some(BlendState::new(Equation::Add, WATER_COMPOSITE_FACTORS.0, WATER_COMPOSITE_FACTORS.1)),
        alpha_blend: Some(BlendState::new(Equation::Add, BlendFactor::One, BlendFactor::OneMinusValue(BlendValue::SourceAlpha))),
        ..Default::default()
    };
    let params = MaterialParams {
        uniforms: uniforms.iter().map(|(n, t)| UniformDesc::new(n, *t)).collect(),
        textures: textures.iter().map(|t| t.to_string()).collect(),
        pipeline_params,
    };
    load_material(ShaderSource::Glsl { vertex: VERTEX, fragment }, params).map_err(|e| e.to_string())
}

/// The textures the neighbours shader declares (every variant declares the same list).
const NEW_TEXTURES: [&str; 8] = ["Neighbours", "Atlas", "Water", "Flow", "Noise", "Bank", "Paths", "SnowByCode"];

/// One variant of the neighbours shader (`neighbours.glsl`): the blocks a material holds. A draw picks the variant
/// that holds only the blocks it uses, so the ground pass carries no water code and no fog, and the unlit and the
/// lit frames share one text. `mediump` is option 4's colour precision. Live water implies the water stage, and the
/// overlay implies it too (both are drawn in the water's draws only).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Variant {
    /// Option 4: the colour and blend-weight maths in mediump.
    mediump: bool,
    /// «Живая вода» (the flow, the ripple, the foam, the shore's waves and the glints).
    live: bool,
    /// The water stage: the water frame's multiply and the water's pixels (the full pass and the overlay).
    water: bool,
    /// The cache's overlay: the pixels with no water and no fog are discarded.
    overlay: bool,
    /// The border's fog («Продолжать карту за краем»).
    mist: bool,
    /// Option 5 (`RAZDOR_TERRAIN_CHEAP`): the nearest cell's code, no blend between the four.
    cheap: bool,
    /// The natural edges (`NAT_EDGES`, «Улучшенная земля»): the blend fractions bent by a slow noise curve.
    edges: bool,
    /// The meadow tone (`NAT_TONE`, «Сильно»): a low-frequency tint on the land.
    tone: bool,
    /// The winding paths (`NAT_PATHS`, «Сильно»): the roads narrow to paths in the mixed quads.
    paths: bool,
    /// The land textures' block (`NAT_DETAIL`, «Улучшенная земля»): the phase offset (off by default) and the fine grain.
    detail: bool,
}

impl Variant {
    /// The variant's index in the layer's list: one bit per flag.
    fn key(self) -> u16 {
        u16::from(self.mediump)
            | u16::from(self.live) << 1
            | u16::from(self.water) << 2
            | u16::from(self.overlay) << 3
            | u16::from(self.mist) << 4
            | u16::from(self.cheap) << 5
            | u16::from(self.edges) << 6
            | u16::from(self.tone) << 7
            | u16::from(self.paths) << 8
            | u16::from(self.detail) << 9
    }
}

/// The text of variant `v`: `neighbours.glsl` with the `#define`s after its version line, and the colour precision
/// and the sharp sampling filled in.
fn variant_text(v: Variant) -> String {
    let defines = format!(
        "#define LIVE_WATER {}\n#define WATER_CODE {}\n#define OVERLAY_PASS {}\n#define EDGE_MIST {}\n#define CHEAP_GROUND {}\n#define NAT_EDGES {}\n#define NAT_TONE {}\n#define NAT_PATHS {}\n#define NAT_DETAIL {}\n",
        u8::from(v.live),
        u8::from(v.water),
        u8::from(v.overlay),
        u8::from(v.mist),
        u8::from(v.cheap),
        u8::from(v.edges),
        u8::from(v.tone),
        u8::from(v.paths),
        u8::from(v.detail)
    );
    let precision = if v.mediump { "mediump" } else { "highp" };
    NEW_FRAGMENT
        .replacen("#version 100\n", &format!("#version 100\n{defines}"), 1)
        .replace("@CP@", precision)
        .replace("@SHARP_UV@", sharp::SHARP_UV_GLSL)
        .replace("// @HOLIDAY@", HOLIDAY_GLSL)
}

/// The neighbours shader's material for variant `v`.
fn make_variant(v: Variant) -> Result<Material, String> {
    make_material(&variant_text(v), &UNIFORMS, &NEW_TEXTURES)
}

impl TerrainLayer {
    /// A layer over the given textures, or `None` without any texture or if no shader compiles
    /// (callers then draw square cells). `water` are the animated water frames, uploaded once;
    /// without all [`WATER_FRAMES`] of them water stays still.
    pub fn new(textures: &[Option<Image>; 16], fill: &[[u8; 4]; 16], water: &[Image]) -> Option<TerrainLayer> {
        let (image, (tw, th)) = pack_terrain_atlas(textures, fill)?;
        let mut opts = options();
        let (mut old, mut composite) = (None, None);
        let mut variants: Vec<(u16, Option<Material>, u64)> = Vec::new();
        let now = super::clock::draw_frame();
        if opts.new_shader {
            // The full variant (every block) is made at start: it proves the shader compiles (else the old one is used).
            // Its mediump twin proves option 4's text; the other variants are made on their first draw (`material`).
            let full = Variant { mediump: false, live: true, water: true, overlay: true, mist: true, cheap: false, edges: false, tone: false, paths: true, detail: true };
            match make_variant(full) {
                Ok(m) => variants.push((full.key(), Some(m), now)),
                Err(e) => razdor::diag!("terrain shader: {e}"),
            }
            if variants.is_empty() {
                razdor::diag!("terrain: the neighbours shader does not compile; the old shader is used");
                opts = Options { new_shader: false, cache: false, mediump: false, ..opts };
            }
            if opts.mediump {
                let twin = Variant { mediump: true, ..full };
                match make_variant(twin) {
                    Ok(m) => variants.push((twin.key(), Some(m), now)),
                    Err(e) => {
                        razdor::diag!("terrain shader (mediump): {e}");
                        opts.mediump = false;
                    }
                }
            }
        }
        if !opts.new_shader {
            old = Some(make_material(&FRAGMENT.replace("// @SHARP_UV@", sharp::SHARP_UV_GLSL).replace("// @HOLIDAY@", HOLIDAY_GLSL), &UNIFORMS, &["Cells", "Atlas", "Water", "SnowByCode"]).map_err(|e| razdor::diag!("terrain shader: {e}")).ok()?);
        }
        if opts.cache {
            composite = make_material(COMPOSITE_FRAGMENT, &[("ScreenSize", UniformType::Float2), ("Shift", UniformType::Float2)], &["Ground"]).map_err(|e| razdor::diag!("terrain cache copy: {e}")).ok();
            opts.cache = composite.is_some();
        }
        let water_composite = if opts.new_shader {
            make_blended_material(WATER_COMPOSITE_FRAGMENT, &[("ScreenSize", UniformType::Float2), ("Mix", UniformType::Float1), ("Shift", UniformType::Float2)], &["Prev", "Cur"])
                .map_err(|e| razdor::diag!("terrain water picture: {e}"))
                .ok()
        } else {
            None
        };
        let atlas = Texture2D::from_rgba8(image.width as u16, image.height as u16, &image.rgba);
        razdor::mem_probe::set_texture("map atlas", razdor::mem_probe::texture_bytes(image.width, image.height, 4));
        atlas.set_filter(FilterMode::Linear);
        let water = if water.len() == WATER_FRAMES && water.iter().all(|f| f.width > 0 && f.height > 0) {
            water.iter().map(water_texture).collect()
        } else {
            Vec::new()
        };
        Some(TerrainLayer {
            old,
            variants: RefCell::new(variants),
            composite,
            opts,
            atlas,
            tile: vec2(tw as f32, th as f32),
            slot: vec2((tw + 2 * PAD) as f32, (th + 2 * PAD) as f32),
            water,
            noise: noise_texture(),
            snow: snow_texture(),
            cells: RefCell::new(None),
            ground: RefCell::new(GroundCache::default()),
            pictures: RefCell::new(WaterPictures::default()),
            water_composite,
        })
    }

    /// Whether the ground cache is in use for this layer (option 2).
    pub fn cache_on(&self) -> bool {
        self.opts.cache
    }

    /// The textures of a `w`×`h` map (the codes, the neighbours, the water mask and the flow),
    /// rebuilt only when the codes or the flow change.
    /// `gen`: the surface generation of `codes` when the caller has one (the map's, which never changes after its
    /// build: the textures are then reused without comparing the codes and the flow, which is O(cells) per call);
    /// `None` compares them (the editor, which edits its codes in place). The flow is a function of the map (its
    /// surface and hills), so the same generation means the same flow.
    fn cells(&self, codes: &[u8], w: u32, h: u32, flow: &[(f32, f32)], gen: Option<u64>) -> MapTextures {
        let mut cache = self.cells.borrow_mut();
        let holiday = super::holiday::on();
        if let Some(c) = cache.as_ref() {
            let same = c.holiday == holiday
                && match gen {
                    Some(g) => c.gen == Some(g) && c.size == (w, h) && c.flow_len == flow.len(),
                    None => c.gen.is_none() && c.size == (w, h) && c.codes == codes && c.flow.as_slice() == flow,
                };
            if same {
                return c.tex.clone();
            }
        }
        let rgba: Vec<u8> = codes.iter().flat_map(|&c| code_texel(c)).collect();
        let cells = Texture2D::from_rgba8(w as u16, h as u16, &rgba);
        cells.set_filter(FilterMode::Nearest);
        let neighbours = Texture2D::from_rgba8((w + 2) as u16, (h + 2) as u16, &neighbour_texels(codes, w, h));
        neighbours.set_filter(FilterMode::Nearest);
        // The live water's per-cell texture: the flow (zero without the field: still water), the river's
        // drift speed and the water mask, baked once per map (the shader reads one texel per cell).
        let field = if flow.len() == codes.len() { flow } else { &[] };
        let bank = super::water::bank_distance(codes, (w, h));
        let wide = super::water::wide_water(&bank, (w, h));
        let speed = if field.is_empty() { Vec::new() } else { super::water::river_speed_from(&bank, &wide, field) };
        let flow_tex = Texture2D::from_rgba8(w as u16, h as u16, &flow_texels(codes, field, &speed));
        flow_tex.set_filter(FilterMode::Linear);
        // The map's edge is not a shore: the water on the border is not wide here, so no wave runs along it (the
        // off-map land makes its bank distance, which the speed uses, but a wave there would be a seam).
        let wide_shore: Vec<bool> = wide.iter().enumerate().map(|(i, &wd)| wd && !is_map_edge(i, w, h)).collect();
        let safe = road_bake::safe_cells(codes, w, h);
        let bank_tex = Texture2D::from_rgba8(w as u16, h as u16, &bank_texels(&bank, &wide_shore, &safe));
        bank_tex.set_filter(FilterMode::Linear);
        // The winding paths: the road's baked distance field, one texel per texel of the bake (`bake_for_map`).
        let baked = road_bake::bake_for_map(codes, w, h);
        let (paths_tex, paths_bytes) = match &baked {
            Some(b) => {
                let (tw, th) = ((b.cells_w * b.texels_per_cell) as u16, (b.cells_h * b.texels_per_cell) as u16);
                let t = Texture2D::from_rgba8(tw, th, &paths_texels(&b.dist));
                t.set_filter(FilterMode::Linear);
                (t, razdor::mem_probe::texture_bytes(u32::from(tw), u32::from(th), 4))
            }
            None => {
                let t = Texture2D::from_rgba8(1, 1, &[0, 0, 0, 255]);
                (t, 0)
            }
        };
        let (biome_bytes, lowland_bytes) = super::weather::mask_texels(codes, holiday);
        // Linear: the old shader's `mask4` reads at texel centres, where linear and nearest give the same texel, so it is
        // unchanged; the snow quads take one linear tap.
        let weather = Texture2D::from_rgba8(w as u16, h as u16, &biome_bytes);
        weather.set_filter(FilterMode::Linear);
        let lowland = Texture2D::from_rgba8(w as u16, h as u16, &lowland_bytes);
        lowland.set_filter(FilterMode::Linear);
        let weather_boxes = super::weather::mask_boxes(&biome_bytes, &lowland_bytes, w as usize);
        razdor::mem_probe::set_texture("terrain layers", 5 * razdor::mem_probe::texture_bytes(w, h, 4) + razdor::mem_probe::texture_bytes(w + 2, h + 2, 4) + paths_bytes);
        let weather_seed = super::weather::map_seed(w, h, codes);
        let tex = MapTextures { cells, neighbours, flow: flow_tex, bank: bank_tex, paths: paths_tex, paths_baked: baked.is_some(), weather, lowland, weather_boxes, weather_seed };
        // The keyed entries hold no copy of the codes and the flow (nothing to compare then).
        let (kept_codes, kept_flow) = if gen.is_some() { (Vec::new(), Vec::new()) } else { (codes.to_vec(), flow.to_vec()) };
        *cache = Some(CellTextures { codes: kept_codes, flow: kept_flow, gen, flow_len: flow.len(), size: (w, h), holiday, tex: tex.clone() });
        tex
    }

    /// Patches the cached cell textures of a map kept by its codes (the Studio's paint stroke; `gen` None) for the
    /// `changed` cells: their codes in the cache, and the cell and neighbour textures around them (`patch_rects`),
    /// uploaded in place. The road bake, the water, the weather and the paths keep what the last full build made
    /// until [`TerrainLayer::invalidate_cells`]. Returns false, and changes nothing, when no such cache of this size
    /// is there (the next draw then makes the textures in full). Cells not in `changed` must equal the cache's codes.
    pub fn patch_codes(&self, codes: &[u8], (w, h): (u32, u32), changed: &[(u32, u32)]) -> bool {
        let mut cache = self.cells.borrow_mut();
        let Some(c) = cache.as_mut() else { return false };
        if c.gen.is_some() || c.size != (w, h) || c.codes.len() != codes.len() || codes.len() != (w * h) as usize {
            return false;
        }
        let Some((cells, texels)) = patch_rects(changed, w, h) else { return true };
        for &(x, y) in changed.iter().filter(|&&(x, y)| x < w && y < h) {
            let i = (y * w + x) as usize;
            c.codes[i] = codes[i];
        }
        upload_rect(&c.tex.cells, code_texels_in(codes, w, cells), cells);
        upload_rect(&c.tex.neighbours, neighbour_texels_in(codes, w, h, texels), texels);
        true
    }

    /// The cells whose codes differ from the cached ones (`patch_codes`' input for a change made outside a stroke, such
    /// as a fill, a cut, an undo or a paste). `None` when there is no cache of this size, or the cache is keyed by a
    /// generation (the next draw then makes the textures in full).
    pub fn changed_cells(&self, codes: &[u8], (w, h): (u32, u32)) -> Option<Vec<(u32, u32)>> {
        let cache = self.cells.borrow();
        let c = cache.as_ref()?;
        if c.gen.is_some() || c.size != (w, h) || c.codes.len() != codes.len() || codes.len() != (w * h) as usize {
            return None;
        }
        Some(diff_cells(&c.codes, codes, w))
    }

    /// Drops the cached textures of the map's codes: the next draw makes them in full (the Studio's stroke end).
    pub fn invalidate_cells(&self) {
        *self.cells.borrow_mut() = None;
    }

    /// The weather's masks of a `w`×`h` map (kept with the cells: rebuilt only when the codes or the
    /// flow change). `flow` as in [`TerrainLayer::draw`].
    pub fn weather_masks(&self, codes: &[u8], (w, h): (u32, u32), flow: &[(f32, f32)], gen: Option<u64>) -> WeatherMasks {
        let maps = self.cells(codes, w, h, flow, gen);
        WeatherMasks { biome: maps.weather, lowland: maps.lowland, boxes: maps.weather_boxes, seed: maps.weather_seed }
    }

    /// The cache's targets for `key` (option 2): the screen's size in physical pixels, made or resized as needed.
    /// Returns the frame's target and what it does (`GroundStep`). `origin`: the camera's whole-pixel origin (physical
    /// pixels) when the camera is a flat one (it moves in whole pixels, so the cache can follow it); `None` otherwise,
    /// and then any change of the camera is a change of the key. While the key changes the ground is drawn live, and
    /// the cache is filled once the key holds for a frame; a whole-pixel move of the camera scrolls the cache.
    /// `water`: the water frame when the overlay may be kept in the cache (the water still, the border's fog off), else
    /// `None`. `None` when the screen has no usable size (then the terrain is drawn live).
    pub fn ground_target(&self, key: u64, origin: Option<(i32, i32)>, water: Option<usize>) -> Option<GroundFrame> {
        let (w, h) = macroquad::miniquad::window::screen_size();
        if !(w >= 1.0 && h >= 1.0 && w <= 8192.0 && h <= 8192.0) {
            return None;
        }
        let (pw, ph) = (w as u32, h as u32);
        let mut g = self.ground.borrow_mut();
        let sized = g.targets[0].as_ref().is_some_and(|t| t.texture.width() as u32 == pw && t.texture.height() as u32 == ph);
        if !sized {
            g.targets = [0, 1].map(|_| {
                let rt = render_target(pw, ph);
                // Linear: the composite reads the cache at a sub-pixel shift (`set_cache_shift`).
                rt.texture.set_filter(FilterMode::Linear);
                Some(rt)
            });
            razdor::mem_probe::set_texture("ground cache", 2 * razdor::mem_probe::texture_bytes(pw, ph, 4));
            g.cur = 0;
            g.key = None;
            g.wkey = None;
        }
        // «Смешивание земли» changed: the cached ground (and the water pictures) hold the other look, so they are drawn again.
        let cheap = cheap_path(self.opts.new_shader, self.opts.cheap, blend_on());
        let nat = natural_look();
        let holiday = (super::holiday::on(), super::holiday::cheap());
        if g.cheap != cheap || g.nat != nat || g.holiday != holiday {
            g.cheap = cheap;
            g.nat = nat;
            g.holiday = holiday;
            g.key = None;
            g.wkey = None;
            *self.pictures.borrow_mut() = WaterPictures::default();
        }
        let moved = g.last != Some((key, origin));
        g.last = Some((key, origin));
        let (cur, targets, here) = (g.cur, g.targets.clone(), g.key == Some(key));
        let at = origin.unwrap_or((0, 0));
        let frame = if here && at == g.at {
            // The view the cache holds: copied, the overlay redrawn when the water's frame changed.
            let step = if water.is_some() && g.wkey != water {
                g.wkey = water;
                GroundStep::Refresh
            } else {
                if water.is_none() {
                    g.wkey = None;
                }
                GroundStep::Copy
            };
            GroundFrame { target: targets[cur].clone()?, prev: None, step }
        } else if let Some(o) = origin.filter(|_| here && (at.0 - g.at.0).abs() < pw as i32 && (at.1 - g.at.1).abs() < ph as i32) {
            // A whole-pixel move: the cache's ground shifts to the other target, and only the strips are drawn.
            let shift = (g.at.0 - o.0, g.at.1 - o.1);
            let refresh = water.is_some() && g.wkey != water;
            let new = 1 - cur;
            g.cur = new;
            g.at = o;
            g.wkey = water;
            let step = GroundStep::Scroll { shift, strips: exposed_strips(shift, (pw as i32, ph as i32)), refresh };
            GROUND_SCROLLS.fetch_add(1, Ordering::Relaxed);
            GroundFrame { target: targets[new].clone()?, prev: targets[cur].clone(), step }
        } else if moved {
            GROUND_MOVING.fetch_add(1, Ordering::Relaxed);
            GroundFrame { target: targets[cur].clone()?, prev: None, step: GroundStep::Moving }
        } else {
            // The camera stopped on a view the cache does not hold: it is filled for this view.
            GROUND_FILLS.fetch_add(1, Ordering::Relaxed);
            g.key = Some(key);
            g.at = at;
            g.wkey = water;
            GroundFrame { target: targets[cur].clone()?, prev: None, step: GroundStep::Fill }
        };
        Some(frame)
    }

    /// The composite's shift for the cached ground and the water picture (physical pixels, screen-down): the camera's
    /// origin less the whole-pixel origin the cache was drawn for. Zero outside the cached frame's draws.
    pub fn set_cache_shift(&self, shift: Vec2) {
        self.ground.borrow_mut().shift = shift;
    }

    /// The shift as the composites' uniform, in their pixel units (`sw`×`sh` of `ScreenSize`): the window position
    /// plus this is the cache's texel (GL's y points up, so the y shift flips).
    fn shift_uniform(&self, (sw, sh): (f32, f32)) -> Vec2 {
        let s = self.ground.borrow().shift;
        let (pw, ph) = macroquad::miniquad::window::screen_size();
        vec2(s.x * sw / pw.max(1.0), -s.y * sh / ph.max(1.0))
    }

    /// Copies the cached ground `from` to `to` shifted by `shift` (physical pixels, `exposed_strips`): texel for texel,
    /// so the pixels the shift keeps are the ones the cache holds. The strips the shift leaves are not written.
    pub fn copy_ground(&self, to: &RenderTarget, from: &RenderTarget, shift: (i32, i32)) {
        let (w, h) = (to.texture.width(), to.texture.height());
        super::render_cache::fill_space(to, Rect::new(0.0, 0.0, w, h), || {
            // A render target's texture is stored in GL row order (the composite reads it at `gl_FragCoord`), so a copy into
            // another target flips it, as `render_cache::blit_screen` does for the screen.
            draw_texture_ex(&from.texture, shift.0 as f32, shift.1 as f32, WHITE, DrawTextureParams { dest_size: Some(vec2(w, h)), flip_y: true, ..Default::default() });
        });
    }

    /// Draws the terrain of a `w`×`h` map (`codes` row by row) into screen rectangle `dest`,
    /// which shows the map area `view` in cells (x0, y0, x1, y1; cell centres at integers).
    /// `cell_px` is the texture pixels per cell (the textures' scale). `water_ms` is the clock
    /// (ms) that animates the water, `None` for still water. `edge`: the ground goes on past the
    /// map's edges: the ground continues, then the animated fog ([`fog_opacity`]); `view` may
    /// reach past the map then. The fog's clock is `water_ms`. `mode`: see [`Mode`]. `flow`: the
    /// rivers' flow per cell (`rules::flow::flow_field`), empty for still water.
    #[allow(clippy::too_many_arguments)]
    pub fn draw(&self, codes: &[u8], (w, h): (u32, u32), dest: Rect, view: Vec4, cell_px: Vec2, water_ms: Option<i64>, edge: bool, mode: Mode, flow: &[(f32, f32)], gen: Option<u64>) {
        if w == 0 || h == 0 || w + 2 > u16::MAX as u32 || h + 2 > u16::MAX as u32 || codes.len() != (w * h) as usize {
            return;
        }
        if mode == Mode::Cached {
            self.draw_cached(dest);
            return;
        }
        // «Живая вода» as a picture (`water_picture_prepare`): its target is drawn at the picture's size, and the overlay
        // composites the pictures when this frame uses them.
        if mode == Mode::Picture {
            let scale = self.pictures.borrow().scale;
            return self.draw_layer(codes, (w, h), dest, view, cell_px, water_ms, edge, Mode::Overlay, flow, scale, gen);
        }
        if mode == Mode::Overlay && self.pictures.borrow().active && self.draw_water_composite(dest) {
            return;
        }
        // Nothing wet and no mist in view: the overlay would discard every pixel, so it is not drawn.
        if mode == Mode::Overlay && !overlay_can_draw(codes, (w, h), view, edge) {
            return;
        }
        self.draw_layer(codes, (w, h), dest, view, cell_px, water_ms, edge, mode, flow, 1.0, gen);
    }

    /// One draw of the layer: the material of the mode, its uniforms and the quad. `res` is the target's size
    /// relative to the screen (1 on the screen, the water picture's scale in its target), so the sampling's
    /// screen pixels per texel are the target's.
    #[allow(clippy::too_many_arguments)]
    fn draw_layer(&self, codes: &[u8], (w, h): (u32, u32), dest: Rect, view: Vec4, cell_px: Vec2, water_ms: Option<i64>, edge: bool, mode: Mode, flow: &[(f32, f32)], res: f32, gen: Option<u64>) {
        // Water and the fog belong to the full pass and the overlay; the ground pass has neither.
        let water_on = matches!(mode, Mode::Full | Mode::Overlay);
        let edge_on = water_on && edge;
        // The variant holds the blocks this draw uses and no others (`Variant`); live water is drawn on the water's draws.
        let cheap = cheap_path(self.opts.new_shader, self.opts.cheap, blend_on());
        // The natural look needs the blend: the cheap ground (blend off) draws without it.
        let nat = natural_look();
        // The maps are made first: the winding paths need the map's bake (none on a map over 1024 cells).
        let maps = self.cells(codes, w, h, flow, gen);
        let variant = Variant {
            mediump: self.opts.mediump,
            live: water_on && water::live(),
            water: water_on,
            overlay: mode == Mode::Overlay,
            mist: edge_on,
            cheap,
            edges: nat.edges && !cheap,
            tone: nat.tone && !cheap,
            paths: nat.paths && !cheap && maps.paths_baked,
            detail: nat.detail && !cheap,
        };
        let Some(m) = self.material(variant) else { return };
        let new = self.opts.new_shader;
        // The trailer's stills (dev-only): the atlas is sampled nearest, so the grass is not streaked.
        if super::world_view::trailer_active() {
            self.atlas.set_filter(FilterMode::Nearest);
        }
        gl_use_material(&m);
        if new {
            m.set_texture("Neighbours", maps.neighbours.clone());
            m.set_texture("Flow", maps.flow.clone());
            m.set_texture("Noise", self.noise.clone());
            m.set_texture("Bank", maps.bank.clone());
            m.set_texture("Paths", maps.paths.clone());
        } else {
            m.set_texture("Cells", maps.cells.clone());
        }
        m.set_texture("Atlas", self.atlas.clone());
        m.set_texture("SnowByCode", self.snow.clone());
        // The holiday look (`holiday.rs`): the snow and the ice; the cheap look's flat mix.
        m.set_uniform("Holiday", if super::holiday::on() { 1.0f32 } else { 0.0 });
        m.set_uniform("HolidayCheap", if super::holiday::cheap() { 1.0f32 } else { 0.0 });
        let water = water_ms.filter(|_| water_on && !self.water.is_empty()).map(|ms| self.water[water_frame(ms)].clone());
        m.set_uniform("WaterOn", if water.is_some() { 1.0f32 } else { 0.0 });
        let water = water.unwrap_or_else(|| self.atlas.clone());
        m.set_uniform("WaterSize", vec2(water.width(), water.height()));
        // Screen pixels per texel: the quad spans `view` cells over `dest`; the atlas has
        // `cell_px` texels per cell, and the water frame 1/3 of its texture per cell.
        let (cells_w, cells_h) = (view.z - view.x, view.w - view.y);
        m.set_uniform("AtlasScale", vec2(res * dest.w / (cells_w * cell_px.x), res * dest.h / (cells_h * cell_px.y)));
        m.set_uniform("WaterScale", vec2(3.0 * res * dest.w / (cells_w * water.width()), 3.0 * res * dest.h / (cells_h * water.height())));
        m.set_texture("Water", water);
        m.set_uniform("View", view);
        m.set_uniform("MapSize", vec2(w as f32, h as f32));
        m.set_uniform("CellPx", cell_px);
        m.set_uniform("Tile", self.tile);
        m.set_uniform("Slot", self.slot);
        m.set_uniform("AtlasSize", vec2(self.atlas.width(), self.atlas.height()));
        let fog = edge_fog_colour();
        m.set_uniform("Edge", vec4(if edge_on { 1.0 } else { 0.0 }, fog[0], fog[1], fog[2]));
        m.set_uniform("Ramp", vec2(EDGE_SOLID, EDGE_FULL));
        // The holiday look slows the water's clock (its flow, ripples and foam) to a quarter; the period still wraps whole.
        let clock = if super::holiday::on() { HOLIDAY_WATER_CLOCK } else { 1.0 };
        m.set_uniform("Clock", water_ms.map_or(0.0, |ms| (ms as f32 / 1000.0 * clock) % CLOCK_PERIOD));
        m.set_uniform("Overlay", if mode == Mode::Overlay { 1.0f32 } else { 0.0 });
        // Live water («Живая вода»): the water's draws only (the full pass and the overlay). The
        // sky's colour is the lighting's (the day's with the lighting off).
        m.set_uniform("LiveWater", if water::live() && water_on { 1.0f32 } else { 0.0 });
        // The water's detail by the zoom: the on-screen cell over the zoom-1 cell (`cell_px`, the map's PX).
        m.set_uniform("Detail", water::lod_detail((dest.w / (view.z - view.x)) / cell_px.x));
        // The sparkle's colour and strength: the light's hour (noon when the lighting is off).
        let glint = water::glint(daylight::shown_hour().unwrap_or(12.0));
        m.set_uniform("Glint", vec4(glint[0], glint[1], glint[2], glint[3]));
        // The natural look's tuning («Улучшенная земля» and the dev switches, `natural_look`).
        let nat = natural_look().tune;
        m.set_uniform("NatS", nat.s);
        m.set_uniform("NatShore", nat.shore);
        m.set_uniform("NatFreq", nat.freq);
        m.set_uniform("NatH", nat.h);
        m.set_uniform("NatTone", nat.tone);
        m.set_uniform("NatTonePeriod", nat.tone_period);
        // The winding paths: the half-width, the softness and the view's screen pixels per cell (the fade by zoom).
        m.set_uniform("NatPathW", nat.path_w);
        m.set_uniform("NatPathSoft", nat.path_soft);
        m.set_uniform("PathPx", dest.w / (view.z - view.x));
        m.set_uniform("NatWarp", nat.warp);
        m.set_uniform("NatWarpFreq", nat.warp_freq);
        m.set_uniform("DetAmp", nat.fine);
        m.set_uniform("DetScale", nat.fine_scale);
        let sky = daylight::sky_rgb();
        m.set_uniform("Sky", vec3(sky[0], sky[1], sky[2]));
        // The ground draws (the whole terrain, the cache's ground) get the shading rate (option 3).
        let vrs = self.opts.vrs && matches!(mode, Mode::Full | Mode::Ground);
        if vrs {
            shading_rate::begin();
        }
        let shown = if new { &maps.neighbours } else { &maps.cells };
        draw_texture_ex(shown, dest.x, dest.y, WHITE, DrawTextureParams { dest_size: Some(dest.size()), ..Default::default() });
        if vrs {
            shading_rate::end();
        }
        gl_use_default_material();
    }

    /// «Живая вода» as a picture: this frame's bookkeeping, called by world_view before the overlay, under the camera's
    /// key `camera_key` (what the picture is drawn for: the view, the tilt, the map). Returns the target to fill now
    /// when a redraw is due: world_view fills it with the layer drawn as `Mode::Picture` under the same camera, and the
    /// overlay then composites the two last drawings (`draw_water_composite`). None: the frame draws the water
    /// directly (the default), or shows the pictures as they are.
    pub fn water_picture_prepare(&self, codes: &[u8], (w, h): (u32, u32), flow: &[(f32, f32)], gen: Option<u64>, water_ms: Option<i64>, camera_key: u64) -> Option<RenderTarget> {
        let want = water::live() && (water::every() > 1 || water::scale() < 1.0) && self.water_composite.is_some();
        if !want {
            self.pictures.borrow_mut().active = false;
            return None;
        }
        let maps = self.cells(codes, w, h, flow, gen);
        let scale = water::scale();
        let (sw, sh) = super::render_cache::base_pixels().unwrap_or_else(macroquad::miniquad::window::screen_size);
        let size = ((sw * scale).round().max(1.0) as u32, (sh * scale).round().max(1.0) as u32);
        // The key: what the picture was drawn for (the camera's key, the target's size, the map, the flow).
        let key = {
            use std::hash::{Hash, Hasher};
            let mut h = std::collections::hash_map::DefaultHasher::new();
            (camera_key, size, scale.to_bits(), maps.weather_seed, flow.len()).hash(&mut h);
            h.finish()
        };
        let now = water_ms.map_or(0.0, |ms| ms as f64 / 1000.0);
        let mut st = self.pictures.borrow_mut();
        st.active = true;
        st.scale = scale;
        st.t_now = now;
        if st.size != size {
            st.targets = [None, None];
            st.size = size;
            st.valid = false;
        }
        if st.key != key {
            st.key = key;
            st.valid = false;
        }
        if st.valid && !water::redraw_due(st.age, water::every()) {
            st.age += 1;
            return None;
        }
        // A redraw goes into the target the older picture does not use (the same one when the view changed).
        let was_valid = st.valid;
        let idx = if was_valid { 1 - st.cur } else { st.cur };
        let target = st.targets[idx]
            .get_or_insert_with(|| {
                let rt = macroquad::texture::render_target(size.0, size.1);
                razdor::mem_probe::set_texture("water pictures", 2 * razdor::mem_probe::texture_bytes(size.0, size.1, 4));
                rt.texture.set_filter(FilterMode::Linear);
                rt
            })
            .clone();
        if was_valid {
            st.t_prev = st.t_cur;
            st.has_prev = true;
        } else {
            st.has_prev = false;
        }
        st.cur = idx;
        st.t_cur = now;
        st.valid = true;
        st.age = 0;
        Some(target)
    }

    /// The water picture's composite over the ground (after `water_picture_prepare`): the two drawings blended in
    /// time (`water::picture_mix`), read at each pixel's window position as the ground's composite is. False when
    /// there is nothing to show; the caller then draws the water at once.
    fn draw_water_composite(&self, dest: Rect) -> bool {
        let Some(composite) = self.water_composite.as_ref() else { return false };
        let st = self.pictures.borrow();
        let prev_idx = if st.has_prev { 1 - st.cur } else { st.cur };
        let mix = water::picture_mix(st.t_now, st.has_prev.then_some(st.t_prev), st.t_cur);
        let (Some(prev), Some(cur)) = (st.targets[prev_idx].clone(), st.targets[st.cur].clone()) else { return false };
        drop(st);
        let (sw, sh) = super::render_cache::base_pixels().unwrap_or_else(macroquad::miniquad::window::screen_size);
        gl_use_material(composite);
        composite.set_texture("Prev", prev.texture.clone());
        composite.set_texture("Cur", cur.texture.clone());
        composite.set_uniform("ScreenSize", vec2(sw, sh));
        composite.set_uniform("Mix", mix);
        composite.set_uniform("Shift", self.shift_uniform((sw, sh)));
        draw_texture_ex(&cur.texture, dest.x, dest.y, WHITE, DrawTextureParams { dest_size: Some(dest.size()), ..Default::default() });
        gl_use_default_material();
        true
    }

    /// The cache's copy: the filled ground, read at each pixel of `dest` by its window position.
    fn draw_cached(&self, dest: Rect) {
        let (Some(m), Some(rt)) = (self.composite.as_ref(), { let g = self.ground.borrow(); g.targets[g.cur].clone() }) else { return };
        // The composite reads the ground at its fragment's place on the target it draws into: the
        // map's scaled target when one is set (`render_cache::with_base`), else the screen.
        let (sw, sh) = super::render_cache::base_pixels().unwrap_or_else(macroquad::miniquad::window::screen_size);
        gl_use_material(m);
        m.set_texture("Ground", rt.texture.clone());
        m.set_uniform("ScreenSize", vec2(sw, sh));
        m.set_uniform("Shift", self.shift_uniform((sw, sh)));
        draw_texture_ex(&rt.texture, dest.x, dest.y, WHITE, DrawTextureParams { dest_size: Some(dest.size()), ..Default::default() });
        gl_use_default_material();
    }

    /// The material of a draw's variant (`Variant`): made on its first use and kept, the failure too (a variant that does
    /// not compile skips its draws, as before). With option 1 off, the old shader's material. At most
    /// `MAX_TERRAIN_VARIANTS` are kept: before a new one is made, the least recently used ones not drawn this frame go.
    fn material(&self, v: Variant) -> Option<Material> {
        if !self.opts.new_shader {
            return self.old.clone();
        }
        let key = v.key();
        let now = super::clock::draw_frame();
        let mut list = self.variants.borrow_mut();
        if let Some(entry) = list.iter_mut().find(|e| e.0 == key) {
            entry.2 = now;
            return entry.1.clone();
        }
        let stamps: Vec<(u16, u64)> = list.iter().map(|e| (e.0, e.2)).collect();
        for dead in variants_to_evict(&stamps, now, MAX_TERRAIN_VARIANTS) {
            list.retain(|e| e.0 != dead);
        }
        let m = make_variant(v).map_err(|e| razdor::diag!("terrain shader (variant {key}): {e}")).ok();
        list.push((key, m.clone(), now));
        m
    }
}

/// The most terrain variants kept at once. Razdor's own guard, not the original's: macroquad's pipeline table has 32
/// slots, shared with the rest of the interface (about 22 are live), and a new settings combination used to add a
/// variant that was never dropped, until the table overflowed ("Pipelines amount exceeded").
const MAX_TERRAIN_VARIANTS: usize = 6;

/// Which variants to drop before a new one is made. `stamps` are each variant's key and the real frame it was last used
/// in. A variant used in frame `now` is never dropped: its queued draw calls still hold its pipeline slot. The rest go
/// least recently used first, until fewer than `cap` variants remain, so the new one keeps the list within `cap`.
fn variants_to_evict(stamps: &[(u16, u64)], now: u64, cap: usize) -> Vec<u16> {
    let mut free: Vec<(u16, u64)> = stamps.iter().copied().filter(|(_, used)| *used < now).collect();
    free.sort_by_key(|(_, used)| *used);
    let excess = (stamps.len() + 1).saturating_sub(cap);
    free.into_iter().take(excess).map(|(key, _)| key).collect()
}

/// Adreno's variable-rate shading for the terrain (option 3). `GL_QCOM_shading_rate` gives
/// `glShadingRateQCOM`, which applies to the draws after it: the terrain's ground draws are
/// shaded at 2×2 pixels per fragment, and the rate goes back to 1×1 after them. The batch is
/// flushed on each side so only the terrain is affected. Off Android, and without the
/// extension, both do nothing.
#[cfg(target_os = "android")]
mod shading_rate {
    use std::ffi::{c_char, c_void, CStr};
    use std::sync::OnceLock;

    /// The tokens of the extension spec (GL_QCOM_shading_rate: SHADING_RATE_1X1_PIXELS_QCOM and
    /// SHADING_RATE_2X2_PIXELS_QCOM).
    const RATE_1X1: u32 = 0x96A6;
    const RATE_2X2: u32 = 0x96A9;

    type RateFn = unsafe extern "C" fn(u32);
    type GetProcFn = unsafe extern "C" fn(*const c_char) -> *const c_void;

    /// `glShadingRateQCOM`, loaded once: from libEGL's `eglGetProcAddress` (miniquad's GL loader
    /// does not list it). `None` without the extension or the function.
    fn rate_fn() -> Option<RateFn> {
        static F: OnceLock<Option<RateFn>> = OnceLock::new();
        *F.get_or_init(load)
    }

    fn load() -> Option<RateFn> {
        // SAFETY: called on the GL thread after the context exists; the symbols are looked up
        // by name in the library the process already has loaded, and the pointers are called
        // with the spec's signatures.
        unsafe {
            let exts = macroquad::miniquad::gl::glGetString(macroquad::miniquad::gl::GL_EXTENSIONS);
            let present = !exts.is_null() && CStr::from_ptr(exts as *const c_char).to_string_lossy().split(' ').any(|e| e == "GL_QCOM_shading_rate");
            if !present {
                razdor::diag::log("terrain VRS: GL_QCOM_shading_rate is absent; option 3 does nothing");
                return None;
            }
            let lib = libc::dlopen(c"libEGL.so".as_ptr(), libc::RTLD_NOLOAD | libc::RTLD_LAZY);
            let get: Option<GetProcFn> = if lib.is_null() {
                None
            } else {
                let sym = libc::dlsym(lib, c"eglGetProcAddress".as_ptr());
                (!sym.is_null()).then(|| std::mem::transmute::<*mut c_void, GetProcFn>(sym))
            };
            let p = get.map_or(std::ptr::null(), |get| get(c"glShadingRateQCOM".as_ptr()));
            razdor::diag::log(&format!("terrain VRS: GL_QCOM_shading_rate present, glShadingRateQCOM {}", if p.is_null() { "not found" } else { "loaded" }));
            (!p.is_null()).then(|| std::mem::transmute::<*const c_void, RateFn>(p))
        }
    }

    fn set(rate: u32) {
        if let Some(f) = rate_fn() {
            // SAFETY: the function was loaded with the extension's signature (`ShadingRateQCOM(enum)`).
            unsafe {
                macroquad::window::get_internal_gl().flush();
                f(rate);
            }
        }
    }

    /// The draws after this are shaded at 2×2.
    pub fn begin() {
        set(RATE_2X2);
    }

    /// The draws after this are shaded at 1×1 again.
    pub fn end() {
        set(RATE_1X1);
    }
}

#[cfg(not(target_os = "android"))]
mod shading_rate {
    /// Desktop: no variable-rate shading (option 3 does nothing).
    pub fn begin() {}
    /// Desktop: as [`begin`].
    pub fn end() {}
}

/// The cells at which `new` differs from `old` (both `w` cells wide, index `y * w + x`), in index order.
fn diff_cells(old: &[u8], new: &[u8], w: u32) -> Vec<(u32, u32)> {
    old.iter()
        .zip(new)
        .enumerate()
        .filter(|(_, (a, b))| a != b)
        .map(|(i, _)| ((i as u32) % w, (i as u32) / w))
        .collect()
}

#[cfg(test)]
mod tests {
    #[test]
    fn diff_cells_lists_the_changed_cells_in_order() {
        let old = [0u8, 1, 2, 3, 4, 5];
        let new = [0u8, 9, 2, 3, 4, 7];
        assert_eq!(super::diff_cells(&old, &new, 3), vec![(1, 0), (2, 1)]);
        assert!(super::diff_cells(&old, &old, 3).is_empty());
    }

    /// CPU part of the full terrain rebuild on a 200x200 map (run with `--ignored --nocapture`): the bank distance,
    /// the wide water, the safe cells, the road bake and the weather masks (the texture uploads are not timed).
    #[test]
    #[ignore]
    fn full_rebuild_cpu_timing_200x200() {
        let (w, h) = (200u32, 200u32);
        let codes: Vec<u8> = (0..w * h).map(|i| { let (x, y) = (i % w, i / w); if (x / 20 + y / 30) % 3 == 0 { (i * 7 % 16) as u8 } else { (x / 9 % 4) as u8 } }).collect();
        let n = 5u32;
        let t = std::time::Instant::now();
        for _ in 0..n { let _ = crate::ui::water::bank_distance(&codes, (w, h)); }
        eprintln!("bank_distance: {:.2} ms", t.elapsed().as_secs_f64() * 1000.0 / f64::from(n));
        let bank = crate::ui::water::bank_distance(&codes, (w, h));
        let t = std::time::Instant::now();
        for _ in 0..n { let _ = crate::ui::water::wide_water(&bank, (w, h)); }
        eprintln!("wide_water: {:.2} ms", t.elapsed().as_secs_f64() * 1000.0 / f64::from(n));
        let t = std::time::Instant::now();
        for _ in 0..n { let _ = super::road_bake::safe_cells(&codes, w, h); }
        eprintln!("safe_cells: {:.2} ms", t.elapsed().as_secs_f64() * 1000.0 / f64::from(n));
        let t = std::time::Instant::now();
        for _ in 0..n { let _ = super::road_bake::bake_for_map(&codes, w, h); }
        eprintln!("bake_for_map: {:.2} ms", t.elapsed().as_secs_f64() * 1000.0 / f64::from(n));
        let t = std::time::Instant::now();
        for _ in 0..n { let _ = crate::ui::weather::mask_texels(&codes, false); }
        eprintln!("mask_texels: {:.2} ms", t.elapsed().as_secs_f64() * 1000.0 / f64::from(n));
        let mut changed = codes.clone();
        changed[777] ^= 1;
        let t = std::time::Instant::now();
        for _ in 0..100 { let _ = super::diff_cells(&codes, &changed, w); }
        eprintln!("diff_cells (one changed cell, the edit frame's extra): {:.4} ms", t.elapsed().as_secs_f64() * 1000.0 / 100.0);
    }

    use super::{variants_to_evict, MAX_TERRAIN_VARIANTS};

    #[test]
    fn variants_evicted_when_unused_over_cap() {
        // Six variants, all from earlier frames: adding one more drops the least recently used.
        let stamps = [(1, 1), (2, 2), (3, 3), (4, 4), (5, 5), (6, 6)];
        assert_eq!(variants_to_evict(&stamps, 10, MAX_TERRAIN_VARIANTS), vec![1]);
        // Under the cap, nothing goes.
        assert!(variants_to_evict(&[(1, 1), (2, 2)], 10, MAX_TERRAIN_VARIANTS).is_empty());
        // Over many frames, a list that evicts before each push stays within the cap after it.
        let cap = MAX_TERRAIN_VARIANTS;
        let mut list: Vec<(u16, u64)> = Vec::new();
        for (frame, key) in (1..=20u16).enumerate() {
            let now = frame as u64 + 1;
            let evict = variants_to_evict(&list, now, cap);
            list.retain(|(k, _)| !evict.contains(k));
            list.push((key, now));
            assert!(list.len() <= cap, "{} variants after frame {now}", list.len());
        }
        // The survivors are the newest ones.
        let mut keys: Vec<u16> = list.iter().map(|(k, _)| *k).collect();
        keys.sort_unstable();
        assert_eq!(keys, vec![15, 16, 17, 18, 19, 20]);
    }

    #[test]
    fn a_variant_used_this_frame_is_never_evicted() {
        // Every variant was drawn this frame: none may go, even over the cap.
        let stamps: Vec<(u16, u64)> = (1..=8).map(|k| (k, 10)).collect();
        assert!(variants_to_evict(&stamps, 10, MAX_TERRAIN_VARIANTS).is_empty());
        // Mixed: only the old one is a candidate, and the current-frame ones stay even though the list is over the cap.
        let mut mixed: Vec<(u16, u64)> = (1..=7).map(|k| (k, 10)).collect();
        mixed.push((9, 3));
        assert_eq!(variants_to_evict(&mixed, 10, MAX_TERRAIN_VARIANTS), vec![9]);
    }

    #[test]
    fn the_water_picture_composite_does_not_darken_the_waters_edge() {
        use super::WATER_COMPOSITE_FACTORS;
        use macroquad::miniquad::{BlendFactor, BlendValue};
        // A «Низкое» water picture (half the screen's size) is read through a linear filter: at the edge of the wet
        // pixels a screen pixel takes half a water texel (alpha 1) and half a cleared one (0, 0, 0, 0). The ground under
        // that edge is the same colour as the water's edge there, so the composite must give that colour back.
        let water = [0.2f32, 0.5, 0.6];
        let src = [water[0] * 0.5, water[1] * 0.5, water[2] * 0.5, 0.5];
        let factor = |f: BlendFactor, a: f32| match f {
            BlendFactor::One => 1.0,
            BlendFactor::Zero => 0.0,
            BlendFactor::Value(BlendValue::SourceAlpha) => a,
            BlendFactor::OneMinusValue(BlendValue::SourceAlpha) => 1.0 - a,
            _ => panic!("an unexpected blend factor"),
        };
        let (s, d) = WATER_COMPOSITE_FACTORS;
        for c in 0..3 {
            let out = src[c] * factor(s, src[3]) + water[c] * factor(d, src[3]);
            assert!((out - water[c]).abs() < 1e-6, "channel {c}: {out} instead of {} (a darker line at the water's edge)", water[c]);
        }
    }

    use super::*;

    #[test]
    fn the_cheap_ground_is_picked_when_the_blend_is_off() {
        // «Смешивание земли» off: the cheap ground, with the new shader only. The dev switch wins over the setting.
        assert!(cheap_path(true, false, false), "blend off: the cheap ground");
        assert!(!cheap_path(true, false, true), "blend on: the blended ground");
        assert!(cheap_path(true, true, true), "RAZDOR_TERRAIN_CHEAP=1 wins over the setting");
        assert!(!cheap_path(false, true, false), "the old shader has no cheap ground");
    }

    #[test]
    fn the_overlay_is_skipped_only_with_no_water_in_view_and_no_mist() {
        let (w, h) = (6u32, 5u32);
        let land = vec![20u8; (w * h) as usize];
        // The view covers cells x 1..3, y 1..3: the cells one each side, and the cell past the east edge of
        // the view (x 4), are read by its pixels; x 5 is not.
        let view = vec4(1.0, 1.0, 3.0, 3.0);
        assert!(!overlay_can_draw(&land, (w, h), view, false));
        let mut codes = land.clone();
        codes[2 * 6 + 4] = 1;
        assert!(overlay_can_draw(&codes, (w, h), view, false));
        let mut codes = land.clone();
        codes[2 * 6 + 5] = 0;
        assert!(!overlay_can_draw(&codes, (w, h), view, false));
        // Codes compare on their low nibble (the shader's `code & 15`): 17 is water code 1, 19 is land (code 3).
        let mut codes = land.clone();
        codes[2 * 6 + 2] = 17;
        assert!(overlay_can_draw(&codes, (w, h), view, false));
        let mut codes = land.clone();
        codes[2 * 6 + 2] = 19;
        assert!(!overlay_can_draw(&codes, (w, h), view, false));
        // Past the east border the pixels read the border column (clamped): water there counts.
        let mut codes = land.clone();
        codes[2 * 6 + 5] = 2;
        assert!(overlay_can_draw(&codes, (w, h), vec4(10.0, 1.0, 12.0, 3.0), false));
        // The border's mist (`edge`) and a view that is not finite always draw.
        assert!(overlay_can_draw(&land, (w, h), view, true));
        assert!(overlay_can_draw(&land, (w, h), vec4(f32::NAN, 1.0, 3.0, 3.0), false));
    }

    #[test]
    fn ab_variants_map_to_their_option_sets() {
        let label = |v| ab_options(v).unwrap().label();
        assert_eq!(label("A"), "opt=1+2+4");
        assert_eq!(label("B"), "opt=1+2");
        assert_eq!(label("C"), "opt=1+4");
        assert_eq!(label("D"), "opt=none");
        assert_eq!(ab_options("E"), None);
        assert_eq!(ab_options("a"), None);
        assert_eq!(ab_options(""), None);
    }

    #[test]
    fn a_scrolled_cache_copies_and_strips_tile_the_screen_exactly() {
        // The copied rectangle (the old screen moved by the shift) and the strips partition the screen: every pixel is
        // either copied or drawn afresh, once. Checked for shifts inside, at and past the screen's size.
        let (w, h) = (17, 9);
        for sx in -20..=20 {
            for sy in -12..=12 {
                let mut hit = vec![0u32; (w * h) as usize];
                let (cx0, cx1, cy0, cy1) = (sx.clamp(0, w), (w + sx).clamp(0, w), sy.clamp(0, h), (h + sy).clamp(0, h));
                for y in cy0..cy1 {
                    for x in cx0..cx1 {
                        hit[(y * w + x) as usize] += 1;
                    }
                }
                for [x, y, rw, rh] in exposed_strips((sx, sy), (w, h)).into_iter().flatten() {
                    assert!(rw > 0 && rh > 0 && x >= 0 && y >= 0 && x + rw <= w && y + rh <= h, "strip out of the screen at {sx},{sy}");
                    for yy in y..y + rh {
                        for xx in x..x + rw {
                            hit[(yy * w + xx) as usize] += 1;
                        }
                    }
                }
                assert!(hit.iter().all(|&n| n == 1), "shift {sx},{sy}: a pixel is copied and drawn twice or not at all");
            }
        }
    }

    #[test]
    fn atlas_slots_hold_wrapped_textures_and_fills() {
        // A 3×2 texture whose pixel (x, y) has red = 10x + y.
        let mut rgba = Vec::new();
        for y in 0..2u8 {
            for x in 0..3u8 {
                rgba.extend_from_slice(&[10 * x + y, 0, 0, 255]);
            }
        }
        let mut textures: [Option<Image>; 16] = Default::default();
        textures[5] = Some(Image { width: 3, height: 2, rgba });
        let fill = [[1, 2, 3, 255]; 16];
        let (atlas, tile) = pack_terrain_atlas(&textures, &fill).unwrap();
        assert_eq!(tile, (3, 2));
        let (sw, sh) = (3 + 2 * PAD, 2 + 2 * PAD);
        assert_eq!((atlas.width, atlas.height), (4 * sw, 4 * sh));
        // Code 5 is slot (1, 1). Its inner pixel (0, 0) is texture (0, 0); the border wraps.
        let (ox, oy) = (sw, sh);
        assert_eq!(atlas.pixel(ox + PAD, oy + PAD)[0], 0);
        assert_eq!(atlas.pixel(ox + PAD + 2, oy + PAD + 1)[0], 21);
        assert_eq!(atlas.pixel(ox + PAD - 1, oy + PAD)[0], 20);
        assert_eq!(atlas.pixel(ox + PAD, oy + PAD - 1)[0], 1);
        assert_eq!(atlas.pixel(ox + PAD + 3, oy + PAD + 2)[0], 0);
        // Other codes are the fill colour.
        assert_eq!(atlas.pixel(0, 0), [1, 2, 3, 255]);
    }

    #[test]
    fn the_extension_continues_the_border_cell() {
        // A 5-cell map: the cells inside are their own; past either border the ground shows the
        // border's own cell, however far out (the edge row or column goes on).
        assert_eq!((0..5).map(|c| edge_cell(c, 5)).collect::<Vec<_>>(), [0, 1, 2, 3, 4]);
        assert_eq!([-1, -2, -9].map(|c| edge_cell(c, 5)), [0, 0, 0]);
        assert_eq!([5, 6, 40].map(|c| edge_cell(c, 5)), [4, 4, 4]);
        assert_eq!(edge_cell(3, 0), 0, "an empty map shows nothing");
    }

    #[test]
    fn the_fog_starts_at_the_border_thickens_and_is_solid_at_the_full_distance() {
        const { assert!(0.0 < EDGE_SOLID && EDGE_SOLID < EDGE_FULL) };
        assert_eq!(fog_opacity(0.0), 0.0, "clear on the border");
        assert_eq!(fog_opacity(EDGE_FULL), 1.0, "solid at the full distance");
        assert_eq!(fog_opacity(EDGE_FULL + 5.0), 1.0, "and beyond");
        assert!(fog_opacity(EDGE_SOLID) >= 0.8 && fog_opacity(EDGE_SOLID) < 1.0, "thick, not yet solid: {}", fog_opacity(EDGE_SOLID));
        // Monotone and within [0, 1] across the whole range: no step, no line.
        let mut last = 0.0;
        for i in 0..=400 {
            let d = i as f32 / 40.0;
            let o = fog_opacity(d);
            assert!((0.0..=1.0).contains(&o) && o >= last - 1e-6, "{d}: {o}");
            last = o;
        }
    }

    #[test]
    fn the_edge_fog_is_the_war_fogs_own_black() {
        // The war fog is drawn in `minimap::FOG_RGB`; the edge fog takes the same colour.
        let c = edge_fog_colour_for(false);
        let w = crate::ui::minimap::FOG_RGB;
        assert_eq!(c, [w[0] as f32 / 255.0, w[1] as f32 / 255.0, w[2] as f32 / 255.0]);
        assert_eq!(c, [0.0, 0.0, 0.0], "the war fog is black");
    }

    #[test]
    fn with_the_mist_the_edge_fog_is_the_mists_colour() {
        // «Туман вместо черноты»: the edge fog takes the mist's colour, so it meets the mist with no seam.
        assert_eq!(edge_fog_colour_for(true), crate::ui::mist::MIST_RGB);
    }

    #[test]
    fn the_flow_texels_keep_still_water_at_128_and_the_ends_at_the_bytes_0_and_255() {
        // Codes 0 (water), 5 (land): the flow in rg (still 128), the speed in b, the water mask in a.
        let codes = [0u8, 5];
        // Water at still: [128, 128, 0 speed, 255 mask]; land with the flow (1, -1) at full speed: [255, 1, 255, 0].
        assert_eq!(flow_texels(&codes, &[(0.0, 0.0), (1.0, -1.0)], &[0.0, 1.0]), vec![128, 128, 0, 255, 255, 1, 255, 0]);
        // The shader's decode of a byte b is (b · 255 - 128) / 127 for b / 255: zero is exact.
        let back = |b: u8| (b as f32 / 255.0 * 255.0 - 128.0) / 127.0;
        assert_eq!(back(128), 0.0);
        assert!((back(255) - 1.0).abs() < 1e-6 && (back(1) + 1.0).abs() < 1e-6);
    }

    #[test]
    fn the_paths_texels_are_the_distance_in_rgb_and_opaque_alpha() {
        // The old expression, one texel per distance: red, green and blue the distance, alpha 255.
        let dist: Vec<u8> = (0..=255u8).chain([7, 0, 200]).collect();
        let old: Vec<u8> = dist.iter().flat_map(|&d| [d, d, d, 255]).collect();
        assert_eq!(paths_texels(&dist), old);
        assert!(paths_texels(&[]).is_empty());
    }

    #[test]
    fn the_flow_texel_mask_is_255_on_the_water_codes_only() {
        // Codes 0-2 are water (shallows and fords, coastal water, deep sea); 3 (lava) and 5 are land.
        let texels = flow_texels(&[0, 3, 2, 5], &[], &[]);
        let alpha: Vec<u8> = texels.chunks(4).map(|t| t[3]).collect();
        assert_eq!(alpha, vec![255, 0, 255, 0]);
        // Still water without the field: flow 128, speed 0.
        assert_eq!(&texels[0..3], &[128, 128, 0]);
    }

    #[test]
    fn code_texels_round_trip_through_the_shader_formula() {
        for code in 0..16u8 {
            let r = code_texel(code)[0] as f32 / 255.0;
            assert_eq!((r * 15.0 + 0.5).floor() as u8, code);
        }
    }

    /// The shader's lookup of the neighbours texture for cell (i, j), as its GLSL reads it: the
    /// cell clamped to the ring, its texel, and the four channels decoded as `floor(v·15 + ½)`.
    fn shader_codes(tex: &[u8], w: i32, h: i32, i: i32, j: i32) -> [u8; 4] {
        let (tx, ty) = (i.clamp(-1, w) + 1, j.clamp(-1, h) + 1);
        let at = ((ty * (w + 2) + tx) * 4) as usize;
        [0, 1, 2, 3].map(|c| ((tex[at + c] as f32 / 255.0) * 15.0 + 0.5).floor() as u8)
    }

    /// Copies `bytes` (the rectangle `rect`, row by row) into a texture's bytes `stride` texels wide: what
    /// `upload_rect` does on the GPU.
    fn blit(mirror: &mut [u8], stride: i32, (x0, y0, x1, y1): (i32, i32, i32, i32), bytes: &[u8]) {
        let row = ((x1 - x0 + 1) * 4) as usize;
        for (r, y) in (y0..=y1).enumerate() {
            let at = ((y * stride + x0) * 4) as usize;
            mirror[at..at + row].copy_from_slice(&bytes[r * row..(r + 1) * row]);
        }
    }

    #[test]
    fn patched_cell_textures_equal_a_full_rebuild() {
        // A 13×9 map of pseudo-random codes; 24 changed cells, the corners and the edges among them.
        let (w, h) = (13u32, 9u32);
        let mut seed = 7u64;
        let mut next = move || {
            seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
            (seed >> 33) as u32
        };
        let old: Vec<u8> = (0..w * h).map(|_| (next() % 16) as u8).collect();
        let mut new = old.clone();
        let mut changed = vec![(0u32, 0u32), (w - 1, h - 1), (0, h - 1), (w - 1, 0)];
        changed.extend((0..20).map(|_| (next() % w, next() % h)));
        for &(x, y) in &changed {
            new[(y * w + x) as usize] = (next() % 16) as u8;
        }
        // The CPU data of the cached textures: the cell texture and the neighbours texture, built for the old codes.
        let full_cells = |codes: &[u8]| code_texels_in(codes, w, (0, 0, w as i32 - 1, h as i32 - 1));
        let mut mirror_cells = full_cells(&old);
        let mut mirror_nb = neighbour_texels(&old, w, h);
        assert_ne!(mirror_cells, full_cells(&new), "the change is visible before the patch");
        let ((cx0, cy0, cx1, cy1), texels) = patch_rects(&changed, w, h).expect("cells on the map");
        // The rectangles reach one cell around the change, and the texels that read it (two around it).
        let (xs, ys): (Vec<i32>, Vec<i32>) = changed.iter().map(|&(x, y)| (x as i32, y as i32)).unzip();
        assert_eq!(cx0, (xs.iter().min().unwrap() - 1).max(0));
        assert_eq!(cy1, (ys.iter().max().unwrap() + 1).min(h as i32 - 1));
        assert_eq!(texels.2, (xs.iter().max().unwrap() + 2).min(w as i32 + 1));
        blit(&mut mirror_cells, w as i32, (cx0, cy0, cx1, cy1), &code_texels_in(&new, w, (cx0, cy0, cx1, cy1)));
        blit(&mut mirror_nb, w as i32 + 2, texels, &neighbour_texels_in(&new, w, h, texels));
        assert_eq!(mirror_cells, full_cells(&new), "the patched cell texture is the full rebuild");
        assert_eq!(mirror_nb, neighbour_texels(&new, w, h), "the patched neighbours texture is the full rebuild");
        assert!(patch_rects(&[(w, h)], w, h).is_none(), "no cell on the map: nothing to patch");
    }

    /// CPU time of a painted stroke frame against a full rebuild, on a real map (`RAZDOR_STUDIO_PKG`: a package
    /// folder; run with `--ignored --nocapture`). The GPU uploads are not timed (they need GL).
    #[test]
    #[ignore]
    fn stroke_frame_cpu_timing_on_a_real_map() {
        let pkg = std::env::var("RAZDOR_STUDIO_PKG").expect("RAZDOR_STUDIO_PKG");
        let mut ws = razdor::studio::Workspace::open(std::path::Path::new(&pkg)).expect("package");
        let map = std::fs::read_dir(std::path::Path::new(&pkg).join("maps")).unwrap().next().unwrap().unwrap().file_name().to_string_lossy().into_owned();
        let i = ws.open_terrain(&map).expect("terrain");
        let (codes, w, h) = (ws.terrains[i].terrain.cells.clone(), ws.terrains[i].terrain.width, ws.terrains[i].terrain.height);
        let ms = |t: std::time::Instant, n: u32| t.elapsed().as_secs_f64() * 1000.0 / f64::from(n);
        let n = 20u32;
        let t = std::time::Instant::now();
        for _ in 0..n {
            std::hint::black_box(road_bake::bake_for_map(&codes, w, h));
        }
        eprintln!("road bake: {:.2} ms per full rebuild", ms(t, n));
        let t = std::time::Instant::now();
        for _ in 0..n {
            let bank = super::water::bank_distance(&codes, (w, h));
            let wide = super::water::wide_water(&bank, (w, h));
            std::hint::black_box(bank_texels(&bank, &wide, &road_bake::safe_cells(&codes, w, h)));
        }
        eprintln!("water bank and safe cells: {:.2} ms per full rebuild", ms(t, n));
        let t = std::time::Instant::now();
        for _ in 0..n {
            std::hint::black_box(crate::ui::weather::mask_texels(&codes, false));
        }
        eprintln!("weather masks: {:.2} ms per full rebuild", ms(t, n));
        let t = std::time::Instant::now();
        for _ in 0..n {
            std::hint::black_box(code_texels_in(&codes, w, (0, 0, w as i32 - 1, h as i32 - 1)));
            std::hint::black_box(neighbour_texels(&codes, w, h));
        }
        eprintln!("cell and neighbour texels: {:.3} ms per full rebuild", ms(t, n));
        // A stroke frame: 24 cells painted (a brush of about 5 cells wide, moving on).
        let mut edited = codes.clone();
        let changed: Vec<(u32, u32)> = (0..24u32).map(|k| (100 + k % 5, 100 + k / 5)).collect();
        for &(x, y) in &changed {
            edited[(y * w + x) as usize] ^= 3;
        }
        let t = std::time::Instant::now();
        for _ in 0..n {
            let ((cx0, cy0, cx1, cy1), texels) = patch_rects(&changed, w, h).unwrap();
            std::hint::black_box(code_texels_in(&edited, w, (cx0, cy0, cx1, cy1)));
            std::hint::black_box(neighbour_texels_in(&edited, w, h, texels));
        }
        eprintln!("stroke frame (24 cells), patch CPU: {:.3} ms", ms(t, n));
    }

    #[test]
    fn neighbour_texels_hold_the_four_codes_with_the_border_clamp() {
        // A 3×2 map, row by row: the codes are 1..=6.
        let codes = [1u8, 2, 3, 4, 5, 6];
        let tex = neighbour_texels(&codes, 3, 2);
        assert_eq!(tex.len(), (3 + 2) * (2 + 2) * 4, "one texel per cell plus the ring");
        // The code the old shader reads at (i, j), clamped as `code_at` clamps it.
        let code_at = |i: i32, j: i32| codes[(edge_cell(j, 2) * 3 + edge_cell(i, 3)) as usize];
        // Every cell from one ring cell out past the map: the four codes equal the old shader's
        // four `code_at` lookups, pixel for pixel.
        for j in -6..=6 {
            for i in -6..=6 {
                let want = [code_at(i, j), code_at(i + 1, j), code_at(i, j + 1), code_at(i + 1, j + 1)];
                assert_eq!(shader_codes(&tex, 3, 2, i, j), want, "cell ({i}, {j})");
            }
        }
        // The corners, spelled out: the first cell has its right and lower neighbours; the last
        // one's neighbours past the edge are its own codes.
        assert_eq!(shader_codes(&tex, 3, 2, 0, 0), [1, 2, 4, 5]);
        assert_eq!(shader_codes(&tex, 3, 2, 2, 1), [6, 6, 6, 6]);
        assert_eq!(shader_codes(&tex, 3, 2, -1, -1), [1, 1, 1, 1], "the ring continues the corner");
    }
}

#[cfg(test)]
mod clock_wrap_tests {
    use super::CLOCK_PERIOD;

    /// The shaders' sine frequencies (rad/s): each a whole number of cycles in `CLOCK_PERIOD`.
    #[test]
    fn every_sine_has_a_whole_number_of_cycles_in_the_clock_period() {
        for w in [1.29983f32, 1.09956, 1.60025] {
            let cycles = w * CLOCK_PERIOD / std::f32::consts::TAU;
            assert!((cycles - cycles.round()).abs() < 0.01, "{w} rad/s: {cycles} cycles");
        }
    }

    /// The shaders' drifts (noise units per second, on the 64-cell lattice): whole periods per wrap.
    #[test]
    fn every_drift_moves_the_noise_a_whole_number_of_lattice_periods_per_wrap() {
        for v in [0.05f32, 0.02, -0.08, 0.2, -0.03, 0.06, 0.07, -0.04, -0.09, -0.05] {
            let periods = v * CLOCK_PERIOD / 64.0;
            assert!((periods - periods.round()).abs() < 0.01, "drift {v}: {periods} periods");
        }
    }
}

#[cfg(test)]
mod variant_tests {
    use super::*;

    /// The text a variant's `#if` blocks leave: the `#define`s (set by `variant_text`) decide each `#if NAME` (`#else`,
    /// `#endif` nest), and the directives are dropped. Only the forms the shader uses.
    fn preprocess(text: &str) -> String {
        let mut defined: std::collections::HashMap<String, bool> = std::collections::HashMap::new();
        let mut out = String::new();
        // Each open `#if`: (the enclosing block is live, this branch is taken).
        let mut stack: Vec<(bool, bool)> = Vec::new();
        let live = |s: &[(bool, bool)]| s.last().is_none_or(|&(p, c)| p && c);
        for line in text.lines() {
            let t = line.trim();
            if let Some(name) = t.strip_prefix("#if ") {
                let parent = live(&stack);
                // `A || B` is true when either define is set (the natural look's blocks share one noise reader).
                let cond = name.split("||").any(|n| defined.get(n.trim()).copied().unwrap_or(false));
                stack.push((parent, cond));
            } else if t == "#else" {
                let top = stack.last_mut().expect("#else without #if");
                top.1 = !top.1;
            } else if t == "#endif" {
                stack.pop().expect("#endif without #if");
            } else if let Some(rest) = t.strip_prefix("#define ") {
                let mut it = rest.split_whitespace();
                let name = it.next().expect("#define without a name");
                if live(&stack) {
                    defined.insert(name.to_string(), it.next().unwrap_or("1") != "0");
                }
            } else if live(&stack) {
                out.push_str(line);
                out.push('\n');
            }
        }
        assert!(stack.is_empty(), "unclosed #if");
        out
    }

    const GROUND: Variant = Variant { mediump: false, live: false, water: false, overlay: false, mist: false, cheap: false, edges: false, tone: false, paths: false, detail: false };
    const OVERLAY_LIVE_MIST: Variant = Variant { mediump: false, live: true, water: true, overlay: true, mist: true, cheap: false, edges: false, tone: false, paths: false, detail: false };

    #[test]
    fn the_ground_pass_holds_the_land_only() {
        let t = preprocess(&variant_text(GROUND));
        for gone in ["discard;", "texture2D(Noise", "texture2D(Bank", "texture2D(Flow", "wnoise(", "vnoise(", "ripple(", "mix(c, Sky", "Edge.x", "texture2D(Water", "shore_foam("] {
            assert!(!t.contains(gone), "the ground pass still holds `{gone}`");
        }
        assert!(t.contains("texture2D(Atlas"), "the ground is read from the atlas");
        assert!(t.contains("texture2D(Neighbours"), "the four codes are read from the neighbours texture");
    }

    #[test]
    fn the_overlay_holds_the_water_its_discard_and_the_fog() {
        let t = preprocess(&variant_text(OVERLAY_LIVE_MIST));
        for kept in ["discard;", "texture2D(Noise", "texture2D(Bank", "shore_foam(", "vnoise(", "mix(c, Sky", "texture2D(Water"] {
            assert!(t.contains(kept), "the live overlay lacks `{kept}`");
        }
    }

    #[test]
    fn the_full_pass_without_live_water_has_no_live_code_and_no_discard() {
        let full = Variant { mediump: false, live: false, water: true, overlay: false, mist: false, cheap: false, edges: false, tone: false, paths: false, detail: false };
        let t = preprocess(&variant_text(full));
        assert!(t.contains("texture2D(Water"), "the water stage is drawn");
        for gone in ["discard;", "texture2D(Noise", "texture2D(Flow", "shore_foam(", "wnoise(", "vnoise(", "Edge.x"] {
            assert!(!t.contains(gone), "the plain full pass still holds `{gone}`");
        }
    }

    /// The variant of a key's bits (one flag per bit, `Variant::key`'s order).
    fn of_bits(bits: u16) -> Variant {
        Variant {
            mediump: bits & 1 != 0,
            live: bits & 2 != 0,
            water: bits & 4 != 0,
            overlay: bits & 8 != 0,
            mist: bits & 16 != 0,
            cheap: bits & 32 != 0,
            edges: bits & 64 != 0,
            tone: bits & 128 != 0,
            paths: bits & 256 != 0,
            detail: bits & 512 != 0,
        }
    }

    #[test]
    fn the_detail_block_is_out_unless_its_flag_is_set() {
        let plain = preprocess(&variant_text(GROUND));
        for gone in ["det_land(", "det_px", "det_offset(", "DetAmp > 0.0", "NatWarp;"] {
            assert!(!plain.contains(gone), "the default ground holds `{gone}`");
        }
        let detail = preprocess(&variant_text(Variant { detail: true, ..GROUND }));
        assert!(detail.contains("det_offset(p)") && detail.contains("mod(px + det_px * det_land(code), Tile)") && detail.contains("DetAmp > 0.0"), "the detail block is in");
        assert!(detail.contains("float nat_noise(") && !detail.contains("nat_weights(p, f, k)"), "the anti-tiling reads the noise alone");
    }

    #[test]
    fn the_natural_blocks_are_out_unless_their_flag_is_set() {
        let plain = preprocess(&variant_text(GROUND));
        for gone in ["Nat", "nat_"] {
            assert!(!plain.contains(gone), "the default ground holds `{gone}`");
        }
        let edges = preprocess(&variant_text(Variant { edges: true, ..GROUND }));
        assert!(edges.contains("float nat_noise(") && edges.contains("nat_weights(p, f, k)") && !edges.contains("nat_land("), "the edges alone: the bend, no tone");
        let tone = preprocess(&variant_text(Variant { tone: true, ..GROUND }));
        assert!(tone.contains("float nat_noise(") && tone.contains("nat_land(k.x)") && !tone.contains("nat_weights("), "the tone alone: the tint, no bend");
    }

    #[test]
    fn every_variant_text_is_fully_assembled() {
        for bits in 0u16..512 {
            let v = of_bits(bits);
            let v = Variant { water: v.water || v.live || v.overlay, ..v };
            let t = variant_text(v);
            assert!(!t.contains("@CP@") && !t.contains("@SHARP_UV@") && !t.contains("// @HOLIDAY@"), "{v:?}: a placeholder is left");
            assert!(t.starts_with("#version 100\n#define LIVE_WATER "), "{v:?}: the defines follow the version line");
            assert_eq!(t.contains("mediump vec3 ground"), v.mediump, "{v:?}: the precision");
        }
    }

    #[test]
    fn variant_keys_are_distinct() {
        let mut seen = std::collections::HashSet::new();
        for bits in 0u16..512 {
            let v = of_bits(bits);
            assert!(seen.insert(v.key()), "{v:?}: a key repeats");
        }
    }
}

#[cfg(test)]
mod natural_tests {
    use super::*;

    #[test]
    fn off_draws_no_natural_block() {
        let look = NaturalGround::Off.look();
        assert!(!look.edges && !look.tone);
    }

    #[test]
    fn soft_is_the_edges_with_the_ramp_and_no_tone() {
        let look = NaturalGround::Soft.look();
        assert!(look.edges && !look.tone, "edges on, tone off");
        assert_eq!(look.tune.h, 0.5, "the ramp's half-width");
        assert_eq!(look.tune.s, 0.30, "the land's bend");
        assert_eq!(look.tune.shore, 0.15, "the shore's bend");
    }

    #[test]
    fn the_detail_block_is_on_in_soft_and_strong_with_no_phase_offset() {
        assert!(NaturalGround::Soft.look().detail && NaturalGround::Strong.look().detail, "both levels have the block");
        assert!(!NaturalGround::Off.look().detail, "off has no block");
        assert_eq!(NaturalGround::Soft.look().tune.warp, 0.0, "no phase offset in «Мягко»: it smeared the grass");
        assert_eq!(NaturalGround::Strong.look().tune.warp, 0.0, "no phase offset in «Сильно»");
        assert_eq!(NaturalGround::Soft.look().tune.fine, 0.0, "no grain in «Мягко»");
        assert!(NaturalGround::Strong.look().tune.fine > 0.0, "the grain in «Сильно»");
    }

    #[test]
    fn strong_adds_the_shore_limit_and_the_meadow_tone() {
        let look = NaturalGround::Strong.look();
        assert!(look.edges && look.tone, "edges and tone on");
        assert_eq!(look.tune.shore, 0.25, "the shore's bend");
        assert_eq!(look.tune.h, 0.5);
        assert_eq!(look.tune.s, 0.30);
        assert_eq!(look.tune.tone, 0.15, "the tone's amplitude");
        assert_eq!(look.tune.tone_period, 12.0, "the tone's period in cells");
    }

    #[test]
    fn the_setting_defaults_to_off() {
        assert_eq!(NaturalGround::default(), NaturalGround::Off);
    }
}


#[cfg(test)]
mod holiday_tests {
    use super::*;
    use razdor::dt::gfx::TERRAIN_TEXTURES;

    #[test]
    fn the_codes_name_the_classes_the_snow_table_is_about() {
        let name = |c: u8| TERRAIN_TEXTURES[c as usize];
        for c in [0, 1, 2] {
            assert!(name(c).contains("Water") || name(c).contains("Shallow"), "{c}: {}", name(c));
        }
        assert_eq!(name(4), "Road.lit");
        for c in [5, 6, 7] {
            assert!(["LowLand.lit", "land.lit", "plain.lit"].contains(&name(c)), "{c}: {}", name(c));
        }
        for c in [8, 9] {
            assert!(["Swamp.lit", "DeepSwamp.lit"].contains(&name(c)), "{c}: {}", name(c));
        }
        assert_eq!(name(10), "Desert.lit");
        assert_eq!(name(14), "Snow.lit");
        assert_eq!(name(15), "Ice.lit");
    }

    #[test]
    fn open_land_gets_full_snow_and_swamp_and_sand_less() {
        for c in [5u8, 6, 7] {
            assert_eq!(snow_amount(c), 1.0, "open land {c}");
        }
        for c in [8u8, 9] {
            assert_eq!(snow_amount(c), 0.6, "swamp {c}");
        }
        assert_eq!(snow_amount(10), 0.5, "desert");
        assert_eq!(snow_amount(13), 0.5, "dust, as the desert");
        assert_eq!(snow_amount(12), 0.5, "stony soil");
    }

    #[test]
    fn snow_and_ice_are_already_white_and_roads_stay_bare() {
        assert_eq!(snow_amount(14), 0.0, "snow is already white");
        assert_eq!(snow_amount(15), 0.0, "ice is already white");
        assert_eq!(snow_amount(4), 0.0, "roads stay readable");
    }

    #[test]
    fn water_is_not_snow_and_fire_or_ash_gets_none() {
        for c in [0u8, 1, 2] {
            assert_eq!(snow_amount(c), 0.0, "water {c} is iced by the shader, not snowed");
        }
        assert_eq!(snow_amount(3), 0.0, "flame land");
        assert_eq!(snow_amount(11), 0.0, "scorched ground");
    }

    #[test]
    fn a_code_past_the_standard_table_gets_no_snow() {
        assert_eq!(snow_amount(16), 0.0);
        assert_eq!(snow_amount(255), 0.0, "a mod's code past the table");
    }

    #[test]
    fn every_amount_is_a_fraction() {
        for c in 0..=255u8 {
            let a = snow_amount(c);
            assert!((0.0..=1.0).contains(&a), "code {c}: {a}");
        }
    }
}

/// CPU time of each pure part of [`TerrainLayer::cells`] on the real map «Другой берег» (run with `RAZDOR_DT_DIR` set,
/// `--ignored --nocapture`). The texture uploads need a GL context and are not timed.
#[cfg(test)]
mod cells_timing {
    use super::*;
    use std::time::Instant;

    #[test]
    #[ignore = "timing only: RAZDOR_DT_DIR, cargo test --profile fasttest --lib ui::terrain::cells_timing -- --ignored --nocapture"]
    fn cells_cpu_parts_timing_other_shore() {
        use razdor::rules::content::{Content, HeroClass};
        use razdor::rules::game::Game;
        let Some(dir) = std::env::var_os(razdor::dt::install::ENV_VAR) else { return };
        let dt = razdor::dt::install::DtInstall::load(std::path::Path::new(&dir)).unwrap();
        let m = dt.maps.iter().find(|m| m.name == "Другой берег").expect("the map");
        let s = m.load().unwrap();
        let g = Game::from_scenario(std::sync::Arc::new(Content::from_dt(&dt)), &s, HeroClass::Knight);
        let map = &g.world.map;
        let codes = map.surface_codes();
        let (w, h) = (map.w as u32, map.h as u32);
        let flow = razdor::rules::flow::flow_field(map);
        let field: &[(f32, f32)] = if flow.len() == codes.len() { &flow } else { &[] };
        let reps = 5;
        let time = |name: &str, f: &mut dyn FnMut()| {
            let mut best = f64::MAX;
            for _ in 0..reps {
                let t = Instant::now();
                f();
                best = best.min(t.elapsed().as_secs_f64() * 1000.0);
            }
            eprintln!("{name}: {best:.2} ms (best of {reps})");
        };
        let speed = if field.is_empty() { Vec::new() } else { crate::ui::water::river_speed(codes, (w, h), field) };
        let bank = crate::ui::water::bank_distance(codes, (w, h));
        let wide = crate::ui::water::wide_water(&bank, (w, h));
        let safe = road_bake::safe_cells(codes, w, h);
        let baked = road_bake::bake_for_map(codes, w, h);
        time("code texels (rgba)", &mut || { let _: Vec<u8> = codes.iter().flat_map(|&c| code_texel(c)).collect(); });
        time("neighbour_texels", &mut || { let _ = neighbour_texels(codes, w, h); });
        time("river_speed", &mut || { if !field.is_empty() { let _ = crate::ui::water::river_speed(codes, (w, h), field); } });
        time("river_speed_from (bank and wide given)", &mut || { if !field.is_empty() { let _ = crate::ui::water::river_speed_from(&bank, &wide, field); } });
        time("flow_texels", &mut || { let _ = flow_texels(codes, field, &speed); });
        time("bank_distance", &mut || { let _ = crate::ui::water::bank_distance(codes, (w, h)); });
        time("wide_water + map edge", &mut || {
            let wide = crate::ui::water::wide_water(&bank, (w, h));
            let _: Vec<bool> = wide.iter().enumerate().map(|(i, &wd)| wd && !is_map_edge(i, w, h)).collect();
        });
        time("safe_cells", &mut || { let _ = road_bake::safe_cells(codes, w, h); });
        time("bank_texels", &mut || { let _ = bank_texels(&bank, &wide, &safe); });
        time("bake_for_map", &mut || { let _ = road_bake::bake_for_map(codes, w, h); });
        if let Some(b) = &baked {
            time("paths_texels", &mut || { let _ = paths_texels(&b.dist); });
        }
        time("weather::mask_texels", &mut || { let _ = crate::ui::weather::mask_texels(codes, false); });
        let (biome, lowland) = crate::ui::weather::mask_texels(codes, false);
        time("weather::mask_boxes", &mut || { let _ = crate::ui::weather::mask_boxes(&biome, &lowland, w as usize); });
        time("weather::map_seed", &mut || { let _ = crate::ui::weather::map_seed(w, h, codes); });
        eprintln!("map {w}x{h}, flow field {}", if field.is_empty() { "none" } else { "on" });
    }
}
