//! The map's light follows the time of day (Razdor's, «Освещение», off by default). Style only: the
//! light is a tint over the drawn map and additive glows at the towns and the armies. No rule,
//! fog, path or save reads it.
//!
//! The sun's elevation `e` is a sine of the hour (1 at noon, -1 at midnight). Brightness `s` is a
//! smooth step of `e`, so the night keeps a floor and the day is the original's colours (only noon
//! is exactly plain). Warmth `w` is a bell around dawn and dusk.

use razdor::local;
use serde::{Deserialize, Serialize};
use std::cell::Cell;

/// The light of one frame: a tint multiplied over the map, and the glows' strength (0 by day).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Light {
    pub tint: [f32; 3],
    pub glow: f32,
}

/// The night's colour (blue), and the dawn and dusk warmth (per channel, at full warmth).
const NIGHT: [f32; 3] = [0.50, 0.58, 0.82];
const WARM: [f32; 3] = [1.0, 0.80, 0.58];

fn smoothstep(a: f32, b: f32, x: f32) -> f32 {
    let t = ((x - a) / (b - a)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

/// The sun at `hour` (0..24, fractional; 0 is midnight, 12 noon): its elevation `e` (a sine of the
/// hour), the brightness `s` (a smooth step of `e`) and the dawn and dusk warmth `w` (a bell).
fn sun(hour: f32) -> (f32, f32, f32) {
    let e = (std::f32::consts::TAU * (hour - 6.0) / 24.0).sin();
    let s = smoothstep(-0.3, 1.0, e);
    let w = (-((e - 0.08) / 0.20).powi(2)).exp();
    (e, s, w)
}

/// The light at `hour` (0..24, fractional; 0 is midnight, 12 noon).
pub fn light_at(hour: f32) -> Light {
    let (e, s, w) = sun(hour);
    let mut tint = [0.0; 3];
    for c in 0..3 {
        let base = lerp(NIGHT[c], 1.0, s);
        tint[c] = (base * lerp(1.0, WARM[c], w * 0.7)).clamp(0.0, 1.0);
    }
    Light { tint, glow: 1.0 - smoothstep(-0.15, 0.20, e) }
}

/// The share of the daylight at `hour` (0..1) that the cloud shadows keep (`cloud_shadow`): 1 by day, 0 at
/// night, eased over dusk and dawn. The same sun's sine as the light: full while the sine is 0.3 or more,
/// none at -0.3 or less. Continuous over the hours (it wraps at midnight).
pub fn shade_at(hour: f32) -> f32 {
    let (e, _, _) = sun(hour);
    smoothstep(-0.3, 0.3, e)
}

/// «Ровная яркость» (`Settings::map_steady`): the tint's luminance is held at this at every hour. Above
/// about 0.71 the night's blue channel must clip at 1 (its own ratios would push it past 1), so the night
/// gives up some of its blue. At 0.85 it still reads blue (about 0.75, 0.87, 1.0), and the day is 15 %
/// under the original's plain noon. Higher, the night turns grey; lower, the day is dim.
pub const STEADY_LUMA: f32 = 0.85;

/// The luminance weights of the tint (Rec. 709).
const LUMA_W: [f32; 3] = [0.2126, 0.7152, 0.0722];

/// The luminance of a colour (`LUMA_W`).
fn luma(c: [f32; 3]) -> f32 {
    LUMA_W[0] * c[0] + LUMA_W[1] * c[1] + LUMA_W[2] * c[2]
}

/// `rgb` rescaled so its luminance is `target`, its channel ratios (its hue) kept. A channel pushed past
/// 1 is clamped, and the luminance it loses is made up on the channels that can still take it (an equal
/// step each, up to three rounds). A black colour stays as it is.
pub fn steady_rgb(rgb: [f32; 3], target: f32) -> [f32; 3] {
    let l = luma(rgb);
    if l <= 1e-6 {
        return rgb;
    }
    let mut c = rgb.map(|x| x * target / l);
    for _ in 0..3 {
        c = c.map(|x| x.clamp(0.0, 1.0));
        let residual = target - luma(c);
        if residual.abs() < 1e-7 {
            break;
        }
        let free: Vec<usize> = (0..3).filter(|&i| if residual > 0.0 { c[i] < 1.0 } else { c[i] > 0.0 }).collect();
        let weight: f32 = free.iter().map(|&i| LUMA_W[i]).sum();
        if free.is_empty() || weight <= 0.0 {
            break;
        }
        for i in free {
            c[i] += residual / weight;
        }
    }
    c.map(|x| x.clamp(0.0, 1.0))
}

/// The light with its tint held at `STEADY_LUMA` (the glows are left as they are).
pub fn steady_light(light: Light) -> Light {
    Light { tint: steady_rgb(light.tint, STEADY_LUMA), glow: light.glow }
}

/// The sky's colour by day, at night (moonlight) and at dawn and dusk (per channel, at full warmth).
const SKY_DAY: [f32; 3] = [0.55, 0.70, 0.85];
const SKY_NIGHT: [f32; 3] = [0.45, 0.52, 0.70];
const SKY_WARM: [f32; 3] = [0.95, 0.70, 0.45];

/// The sky's colour at `hour`: the day's blended toward the night's by the sun's brightness, and
/// toward the dawn and dusk warmth by the same bell as the light's tint.
pub fn sky_at(hour: f32) -> [f32; 3] {
    let (_, s, w) = sun(hour);
    let mut sky = [0.0; 3];
    for c in 0..3 {
        let base = lerp(SKY_NIGHT[c], SKY_DAY[c], s);
        sky[c] = lerp(base, SKY_WARM[c], w * 0.7);
    }
    sky
}

/// The moon's elevation in radians, which casts the night's shadow (`casts_at`).
const MOON_ELEV: f32 = 0.6;

/// The painted shadows' factor at `hour` (`ShadowK` in the lit pass): 0.55 at night, 1.15 at a low sun
/// (dawn and dusk), 1.0 at a high one; it is the painted shadows that deepen toward dusk and fade at night.
pub fn shadow_k_at(hour: f32) -> f32 {
    let (e, _, _) = sun(hour);
    let up = e.clamp(0.0, 1.0);
    // 1 by day (the sun up), 0 at night (the moon). The blend runs over the sun's sine from -0.5 to 0.
    let day = smoothstep(-0.5, 0.0, e);
    lerp(0.55, lerp(1.15, 1.0, smoothstep(0.3, 1.0, up)), day)
}

/// The shadows (`Settings::map_shadows`, «Тени»): the original's painted ones (the default), or
/// cast by the sun in real time (`casts_at`; the sprites' painted shadows are removed).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum ShadowMode {
    #[default]
    Painted,
    Sun,
}

/// A cast shadow of one light: its direction on the map (a unit vector, x east, y south: away from
/// the light), its length per unit of height (the cotangent of the elevation, clamped) and its alpha
/// at full light (0 when the light is down).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Cast {
    pub dir: [f32; 2],
    pub len: f32,
    pub alpha: f32,
}

