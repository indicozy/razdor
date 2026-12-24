//! The holiday look's frame on a marble window (`holiday::on()`, `Skin::Marble`, drawn by
//! `chrome::window_styled`): snow on the top edge and a string of blinking coloured lights under the
//! title. Style only. Each window draws its content after this, so the lights stay behind it.
//!
//! The snow is a picture made once (`SNOW`), tileable in x, with faded ends; the lights are two small
//! sprites (`LIGHTS`) and a wire. The sizes follow `chrome::k()`, the geometry and the blink are pure
//! functions (tested without a window).

use std::cell::RefCell;
use std::f32::consts::TAU;

use macroquad::prelude::*;
use razdor::local;

use super::{chrome, clock};

/// Logical px (`chrome::k()` units) of one tile of the snow, which repeats across the window.
const TILE: f32 = 280.0;
/// Logical px of the snow's faded end at each side.
const CAP: f32 = 16.0;
/// Logical px the snow overhangs each side of the window.
const OVER: f32 = 10.0;
/// Logical px of the snow above the edge; below it the drift hangs 1-6 px (`profile`).
const ABOVE: f32 = 10.0;
/// Logical px of the whole snow band (above and below the edge).
const SNOW_H: f32 = 16.0;
/// Texels per logical px of the snow picture.
const SUP: f32 = 2.0;
/// The right end over the close box (this many logical px in from the right edge) has no hanging
/// part, so the snow does not cover the box.
const CLOSE_ZONE: f32 = 26.0;
/// Logical px of wire per arc: about four bulbs per arc.
const ARC_W: f32 = 80.0;
/// Logical px the wire sags at the middle of an arc.
const SAG: f32 = 7.0;
/// Logical px from the wire down to a bulb's centre.
const BULB_DY: f32 = 3.0;
/// Logical px of a bulb's core (diameter) and of its glow (diameter).
const BULB_D: f32 = 6.0;
const GLOW_D: f32 = 22.0;
/// Where the four bulbs of an arc sit along it (fractions of the arc's width).
const BULB_T: [f32; 4] = [0.15, 0.4, 0.6, 0.85];
/// The bulbs' colours in turn: red, yellow, green, blue.
const COLORS: [[f32; 3]; 4] = [[1.0, 0.27, 0.24], [1.0, 0.80, 0.27], [0.31, 0.86, 0.43], [0.35, 0.63, 1.0]];
/// The wire: a thin dark green.
const WIRE: [f32; 3] = [0.08, 0.24, 0.14];
/// The blink's period in seconds, and the least a bulb dims to (`blink`).
const BLINK_PERIOD: f64 = 3.0;
const DIM: f32 = 0.45;

/// The snow's four pictures: the full band and the band above the edge only (over the close box),
/// each as a tile and as its faded end (the right end is drawn flipped).
#[derive(Clone)]
struct Snow {
    band: Texture2D,
    top: Texture2D,
    cap: Texture2D,
    cap_top: Texture2D,
}

local! {
    /// The snow's pictures, made at the first frame of the look.
    static SNOW: RefCell<Option<Snow>> = RefCell::new(None);
    /// The lights' sprites: the glow and the bulb.
    static LIGHTS: RefCell<Option<(Texture2D, Texture2D)>> = RefCell::new(None);
}

/// Draws the look's snow and lights on the window `r`, whose title strip ends at `strip_bottom`.
pub fn draw(r: Rect, strip_bottom: f32) {
    // On a phone the decoration takes the phone's dp when that is bigger, so a bulb stays a bulb.
    let k = chrome::k().max(super::display::dp_px().unwrap_or(0.0));
    SNOW.with(|c| {
        let mut c = c.borrow_mut();
        let snow = c.get_or_insert_with(make_snow);
        draw_snow(snow, r, k);
    });
    if !lights_fit(r.h, screen_height()) {
        return;
    }
    LIGHTS.with(|c| {
        let mut c = c.borrow_mut();
        let (glow, bulb) = c.get_or_insert_with(make_lights);
        draw_lights(glow, bulb, r, strip_bottom, k);
    });
}