/// The sun's shadow and the moon's at one hour (`casts_at`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Casts {
    pub sun: Cast,
    pub moon: Cast,
}

/// The sun's shadow alpha at full light (by day), fading through the dusk.
const SUN_ALPHA: f32 = 0.9;
/// The moon's shadow alpha, from dusk to dawn.
const MOON_ALPHA: f32 = 0.15;
/// The shortest and the longest shadow per unit of height (the dawn's cap, `perf-analysis`).
const LEN_MIN: f32 = 0.25;
const LEN_MAX: f32 = 2.6;
/// The moon's bearing toward the light: fixed in the south-west (x east, y south).
const MOON_BEARING: [f32; 2] = [-std::f32::consts::FRAC_1_SQRT_2, std::f32::consts::FRAC_1_SQRT_2];

/// The sun's bearing toward the light at `hour` (unit, x east, y south): east at 6:00, south at 12:00,
/// west at 18:00, so the shadows point away from it (west at 6:00, north at noon, east at 18:00).
fn sun_bearing(hour: f32) -> [f32; 2] {
    let a = std::f32::consts::TAU * (hour - 6.0) / 24.0;
    [a.cos(), a.sin()]
}

/// The shadow sun's elevation at `hour` (radians): a stylised arc, 12° at dawn and dusk (and the night),
/// 40° at noon, so the shadows are long in the morning and afternoon and short at midday. Separate from
/// the tint's curve (`sun`).
fn shadow_elevation(hour: f32) -> f32 {
    let day = (std::f32::consts::PI * (hour - 6.0) / 12.0).sin().max(0.0);
    (12.0 + 28.0 * day).to_radians()
}

/// The shadow length per unit of height at an elevation: its cotangent, clamped to the cap.
fn cast_len(elev: f32) -> f32 {
    (1.0 / elev.tan()).clamp(LEN_MIN, LEN_MAX)
}

/// The moon's weight at `hour`: 0 by day, 1 from 20:00 to 5:00, ramps over 19:00 to 20:00 and 5:00
/// to 6:00 (the dawn). Continuous over the day's wrap at midnight.
fn night_weight(hour: f32) -> f32 {
    let h = if hour < 12.0 { hour + 24.0 } else { hour };
    smoothstep(19.0, 20.0, h) * (1.0 - smoothstep(29.0, 30.0, h))
}

/// The cast shadows at `hour` (0..24, fractional). The sun's: away from the sun's bearing, its length
/// from its elevation (`shadow_elevation`), alpha by day and fading through the dusk
/// (`e` below 0.1 of the sine). The moon's: fixed in the south-west, alpha from dusk to dawn.
pub fn casts_at(hour: f32) -> Casts {
    let (e, _, _) = sun(hour);
    let toward = sun_bearing(hour);
    let sun_cast = Cast {
        dir: [-toward[0], -toward[1]],
        len: cast_len(shadow_elevation(hour)),
        alpha: SUN_ALPHA * smoothstep(-0.12, 0.1, e),
    };
    let moon_cast = Cast {
        dir: [-MOON_BEARING[0], -MOON_BEARING[1]],
        len: cast_len(MOON_ELEV),
        alpha: MOON_ALPHA * night_weight(hour),
    };
    Casts { sun: sun_cast, moon: moon_cast }
}

// The hour of the last frame that had the light on (`None` when it was off or not yet drawn).
local! {
    static LAST_HOUR: Cell<Option<f32>> = Cell::new(None);
}

/// The sky's colour for the water (`terrain`'s `Sky`): the light's hour when the light is on, the
/// day's colour otherwise. With «Ровная яркость» the sky keeps the day's brightness and only its hue
/// changes (the water it lies on does not flash either).
pub fn sky_rgb() -> [f32; 3] {
    match LAST_HOUR.get() {
        Some(h) if steady() => steady_rgb(sky_at(h), luma(SKY_DAY)),
        Some(h) => sky_at(h),
        None => SKY_DAY,
    }
}

/// The hour in -12..12 that is the shortest way from `from` to `to` (on the 24 h circle).
fn signed_gap(from: f32, to: f32) -> f32 {
    (to - from + 12.0).rem_euclid(24.0) - 12.0
}

/// Hours a second the shown hour may move toward the game's over a jump (a gap over `FOLLOW_GAP`).
const EASE_RATE: f32 = 24.0;
/// A gap up to this many hours is followed at once. The game clock runs on in small steps while the army
/// travels (a few hours a second in the snapshots), and a proportional ease trailed behind it by a fraction
/// of an hour, so the light and the shadows came on late; the steps are followed as they come instead.
const FOLLOW_GAP: f32 = 1.0;

/// The shown hour moved toward `target`, the shortest way round the day (`dt` in seconds). A gap of up to
/// `FOLLOW_GAP` is followed at once; a larger one (a jump) is moved toward at `EASE_RATE` hours a second, so
/// dusk does not become night in one frame; a gap over 6 h (a load) snaps to the target.
pub fn ease_hour(shown: f32, target: f32, dt: f32) -> f32 {
    let d = signed_gap(shown, target);
    if d.abs() > 6.0 || d.abs() <= FOLLOW_GAP {
        return target.rem_euclid(24.0);
    }
    (shown + d.signum() * (EASE_RATE * dt.max(0.0)).min(d.abs())).rem_euclid(24.0)
}

/// The setting «Освещение» (`Settings::map_light`): off, the game's clock, a real-time day
/// cycle, or a fixed hour.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub enum LightMode {
    #[default]
    Off,
    GameClock,
    Cycle,
    Fixed,
}

impl LightMode {
    /// The next mode in the settings row: Off, game clock, cycle, fixed hour, Off.
    pub fn next(self) -> LightMode {
        match self {
            LightMode::Off => LightMode::GameClock,
            LightMode::GameClock => LightMode::Cycle,
            LightMode::Cycle => LightMode::Fixed,
            LightMode::Fixed => LightMode::Off,
        }
    }
}

/// The settings the drawing takes in every frame.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Prefs {
    mode: LightMode,
    /// Real minutes per game day in `Cycle`.
    cycle_minutes: u32,
    /// The hour in `Fixed`.
    fixed_hour: u32,
    shadows: ShadowMode,
    quality: super::lights::Quality,
}

local! {
    static PREFS: Cell<Prefs> = Cell::new(Prefs { mode: LightMode::Off, cycle_minutes: 24, fixed_hour: 18, shadows: ShadowMode::Painted, quality: super::lights::Quality::High });
    /// `RAZDOR_LIGHT_QUALITY=high|medium|low` (a snapshot's quality, read once): it wins over the setting.
    static ENV_QUALITY: Option<super::lights::Quality> = std::env::var("RAZDOR_LIGHT_QUALITY").ok().and_then(|s| super::lights::Quality::parse(&s));
    /// `RAZDOR_SHADOWS=sun|painted` (a snapshot's shadows, read once): it wins over the settings.
    static ENV_SHADOWS: Option<ShadowMode> = std::env::var("RAZDOR_SHADOWS").ok().and_then(|s| match s.trim() {
        "sun" => Some(ShadowMode::Sun),
        "painted" => Some(ShadowMode::Painted),
        _ => None,
    });
    /// `RAZDOR_STEADY=1|0` (a snapshot's «Ровная яркость», read once): it wins over the setting.
    static ENV_STEADY: Option<bool> = std::env::var("RAZDOR_STEADY").ok().and_then(|s| match s.trim() {
        "1" => Some(true),
        "0" => Some(false),
        _ => None,
    });
    /// «Ровная яркость» (`Settings::map_steady`), taken in every frame by `set_steady`.
    static STEADY: Cell<bool> = Cell::new(false);
    /// The hour the game-clock mode shows, eased toward the game's (`None` until the first frame).
    static SHOWN_HOUR: Cell<Option<f32>> = Cell::new(None);
    /// `RAZDOR_LIGHT_HOUR` (a snapshot's fixed hour, read once): it wins over the settings.
    static ENV_HOUR: Option<f32> = std::env::var("RAZDOR_LIGHT_HOUR").ok().and_then(|s| s.trim().parse::<f32>().ok());
    /// The trailer's `clock hold` (`ui::trailer`): the game-clock mode keeps this hour for the whole shot.
    static HOLD: Cell<Option<f32>> = Cell::new(None);
    /// A trailer run's timed hour (`set_sweep`): the held hour is shown at once and the casts follow it.
    static SWEEP: Cell<bool> = Cell::new(false);
}

/// A trailer run's timed hour (`ui::trailer`): the held hour is shown at once (no easing) and the cast
/// shadows follow the hour continuously (`casts_at`) instead of stepping once an hour. Never set in play.
pub fn set_sweep(on: bool) {
    SWEEP.set(on);
}

/// Holds the game-clock mode's hour at `hour` (a trailer run's `clock hold`), or `None` to let the clock run.
/// Only the light reads it: the game's own time runs on.
pub fn set_hold(hour: Option<f32>) {
    HOLD.set(hour.map(|h| h.rem_euclid(24.0)));
}

/// Takes the settings «Освещение», «Тени» and «Качество света» in (every frame).
pub fn set_prefs(mode: LightMode, cycle_minutes: u32, fixed_hour: u32, shadows: ShadowMode, quality: super::lights::Quality) {
    PREFS.set(Prefs { mode, cycle_minutes, fixed_hour, shadows, quality });
}

/// Takes the setting «Ровная яркость» in (every frame, next to `set_prefs`).
pub fn set_steady(on: bool) {
    STEADY.set(on);
}

/// Whether the light's brightness is held at every hour: `RAZDOR_STEADY` when set, else the setting.
pub fn steady() -> bool {
    ENV_STEADY.with(|e| *e).unwrap_or(STEADY.get())
}

/// The light at `hour` as the settings take it: with «Ровная яркость» its tint is held at `STEADY_LUMA`.
fn lit(hour: f32) -> Light {
    let light = light_at(hour);
    if steady() { steady_light(light) } else { light }
}

/// The point lights' quality in effect: `RAZDOR_LIGHT_QUALITY` when set, else the setting.
pub fn quality() -> super::lights::Quality {
    ENV_QUALITY.with(|e| *e).unwrap_or(PREFS.get().quality)
}

/// The shadows in effect: `RAZDOR_SHADOWS` when set, else the setting.
pub fn shadow_mode() -> ShadowMode {
    ENV_SHADOWS.with(|e| *e).unwrap_or(PREFS.get().shadows)
}

/// Seconds without a look's frame after which the look counts as left (the map was left or another loaded).
const LOOK_GAP: f64 = 1.0;

local! {
    /// The look's shown hour, eased toward its target (None until the look's first frame).
    static LOOK_SHOWN: Cell<Option<f32>> = Cell::new(None);
    /// The real time of the last frame that had the look (`-inf` when none).
    static LOOK_AT: Cell<f64> = Cell::new(f64::NEG_INFINITY);
}