/// The snow's height profile at logical x: how far it rises above the edge and hangs below it.
fn profile(x: f32) -> (f32, f32) {
    let p = TAU * x / TILE;
    let above = ABOVE * (0.76 + 0.15 * (2.0 * p + 0.7).sin() + 0.09 * (5.0 * p + 2.1).sin());
    let below = 3.7 + 1.4 * (3.0 * p + 1.3).sin() + 0.8 * (7.0 * p + 0.4).sin();
    (above, below)
}

/// The lights hang only in a small window (a question, a message). A big one (the settings, the maps' list)
/// starts its buttons right under the title: the lights behind them showed as specks.
pub fn lights_fit(window_h: f32, screen_h: f32) -> bool {
    window_h < 0.6 * screen_h
}

/// How many arcs of the string fit `width` px at scale `k` (at least one).
pub fn arc_count(width: f32, k: f32) -> usize {
    ((width / (ARC_W * k)).round() as usize).max(1)
}

/// The bulb's brightness factor, from `DIM` to 1, for the bulb number `index` at time `now` (seconds):
/// each bulb fades over `BLINK_PERIOD`, out of phase with the others.
pub fn blink(now: f64, index: usize) -> f32 {
    let s = (TAU as f64 * (now / BLINK_PERIOD + index as f64 * 0.37)).sin() as f32;
    let mid = (1.0 + DIM) / 2.0;
    mid + (1.0 - DIM) / 2.0 * s
}

/// The string's top-left wire point and the arc width: the string spans the window's inside, under
/// the title strip.
fn string_box(r: Rect, strip_bottom: f32, k: f32, arcs: usize) -> (f32, f32, f32) {
    let x0 = r.x + 6.0 * k;
    let aw = (r.w - 12.0 * k) / arcs as f32;
    (x0, strip_bottom + 2.0 * k, aw)
}

/// The sag of the wire at `t` along an arc (0 at its ends, `4 * SAG * k` at the middle).
fn sag(t: f32, k: f32) -> f32 {
    4.0 * SAG * k * t * (1.0 - t)
}

/// The centre of bulb `j` of arc `arc`, in px (pure: tested to lie inside the window).
pub fn bulb_at(r: Rect, strip_bottom: f32, k: f32, arcs: usize, arc: usize, j: usize) -> Vec2 {
    let (x0, y0, aw) = string_box(r, strip_bottom, k, arcs);
    let t = BULB_T[j];
    vec2(x0 + aw * (arc as f32 + t), y0 + sag(t, k) + BULB_DY * k)
}

fn make_snow() -> Snow {
    let band_w = (TILE * SUP) as usize;
    let cap_w = (CAP * SUP) as usize;
    Snow {
        band: texture(band_w, snow_pixels(band_w, CAP, true, false)),
        top: texture(band_w, snow_pixels(band_w, CAP, false, false)),
        cap: texture(cap_w, snow_pixels(cap_w, 0.0, true, true)),
        cap_top: texture(cap_w, snow_pixels(cap_w, 0.0, false, true)),
    }
}

/// The snow's RGBA picture, `w` texels wide: the profile at logical x = `offset` + column / `SUP`,
/// white at the top to pale blue at the bottom, the hanging part only when `below`, the drift
/// growing from nothing across the picture when `fade`.
fn snow_pixels(w: usize, offset: f32, below: bool, fade: bool) -> Vec<u8> {
    let h = (SNOW_H * SUP) as usize;
    let mut px = vec![0u8; w * h * 4];
    for xi in 0..w {
        let (above, under) = profile(xi as f32 / SUP + offset);
        // The end of the drift thins to a rounded tip.
        let thin = if fade { (xi as f32 / w as f32).sqrt() } else { 1.0 };
        let (above, under) = (above * thin, if below { under * thin } else { 0.0 });
        for yi in 0..h {
            let y = (yi as f32 + 0.5) / SUP - ABOVE;
            // The edge's own texel is partly covered: a soft outline.
            let cover = ((y + above) * SUP + 0.5).min((under - y) * SUP + 0.5).clamp(0.0, 1.0);
            if cover <= 0.0 {
                continue;
            }
            let f = ((y + above) / (above + under)).clamp(0.0, 1.0);
            let i = (yi * w + xi) * 4;
            px[i] = (250.0 - 62.0 * f) as u8;
            px[i + 1] = (253.0 - 46.0 * f) as u8;
            px[i + 2] = (255.0 - 20.0 * f) as u8;
            px[i + 3] = (255.0 * cover) as u8;
        }
    }
    px
}

fn make_lights() -> (Texture2D, Texture2D) {
    // The glow: a soft white disc, the tint sets its colour.
    let n = 32usize;
    let mut glow = vec![0u8; n * n * 4];
    // The bulb: a white disc with a brighter middle.
    let m = 16usize;
    let mut bulb = vec![0u8; m * m * 4];
    for (size, px, glow_kind) in [(n, &mut glow, true), (m, &mut bulb, false)] {
        for y in 0..size {
            for x in 0..size {
                let d = ((x as f32 + 0.5 - size as f32 / 2.0).hypot(y as f32 + 0.5 - size as f32 / 2.0)) / (size as f32 / 2.0);
                let (shade, alpha) = if glow_kind {
                    (1.0, (1.0 - d).max(0.0).powi(2))
                } else {
                    (1.0 - 0.3 * d, ((1.0 - d) / 0.25).clamp(0.0, 1.0))
                };
                let i = (y * size + x) * 4;
                px[i] = (255.0 * shade) as u8;
                px[i + 1] = (255.0 * shade) as u8;
                px[i + 2] = (255.0 * shade) as u8;
                px[i + 3] = (255.0 * alpha) as u8;
            }
        }
    }
    (texture(n, glow), texture(m, bulb))
}

fn texture(w: usize, px: Vec<u8>) -> Texture2D {
    let h = px.len() / (w * 4);
    Texture2D::from_rgba8(w as u16, h as u16, &px)
}

fn draw_snow(s: &Snow, r: Rect, k: f32) {
    let y = r.y - ABOVE * k;
    let h = SNOW_H * k;
    let left = r.x - OVER * k;
    let right = r.right() + OVER * k;
    let cap = CAP * k;
    let start = left + cap;
    let zone = (r.right() - CLOSE_ZONE * k).max(start);
    let end = (right - cap).max(zone);
    band(&s.band, start, zone, y, h, k, CAP);
    band(&s.top, zone, end, y, h, k, CAP + (zone - start) / k);
    piece(&s.cap, Rect::new(0.0, 0.0, CAP * SUP, SNOW_H * SUP), Rect::new(left, y, cap, h), false);
    piece(&s.cap_top, Rect::new(0.0, 0.0, CAP * SUP, SNOW_H * SUP), Rect::new(end, y, right - end, h), true);
}

/// Tiles `tex` from `x0` to `x1`, its logical phase at `x0` being `phase` (a tile's width repeats).
fn band(tex: &Texture2D, x0: f32, x1: f32, y: f32, h: f32, k: f32, phase: f32) {
    let wt = TILE * SUP;
    let mut u = phase.rem_euclid(TILE) * SUP;
    let mut x = x0;
    while x < x1 - 0.01 {
        let w = (x1 - x).min((wt - u) / SUP * k);
        let src = Rect::new(u, 0.0, w / k * SUP, SNOW_H * SUP);
        piece(tex, src, Rect::new(x, y, w, h), false);
        x += w;
        u = (u + w / k * SUP) % wt;
    }
}

fn piece(tex: &Texture2D, src: Rect, dst: Rect, flip: bool) {
    draw_texture_ex(
        tex,
        dst.x,
        dst.y,
        WHITE,
        DrawTextureParams { dest_size: Some(vec2(dst.w, dst.h)), source: Some(src), flip_x: flip, ..Default::default() },
    );
}