/// A map's `[look]` holds its own hour: the look's light is drawn while the map is shown and the look
/// has an hour, whatever «Освещение» and «Ровная яркость» say.
/// The light of a map with a `[look]` hour (`hour`, the look's, `real_secs` the wall clock, `dt` the frame's
/// length): eased from the last look's hour like the game clock, and not held to «Ровная яркость». The
/// settings are not changed. `RAZDOR_LIGHT_HOUR` still wins. A look not drawn for `LOOK_GAP` starts again.
pub fn frame_light_look(hour: f32, real_secs: f64, dt: f32) -> Light {
    if real_secs - LOOK_AT.get() > LOOK_GAP {
        LOOK_SHOWN.set(None);
    }
    LOOK_AT.set(real_secs);
    let target = ENV_HOUR.with(|h| *h).unwrap_or(hour).rem_euclid(24.0);
    let shown = LOOK_SHOWN.get().map_or(target, |h| ease_hour(h, target, dt));
    LOOK_SHOWN.set(Some(shown));
    LAST_HOUR.set(Some(shown));
    light_at(shown)
}

/// Whether the map's look holds the light this frame (`frame_light_look` ran a moment ago).
pub fn look_active() -> bool {
    crate::ui::clock::now() - LOOK_AT.get() <= LOOK_GAP
}

/// Drops the look's light: the next frame starts from the settings (and a look starts at its value at once).
pub fn forget_look() {
    LOOK_SHOWN.set(None);
    LOOK_AT.set(f64::NEG_INFINITY);
}

/// The light of this frame, or None when it is off (the frame is then drawn as before).
/// `game_hour` is the game's hour of day, `real_secs` the wall clock, `dt` the frame's length.
pub fn frame_light(game_hour: f32, real_secs: f64, dt: f32) -> Option<Light> {
    if let Some(h) = ENV_HOUR.with(|h| *h) {
        LAST_HOUR.set(Some(h.rem_euclid(24.0)));
        return Some(lit(h.rem_euclid(24.0)));
    }
    let prefs = PREFS.get();
    let hour = match prefs.mode {
        LightMode::Off => {
            LAST_HOUR.set(None);
            return None;
        }
        LightMode::GameClock => {
            let held = HOLD.get();
            let game_hour = held.unwrap_or(game_hour);
            let shown = match SHOWN_HOUR.get() {
                _ if SWEEP.get() && held.is_some() => game_hour.rem_euclid(24.0),
                Some(h) => ease_hour(h, game_hour, dt),
                None => game_hour.rem_euclid(24.0),
            };
            SHOWN_HOUR.set(Some(shown));
            shown
        }
        LightMode::Cycle => {
            let day_secs = f64::from(prefs.cycle_minutes.max(1)) * 60.0;
            ((real_secs / day_secs * 24.0).rem_euclid(24.0)) as f32
        }
        LightMode::Fixed => (prefs.fixed_hour % 24) as f32,
    };
    LAST_HOUR.set(Some(hour));
    Some(lit(hour))
}

/// The hour the lighting shows this frame, when the lighting is on (`frame_light`); None otherwise.
pub fn shown_hour() -> Option<f32> {
    LAST_HOUR.get()
}

/// The painted shadows' factor of this frame (`shadow_k_at` the hour `frame_light` just set; 0 in Sun mode,
/// where the sun casts them instead), None when the light is off. Call it after `frame_light` in the same frame.
pub fn frame_shadow_k() -> Option<f32> {
    let hour = LAST_HOUR.get()?;
    Some(if shadow_mode() == ShadowMode::Sun { 0.0 } else { shadow_k_at(hour) })
}

/// The sun's form shading of this frame (Sun mode, in day): the share of a face turned away from the sun that
/// takes the shadow tone (0.35 low sun, 0.15 at noon), and the direction toward the sun on the ground (unit,
/// x east, y south). None with the painted shadows, at night, or with the light off.
pub fn form_sun() -> Option<(f32, [f32; 2])> {
    let hour = LAST_HOUR.get()?;
    if shadow_mode() != ShadowMode::Sun {
        return None;
    }
    let (e, _, _) = sun(hour);
    let day = smoothstep(-0.05, 0.1, e);
    if day <= 0.0 {
        return None;
    }
    let k = day * lerp(0.40, 0.20, e.clamp(0.0, 1.0));
    Some((k, sun_bearing(hour)))
}

/// The cast shadows of this frame (`casts_stepped` the hour `frame_light` just set), None unless
/// `sun_shadows_on`.
pub fn frame_casts() -> Option<Casts> {
    let hour = LAST_HOUR.get()?;
    (shadow_mode() == ShadowMode::Sun).then(|| if SWEEP.get() { casts_at(hour) } else { casts_stepped(hour) })
}