fn draw_lights(glow: &Texture2D, bulb: &Texture2D, r: Rect, strip_bottom: f32, k: f32) {
    let arcs = arc_count(r.w - 12.0 * k, k);
    let (x0, y0, aw) = string_box(r, strip_bottom, k, arcs);
    let now = clock::now();
    let wire = Color::new(WIRE[0], WIRE[1], WIRE[2], 1.0);
    let thick = (1.5 * k).max(1.0);
    for a in 0..arcs {
        let xs = x0 + aw * a as f32;
        let mut prev = vec2(xs, y0);
        for s in 1..=8 {
            let t = s as f32 / 8.0;
            let p = vec2(xs + aw * t, y0 + sag(t, k));
            draw_line(prev.x, prev.y, p.x, p.y, thick, wire);
            prev = p;
        }
    }
    for a in 0..arcs {
        for j in 0..BULB_T.len() {
            let c = bulb_at(r, strip_bottom, k, arcs, a, j);
            let idx = a * BULB_T.len() + j;
            let f = blink(now, idx);
            let [cr, cg, cb] = COLORS[idx % COLORS.len()];
            let g = GLOW_D * k;
            draw_texture_ex(
                glow,
                c.x - g / 2.0,
                c.y - g / 2.0,
                Color::new(cr, cg, cb, 0.8 * f),
                DrawTextureParams { dest_size: Some(vec2(g, g)), ..Default::default() },
            );
        }
    }
    for a in 0..arcs {
        for j in 0..BULB_T.len() {
            let c = bulb_at(r, strip_bottom, k, arcs, a, j);
            let idx = a * BULB_T.len() + j;
            let f = blink(now, idx);
            let [cr, cg, cb] = COLORS[idx % COLORS.len()];
            let d = BULB_D * k;
            draw_texture_ex(
                bulb,
                c.x - d / 2.0,
                c.y - d / 2.0,
                Color::new(cr * f, cg * f, cb * f, 1.0),
                DrawTextureParams { dest_size: Some(vec2(d, d)), ..Default::default() },
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn arcs_follow_the_width() {
        assert_eq!(arc_count(800.0, 1.0), 10);
        assert_eq!(arc_count(800.0, 2.0), 5);
        assert_eq!(arc_count(10.0, 1.0), 1);
        assert_eq!(arc_count(0.0, 1.0), 1);
    }

    #[test]
    fn a_big_window_has_no_lights() {
        assert!(lights_fit(200.0, 800.0));
        assert!(!lights_fit(580.0, 800.0));
    }

    #[test]
    fn blink_stays_between_dim_and_full() {
        for i in 0..40 {
            for step in 0..300 {
                let f = blink(step as f64 * 0.1, i);
                assert!((DIM - 1e-4..=1.0 + 1e-4).contains(&f), "blink {f} at {step} bulb {i}");
            }
        }
        // Out of phase: two bulbs at one moment are not both at the same brightness.
        assert!((blink(1.0, 0) - blink(1.0, 1)).abs() > 1e-3);
    }

    #[test]
    fn bulbs_lie_inside_the_window_under_the_strip() {
        for (w, k) in [(480.0, 1.0), (800.0, 1.0), (300.0, 2.75), (1200.0, 1.5)] {
            let r = Rect::new(100.0, 200.0, w, 300.0);
            let strip_bottom = r.y + 26.0 * k;
            let arcs = arc_count(r.w - 12.0 * k, k);
            for a in 0..arcs {
                for j in 0..BULB_T.len() {
                    let c = bulb_at(r, strip_bottom, k, arcs, a, j);
                    assert!(c.x > r.x && c.x < r.right(), "x {} in {w}", c.x);
                    assert!(c.y > strip_bottom && c.y < strip_bottom + 14.0 * k, "y {} at k {k}", c.y);
                }
            }
        }
    }

    #[test]
    fn snow_profile_is_periodic_and_in_range() {
        assert!((profile(0.0).0 - profile(TILE).0).abs() < 1e-4);
        assert!((profile(0.0).1 - profile(TILE).1).abs() < 1e-4);
        for i in 0..=TILE as usize {
            let (above, below) = profile(i as f32);
            assert!((5.0..=10.01).contains(&above), "above {above}");
            assert!((1.0..=6.01).contains(&below), "below {below}");
        }
    }
}