/// The cast shadows at a shown hour with their geometry stepped to the whole hour: the direction and the
/// length are those of `floor(hour)`, so the shadows move once an hour and are the same all through it.
/// Only the alpha follows the hour (the sky's curve is continuous, `casts_at`).
pub fn casts_stepped(hour: f32) -> Casts {
    let now = casts_at(hour);
    let step = casts_at(hour.floor());
    Casts {
        sun: Cast { dir: step.sun.dir, len: step.sun.len, alpha: now.sun.alpha },
        moon: Cast { dir: step.moon.dir, len: step.moon.len, alpha: now.moon.alpha },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lum(t: [f32; 3]) -> f32 {
        0.299 * t[0] + 0.587 * t[1] + 0.114 * t[2]
    }

    #[test]
    fn noon_is_plain_and_bright() {
        let noon = light_at(12.0);
        for c in noon.tint {
            assert!((c - 1.0).abs() < 1e-3, "noon tint {c}");
        }
        assert!(noon.glow < 0.01);
    }

    #[test]
    fn midnight_glows_fully() {
        assert!(light_at(0.0).glow > 0.99);
    }

    #[test]
    fn night_keeps_a_floor_of_light() {
        for i in 0..96 {
            let h = i as f32 * 0.25;
            let l = lum(light_at(h).tint);
            assert!(l >= 0.55, "hour {h}: luminance {l}");
        }
    }

    #[test]
    fn dusk_is_warmer_than_night() {
        // The warmth is a bell round e = 0.08 (about 18:00): there the red keeps most of its
        // share (r/b near 0.9), while the night's blue leaves r/b near 0.6. The formula's warmth
        // at 19:00 is already faded, so the test looks at the dusk's peak.
        let dusk = light_at(18.0).tint;
        let night = light_at(1.0).tint;
        assert!(dusk[0] / dusk[2] > 0.85, "dusk r/b {}", dusk[0] / dusk[2]);
        assert!(dusk[0] / dusk[2] > night[0] / night[2] + 0.2);
    }

    #[test]
    fn night_is_blue() {
        let t = light_at(1.0).tint;
        assert!(t[2] > t[0], "night tint {t:?}");
    }

    #[test]
    fn adjacent_quarter_hours_change_little() {
        // The steepest step is at dawn and dusk (about 0.08 a channel in a quarter hour, from the
        // warmth bell); the test allows that and no more.
        let mut prev = light_at(0.0).tint;
        for i in 1..=96 {
            let t = light_at(i as f32 * 0.25).tint;
            for c in 0..3 {
                assert!((t[c] - prev[c]).abs() < 0.1, "hour {}: channel {c} jumps", i as f32 * 0.25);
            }
            prev = t;
        }
    }

    #[test]
    fn ease_wraps_the_short_way() {
        // A jump of 2 h across midnight: the first step is toward the target, not back round the day.
        let eased = ease_hour(23.0, 1.0, 0.01);
        assert!(eased > 23.0 && eased < 24.0, "eased to {eased}, not back round the day");
    }

    #[test]
    fn ease_follows_the_clock_without_lag_and_moves_a_jump_over_a_few_frames() {
        // A clock running 3 h a second (a travel): the shown hour is the game's at every frame.
        let mut shown = 9.0;
        for i in 1..=120 {
            let game = 9.0 + 3.0 * i as f32 / 60.0;
            shown = ease_hour(shown, game, 1.0 / 60.0);
            assert!((shown - game).abs() < 1e-4, "frame {i}: shown {shown}, game {game}");
        }
        // A 4 h jump (not a load) is moved toward, not made in one frame, and it arrives within half a second.
        let first = ease_hour(10.0, 14.0, 1.0 / 60.0);
        assert!(first > 10.0 && first < 14.0, "one frame: {first}");
        let mut h = 10.0;
        for _ in 0..30 {
            h = ease_hour(h, 14.0, 1.0 / 60.0);
        }
        assert!((h - 14.0).abs() < 1e-4, "after half a second: {h}");
    }

    #[test]
    fn the_sun_shadows_follow_the_game_clock_frame_by_frame() {
        set_prefs(LightMode::GameClock, 24, 18, ShadowMode::Sun, crate::ui::lights::Quality::High);
        // The clock runs on from 9:00 to 11:00 in quarter-hour steps: each frame's shadows are the ones of that hour.
        for i in 0..=40 {
            let game = 9.0 + i as f32 * 0.05;
            frame_light(game, 0.0, 1.0 / 60.0);
            assert_eq!(frame_casts(), Some(casts_stepped(game)), "frame {i}: the shadows of {game} h");
        }
        assert_ne!(casts_at(9.0).sun.len, casts_at(11.0).sun.len, "the shadows change over the two hours");
        set_prefs(LightMode::Off, 24, 18, ShadowMode::Painted, crate::ui::lights::Quality::High);
    }

    #[test]
    fn the_shadow_geometry_steps_once_an_hour_and_the_alpha_follows_the_hour() {
        let base = casts_stepped(10.0);
        for i in 0..10 {
            let h = 10.0 + i as f32 * 0.099;
            assert_eq!(casts_stepped(h).sun.dir, base.sun.dir, "{h} h: the direction holds through the hour");
            assert_eq!(casts_stepped(h).sun.len, base.sun.len, "{h} h: the length holds through the hour");
            assert_eq!(casts_stepped(h).moon.dir, base.moon.dir, "{h} h: the moon's direction holds too");
        }
        let next = casts_stepped(11.0);
        assert!(next.sun.len != base.sun.len && next.sun.dir != base.sun.dir, "the next hour steps the geometry");
        for h in [10.0, 10.5, 10.99] {
            assert!((casts_stepped(h).sun.alpha - casts_at(h).sun.alpha).abs() < 1e-6, "{h} h: the alpha is the hour's own");
        }
    }

    #[test]
    fn ease_snaps_on_a_long_jump() {
        assert_eq!(ease_hour(2.0, 15.0, 0.016), 15.0);
        assert_eq!(ease_hour(20.0, 3.0, 0.016), 3.0);
    }

    #[test]
    fn ease_converges() {
        let mut h = 0.0;
        for _ in 0..600 {
            h = ease_hour(h, 12.0, 1.0 / 60.0);
        }
        assert!((h - 12.0).abs() < 1e-3, "converged to {h}");
    }

    #[test]
    fn the_sky_is_the_day_colour_at_noon_and_blue_at_night() {
        let noon = sky_at(12.0);
        for (c, d) in noon.iter().zip(SKY_DAY) {
            assert!((c - d).abs() < 1e-3, "noon sky {noon:?}");
        }
        let night = sky_at(1.0);
        assert!(night[2] > night[0], "night sky {night:?}");
    }

    #[test]
    fn the_dusk_sky_is_warmer_than_the_night_sky() {
        let dusk = sky_at(18.0);
        let night = sky_at(1.0);
        assert!(dusk[0] / dusk[2] > night[0] / night[2] + 0.2, "dusk {dusk:?} night {night:?}");
    }

    #[test]
    fn the_sky_is_the_day_colour_with_the_light_off_and_the_light_s_hour_on() {
        set_prefs(LightMode::Off, 24, 18, ShadowMode::Painted, crate::ui::lights::Quality::High);
        assert!(frame_light(12.0, 0.0, 0.016).is_none());
        assert_eq!(sky_rgb(), SKY_DAY, "lighting off: the day's colour");
        set_prefs(LightMode::Fixed, 24, 1, ShadowMode::Painted, crate::ui::lights::Quality::High);
        frame_light(12.0, 0.0, 0.016);
        assert_eq!(sky_rgb(), sky_at(1.0), "the light's hour");
        set_prefs(LightMode::Off, 24, 18, ShadowMode::Painted, crate::ui::lights::Quality::High);
        frame_light(12.0, 0.0, 0.016);
        assert_eq!(sky_rgb(), SKY_DAY);
    }

    #[test]
    fn modes_cycle_and_default_off() {
        assert_eq!(LightMode::default(), LightMode::Off);
        assert_eq!(LightMode::Off.next(), LightMode::GameClock);
        assert_eq!(LightMode::GameClock.next(), LightMode::Cycle);
        assert_eq!(LightMode::Cycle.next(), LightMode::Fixed);
        assert_eq!(LightMode::Fixed.next(), LightMode::Off);
    }

    #[test]
    fn off_draws_nothing_and_fixed_follows_the_setting() {
        set_prefs(LightMode::Off, 24, 18, ShadowMode::Painted, crate::ui::lights::Quality::High);
        assert!(frame_light(12.0, 0.0, 0.016).is_none());
        set_prefs(LightMode::Fixed, 24, 1, ShadowMode::Painted, crate::ui::lights::Quality::High);
        assert_eq!(frame_light(12.0, 0.0, 0.016), Some(light_at(1.0)));
        set_prefs(LightMode::Off, 24, 18, ShadowMode::Painted, crate::ui::lights::Quality::High);
    }

    #[test]
    fn cycle_runs_one_day_per_cycle_minutes() {
        set_prefs(LightMode::Cycle, 12, 18, ShadowMode::Painted, crate::ui::lights::Quality::High);
        // Half of a 12-minute day in: noon.
        let noon = frame_light(0.0, 6.0 * 60.0, 0.016).expect("cycle is on");
        assert_eq!(noon, light_at(12.0));
        set_prefs(LightMode::Off, 24, 18, ShadowMode::Painted, crate::ui::lights::Quality::High);
    }

    #[test]
    fn the_painted_shadows_deepen_at_low_sun_and_fade_at_night() {
        assert!((shadow_k_at(18.0) - 1.15).abs() < 1e-5, "dusk {}", shadow_k_at(18.0));
        assert!((shadow_k_at(1.0) - 0.55).abs() < 1e-5, "night {}", shadow_k_at(1.0));
        assert!((shadow_k_at(12.0) - 1.0).abs() < 1e-5, "noon shadows are the painted ones");
    }

    #[test]
    fn adjacent_quarter_hours_change_the_shadow_factor_little() {
        let mut prev = shadow_k_at(0.0);
        for i in 1..=96 {
            let h = i as f32 * 0.25;
            let k = shadow_k_at(h);
            assert!((k - prev).abs() < 0.15, "hour {h}: shadow factor jumps");
            prev = k;
        }
    }

    #[test]
    fn the_frame_shadow_factor_follows_the_frame_light() {
        set_prefs(LightMode::Off, 24, 18, ShadowMode::Painted, crate::ui::lights::Quality::High);
        frame_light(12.0, 0.0, 0.016);
        assert!(frame_shadow_k().is_none(), "lighting off: none");
        set_prefs(LightMode::Fixed, 24, 1, ShadowMode::Painted, crate::ui::lights::Quality::High);
        frame_light(12.0, 0.0, 0.016);
        assert_eq!(frame_shadow_k(), Some(shadow_k_at(1.0)));
        set_prefs(LightMode::Fixed, 24, 1, ShadowMode::Sun, crate::ui::lights::Quality::High);
        frame_light(12.0, 0.0, 0.016);
        assert_eq!(frame_shadow_k(), Some(0.0), "sun: the sun casts the shadows, none painted");
        set_prefs(LightMode::Off, 24, 18, ShadowMode::Painted, crate::ui::lights::Quality::High);
        frame_light(12.0, 0.0, 0.016);
        assert!(frame_shadow_k().is_none());
    }

    fn approx(a: [f32; 2], b: [f32; 2]) -> bool {
        (a[0] - b[0]).abs() < 1e-4 && (a[1] - b[1]).abs() < 1e-4
    }

    #[test]
    fn the_sun_casts_west_at_six_north_at_noon_and_east_at_eighteen() {
        // The shadow points away from the sun: the sun is east at 6:00, so the shadow is west.
        assert!(approx(casts_at(6.0).sun.dir, [-1.0, 0.0]), "6:00 {:?}", casts_at(6.0).sun.dir);
        assert!(approx(casts_at(12.0).sun.dir, [0.0, -1.0]), "noon {:?}", casts_at(12.0).sun.dir);
        assert!(approx(casts_at(18.0).sun.dir, [1.0, 0.0]), "18:00 {:?}", casts_at(18.0).sun.dir);
    }

    #[test]
    fn the_shadow_is_longer_in_the_morning_than_at_noon_and_capped() {
        assert!(casts_at(7.0).sun.len > casts_at(12.0).sun.len, "7:00 {} noon {}", casts_at(7.0).sun.len, casts_at(12.0).sun.len);
        for i in 0..96 {
            let h = i as f32 * 0.25;
            let len = casts_at(h).sun.len;
            assert!((LEN_MIN..=LEN_MAX).contains(&len), "hour {h}: length {len}");
        }
        assert!((casts_at(6.0).sun.len - LEN_MAX).abs() < 1e-5, "the dawn is capped at {LEN_MAX}");
    }

    #[test]
    fn the_shadow_sun_is_stylised_12_degrees_at_dawn_and_40_at_noon() {
        assert!((shadow_elevation(12.0).to_degrees() - 40.0).abs() < 1e-3, "noon {}", shadow_elevation(12.0).to_degrees());
        assert!((shadow_elevation(6.0).to_degrees() - 12.0).abs() < 1e-3, "dawn");
        assert!((shadow_elevation(18.0).to_degrees() - 12.0).abs() < 1e-3, "dusk");
        // Lengths: 10:00 about 1.4, noon about 1.2, and the dawn and dusk hit the cap.
        assert!((casts_at(10.0).sun.len - 1.36).abs() < 0.05, "10:00 length {}", casts_at(10.0).sun.len);
        assert!((casts_at(12.0).sun.len - 1.19).abs() < 0.05, "noon length {}", casts_at(12.0).sun.len);
        assert!((casts_at(7.0).sun.len - LEN_MAX).abs() < 1e-5, "7:00 length {}", casts_at(7.0).sun.len);
        assert!((casts_at(17.0).sun.len - LEN_MAX).abs() < 1e-5, "17:00 length {}", casts_at(17.0).sun.len);
    }

    #[test]
    fn the_sun_shadow_is_strong_by_day_and_gone_at_night() {
        assert!((casts_at(10.0).sun.alpha - SUN_ALPHA).abs() < 1e-5, "by day {}", casts_at(10.0).sun.alpha);
        assert!(casts_at(1.0).sun.alpha < 1e-5 && casts_at(23.0).sun.alpha < 1e-5, "the sun is down");
    }

    #[test]
    fn the_moon_casts_from_the_south_west_at_night_only() {
        let night = casts_at(23.0).moon;
        assert!((night.alpha - MOON_ALPHA).abs() < 1e-5, "23:00 moon alpha {}", night.alpha);
        // The moon is in the south-west, so its shadow points north-east, whatever the hour.
        assert!(approx(night.dir, [std::f32::consts::FRAC_1_SQRT_2, -std::f32::consts::FRAC_1_SQRT_2]), "{:?}", night.dir);
        assert!(casts_at(1.0).moon.alpha > 0.11 && casts_at(5.0).moon.alpha > 0.11, "from dusk to dawn");
        for h in [9.0, 12.0, 16.0, 18.0] {
            assert!(casts_at(h).moon.alpha < 1e-5, "{h}:00 the moon is not up");
        }
        assert!(casts_at(19.5).moon.alpha < MOON_ALPHA && casts_at(19.5).moon.alpha > 0.0, "the moon comes up over the dusk");
        assert!(casts_at(6.0).moon.alpha < 1e-5, "gone at dawn");
    }

    #[test]
    fn the_casts_change_little_from_one_quarter_hour_to_the_next_all_day() {
        let mut prev = casts_at(0.0);
        for i in 1..=96 {
            let h = i as f32 * 0.25;
            let c = casts_at(h);
            assert!((c.sun.dir[0] - prev.sun.dir[0]).abs() < 0.1 && (c.sun.dir[1] - prev.sun.dir[1]).abs() < 0.1, "hour {h}: sun bearing jumps");
            // The steepest step is the dawn's cotangent (about 0.4 a quarter hour, before the cap bites).
            assert!((c.sun.len - prev.sun.len).abs() < 0.5, "hour {h}: sun length jumps {} -> {}", prev.sun.len, c.sun.len);
            // The dusk fade runs the full alpha (0.9) over about an hour: a step is under 0.4 a quarter hour.
            assert!((c.sun.alpha - prev.sun.alpha).abs() < 0.4, "hour {h}: sun alpha jumps");
            assert!((c.moon.alpha - prev.moon.alpha).abs() < 0.06, "hour {h}: moon alpha jumps");
            prev = c;
        }
        // Midnight: 23:59 and 0:00 are the same night.
        let (late, early) = (casts_at(23.99), casts_at(0.0));
        assert!((late.moon.alpha - early.moon.alpha).abs() < 1e-3 && (late.sun.dir[0] - early.sun.dir[0]).abs() < 0.05);
    }

    #[test]
    fn the_sun_shadows_are_the_frame_s_only_in_the_sun_mode_with_the_light_on() {
        set_prefs(LightMode::Fixed, 24, 10, ShadowMode::Painted, crate::ui::lights::Quality::High);
        frame_light(12.0, 0.0, 0.016);
        assert!(frame_casts().is_none(), "painted: no sun shadows");
        assert_eq!(frame_shadow_k(), Some(shadow_k_at(10.0)), "painted: the painted shadows' factor");
        set_prefs(LightMode::Fixed, 24, 10, ShadowMode::Sun, crate::ui::lights::Quality::High);
        frame_light(12.0, 0.0, 0.016);
        assert_eq!(frame_casts(), Some(casts_at(10.0)));
        assert_eq!(frame_shadow_k(), Some(0.0), "sun: no painted shadows");
        set_prefs(LightMode::Off, 24, 10, ShadowMode::Sun, crate::ui::lights::Quality::High);
        frame_light(12.0, 0.0, 0.016);
        assert!(frame_casts().is_none() && frame_shadow_k().is_none(), "lighting off: nothing, shadows or not");
        set_prefs(LightMode::Off, 24, 18, ShadowMode::Painted, crate::ui::lights::Quality::High);
    }

    #[test]
    fn a_timed_sweep_shows_the_held_hour_at_once_and_casts_the_shadows_at_it() {
        set_prefs(LightMode::GameClock, 24, 18, ShadowMode::Sun, crate::ui::lights::Quality::High);
        set_hold(Some(10.5));
        frame_light(3.0, 0.0, 0.016);
        frame_light(3.0, 0.0, 0.016);
        assert_eq!(frame_casts(), Some(casts_stepped(10.5)), "without the sweep: the casts step once an hour");
        set_sweep(true);
        frame_light(3.0, 0.0, 0.016);
        assert_eq!(shown_hour(), Some(10.5), "the sweep shows the held hour with no easing");
        assert_eq!(frame_casts(), Some(casts_at(10.5)), "the sweep: the casts follow the hour");
        assert_ne!(casts_at(10.5).sun.dir, casts_stepped(10.5).sun.dir, "the fraction matters");
        set_sweep(false);
        set_hold(None);
        set_prefs(LightMode::Off, 24, 18, ShadowMode::Painted, crate::ui::lights::Quality::High);
    }

    #[test]
    fn the_shadow_mode_defaults_to_painted_and_survives_serialization() {
        assert_eq!(ShadowMode::default(), ShadowMode::Painted);
        let back: ShadowMode = serde_json::from_str(&serde_json::to_string(&ShadowMode::Sun).unwrap()).unwrap();
        assert_eq!(back, ShadowMode::Sun);
    }

    #[test]
    fn steady_rgb_hits_the_target_and_keeps_the_channels_in_range() {
        // A blue that would clip: the luminance it loses is made up on the other channels.
        for rgb in [[0.2, 0.2, 1.0], [0.5, 0.58, 0.82], [1.0, 0.8, 0.58], [0.55, 0.70, 0.85]] {
            for target in [0.3, 0.6, 0.85] {
                let s = steady_rgb(rgb, target);
                assert!(s.iter().all(|c| (0.0..=1.0).contains(c)), "{rgb:?} at {target}: {s:?}");
                assert!((luma(s) - target).abs() < 1e-4, "{rgb:?} at {target}: luminance {}", luma(s));
            }
        }
        assert_eq!(steady_rgb([0.0; 3], 0.85), [0.0; 3], "black stays black");
    }

    #[test]
    fn steady_light_holds_the_luminance_at_every_hour() {
        for i in 0..96 {
            let h = i as f32 * 0.25;
            let l = steady_light(light_at(h));
            assert!((luma(l.tint) - STEADY_LUMA).abs() <= 0.01, "hour {h}: luminance {}", luma(l.tint));
            assert_eq!(l.glow, light_at(h).glow, "hour {h}: the glows stay as they are");
        }
    }

    #[test]
    fn steady_light_keeps_the_hue_of_night_and_noon() {
        let night = steady_light(light_at(1.0)).tint;
        let noon = steady_light(light_at(12.0)).tint;
        // Noon is white at any brightness; the night stays blue (its red well under its blue).
        assert!(noon[0] / noon[2] > 0.99, "noon {noon:?}");
        assert!(night[0] / night[2] < 0.85, "night {night:?}");
        let dusk = steady_light(light_at(18.0)).tint;
        assert!(dusk[0] / dusk[2] > night[0] / night[2] + 0.1, "dusk {dusk:?} is warmer than the night {night:?}");
    }

    #[test]
    fn steady_off_leaves_the_light_as_it_was_and_on_holds_it_in_frames() {
        set_prefs(LightMode::Fixed, 24, 1, ShadowMode::Painted, crate::ui::lights::Quality::High);
        set_steady(false);
        assert_eq!(frame_light(12.0, 0.0, 0.016), Some(light_at(1.0)), "steady off: the light as before");
        assert_eq!(sky_rgb(), sky_at(1.0), "steady off: the sky as before");
        set_steady(true);
        assert_eq!(frame_light(12.0, 0.0, 0.016), Some(steady_light(light_at(1.0))), "steady on: the held light");
        // The sky keeps the day's brightness at every hour, only its hue moves. A 24-minute cycle puts the
        // hour at `real_secs / 60` exactly (no easing).
        set_prefs(LightMode::Cycle, 24, 18, ShadowMode::Painted, crate::ui::lights::Quality::High);
        for h in [0.0, 5.0, 7.0, 12.0, 18.0, 20.0] {
            frame_light(0.0, h * 60.0, 0.016);
            let sky = sky_rgb();
            assert!((luma(sky) - luma(SKY_DAY)).abs() < 1e-3, "hour {h}: the sky's luminance {}", luma(sky));
        }
        set_steady(false);
        set_prefs(LightMode::Off, 24, 18, ShadowMode::Painted, crate::ui::lights::Quality::High);
    }

    /// Drops the look and the light prefs back to off (the globals are per thread).
    fn reset_look() {
        forget_look();
        set_prefs(LightMode::Off, 24, 18, ShadowMode::Painted, crate::ui::lights::Quality::High);
    }

    #[test]
    fn the_look_starts_at_its_hour_at_once() {
        reset_look();
        // the look is drawn although the prefs say off
        assert_eq!(frame_light_look(10.0, 0.0, 0.016), light_at(10.0));
        assert_eq!(shown_hour(), Some(10.0));
        reset_look();
    }

    #[test]
    fn the_look_eases_to_a_new_hour_over_frames() {
        reset_look();
        frame_light_look(10.0, 0.0, 0.016);
        frame_light_look(14.0, 0.05, 0.05);
        let first = shown_hour().expect("the look is shown");
        assert!(first > 10.0 && first < 14.0, "eased to {first}");
        let mut t = 0.05;
        for _ in 0..200 {
            t += 0.05;
            frame_light_look(14.0, t, 0.05);
        }
        assert_eq!(shown_hour(), Some(14.0), "settled on the new hour");
        reset_look();
    }

    #[test]
    fn the_look_starts_again_after_a_gap() {
        reset_look();
        frame_light_look(10.0, 0.0, 0.016);
        // exactly LOOK_GAP later the look still counts: it eases on
        frame_light_look(14.0, LOOK_GAP, 0.05);
        assert!(shown_hour().expect("shown") < 14.0, "no gap yet");
        // a gap over LOOK_GAP: the new hour at once
        assert_eq!(frame_light_look(18.0, 2.0 * LOOK_GAP + 0.5, 0.05), light_at(18.0));
        assert_eq!(shown_hour(), Some(18.0));
        reset_look();
    }

    #[test]
    fn forget_look_starts_the_look_fresh() {
        reset_look();
        frame_light_look(10.0, 0.0, 0.016);
        frame_light_look(14.0, 0.05, 0.05);
        forget_look();
        frame_light_look(18.0, 0.1, 0.05);
        assert_eq!(shown_hour(), Some(18.0));
        reset_look();
    }

    #[test]
    fn the_look_leaves_the_light_prefs_alone() {
        reset_look();
        for mode in [LightMode::Off, LightMode::Fixed] {
            set_prefs(mode, 24, 1, ShadowMode::Sun, crate::ui::lights::Quality::High);
            set_steady(true);
            let before = PREFS.get();
            let steady_before = steady();
            frame_light_look(12.0, 0.0, 0.016);
            frame_light_look(6.0, 0.05, 0.05);
            forget_look();
            assert_eq!(PREFS.get(), before, "{mode:?}: prefs");
            assert_eq!(steady(), steady_before, "{mode:?}: steady");
        }
        set_steady(false);
        reset_look();
    }

    #[test]
    fn after_forget_look_the_light_is_what_the_prefs_say() {
        reset_look();
        frame_light_look(10.0, 0.0, 0.016);
        forget_look();
        assert!(frame_light(12.0, 0.0, 0.016).is_none(), "prefs off: no light");
        set_prefs(LightMode::Fixed, 24, 1, ShadowMode::Painted, crate::ui::lights::Quality::High);
        assert_eq!(frame_light(12.0, 0.0, 0.016), Some(light_at(1.0)));
        reset_look();
    }
}
