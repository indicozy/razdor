//! The original's main menu (the 18:08 frame of the gameplay video): the burning ruins
//! (`Windows/Castle.lit`) over the whole screen, the silver "Времена Раздора" logo
//! (`Title_RUS.ugs`) with flames rising off its letters (`TitleFlame_RUS.lit`), one fire
//! (`MenuFlame.lit`) behind the whole column of buttons, and five oval buttons over it (`mb2.ugs`,
//! the last one pointed: silver frames round a violet marble middle) with the words of
//! `SMText_RUS.lit`; the button under the mouse turns gold. Razdor's own extras, the custom battle and the mods,
//! sit small in the bottom corners. Layout numbers are pixels of the 960×720 video, scaled by [`chrome::k`].

use std::cell::Cell;

use razdor::depth;
use razdor::frame_probe;
use razdor::local;
use crate::ui::input::{get_keys_pressed, is_mouse_button_down};
use macroquad::prelude::*;

use razdor::i18n::{self, n_, tr, Lang};
use razdor::trf;

use super::audio::{cue, Cue};
use super::daylight::{LightMode, ShadowMode};
use super::chrome::{self, Fx};
use super::keymap;
use super::minimap;
use super::window_layout;
use super::view25::{CameraTune, FIRST_TUNE, THIRD_TUNE};
use super::widgets::*;

/// What the player picked.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pick {
    NewGame,
    Load,
    Options,
    Authors,
    Exit,
    /// Razdor's custom battle (`ui::custom_battle`).
    Custom,
    /// Razdor's "Maps and mods" (`ui::hub_view`).
    Hub,
    /// The same window on its Mods tab: the last entry of the Mods link's list («Скачать моды…»).
    HubMods,
    /// Razdor Studio (`ui::studio`).
    #[cfg(feature = "studio")]
    Studio,
}

/// The five buttons, top to bottom, with the row of `SMText_RUS` holding their word.
const BUTTONS: [(Pick, &str); 5] = [
    (Pick::NewGame, n_("New game")),
    (Pick::Load, n_("Load")),
    (Pick::Options, n_("Options")),
    (Pick::Authors, n_("Authors")),
    (Pick::Exit, n_("Exit")),
];

/// Size of an oval button (video pixels): `mb2.ugs` drawn 1:1 at 1024×768.
const OVAL: Vec2 = Vec2::new(214.0, 112.0);

/// Centre y of landscape oval `i` (video px from the canvas top): the original's column
/// (232 + 92 · i). The ovals keep the original's size at every text size: their words are large
/// already, and grown ovals ran into each other and the foot lines.
fn button_centre(i: usize) -> f32 {
    232.0 + i as f32 * 92.0
}

/// A phone held upright (`upright_dp`): the buttons are this many times the landscape size,
/// in one column under the logo, and the links are chips at the bottom (the owner's choice,
/// 2026-10-26, mockup "A: ×1.6").
const PORTRAIT_SCALE: f32 = 1.6;
/// The smallest touch target of a phone's link, in dp.
const TOUCH_DP: f32 = 48.0;
/// A tile of the bottom bar held upright, in dp (the mockup's tiles, 64–72 dp tall).
const TILE_DP: f32 = 68.0;
/// The link tiles: the custom battle, the maps and mods, «Редактор» (a build with the studio), the
/// Discord and the Mods tile (`chip_links`); the bottom bar held upright, or the stack held sideways.
const LINKS: usize = if cfg!(feature = "studio") { 5 } else { 4 };
/// The bottom bar's margin at the screen's sides and the gap between its tiles, in dp.
const CHIP_MARGIN_DP: f32 = 12.0;
const CHIP_GAP_DP: f32 = 8.0;
/// The version label's text on a phone, in dp (its sp; the menu's other small texts are 12 sp and up).
const VERSION_PHONE_DP: f32 = 13.0;
/// The chosen mod's list (the title's link or its tile), its key in the popup lists.
const MOD_LIST: &str = "razdor:menu-mod";

// Final title-flame placement from the temporary development tuner.
const LOGO_FLAME_X: f32 = -16.0;
const LOGO_FLAME_Y: f32 = 12.0;
const LOGO_FLAME_WIDTH: f32 = 0.95;
const LOGO_FLAME_HEIGHT: f32 = 1.52;
const LOGO_FLAME_GLOW: f32 = 0.85;

/// «Фон меню» (`audio::Settings::menu_frame`, Razdor's; the contributor's change, merged with the owner's yes 2026-11-22): how the
/// menu's picture meets a screen of another shape. «Растянуто», the default, stretches it over the
/// whole screen as before; «Обрезано» keeps its proportions, fills the screen and cuts off what does
/// not fit, nearer the top (`MENU_CROP_TOP`), so the towers' roofs stay.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum MenuFrame {
    #[default]
    Stretched,
    Cropped,
}

impl MenuFrame {
    /// The other choice, on a click of the row.
    pub fn next(self) -> MenuFrame {
        match self {
            MenuFrame::Stretched => MenuFrame::Cropped,
            MenuFrame::Cropped => MenuFrame::Stretched,
        }
    }

    /// The row's value.
    pub fn label(self) -> &'static str {
        match self {
            MenuFrame::Stretched => tr("Stretched"),
            MenuFrame::Cropped => tr("Cropped"),
        }
    }
}

/// How far down the rows a cropped menu picture keeps (`chrome::crop_source`'s `top`): on a 16:9
/// screen the 512×512 `Castle.lit` shows its rows 30 to 318, the band picked by looking at the
/// picture (the towers' roofs stay; above them is only sky).
const MENU_CROP_TOP: f32 = 30.0 / 224.0;

local! {
    /// The menu's frame in use (`set_menu_frame`, from the settings every frame).
    static MENU_FRAME: Cell<MenuFrame> = const { Cell::new(MenuFrame::Stretched) };
}

/// Sets the menu picture's frame (`display::follow_settings`).
pub fn set_menu_frame(frame: MenuFrame) {
    MENU_FRAME.with(|f| f.set(frame));
}

/// The part of the menu's picture (`pic`: width, height) drawn over the `screen` (width, height) in
/// `frame`, in picture pixels; None draws the whole picture stretched over the screen. Stretched is
/// the frame as it always was: stretched, but a phone in portrait gets the centre
/// (`chrome::cover_source`).
fn menu_source(frame: MenuFrame, pic: (f32, f32), screen: (f32, f32)) -> Option<Rect> {
    match frame {
        MenuFrame::Stretched => chrome::cover_source(pic, screen),
        MenuFrame::Cropped => chrome::crop_source(pic, screen, MENU_CROP_TOP),
    }
}

/// A layer of the main menu, for its texture filter ([`layer_filter`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Layer {
    /// `Castle.lit`, the burning ruins.
    Background,
    /// `TitleFlame_RUS.lit`, the flames behind the logo's letters.
    TitleFlame,
    /// `MenuFlame.lit`, the fire behind the column of buttons.
    MenuFire,
    /// `Title_RUS.ugs`, the silver letters.
    Logo,
    /// `mb2.ugs`, the ovals' frames and marble.
    Frames,
    /// `SMText_RUS.lit`, the buttons' words.
    Words,
}

/// How the original filters each layer of its main menu (0x4c7774 and 0x4c7d40): stage 0's
/// MAGFILTER and MINFILTER are set to LINEAR at 0x4c77b4–0x4c77d6 for the background and the two
/// flames (drawn 0x4c77f2–0x4c7b9c), back to POINT at 0x4c7bab–0x4c7be1 for the logo's seven tiles
/// and the ovals' frames (0x4c7d40), and to LINEAR again at 0x4c7e65 for the words. LINEAR is drawn
/// plain bilinear, POINT with Razdor's sharp sampler (crisp texels, as POINT is, at uneven scales too).
fn layer_filter(layer: Layer) -> chrome::Filter {
    match layer {
        Layer::Background | Layer::TitleFlame | Layer::MenuFire | Layer::Words => chrome::Filter::Smooth,
        Layer::Logo | Layer::Frames => chrome::Filter::Sharp,
    }
}

/// The burning ruins over the whole screen, a little warmer where the fire glows, framed as the
/// settings say (`MenuFrame`), enlarged with Lanczos and sharpened (`menu_backdrop`). Not panned: the screen behind a panned title stays covered (`ui::pan`).
fn background() {
    super::pan::unpanned(|| match chrome::win("Castle") {
        Some(t) => {
            let (sw, sh) = (screen_width(), screen_height());
            let screen = Rect::new(0.0, 0.0, sw, sh);
            let pic = (t.width(), t.height());
            let src = menu_source(MENU_FRAME.with(|f| f.get()), pic, (sw, sh));
            // The picture enlarged with Lanczos and sharpened (the contributor's change, merged with the owner's yes 2026-11-22)
            // (`menu_backdrop`); until that is made, as the original filters it.
            let crop = src.unwrap_or(Rect::new(0.0, 0.0, pic.0, pic.1));
            if !super::menu_backdrop::show(crop, screen) {
                chrome::filtered(layer_filter(Layer::Background), || match src {
                    Some(src) => chrome::tex_src(&t, src, screen, WHITE),
                    None => chrome::tex(&t, screen, WHITE),
                });
            }
        }
        None => clear_background(Color::from_rgba(60, 30, 12, 255)),
    });
}

/// The current and next frame, and the blend between them, for a looping animation.
fn flame_phase(t: f64, fps: f64, frames: usize) -> (usize, usize, f32) {
    let phase = (t * fps).rem_euclid(frames as f64);
    let current = phase.floor() as usize;
    (current, (current + 1) % frames, phase.fract() as f32)
}

/// One cell of the 4×4 sheet of 128×128 flame frames (`MenuFlame.lit`), counted down the columns
/// as the original does (0x4c7a64–0x4c7ac5): frame `f` is column `f / 4`, row `f % 4`.
fn flame_frame(frame: usize) -> Rect {
    Rect::new((frame / 4) as f32 * 128.0, (frame % 4) as f32 * 128.0, 128.0, 128.0)
}

/// Cross-fades consecutive frames so the additive flame grows and dies away smoothly.
fn draw_flame_frames(
    texture: &Texture2D,
    t: f64,
    fps: f64,
    frames: usize,
    source: impl Fn(usize) -> Rect,
    dest: Rect,
    tint: Color,
) {
    frame_probe::time(frame_probe::Stage::MenuFlames, || {
        let (current, next, blend) = flame_phase(t, fps, frames);
        chrome::additive_filtered(layer_filter(Layer::TitleFlame), || {
            let mut current_tint = tint;
            current_tint.a *= 1.0 - blend;
            chrome::tex_src(texture, source(current), dest, current_tint);
            if blend > 0.0 {
                let mut next_tint = tint;
                next_tint.a *= blend;
                chrome::tex_src(texture, source(next), dest, next_tint);
            }
        });
    });
}

/// The logo, with the flames of `TitleFlame_RUS` (9 frames of the two words, one above the
/// other) licking up behind its letters.
fn logo() {
    let k = chrome::k();
    let w = 840.0 * k;
    let h = w * 128.0 / 896.0;
    // The letters sit left in the picture: the video shows them centred.
    let x = screen_width() / 2.0 - w / 2.0 + 25.0 * k;
    // Held upright, the logo sits over the column (`portrait_menu`); otherwise on the canvas.
    let y = upright_menu().map_or(chrome::canvas_top() + 50.0 * k, |m| m.logo_top);
    if let Some(fl) = chrome::win_fx("TitleFlame_RUS", Fx::Glow) {
        let fh = fl.height() / 9.0;
        let fw = fl.width() / 2.0;
        // Keep the flame frame's aspect ratio and centre it over the visible lettering.
        // The source frame follows the word's silhouette; centring lets it fill the whole
        // text shape while the silver logo drawn below stays legible on top.
        let base_w = w / 2.0;
        let base_h = base_w * fh / fw;
        let base_y = y + (h - base_h) / 2.0;
        // Let the glow extend past the logo's sides and top while keeping the bottom
        // aligned with the letter flames in the source art.
        let flame_w = base_w * LOGO_FLAME_WIDTH;
        let flame_h = base_h * LOGO_FLAME_HEIGHT;
        let flame_y = base_y + base_h - flame_h + LOGO_FLAME_Y * k;
        let t = crate::ui::clock::now();
        // The two words, each half of the sheet, over each half of the logo.
        for half in 0..2 {
            let dst_x = x + half as f32 * base_w - (flame_w - base_w) / 2.0 + LOGO_FLAME_X * k;
            let dst = Rect::new(dst_x, flame_y, flame_w, flame_h);
            draw_flame_frames(
                &fl,
                t,
                10.0,
                9,
                |frame| {
                    Rect::new(half as f32 * fw, frame as f32 * fh, fw, fh)
                },
                dst,
                Color::new(1.0, 0.55, 0.2, LOGO_FLAME_GLOW),
            );
        }
    }
    match chrome::win_ugs("Title_RUS") {
        Some(t) => chrome::filtered(layer_filter(Layer::Logo), || chrome::tex(&t, Rect::new(x, y, w, h), WHITE)),
        None => text_centered(tr("A time of discord"), screen_width() / 2.0, y + h * 0.7, 64.0 * k, chrome::SILVER),
    }
}

local! {
    /// The main menu item under the pointer at the last frame.
    static HOVERED: std::cell::Cell<Option<usize>> = const { std::cell::Cell::new(None) };
}

/// The original's one fire behind the whole column of buttons (`MenuFlame.lit`, loaded
/// 0x4dd965–0x4dd9c3, drawn 0x4c7a02–0x4c7b9c): x 312–712, y 150–740 of its 1024 × 768 screen. Its
/// buttons' centres there are 247.5 + 98.1 · i ([`button_centre`] / [`VIDEO_PER_ORIGINAL`]), so the
/// fire is 400 px wide on the column, from 97.5 px above the first centre to 100 px below the last.
const FIRE_W: f32 = 400.0;
const FIRE_ABOVE: f32 = 97.5;
const FIRE_BELOW: f32 = 100.0;
/// Video px per px of the original's 1024 × 768 screen.
const VIDEO_PER_ORIGINAL: f32 = 0.9375;
/// The fire's colour: the vertex colour 0x00FFA000 times the texture (stage 0's default `MODULATE`,
/// 0x4c78ff), added to what is below (`SRCALPHA` / `ONE`, 0x4c7864–0x4c78ae).
const FIRE_TINT: Color = Color::new(1.0, 160.0 / 255.0, 0.0, 1.0);

/// The fire's two frames at `t` seconds and how much of each is added (0x4c7a02–0x4c7a4b): frame
/// `(ms / 100) mod 16` and the next one (the 16th wraps to the first), cross-faded by
/// `a = (ms mod 100) · 128 / 100` (integer): vertex alpha `(128 − a) / 255` and `a / 255`. The stage's
/// alpha op is `BLENDDIFFUSEALPHA` over an opaque texture (`MenuFlame.lit` has no alpha plane) with
/// the default `ALPHAARG2 = CURRENT`, the vertex alpha `d` itself, so a frame is added at
/// `d + d · (1 − d)`, not `d`: up to 0.75 of a frame, about 0.88 of the two together mid-fade.
fn fire_frames(t: f64) -> (usize, usize, f32, f32) {
    let ms = (t * 1000.0).max(0.0) as u64;
    let frame = ((ms / 100) % 16) as usize;
    let a = (ms % 100 * 128 / 100) as f32;
    let added = |d: f32| d + d * (1.0 - d);
    (frame, (frame + 1) % 16, added((128.0 - a) / 255.0), added(a / 255.0))
}

/// The screen rect of the menu's fire for the column of `buttons` (as [`oval_rect`] gives them) at
/// `k` screen px per video px (the column's own: [`PORTRAIT_SCALE`] times more held upright): on
/// the column's centre, from above the first oval to below the last.
fn fire_rect(buttons: &[Rect], k: f32) -> Rect {
    let u = VIDEO_PER_ORIGINAL * k;
    let (first, last) = (buttons[0].center(), buttons[buttons.len() - 1].center());
    let top = first.y - FIRE_ABOVE * u;
    Rect::new(first.x - FIRE_W / 2.0 * u, top, FIRE_W * u, last.y + FIRE_BELOW * u - top)
}

/// The fire behind the menu's buttons: one for the column, drawn before the logo and the buttons
/// ([`backdrop_layers`]), so it never lies over a frame.
fn menu_fire() {
    let k = chrome::k() * upright_menu().map_or(1.0, |m| m.scale);
    let buttons: Vec<Rect> = (0..BUTTONS.len()).map(oval_rect).collect();
    if let Some(fl) = chrome::win_fx("MenuFlame", Fx::Glow) {
        let dst = fire_rect(&buttons, k);
        let (f, next, a, b) = fire_frames(crate::ui::clock::now());
        frame_probe::time(frame_probe::Stage::MenuFlames, || {
            chrome::additive_filtered(layer_filter(Layer::MenuFire), || {
                chrome::tex_src(&fl, flame_frame(f), dst, Color { a, ..FIRE_TINT });
                chrome::tex_src(&fl, flame_frame(next), dst, Color { a: b, ..FIRE_TINT });
            });
        });
    }
}

/// An oval button over the menu's fire ([`menu_fire`]): its picture (the frame and the marble middle,
/// gold under the mouse) and its word. Returns true when clicked.
fn oval(i: usize, label: &str, hot: Option<usize>) -> bool {
    let k = chrome::k() * upright_menu().map_or(1.0, |m| m.scale);
    let r = oval_rect(i);
    let c = r.center();
    let size = OVAL * k;
    let (hover, _down, pressed) = super::widgets::button_state(r, hot == Some(i));
    // The bell as the pointer comes onto an item (interface.md §4, 0x4b9b3c); leaving clears
    // the light.
    HOVERED.with(|h| {
        if hover && h.get() != Some(i) {
            h.set(Some(i));
            cue(Cue::MenuSelect);
        } else if !hover && h.get() == Some(i) {
            h.set(None);
        }
    });
    // `mb2.ugs`: the round oval on top, the pointed one (the last button) below. The marble middle
    // is in the picture (an ARGB 4444 texture, `gfx::UGS_TEXTURE_STILLS`), 11/15 opaque, drawn as the
    // original does ([`chrome::menu_frame`]): the fire shows through it, and the button under the
    // mouse is added to what is below, lighter.
    if let Some(t) = chrome::win_ugs("mb2") {
        let pointed = i + 1 == BUTTONS.len();
        let (src, dst) = oval_picture(c, k * VIDEO_PER_ORIGINAL, t.width(), t.height(), pointed);
        // The frames stay sharp (POINT, 0x4c7bab–0x4c7be1): `menu_frame` samples sharply.
        debug_assert_eq!(layer_filter(Layer::Frames), chrome::Filter::Sharp);
        chrome::menu_frame(|| chrome::tex_src(&t, src, dst, frame_colour(hover)));
    } else {
        draw_ellipse_lines(c.x, c.y, size.x / 2.0, size.y / 2.0, 0.0, 3.0, if hover { chrome::GOLD } else { chrome::SILVER });
    }
    // The holiday look only: its snow is bright under the buttons, and the hovered button's light
    // (added to the frame and to the word) turns it to white. A dark plate under the light keeps the
    // word readable there. Razdor's, not the original's: the original's backdrop is dark, so vanilla
    // draws nothing here.
    if hover && super::holiday::on() {
        chrome::multiply(|| draw_ellipse(c.x, c.y, size.x * 0.42, size.y * 0.42, 0.0, Color::new(0.55, 0.55, 0.55, 1.0)));
    }
    word(i, label, c, hover, k);
    if pressed {
        cue(Cue::MenuPress);
        return true;
    }
    false
}

/// The vertex colour of an oval's picture for [`chrome::menu_frame`] (0x4c7d40): white with the
/// texture's alpha kept, or, under the mouse, 0x00C4C4C4 with alpha 0, added to what is below.
fn frame_colour(hover: bool) -> Color {
    if hover {
        Color::new(196.0 / 255.0, 196.0 / 255.0, 196.0 / 255.0, 0.0)
    } else {
        WHITE
    }
}

/// A button's word colour, the vertex colour of its quad (0x4c7d40): 0x96AADC, under the mouse the
/// yellowish 0xE6E68C (0x4c7e22, 0x4c7dc5). The original adds it to what is below ([`word`]).
fn word_colour(hover: bool) -> Color {
    if hover {
        Color::from_rgba(0xE6, 0xE6, 0x8C, 255)
    } else {
        Color::from_rgba(0x96, 0xAA, 0xDC, 255)
    }
}

/// An English word (Razdor's: the original has only the Russian sheet) is drawn this much bigger
/// than the Russian words' capital height and widest width below.
const WORD_SCALE: f32 = 1.05;
/// The engraved words' capital height and the widest word's width (sheet pixels of
/// `SMText_RUS`: «Н» of «Новая Игра» is 16 rows, «Н» of «Настройки» 15; «Новая Игра» 124
/// columns): an English word is drawn as tall, and at most as wide.
const WORD_CAP: f32 = 15.5;
const WORD_WIDTH: f32 = 124.0;
/// The dark rim round an English word (video pixels).
const WORD_RIM: f32 = 1.5;
const WORD_EDGE: Color = Color::new(0.12, 0.05, 0.25, 0.8);

/// The original's word quad on its 1024 × 768 screen (loaded at 0x4dd6e1…, the loop over 0x65a2c0):
/// 138 × 25.875 px (0x48c4c0 with 0x41cf0000, 0x430a0000), its left 45 px and top 35 px inside the
/// oval's frame (x 442.5 against the frame's 397.5, y 234.5 + 98 · i against 199.5 + 98 · i), the
/// sheet's whole width and a band of 0.1875 of the texture's height per word. The texture is the
/// picture padded to a power of two (the frames' quad takes u 0.890625 of `mb2.ugs`, 228 of 256), so
/// for `SMText_RUS` (128 × 120 in a 128 × 128 texture) a band is 24 rows: the five words at rows 4,
/// 27, 51, 75 and 99 each sit in their own 24.
const ORIGINAL_WORD: (f32, f32, f32, f32) = (45.0, 35.0, 138.0, 25.875);
const ORIGINAL_WORD_BAND: f32 = 0.1875;

/// Where a button's word is drawn (row `i` of a `sheet` of (width, height) texels) for the button centred at
/// `c`, at `k` screen px per video px: (the band of the sheet, the screen rect), as the original's quad
/// ([`ORIGINAL_WORD`]): the frame's left and top as `oval_picture` places it (114 and 46 original px
/// from the centre), then the word's offset and size inside it.
fn word_quad(i: usize, c: Vec2, k: f32, sheet: (f32, f32)) -> (Rect, Rect) {
    let u = k * VIDEO_PER_ORIGINAL;
    let (dx, dy, w, h) = ORIGINAL_WORD;
    let dst = Rect::new(c.x - 114.0 * u + dx * u, c.y - 46.0 * u + dy * u, w * u, h * u);
    let band = (sheet.1 as u32).next_power_of_two() as f32 * ORIGINAL_WORD_BAND;
    (Rect::new(0.0, i as f32 * band, sheet.0, band), dst)
}

/// A button's word as the original draws it (0x4c7d40, after the frames): one quad of `SMText_RUS`
/// ([`word_quad`]), no rim, filtered LINEAR (0x4c7e65), the texture times the vertex colour
/// ([`word_colour`]) with vertex alpha 0 under `BLENDDIFFUSEALPHA` and `ONE / INVSRCALPHA`: added to
/// what is below. Without the Russian sheet (English) Razdor's engraved text, in the same colours.
fn word(i: usize, label: &str, c: Vec2, hover: bool, k: f32) {
    let color = word_colour(hover);
    match (i18n::lang() == Lang::Ru).then(|| chrome::win("SMText_RUS")).flatten() {
        Some(t) => {
            let (src, dst) = word_quad(i, c, k, (t.width(), t.height()));
            chrome::additive_filtered(layer_filter(Layer::Words), || chrome::tex_src(&t, src, dst, color));
        }
        None => {
            let box_ = (WORD_CAP * WORD_SCALE * k, WORD_WIDTH * WORD_SCALE * k);
            chrome::engraved_centered(label, c, box_, (WORD_RIM * k, (0.6 * k).max(1.0)), color, WORD_EDGE);
        }
    }
}

/// The Razdor players' Discord server, as the site links it (where the community shares the game).
pub(super) const DISCORD_INVITE: &str = "https://discord.gg/wmMksmWFDM";
/// Razdor's free itch.io page (the game's own page there, opened from the main menu on desktop).
pub(super) const ITCH_PAGE: &str = "https://indicozy.itch.io/razdor";
/// The illustrated install guide on the website (the pages of the gh-pages branch of the repo),
/// in Russian and in English: the not-found block's «How to install» picks by the interface language.
const INSTALL_GUIDE_RU: &str = "https://indicozy.github.io/razdor/install.html";
const INSTALL_GUIDE_EN: &str = "https://indicozy.github.io/razdor/install-en.html";

/// The install guide's page in the current interface language.
pub fn install_guide() -> &'static str {
    if razdor::i18n::lang() == razdor::i18n::Lang::Ru { INSTALL_GUIDE_RU } else { INSTALL_GUIDE_EN }
}

/// Opens `url` in the player's browser: `xdg-open`, `explorer` or `open` on desktop, an intent
/// on Android (`ui::android::open_url`), the app's `openURL` on iOS (`ui::mobile::open_url`).
pub fn open_link(url: &str) {
    #[cfg(target_os = "android")]
    super::android::open_url(url);
    #[cfg(target_os = "ios")]
    super::mobile::open_url(url);
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    razdor::update::open_in_browser(url);
}

/// Opens the folder `dir` in the system's file manager (Razdor's own, a player's request: the
/// Files app on iOS). True when it was handed to the system. Not on Android: there the Load window's
/// «Перенос…» exports and imports instead (`ui::transfer`), as the Files app cannot open the app's folder.
#[cfg(not(target_os = "android"))]
pub fn open_folder(dir: &std::path::Path) -> bool {
    let text = dir.to_string_lossy();
    #[cfg(target_os = "ios")]
    return super::mobile::open_folder(&text);
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    razdor::update::open_in_browser(&text)
}

/// A small text link (the Razdor extras) of text `size`. Returns true when clicked.
fn link(label: &str, x: f32, y: f32, right: bool, size: f32) -> bool {
    let w = measure(label, size).width;
    let x = if right { x - w } else { x };
    let (_, down, pressed) = super::widgets::button_state(Rect::new(x, y - size, w, size * 1.3), true);
    let color = if down { chrome::GOLD } else { Color::new(0.95, 0.88, 0.72, 0.85) };
    chrome::shadow_text(label, x, y, size, color);
    if pressed {
        cue(Cue::Button);
        return true;
    }
    false
}

/// The menu's ruins and logo without the buttons (behind the load and new-game windows).
pub fn backdrop() {
    draw_backdrop(false);
}

/// A layer of the title screens' backdrop.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Backdrop {
    Ruins,
    /// The holiday snow over the ruins, under the fire and the logo ([`weather::draw_menu_snow`]).
    Snow,
    /// The main menu's fire behind its buttons ([`menu_fire`]).
    MenuFire,
    Logo,
    Foot,
}

/// The backdrop's layers in drawing order, as the original's (the ruins 0x4c7834, the menu's fire
/// 0x4c7a02, the logo up to 0x4c7774; the buttons' frames after all of them, 0x4c7d40). Only the main
/// menu (`main_menu`) has the fire: under the logo, under every button. The snow is the main menu's
/// too, and only while the holiday look is on (`holiday`: the setting and the Christmas mod played) with
/// «Снегопад» on (`snowfall`).
fn backdrop_layers(main_menu: bool, holiday: bool, snowfall: bool) -> Vec<Backdrop> {
    [Backdrop::Ruins, Backdrop::Snow, Backdrop::MenuFire, Backdrop::Logo, Backdrop::Foot]
        .into_iter()
        .filter(|l| match l {
            Backdrop::Snow => main_menu && holiday && snowfall,
            Backdrop::MenuFire => main_menu,
            _ => true,
        })
        .collect()
}

fn draw_backdrop(main_menu: bool) {
    // The ruins, the logo and the foot are the interface's own: a title window's scale (set by
    // the window's frame, `window_layout::title_scale`) does not reach them.
    let _scale = super::display::enter_window_scale(None);
    // Timed for the other screens too (`ui::hub_view`, `new_game`, `saves`, ...): their stage lines name them.
    for layer in backdrop_layers(main_menu, super::holiday::on(), super::holiday::snowfall()) {
        match layer {
            Backdrop::Ruins => frame_probe::time(frame_probe::Stage::MenuBackground, background),
            // The snow is the map's snow pass: its cost is the menu's frame time.
            Backdrop::Snow => {
                let t = super::clock::now();
                let cheap = super::holiday::cheap();
                frame_probe::time(frame_probe::Stage::MenuBackground, || super::weather::draw_menu_snow(screen_width(), screen_height(), cheap, t));
            }
            Backdrop::MenuFire => menu_fire(),
            Backdrop::Logo => frame_probe::time(frame_probe::Stage::MenuLogo, logo),
            Backdrop::Foot => frame_probe::time(frame_probe::Stage::MenuWidgets, foot_lines),
        }
    }
}

/// The dots of the loader's spinning mark.
const SPIN_DOTS: usize = 8;

/// The loader's dot `i` of `n` at time `t` (seconds): the head turns about one dot in six a second,
/// and each dot behind it is fainter (0.2 to 1, pure).
pub fn spinner_alpha(i: usize, n: usize, t: f64) -> f32 {
    let n = n.max(1);
    let head = (t * 6.0).rem_euclid(n as f64) as f32;
    let behind = (i as f32 - head).rem_euclid(n as f32);
    1.0 - 0.8 * behind / n as f32
}

/// The loader in the bottom-left, a spinning mark and a short text, while a background job runs
/// (`holiday_start::loader_label`). It sits just above the bottom-left links (or the version line held
/// upright), so it covers nothing the menu has there. `phone`: the phone's dp; the text is 13 dp there.
fn loader(k: f32, phone: Option<f32>) {
    let Some(label) = super::holiday_start::loader_label() else { return };
    let t = super::clock::now();
    let ink = Color::new(0.92, 0.92, 0.92, 1.0);
    // The bottom-left links' top, and the text's height above it.
    let link = 18.0 * k * super::display::button_grow();
    let links_top = screen_height() - 22.0 * k - sideways_foot_extra(k) - link * 1.3;
    let (size, x, y) = match phone {
        Some(dp) => {
            let size = VERSION_PHONE_DP * dp;
            let safe = super::display::safe_area();
            match upright_menu() {
                // Held upright, the bottom-left holds the promo's picture and its caption: the loader
                // goes to the top-left, under the safe inset, where the menu has nothing.
                Some(_) => (size, safe.left + 16.0 * k, safe.top + 16.0 * k + size),
                None => {
                    let y = links_top - 0.6 * size;
                    (size, foot_x0(k, y, size, screen_height(), &safe), y)
                }
            }
        }
        None => (14.0 * k, 16.0 * k, links_top - 8.0 * k),
    };
    let r = size * 0.42;
    let (cx, cy) = (x + r, y - size * 0.35);
    for i in 0..SPIN_DOTS {
        let a = i as f32 / SPIN_DOTS as f32 * std::f32::consts::TAU;
        let alpha = spinner_alpha(i, SPIN_DOTS, t);
        draw_circle(cx + r * a.cos(), cy + r * a.sin(), size * 0.1, Color::new(ink.r, ink.g, ink.b, alpha));
    }
    let text = tr(label);
    super::dt_font::legacy_metrics_if(phone.is_some(), || chrome::shadow_text(text, x + 2.0 * r + size * 0.6, y, size, ink));
}

/// The server's status mark in the top-right corner (`razdor::server_status`): a coloured dot and a
/// short text, right-aligned under the safe inset. The top corner holds nothing else of the menu on
/// the desktop and the phones, and the bottom corners are taken by the loader, the version line, the
/// links and the promo. It is not a touch target. Snapshots draw it only when `RAZDOR_SERVER_STATUS`
/// forces a state, so the other shots stay as they are.
fn server_mark(k: f32, phone: Option<f32>) {
    use razdor::server_status::{self, Mark};
    let mark = match server_status::forced() {
        Some(m) => m,
        None if super::clock::is_snapshot() => return,
        None => {
            let phase = super::cloud_store::shared().map(|s| s.phase).unwrap_or_default();
            server_status::mark(razdor::remote_config::telemetry_allowed(), super::cloud_store::has_account(), phase)
        }
    };
    let green = Color::new(0.42, 0.86, 0.45, 1.0);
    let grey = Color::new(0.66, 0.66, 0.66, 1.0);
    let ink = Color::new(0.92, 0.92, 0.92, 1.0);
    let (text, dot) = match mark {
        Mark::Online => (tr("Server: online"), green),
        Mark::Offline => (tr("Server: no link"), grey),
        Mark::Off => (tr("Server: off"), grey),
        Mark::Unknown => return,
    };
    let (size, safe) = (
        match phone {
            Some(dp) => VERSION_PHONE_DP * dp,
            None => 14.0 * k,
        },
        super::display::safe_area(),
    );
    let r = size * 0.3;
    let top = safe.top + 16.0 * k;
    super::dt_font::legacy_metrics_if(phone.is_some(), || {
        let tw = measure(text, size).width;
        let right = screen_width() - safe.right - 16.0 * k;
        let x = right - tw - 2.0 * r - size * 0.6;
        let y = top + size;
        draw_circle(x + r, y - size * 0.35, r, dot);
        chrome::shadow_text(text, x + 2.0 * r + size * 0.6, y, size, ink);
    });
}

/// The menu's foot (4c7774): the version line (`[SpecialTexts] VerInfo`), small and white, on the
/// bottom row at the left.
fn foot_lines() {
    let k = chrome::k();
    let y = foot_y(k);
    let ink = Color::new(0.92, 0.92, 0.92, 1.0);
    let Some(dp) = super::display::dp_px() else {
        // The desktop's: 11 × k.
        if let Some(v) = chrome::ui_text("SpecialTexts", "VerInfo") {
            chrome::shadow_text(&v, 5.0 * k, y, 11.0 * k, ink);
        }
        return;
    };
    // On a phone the line is the version label's size (13 dp, a player's report: 11 × k was
    // unreadable). Held sideways the bottom-left corner's rounding can reach it: it starts past
    // the corner (`foot_x0`).
    let x0 = foot_x0(k, y, VERSION_PHONE_DP * dp, screen_height(), &super::display::safe_area());
    super::dt_font::legacy_metrics_if(true, || {
        if let Some(v) = chrome::ui_text("SpecialTexts", "VerInfo") {
            chrome::shadow_text(&v, x0, y, VERSION_PHONE_DP * dp, ink);
        }
    });
}

/// The baseline of the foot's bottom row: just above the chips held upright, else 4 × k above the bottom.
fn foot_y(k: f32) -> f32 {
    upright_menu().map_or(screen_height() - 4.0 * k, |m| m.foot_y)
}

/// The horizontal inset (px) of a circle of `radius` at `depth` px above its bottom edge: how far a
/// rounded bottom corner cuts into a row of text that high. 0 at `depth` >= `radius`, `radius` at 0.
fn corner_clearance(radius: f32, depth: f32) -> f32 {
    let depth = depth.max(0.0);
    if radius <= 0.0 || depth >= radius {
        return 0.0;
    }
    let d = radius - depth;
    radius - (radius * radius - d * d).max(0.0).sqrt()
}

/// Where the phone's foot text starts from the left (px): 5 × k, or, when the bottom-left corner's
/// rounding reaches the lines, past it (`corner_clearance`) and 4 × k more. `y` is the bottom row's
/// baseline and `size` its text size on a `sh`-high screen; `safe` is the screen's safe area.
fn foot_x0(k: f32, y: f32, size: f32, sh: f32, safe: &super::display::SafeArea) -> f32 {
    // The lowest glyph reaches a quarter of the size below the baseline.
    let depth = (sh - (y + 0.25 * size)).max(0.0);
    (5.0 * k).max(safe.left + corner_clearance(safe.corner_bl, depth) + 4.0 * k)
}

/// How much taller the phone's version text is than the desktop's 11 × k, held sideways (0 elsewhere):
/// the corner links and the version line above them lift by it, so the text stays clear of them.
fn sideways_foot_extra(k: f32) -> f32 {
    match super::display::dp_px() {
        Some(dp) if !super::window_layout::portrait() => (VERSION_PHONE_DP * dp - 11.0 * k).max(0.0),
        _ => 0.0,
    }
}

/// The dp of a phone held upright (its stacked menu), else None.
fn upright_dp() -> Option<f32> {
    super::display::dp_px().filter(|_| super::window_layout::portrait())
}

/// The five buttons in the landscape layout: the original's column (video geometry, 1:1 at
/// `k`, centred on a `sw` × `sh` screen; neighbouring ovals overlap by 20 px at Normal).
fn landscape_buttons(sw: f32, sh: f32, k: f32) -> [Rect; 5] {
    let top = chrome::centred_top(sw, sh, 720.0 * k);
    std::array::from_fn(|i| {
        let c = vec2(sw / 2.0, top + button_centre(i) * k);
        let size = OVAL * k;
        Rect::new(c.x - size.x / 2.0, c.y - size.y / 2.0, size.x, size.y)
    })
}

/// Where the two ovals of `mb2.ugs` (`w` × `h` texels) cut: the round one is rows `0..120`
/// (its body ends at row 96; rows 96..120 are empty) and the pointed one (the last button)
/// starts at row 120 with its top ornament. The half (`h / 2` = 125.5) cut the pointed one's
/// top rows off and drew them under the round oval, as a loose strip.
const MB2_SPLIT: f32 = 120.0;

/// The source and destination rects of an oval's picture, for the oval centred on `c`, at `s`
/// screen px per texel. The round oval's middle is 46 texels below the top of its piece. The
/// pointed one is drawn in the left 196 texels, and its body keeps the place the half cut gave
/// it (its piece top is `h / 2 - MB2_SPLIT` texels higher), so the landscape body is unchanged.
fn oval_picture(c: Vec2, s: f32, w: f32, h: f32, pointed: bool) -> (Rect, Rect) {
    if pointed {
        let dx = 16.0;
        let top = c.y - 46.0 * s - (h / 2.0 - MB2_SPLIT) * s;
        (
            Rect::new(0.0, MB2_SPLIT, w, h - MB2_SPLIT),
            Rect::new(c.x - (w / 2.0 - dx) * s, top, w * s, (h - MB2_SPLIT) * s),
        )
    } else {
        (Rect::new(0.0, 0.0, w, MB2_SPLIT), Rect::new(c.x - w / 2.0 * s, c.y - 46.0 * s, w * s, MB2_SPLIT * s))
    }
}

/// The menu held upright: the buttons are a column of [`PORTRAIT_SCALE`] × the landscape size
/// starting under the logo, and the links are a row of tiles at the bottom. Held sideways the ovals
/// stay in the original's column and the tiles are a stack on the right (`landscape_menu`).
#[derive(Clone, Copy, Debug, PartialEq)]
struct PortraitMenu {
    buttons: [Rect; 5],
    /// The tiles' row (upright) or stack (sideways): its top and a tile's height (a touch target
    /// of at least [`TOUCH_DP`]).
    chip_top: f32,
    chip_h: f32,
    /// The tiles, left to right (upright) or top to bottom (sideways): the custom battle, the maps
    /// and mods, «Редактор», the Discord and the Mods tile (`chip_links`).
    chips: [Rect; LINKS],
    /// The baseline of the version line, just above the tiles (upright) or the bottom (sideways).
    foot_y: f32,
    /// The top of the logo: the space above it is free for the not-found block.
    logo_top: f32,
    /// The ovals' scale over the landscape size: [`PORTRAIT_SCALE`] held upright, 1 sideways.
    scale: f32,
}

impl PortraitMenu {
    /// The baseline of the version line.
    fn version_y(&self, k: f32) -> f32 {
        self.foot_y - 24.0 * k
    }

    /// The baseline of an installed update's notice (above the version line).
    fn notice_y(&self, k: f32) -> f32 {
        self.foot_y - 48.0 * k
    }

    /// The bottom of the not-found block: above the logo, where the screen is empty (the column
    /// under the logo would cover a block below it).
    fn block_bottom(&self, k: f32) -> f32 {
        self.logo_top - 16.0 * k
    }
}

/// The portrait menu on a `sw` × `sh` screen at interface scale `k`, a phone of `dp` screen px
/// per dp, its top safe inset `safe_top` (physical px), and `reserve` the space above the logo that
/// the not-found block takes (zero with an install found).
fn portrait_menu(sw: f32, sh: f32, k: f32, dp: f32, safe_top: f32, reserve: f32) -> PortraitMenu {
    // The logo (`logo`): 840 px wide, 128/896 of that high.
    let logo_h = 840.0 * 128.0 / 896.0 * k;
    // The tiles grow with the text size (`button_grow`, the owner's decision of 2026-10-31); the
    // ovals keep their size (see `button_centre`).
    let g = super::display::button_grow();
    let size = OVAL * (PORTRAIT_SCALE * k);
    let chip_h = TILE_DP * dp;
    let chip_top = sh - 16.0 * k - chip_h;
    let foot_y = chip_top - 12.0 * k;
    // The column keeps the place it had over the old, shorter link row (its foot line at
    // `column_foot`), so the menu's buttons do not move with the taller tiles.
    let column_foot = sh - 16.0 * k - (TOUCH_DP * dp).max(24.0 * k) * g - 12.0 * k;
    // The column ends above the lines. Its middle is the middle of the area between the top safe
    // inset and the foot lines; the logo stays 24 px above the column and never above the inset,
    // and the column moves down only when it must. Its gaps are shared out between the five
    // buttons (at least 6 px, at most 20 px).
    let column_end = column_foot - 70.0 * k;
    let middle = (safe_top + column_foot) / 2.0;
    // `reserve`: the space above the logo that the not-found block takes (zero without it).
    let min_first = safe_top + reserve + logo_h + 24.0 * k;
    let gap = ((column_end - min_first - 5.0 * size.y) / 4.0).clamp(6.0 * k, 20.0 * k);
    let span = 5.0 * size.y + 4.0 * gap;
    let first = (middle - span / 2.0).clamp(min_first, (column_end - span).max(min_first));
    let logo_top = first - 24.0 * k - logo_h;
    let x = sw / 2.0 - size.x / 2.0;
    let buttons = std::array::from_fn(|i| Rect::new(x, first + i as f32 * (size.y + gap), size.x, size.y));
    let margin = CHIP_MARGIN_DP * dp;
    let gap = CHIP_GAP_DP * dp;
    let w = (sw - 2.0 * margin - (LINKS - 1) as f32 * gap) / LINKS as f32;
    let chips = std::array::from_fn(|j| Rect::new(margin + j as f32 * (w + gap), chip_top, w, chip_h));
    PortraitMenu { buttons, chip_top, chip_h, chips, foot_y, logo_top, scale: PORTRAIT_SCALE }
}

/// The menu held sideways on a phone (`dp` screen px per dp, `safe_top` as `portrait_menu`): the
/// five ovals stay in the original's column (`landscape_buttons`, unchanged), the logo and the
/// version line stay where the landscape menu puts them, and the link tiles are a stack
/// down the right edge (the owner's choice, 2026-11-09). The stack starts right of the logo and
/// the column, ends above the version line, and each tile is [`TILE_DP`] tall or less to fit
/// (never under [`TOUCH_DP`]).
fn landscape_menu(sw: f32, sh: f32, k: f32, dp: f32, safe_top: f32) -> PortraitMenu {
    let safe = super::display::safe_area();
    let margin = CHIP_MARGIN_DP * dp;
    let gap = CHIP_GAP_DP * dp;
    let buttons = landscape_buttons(sw, sh, k);
    let column_right = buttons.iter().map(|r| r.x + r.w).fold(f32::MIN, f32::max);
    // The logo as `logo` draws it: 840 k wide, its letters 25 k right of the centre.
    let logo_w = 840.0 * k;
    let logo_top = chrome::centred_top(sw, sh, 720.0 * k) + 50.0 * k;
    let logo_right = sw / 2.0 - logo_w / 2.0 + 25.0 * k + logo_w;
    // The version line at the bottom (as the landscape foot draws it).
    let foot_y = sh - 4.0 * k;
    let version_y = foot_y - 24.0 * k;
    // The stack: from the top safe inset to just above the version line, right of the logo and the column.
    // Half of the room right of the logo and the column (the owner, 2026-11-09), kept at the right edge.
    let right = sw - safe.right - margin;
    let room = right - (logo_right.max(column_right) + gap);
    let left = right - room / 2.0;
    let top = safe_top + 8.0 * k;
    let bottom = version_y - VERSION_PHONE_DP * dp - 12.0 * k;
    let tile_h = (TILE_DP * dp).min((bottom - top - (LINKS - 1) as f32 * gap) / LINKS as f32);
    let total = LINKS as f32 * tile_h + (LINKS - 1) as f32 * gap;
    let first = top + ((bottom - top) - total) / 2.0;
    let chips = std::array::from_fn(|j| Rect::new(left, first + j as f32 * (tile_h + gap), right - left, tile_h));
    PortraitMenu { buttons, chip_top: first, chip_h: tile_h, chips, foot_y, logo_top, scale: 1.0 }
}

local! {
    /// The space the not-found block takes above the upright menu's logo, as this frame draws it
    /// (`screens::upright_reserve`; zero when an install is found).
    static BLOCK_RESERVE: Cell<f32> = const { Cell::new(0.0) };
    /// The main menu is being drawn sideways on a phone with the tile layout (`frame`): only this
    /// frame's logo, foot and buttons take it; the other screens' backdrops keep the corner links.
    static SIDE_TILES: Cell<bool> = const { Cell::new(false) };
}

/// The top of the version line of the portrait menu on a `sw` × `sh` screen at scale `k`: the
/// title windows keep above it (`window_layout::portrait_title`).
pub fn portrait_foot_top(sw: f32, sh: f32, k: f32, dp: f32, safe_top: f32) -> f32 {
    portrait_menu(sw, sh, k, dp, safe_top, BLOCK_RESERVE.with(Cell::get)).foot_y
}

/// The current menu's tile geometry on a phone: held upright, or sideways while `frame` draws the
/// tile layout there (`SIDE_TILES`). None on the desktop and on the other screens' backdrops.
fn upright_menu() -> Option<PortraitMenu> {
    let dp = super::display::dp_px()?;
    let (sw, sh) = (screen_width(), screen_height());
    let safe_top = super::display::safe_area().top;
    if sh > sw {
        return Some(portrait_menu(sw, sh, chrome::k(), dp, safe_top, BLOCK_RESERVE.with(Cell::get)));
    }
    SIDE_TILES.with(Cell::get).then(|| landscape_menu(sw, sh, chrome::k(), dp, safe_top))
}

/// The screen rectangle of oval button `i`.
fn oval_rect(i: usize) -> Rect {
    match upright_menu() {
        Some(m) => m.buttons[i],
        None => landscape_buttons(screen_width(), screen_height(), chrome::k())[i],
    }
}

/// The left, width and bottom of the phones' not-found block (`screens::menu_not_found`): beside
/// the buttons' column when the menu is landscape, under the column (full width, above the
/// lines) when held upright.
pub fn not_found_box(k: f32) -> (f32, f32, f32) {
    match upright_menu() {
        Some(m) => (16.0 * k, screen_width() - 32.0 * k, m.block_bottom(k)),
        None => (16.0 * k, (left_edge() - 32.0 * k).max(120.0 * k), screen_height() - 60.0 * k),
    }
}

/// The tallest the not-found block may be on an upright phone, in px: the menu keeps its logo and
/// its five ovals at their smallest gaps above the bottom bar (`portrait_menu`), and the block takes
/// the rest from the safe area. Unbounded when the phone is not held upright.
pub fn upright_block_budget(k: f32) -> f32 {
    let Some(dp) = upright_dp() else {
        return f32::MAX;
    };
    let g = super::display::button_grow();
    let size = OVAL * (PORTRAIT_SCALE * k);
    let column_foot = screen_height() - 16.0 * k - (TOUCH_DP * dp).max(24.0 * k) * g - 12.0 * k;
    let column_end = column_foot - 70.0 * k;
    let logo_h = 840.0 * 128.0 / 896.0 * k;
    let span_min = 5.0 * size.y + 4.0 * 6.0 * k;
    column_end - span_min - logo_h - 24.0 * k - 16.0 * k - 8.0 * k - super::display::safe_area().top
}

/// The baseline of the title screen's update notice (`update_view::title_line`).
pub fn notice_y(k: f32) -> f32 {
    match upright_menu() {
        Some(m) => m.notice_y(k),
        None => screen_height() - 44.0 * k,
    }
}

/// The one button under the pointer: neighbouring ovals overlap by 20 px, and the original's
/// hit test (0x4743c8) reports a single widget, the first in order. Without this the pointer in
/// an overlap counted as on two buttons, which took the light from each other every frame and
/// rang the bell each time.
fn hot_button(pointer: Vec2, n: usize) -> Option<usize> {
    (0..n).find(|&i| oval_rect(i).contains(pointer))
}

/// The screen x of the leftmost button (its oval's left edge): the phones' not-found block sits
/// to the left of it (on the desktop too, where the not-found block sits in the same column).
pub fn left_edge() -> f32 {
    (0..BUTTONS.len()).map(|i| oval_rect(i).x).fold(f32::MAX, f32::min)
}

/// Draws the menu; returns what was picked. `no_install`: the install was not found, so the
/// phones' not-found block is drawn beside the buttons.
pub fn frame(no_install: bool, mods: &[(String, razdor::hub::Text)], active: Option<&str>, busy: bool) -> Option<Pick> {
    BLOCK_RESERVE.with(|r| r.set(if no_install { super::screens::upright_reserve(chrome::k()) } else { 0.0 }));
    // Sideways on a phone the menu takes the tile layout, unless the not-found block needs the
    // left column (no install): then the corner links stay, as before.
    let sideways = screen_width() > screen_height() && super::display::dp_px().is_some();
    SIDE_TILES.with(|t| t.set(sideways && !no_install));
    let mod_choice = (!mods.is_empty()).then(|| super::new_game::mod_choice(mods, active, busy));
    draw_backdrop(true);
    let mut pick = None;
    // The holiday windows (the season's welcome, the letter) are modals over the menu: no button under them.
    let asking = super::holiday_windows::up() || super::holiday_map::up();
    let hot = if input_blocked() || asking { None } else { hot_button(crate::ui::widgets::pointer().into(), BUTTONS.len()) };
    frame_probe::time(frame_probe::Stage::MenuButtons, || {
        for (i, (p, label)) in BUTTONS.iter().enumerate() {
            if oval(i, tr(label), hot) {
                pick = Some(*p);
            }
        }
    });
    frame_probe::time(frame_probe::Stage::MenuWidgets, || super::screens::menu_not_found(no_install));
    let k = chrome::k();
    // The version line sits above the links: the landscape corner's, or the chips' row when
    // held upright.
    let version_y = frame_probe::time(frame_probe::Stage::MenuWidgets, || match upright_menu() {
        Some(m) => {
            if let Some(p) = chip_links(&m, k, mods, mod_choice.as_ref()) {
                pick = Some(p);
            }
            m.version_y(k)
        }
        None => {
            if let Some(p) = corner_links(k, mods, mod_choice.as_ref()) {
                pick = Some(p);
            }
            screen_height() - 22.0 * k - 26.0 * k - sideways_foot_extra(k)
        }
    });
    // This program's version, small in the corner above the links.
    let version = format!("v{}", super::update_view::shown_version(env!("CARGO_PKG_VERSION"), super::clock::is_snapshot()));
    // On a phone the version is 13 dp (a player's report of 1503: 12 px grey over the picture was
    // hard to read) and brighter; the desktop's is as it was.
    let phone = super::display::dp_px();
    let (vsize, vcolour) = match phone {
        Some(dp) => (VERSION_PHONE_DP * dp, Color::new(0.95, 0.88, 0.72, 0.9)),
        None => (12.0 * k, Color::new(0.95, 0.88, 0.72, 0.6)),
    };
    frame_probe::time(frame_probe::Stage::MenuWidgets, || {
        super::dt_font::legacy_metrics_if(phone.is_some(), || {
            let vw = measure(&version, vsize).width;
            chrome::shadow_text(&version, screen_width() - 16.0 * k - vw, version_y, vsize, vcolour);
        });
    });
    frame_probe::time(frame_probe::Stage::MenuWidgets, || loader(k, phone));
    frame_probe::time(frame_probe::Stage::MenuWidgets, || server_mark(k, phone));
    frame_probe::time(frame_probe::Stage::AdCapsule, || thorny_promo(k, version_y - vsize - 6.0 * k));
    // An update put in place says so (an "Always" update has no window of its own).
    frame_probe::time(frame_probe::Stage::MenuWidgets, super::update_view::title_line);
    // Esc quits the game at once, without a question, as in the original (0x4c8059); a
    // gamepad's Start, which is Esc elsewhere, does not (Razdor's: pressed to open a menu,
    // it would end the game).
    if key(KeyCode::Escape) && !crate::ui::input::pad_key_pressed(KeyCode::Escape) {
        pick = Some(Pick::Exit);
    }
    if asking {
        super::holiday_windows::frame();
        super::holiday_map::frame();
        pick = None;
    }
    SIDE_TILES.with(|t| t.set(false));
    pick
}

/// The promo's picture and caption colours: a warm cream, the gold when it is pointed at.
const PROMO_INK: Color = Color::new(1.0, 0.93, 0.75, 1.0);

/// Razdor's own promo, not the original's: an ad from the `ads/` folder (`ads::promo`, the
/// developers' condition for sharing the game's assets, 2026-11-12), shown on the main menu on
/// every platform, with or without an install. Its picture and caption are one block, a click
/// anywhere on it opens the ad's link. Three layouts:
/// - the desktop: the picture 231 × k wide bottom right above the version line (`bottom`), the
///   caption one line above it right-aligned (two lines when it would reach the oval buttons);
/// - a phone held upright: one row above the version line, the picture on the left (150 dp, less
///   on a narrow screen) and the caption beside it (16 dp, three lines at most);
/// - a phone held sideways: on the left, vertically centred, left of the oval buttons, the caption
///   above the picture (160 dp).
///
/// An installed update's notice keeps above it (the upright and desktop layouts).
fn thorny_promo(k: f32, bottom: f32) {
    let Some(promo) = super::ads::promo() else { return };
    match super::display::dp_px() {
        None => desktop_promo(k, bottom, &promo),
        Some(dp) if screen_width() > screen_height() => sideways_promo(k, dp, &promo),
        Some(dp) => upright_promo(k, dp, bottom, &promo),
    }
}

/// The picture's height for its width `w` (the file's own aspect).
fn picture_height(promo: &super::ads::Promo, w: f32) -> f32 {
    w * promo.texture.height() / promo.texture.width()
}

/// The bottom edge the promo may use: `bottom`, lifted above an installed update's notice.
fn promo_bottom(k: f32, bottom: f32) -> f32 {
    if matches!(razdor::update::status(), razdor::update::Status::Installed(_)) {
        bottom.min(notice_y(k) - 22.0 * k)
    } else {
        bottom
    }
}

/// The right-most edge of the ovals that reach into the band `top`..`bottom` (0 when none does).
fn oval_edge(top: f32, bottom: f32) -> f32 {
    (0..BUTTONS.len())
        .map(oval_rect)
        .filter(|r| r.y < bottom && r.y + r.h > top)
        .map(|r| r.x + r.w)
        .fold(0.0, f32::max)
}

/// The promo's hover and press over its whole block `hit`: a press opens the link. Returns whether
/// the block is lit (hovered or pressed). A press also counts the click (`telemetry::Hub::link_out`,
/// anonymous) under the ad's `id`, from the place `from`.
fn promo_pointer(hit: Rect, url: &str, id: &str, from: &str) -> bool {
    // Under an open window the promo is not live (as the buttons under it are not): its target is
    // disabled, so it neither lights nor opens the link.
    let (hover, down, pressed) = super::widgets::button_state(hit, !super::widgets::input_blocked());
    if pressed {
        cue(Cue::Button);
        open_link(url);
        if let Some(hub) = razdor::telemetry::hub() {
            let today = razdor::telemetry::now_secs() / 86_400;
            if let Err(e) = hub.link_out(id, from, today) {
                razdor::diag!("link-out: not counted: {e:?}");
            }
        }
    }
    hover || down
}

/// The picture at `pic`: a dark edge, or the gold one when lit (`k` the interface scale).
fn promo_picture(promo: &super::ads::Promo, pic: Rect, k: f32, lit: bool) {
    draw_texture_ex(&promo.texture, pic.x, pic.y, WHITE, DrawTextureParams { dest_size: Some(vec2(pic.w, pic.h)), ..Default::default() });
    if lit {
        draw_rectangle_lines(pic.x + k, pic.y + k, pic.w - 2.0 * k, pic.h - 2.0 * k, 2.0 * k, chrome::GOLD);
    } else {
        draw_rectangle_lines(pic.x + 0.5 * k, pic.y + 0.5 * k, pic.w - k, pic.h - k, k, Color::new(0.08, 0.05, 0.03, 1.0));
    }
}

/// The desktop's promo: the picture (231 × k, half the file) above `bottom`, right-aligned at the
/// screen's margin, with the caption above it.
fn desktop_promo(k: f32, bottom: f32, promo: &super::ads::Promo) {
    let bottom = promo_bottom(k, bottom);
    let right = screen_width() - 16.0 * k;
    let pic_w = 231.0 * k;
    let pic_h = picture_height(promo, pic_w);
    let pic = Rect::new(right - pic_w, bottom - pic_h, pic_w, pic_h);
    let size = 16.0 * k;
    let pitch = size * 1.25;
    let caption = promo.caption();
    super::dt_font::legacy_metrics_if(false, || {
        // The room left of the buttons in the caption's band (a 12 × k gap); one line when it fits.
        let band_top = pic.y - 3.0 * pitch - 8.0 * k;
        let left = (oval_edge(band_top, bottom) + 12.0 * k).max(16.0 * k);
        let avail = right - left;
        let lines = if measure(caption, size).width <= avail {
            vec![caption.to_string()]
        } else {
            wrap_label(caption, avail, size)
        };
        let widest = lines.iter().map(|l| measure(l, size).width).fold(0.0, f32::max).max(pic_w);
        let cap_top = pic.y - 6.0 * k - lines.len() as f32 * pitch;
        let hit = Rect::new(right - widest, cap_top, widest, pic.y + pic.h - cap_top);
        let lit = promo_pointer(hit, &promo.url, &promo.id, "game-desktop");
        let ink = if lit { chrome::GOLD } else { PROMO_INK };
        for (i, line) in lines.iter().enumerate() {
            let w = measure(line, size).width;
            let base = pic.y - 6.0 * k - (lines.len() - 1 - i) as f32 * pitch;
            chrome::shadow_text(line, right - w, base, size, ink);
        }
        promo_picture(promo, pic, k, lit);
    });
}

/// The upright promo's row (`upright_promo`): `width` wide from `left`, its bottom at `bottom`, as
/// tall as the caption block (`block_h`) or the picture (`pic_w` × `pic_h`), whichever is taller.
/// Returns the row and the picture, the picture at the row's left and centred in it.
fn upright_row(left: f32, width: f32, bottom: f32, pic_w: f32, pic_h: f32, block_h: f32) -> (Rect, Rect) {
    let row_h = block_h.max(pic_h);
    let row = Rect::new(left, bottom - row_h, width, row_h);
    (row, Rect::new(left, row.y + (row_h - pic_h) / 2.0, pic_w, pic_h))
}

/// The upright promo beside the buttons, when they reach its row (`upright_promo`): in the column
/// right of the buttons (12 dp from their right edge, to the margin), the picture at the bottom on
/// `bottom` and the caption above it, left-aligned, 16 dp (15, 14 when it takes more than four lines).
fn upright_beside(k: f32, dp: f32, bottom: f32, promo: &super::ads::Promo) {
    let safe = super::display::safe_area();
    let oval_right = (0..BUTTONS.len()).map(|i| oval_rect(i).x + oval_rect(i).w).fold(0.0, f32::max);
    let left = oval_right + 12.0 * dp;
    let width = screen_width() - safe.right - 12.0 * dp - left;
    if width < 60.0 * dp {
        return;
    }
    let pic_h = picture_height(promo, width);
    let caption = promo.caption();
    super::dt_font::legacy_metrics_if(true, || {
        let (size, lines) = [16.0, 15.0, 14.0]
            .iter()
            .map(|s| (s * dp, wrap_label(caption, width, s * dp)))
            .find(|(_, l)| l.len() <= 4)
            .unwrap_or_else(|| (14.0 * dp, wrap_label(caption, width, 14.0 * dp)));
        let pitch = size * 1.25;
        let gap = 6.0 * k;
        let block_h = lines.len() as f32 * pitch + gap + pic_h;
        let block = Rect::new(left, bottom - block_h, width, block_h);
        let pic = Rect::new(left, bottom - pic_h, width, pic_h);
        let lit = promo_pointer(block, &promo.url, &promo.id, "game-phone-upright");
        let ink = if lit { chrome::GOLD } else { PROMO_INK };
        for (i, line) in lines.iter().enumerate() {
            chrome::shadow_text(line, left, block.y + i as f32 * pitch + size * 0.85, size, ink);
        }
        promo_picture(promo, pic, k, lit);
    });
}

/// The sideways promo's block (`sideways_promo`): the caption (`text_h` high), a `gap`, then the
/// picture, all `pic_w` wide from `left` and centred on the screen's height `screen_h`. Returns
/// the block and the picture.
fn sideways_block(left: f32, screen_h: f32, pic_w: f32, pic_h: f32, text_h: f32, gap: f32) -> (Rect, Rect) {
    let block_h = text_h + gap + pic_h;
    let top = (screen_h - block_h) / 2.0;
    (Rect::new(left, top, pic_w, block_h), Rect::new(left, top + text_h + gap, pic_w, pic_h))
}

/// The promo on a phone held upright: one row above `bottom`, the picture left, the caption right
/// of it, the row's middle on the picture's. The whole row is the target.
fn upright_promo(k: f32, dp: f32, bottom: f32, promo: &super::ads::Promo) {
    let bottom = promo_bottom(k, bottom);
    let safe = super::display::safe_area();
    let left = safe.left + 16.0 * k;
    let right = screen_width() - safe.right - 16.0 * k;
    let row_w = right - left;
    let pic_w = (150.0 * dp).min(row_w * 0.45);
    let pic_h = picture_height(promo, pic_w);
    let cap_x = left + pic_w + 10.0 * dp;
    let cap_w = right - cap_x;
    let caption = promo.caption();
    // The buttons reach the row's band (no install: the not-found block moves the column down):
    // the promo goes beside them instead.
    let band_top = bottom - pic_h.max(60.0 * dp);
    if (0..BUTTONS.len()).any(|i| {
        let r = oval_rect(i);
        r.y < bottom && r.y + r.h > band_top
    }) {
        return upright_beside(k, dp, bottom, promo);
    }
    super::dt_font::legacy_metrics_if(true, || {
        // 16 dp, then 15, then 14: the largest size that keeps the caption to three lines.
        let (size, lines) = [16.0, 15.0, 14.0]
            .iter()
            .map(|s| (s * dp, wrap_label(caption, cap_w, s * dp)))
            .find(|(_, l)| l.len() <= 3)
            .unwrap_or_else(|| (14.0 * dp, wrap_label(caption, cap_w, 14.0 * dp)));
        let pitch = size * 1.25;
        let block_h = lines.len() as f32 * pitch;
        let (row, pic) = upright_row(left, row_w, bottom, pic_w, pic_h, block_h);
        let lit = promo_pointer(row, &promo.url, &promo.id, "game-phone-upright");
        let ink = if lit { chrome::GOLD } else { PROMO_INK };
        let cap_top = row.y + (row.h - block_h) / 2.0;
        for (i, line) in lines.iter().enumerate() {
            chrome::shadow_text(line, cap_x, cap_top + i as f32 * pitch + size * 0.85, size, ink);
        }
        promo_picture(promo, pic, k, lit);
    });
}

/// The promo on a phone held sideways: on the left, vertically centred, left of the oval buttons
/// (their left edge less a 16 × k gap); the caption above the picture, left-aligned to it. Without
/// an install (the not-found block is on the left) it sits right of the buttons instead.
fn sideways_promo(k: f32, dp: f32, promo: &super::ads::Promo) {
    let safe = super::display::safe_area();
    // Without an install the not-found block takes the left (no tile stack on the right): the
    // promo goes to the right of the buttons, in the free column there.
    let (left, room) = if SIDE_TILES.with(Cell::get) {
        let left = safe.left + 16.0 * k;
        let oval_left = (0..BUTTONS.len()).map(|i| oval_rect(i).x).fold(f32::MAX, f32::min);
        (left, oval_left - 16.0 * k - left)
    } else {
        let oval_right = (0..BUTTONS.len()).map(|i| oval_rect(i).x + oval_rect(i).w).fold(0.0, f32::max);
        let left = oval_right + 16.0 * k;
        (left, screen_width() - safe.right - 16.0 * k - left)
    };
    let pic_w = (160.0 * dp).min(room);
    if pic_w <= 0.0 {
        return;
    }
    let pic_h = picture_height(promo, pic_w);
    let caption = promo.caption();
    super::dt_font::legacy_metrics_if(true, || {
        // 16 dp, or 15 when the caption would take more than four lines.
        let (size, lines) = [16.0, 15.0]
            .iter()
            .map(|s| (s * dp, wrap_label(caption, pic_w, s * dp)))
            .find(|(_, l)| l.len() <= 4)
            .unwrap_or_else(|| (15.0 * dp, wrap_label(caption, pic_w, 15.0 * dp)));
        let pitch = size * 1.25;
        let gap = 8.0 * k;
        let (block, pic) = sideways_block(left, screen_height(), pic_w, pic_h, lines.len() as f32 * pitch, gap);
        let lit = promo_pointer(block, &promo.url, &promo.id, "game-phone-sideways");
        let ink = if lit { chrome::GOLD } else { PROMO_INK };
        for (i, line) in lines.iter().enumerate() {
            chrome::shadow_text(line, left, block.y + i as f32 * pitch + size * 0.85, size, ink);
        }
        promo_picture(promo, pic, k, lit);
    });
}

/// The links in the landscape corners, over the original's version line: the custom battle, the
/// maps and mods and the Discord at the left, the itch.io page too on desktop only (phones keep
/// their tiles), the Mods link at the right (the mod played, or
/// «Моды»; where the language link was, 2026-11-13). «Редактор» opens Razdor Studio on every build (feature `studio`);
/// the old `.DTm` editor stays unlinked. Returns what was picked.
fn corner_links(k: f32, mods: &[(String, razdor::hub::Text)], mod_choice: Option<&super::new_game::ModChoice>) -> Option<Pick> {
    let mut pick = None;
    let y = screen_height() - 22.0 * k - sideways_foot_extra(k);
    // The links grow with the text size (`button_grow`, the owner's decision of 2026-10-31).
    let size = 18.0 * k * super::display::button_grow();
    let custom = tr("Custom battle");
    if link(custom, 16.0 * k, y, false, size) {
        pick = Some(Pick::Custom);
    }
    let mut x = 16.0 * k + measure(custom, size).width + 28.0 * k;
    if link(tr("Maps and mods"), x, y, false, size) {
        pick = Some(Pick::Hub);
    }
    x += measure(tr("Maps and mods"), size).width + 28.0 * k;
    #[cfg(feature = "studio")]
    {
        let studio = tr("Editor");
        if link(studio, x, y, false, size) {
            pick = Some(Pick::Studio);
        }
        x += measure(studio, size).width + 28.0 * k;
    }
    // The players' Discord (the owner's wish): the invite of the site, in the browser; on phones
    // too (`open_link` hands it to the system's browser there).
    if link("Discord", x, y, false, size) {
        open_link(DISCORD_INVITE);
    }
    // The itch.io page is desktop only: phones keep their four tiles (a fifth made the tile labels
    // too small, under 12 sp, and the corner links there crowd).
    if super::display::dp_px().is_none() {
        x += measure("Discord", size).width + 28.0 * k;
        if link("itch.io", x, y, false, size) {
            open_link(ITCH_PAGE);
        }
    }
    // The Mods link, right-aligned in the corner: the mod played (its list on a click), or «Моды».
    let label = mods_label(mod_choice);
    let w = measure(label, size).width;
    let right = screen_width() - 16.0 * k;
    let pressed = link(label, right, y, true, size);
    if let Some(p) = mod_link_action(Rect::new(right - w, y - size, w, size * 1.3), pressed, mods, mod_choice, k) {
        pick = Some(p);
    }
    pick
}

/// The links held upright: a bottom bar of equal tiles (the mockup's), each a marble frame
/// with its icon (the game bar's own art, when the install has it) and its label under it. A
/// tile is a touch target of [`TILE_DP`] high. The tiles: the custom battle, the maps and mods,
/// «Редактор» (label only), the Discord and the Mods tile (where the language tile was, 2026-11-13).
fn chip_links(m: &PortraitMenu, k: f32, mods: &[(String, razdor::hub::Text)], mod_choice: Option<&super::new_game::ModChoice>) -> Option<Pick> {
    let mut pick = None;
    let dp = super::display::dp_px().unwrap_or(1.0);
    // The tiles in order, each with its label, its game bar icon (`button-icon-N`: 6 the crossed
    // swords, 8 the map; the others have none in the install and show their label alone), and its
    // link. «Редактор» is a tile only in a build with the studio.
    let mut tiles: Vec<(&str, Option<&str>, Tile)> = vec![(tr("Custom battle"), Some("button-icon-6"), Tile::Custom), (tr("Maps and mods"), Some("button-icon-8"), Tile::Hub)];
    #[cfg(feature = "studio")]
    tiles.push((tr("Editor"), None, Tile::Studio));
    tiles.push(("Discord", None, Tile::Discord));
    tiles.push((mods_label(mod_choice), None, Tile::Mods));
    let w = m.chips[0].w;
    let marble = chrome::win("Win-marble");
    // Sideways the tiles are narrow: the labels keep their size and wrap inside the tile (`label_lines`).
    let wrap = screen_width() > screen_height();
    // One size for the labels (grown by `button_grow`): the largest that fits the widest of the
    // fixed ones. The Mods tile's text (the mod's title, say) wraps in its tile instead.
    let size = super::dt_font::legacy_metrics_if(true, || {
        let base = 14.0 * dp * super::display::button_grow();
        if wrap {
            return base;
        }
        tiles.iter().map(|(label, _, tile)| if *tile == Tile::Mods { tr(n_("Mods")) } else { *label }).fold(base, |size, l| {
            let tw = measure(l, size).width;
            if tw > w - 8.0 * dp { size * (w - 8.0 * dp) / tw } else { size }
        })
    });
    for (j, (label, icon, tile)) in tiles.iter().enumerate() {
        let r = m.chips[j];
        let lines = super::dt_font::legacy_metrics_if(true, || label_lines(label, r.w - 8.0 * dp, size, wrap));
        let pressed = chip_tile(r, k, dp, &lines, size, *icon, marble.as_ref());
        match tile {
            Tile::Custom if pressed => pick = Some(Pick::Custom),
            Tile::Hub if pressed => pick = Some(Pick::Hub),
            #[cfg(feature = "studio")]
            Tile::Studio if pressed => pick = Some(Pick::Studio),
            Tile::Discord if pressed => open_link(DISCORD_INVITE),
            Tile::Mods => {
                if let Some(p) = mod_link_action(r, pressed, mods, mod_choice, k) {
                    pick = Some(p);
                }
            }
            _ => {}
        }
    }
    pick
}

/// The kinds of the link tiles (`chip_links`).
#[derive(Clone, Copy, PartialEq, Eq)]
enum Tile {
    Custom,
    Hub,
    #[cfg(feature = "studio")]
    Studio,
    Discord,
    Mods,
}

/// The lines of a tile's label within `room` px: one line when it fits, else (and always sideways,
/// `wrap`) the words wrapped so that no line is wider than `room`. A word wider than the room stays
/// whole (never cut).
fn label_lines(label: &str, room: f32, size: f32, wrap: bool) -> Vec<String> {
    if wrap || measure(label, size).width > room { wrap_label(label, room, size) } else { vec![label.to_string()] }
}

/// One marble tile of the bottom bar, at `r`, with its label lines (`label_lines`) and the game
/// bar's icon `icon`, when the install has it. Two lines take a smaller icon above them. Returns
/// whether it was pressed this frame.
fn chip_tile(r: Rect, k: f32, dp: f32, lines: &[String], size: f32, icon: Option<&str>, marble: Option<&Texture2D>) -> bool {
    let (hover, down, pressed) = super::widgets::button_state(r, true);
    // The marble tile, its silver edge and the gold when the pointer is on it.
    match marble {
        Some(t) => chrome::tile(t, r, k, Color::new(0.8, 0.8, 0.8, 1.0)),
        None => plate(r, 10.0 * k, Color::new(0.08, 0.05, 0.03, 1.0)),
    }
    let edge = if down || hover { chrome::GOLD } else { chrome::SILVER };
    draw_rectangle_lines(r.x, r.y, r.w, r.h, 2.0, edge);
    let color = if down || hover { chrome::GOLD } else { Color::new(0.95, 0.88, 0.72, 1.0) };
    // The label is drawn at its own size, not snapped to the original's bitmap sizes (phones).
    super::dt_font::legacy_metrics_if(true, || {
        let n = lines.len() as f32;
        let wrapped = lines.len() > 1;
        let pitch = size * 1.2;
        // With an icon, the last line sits on the tile's bottom; the lines above it.
        let last_base = icon.and_then(|name| chrome::win_fx(name, Fx::Glow)).map(|t| {
            let ih = if wrapped { 22.0 * dp } else { 28.0 * dp };
            let iw = t.width() * ih / t.height();
            let top = if wrapped { 4.0 * dp } else { 7.0 * dp };
            chrome::tex(&t, Rect::new(r.x + (r.w - iw) / 2.0, r.y + top, iw, ih), WHITE);
            r.y + r.h - if wrapped { 6.0 * dp } else { 9.0 * dp }
        });
        for (i, line) in lines.iter().enumerate() {
            let tw = measure(line, size).width;
            let y = match last_base {
                Some(last) => last - pitch * (n - 1.0 - i as f32),
                // Without an icon the lines are centred in the tile (one line: as before).
                None => r.y + r.h / 2.0 - (pitch * (n - 1.0) + size) / 2.0 + size * 0.85 + pitch * i as f32,
            };
            chrome::shadow_text(line, r.x + (r.w - tw) / 2.0, y, size, color);
        }
    });
    if pressed {
        cue(Cue::Button);
    }
    pressed
}

/// The Mods link's text (the corner's, the tile's): the mod played (`ModChoice::shown`), or «Моды»
/// with no mod installed.
fn mods_label(mc: Option<&super::new_game::ModChoice>) -> &str {
    match mc {
        Some(mc) => mc.shown(),
        None => tr(n_("Mods")),
    }
}

/// What the Mods link's list picks (see `mod_menu_entries`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ModMenuPick {
    /// A choice of the base game (index 0) or of an installed mod, as `ModChoice::labels` numbers them.
    Mod(i64),
    /// The last entry: «Скачать моды…», the hub on its Mods tab. It changes no mod.
    GetMods,
}

/// The Mods link's list: the choices of `labels` (the base game first, then each installed mod;
/// `ModChoice::labels`), then «Скачать моды…» as the last entry, numbered `labels.len()`.
fn mod_menu_entries(labels: &[String]) -> Vec<(i64, String)> {
    let mut options: Vec<(i64, String)> = labels.iter().enumerate().map(|(i, l)| (i as i64, l.clone())).collect();
    options.push((labels.len() as i64, tr("Get mods…").to_string()));
    options
}

/// What the list's entry `index` means for `labels_len` choices: the last entry is the hub, the
/// others the mod choices; `None` for an index the list does not have.
fn mod_menu_pick(index: i64, labels_len: usize) -> Option<ModMenuPick> {
    if index < 0 {
        None
    } else if index as usize == labels_len {
        Some(ModMenuPick::GetMods)
    } else if (index as usize) < labels_len {
        Some(ModMenuPick::Mod(index))
    } else {
        None
    }
}

/// The Mods link (the landscape corner's or the upright tile, at `r`) for this frame. A click always
/// opens its list over `r`, also with no mod installed (then the base game alone) and while a mod
/// is being built. A mod entry picked is asked of the app (`new_game::request_mod`: played from the
/// next frame); the current one and a mod being built take no choice (1441). «Скачать моды…» (the
/// last entry) returns `Pick::HubMods` and changes no mod.
fn mod_link_action(r: Rect, pressed: bool, mods: &[(String, razdor::hub::Text)], mc: Option<&super::new_game::ModChoice>, k: f32) -> Option<Pick> {
    // With no mod installed the list holds the base game only (the menu builds no `ModChoice` then).
    let (labels, current, busy) = match mc {
        Some(mc) => (mc.labels.clone(), mc.current, mc.busy),
        None => (super::new_game::mod_choice(&[], None, false).labels, 0, false),
    };
    let mut pick = None;
    if let Some(v) = take_pick(MOD_LIST) {
        match mod_menu_pick(v, labels.len()) {
            Some(ModMenuPick::GetMods) => pick = Some(Pick::HubMods),
            Some(ModMenuPick::Mod(v)) if v != current && !busy => super::new_game::request_mod(super::new_game::mod_id_at(mods, v)),
            _ => {}
        }
    }
    if pressed || super::snapshot::open_mod_list() {
        open_list(MOD_LIST, r, current, &mod_menu_entries(&labels), k);
    }
    pick
}

/// A rounded rectangle of radius `rad` (at most half its sides).
fn plate(r: Rect, rad: f32, c: Color) {
    let rad = rad.min(r.w / 2.0).min(r.h / 2.0);
    draw_rectangle(r.x + rad, r.y, r.w - 2.0 * rad, r.h, c);
    draw_rectangle(r.x, r.y + rad, r.w, r.h - 2.0 * rad, c);
    for (x, y) in [(r.x + rad, r.y + rad), (r.x + r.w - rad, r.y + rad), (r.x + rad, r.y + r.h - rad), (r.x + r.w - rad, r.y + r.h - rad)] {
        draw_circle(x, y, rad, c);
    }
}

/// The credits picture of the install: its dark outline (`Credits_Alpha` as the alpha of
/// black) and its letters (`Credits_Color`, drawn additively).
#[derive(Clone)]
struct Credits {
    shadow: Texture2D,
    letters: Texture2D,
}

local! {
    /// The credits, made once.
    static CREDITS: std::cell::OnceCell<Option<Credits>> = const { std::cell::OnceCell::new() };
    /// The credits window the player scrolled (when it opened, how far from the timed scroll
    /// in the picture's pixels).
    static CREDITS_NUDGE: std::cell::Cell<(f64, f32)> = const { std::cell::Cell::new((f64::NAN, 0.0)) };
}

/// The players who helped Razdor with bug reports and contributions, by their Discord names
/// (the owner's wish, 2026-10-22): those with a fixed report (the owner, 2026-10-24), most fixed first; a display name in letters the fonts lack
/// (Cyrillic Extended-B, Greek, IPA) is given as the Discord tag instead.
const THANKS: [&str; 9] = ["Нлтчк", "ivantykhonchuk", "Теневой Лорд", "! TuttiFrutti", "turgrin", "9ibatnk", "OBANAI77", "nik0N", "Hristos"];
/// The names column beside the credits window (the owner's choice, 2026-10-23): its margin
/// from the screen's edges and from the window, in px at the UI scale (k).
const COLUMN_MARGIN: f32 = 16.0;
/// The narrowest side the column takes (px at k); narrower, the other side, else under the window.
const SIDE_MIN_W: f32 = 120.0;
/// Line spacing of the column, times the line's type size.
const COLUMN_LEAD: f32 = 1.3;
/// The smallest scale the column is drawn at before it takes another column under the window.
const COLUMN_MIN_SCALE: f32 = 0.6;

/// One line of the names column: its text, type size (px at k), colour, and the gap above it.
struct CreditLine {
    text: String,
    size: f32,
    color: Color,
    gap: f32,
}

impl CreditLine {
    /// Its row's height at scale `s` (k included in `s`): the line and the gap above.
    fn row(&self, s: f32) -> f32 {
        (self.size * COLUMN_LEAD + self.gap) * s
    }

    fn width(&self, s: f32) -> f32 {
        measure(&self.text, self.size * s).width
    }
}

/// Razdor's developer, the rest of the credits' names: the role in gold, the name in white.
fn thanks_lines() -> Vec<CreditLine> {
    let line = |text: &str, size: f32, color: Color, gap: f32| CreditLine { text: text.to_string(), size, color, gap };
    let mut lines = vec![
        line(tr("Razdor developer"), 20.0, chrome::GOLD, 0.0),
        line("indicozy", 22.0, WHITE, 0.0),
        line(tr("Contributors"), 20.0, chrome::GOLD, 14.0),
        line("Eizenvald", 18.0, WHITE, 0.0),
        line("Hanzinner", 18.0, WHITE, 0.0),
        line(tr("Thanks to the players"), 20.0, chrome::GOLD, 14.0),
    ];
    lines.extend(THANKS.iter().map(|name| line(name, 18.0, WHITE, 0.0)));
    lines
}

/// The lines in `n` columns, in order, each line on its own row.
fn columns(lines: &[CreditLine], n: usize) -> Vec<&[CreditLine]> {
    lines.chunks(lines.len().div_ceil(n.max(1))).collect()
}

/// The columns' height and width at scale `s`, with the gaps between them.
fn columns_size(lines: &[CreditLine], n: usize, k: f32) -> (f32, f32) {
    let cols = columns(lines, n);
    let height = cols.iter().map(|c| c.iter().map(|l| l.row(k)).sum::<f32>()).fold(0.0, f32::max);
    let widths: f32 = cols.iter().map(|c| c.iter().map(|l| l.width(k)).fold(0.0, f32::max)).sum();
    (height, widths + COLUMN_MARGIN * k * (cols.len() as f32 - 1.0))
}

/// The scale (up to 1) at which `n` columns of `lines` fit `area`.
fn columns_fit(lines: &[CreditLine], n: usize, area: Rect, k: f32) -> f32 {
    let (height, width) = columns_size(lines, n, k);
    (area.h / height).min(area.w / width).min(1.0)
}

/// Draws the lines in `n` columns centred in `area`, at the largest scale that fits it.
fn draw_columns(lines: &[CreditLine], n: usize, area: Rect, k: f32) {
    let s = columns_fit(lines, n, area, k).max(0.3) * k;
    let (height, width) = columns_size(lines, n, s);
    let mut x = area.center().x - width / 2.0;
    let top = (area.center().y - height / 2.0).max(area.y);
    for col in columns(lines, n) {
        let cw = col.iter().map(|l| l.width(s)).fold(0.0, f32::max);
        let mut y = top;
        for l in col {
            let size = l.size * s;
            let lw = measure(&l.text, size).width;
            chrome::shadow_text(&l.text, x + (cw - lw) / 2.0, y + l.gap * s, size, l.color);
            y += l.row(s);
        }
        x += cw + COLUMN_MARGIN * s;
    }
}

/// The names beside the credits window, outside it and never in the roll: on the right of the
/// window, else on its left, else under it (one line per name, smaller, in as many columns as
/// it takes). Always drawn.
fn thanks_column(page: Rect) {
    let k = chrome::k();
    let m = COLUMN_MARGIN * k;
    let lines = thanks_lines();
    let (sw, sh) = (screen_width(), screen_height());
    let right = sw - (page.x + page.w) - 2.0 * m;
    let left = page.x - 2.0 * m;
    let min_w = SIDE_MIN_W * k;
    // Centred on the window's middle, as far as the screen's margins allow.
    let cy = page.center().y;
    let half = (cy - m).min(sh - m - cy).max(0.0);
    let side = |x: f32, w: f32| draw_columns(&lines, 1, Rect::new(x, cy - half, w, 2.0 * half), k);
    if right >= min_w {
        side(page.x + page.w + m, right);
    } else if left >= min_w {
        side(m, left);
    } else {
        // Under the window, down to the footer on a phone held upright (the screen's bottom else).
    let strip = Rect::new(m, page.y + page.h + m, sw - 2.0 * m, window_layout::title_bottom() - page.y - page.h - 2.0 * m);
        let n = (1..=lines.len()).find(|&n| columns_fit(&lines, n, strip, k) >= COLUMN_MIN_SCALE).unwrap_or(lines.len());
        draw_columns(&lines, n, strip, k);
    }
}

fn credits() -> Option<Credits> {
    CREDITS.with(|c| {
        c.get_or_init(|| {
            let mut color = chrome::image("Windows/Credits_Color.lit")?;
            let alpha = chrome::image("Windows/Credits_Alpha.lit")?;
            if (color.width, color.height) != (alpha.width, alpha.height) {
                return None;
            }
            let (w, h) = (u16::try_from(color.width).ok()?, u16::try_from(color.height).ok()?);
            let shadow: Vec<u8> = alpha.rgba.chunks_exact(4).flat_map(|a| [0, 0, 0, a[0].max(a[1]).max(a[2])]).collect();
            color.rgba.chunks_exact_mut(4).for_each(|p| p[3] = 255);
            let make = |rgba: &[u8]| {
                let t = Texture2D::from_rgba8(w, h, rgba);
                t.set_filter(FilterMode::Linear);
                t
            };
            Some(Credits { shadow: make(&shadow), letters: make(&color.rgba) })
        })
        .clone()
    })
}

/// A text of the install (`[<section>] <key>`) in Russian, else ours.
fn own(section: &str, key: &str, ours: &'static str) -> String {
    let t = (i18n::lang() == Lang::Ru).then(|| chrome::ui_text(section, key)).flatten();
    t.unwrap_or_else(|| tr(ours).to_string())
}

/// A window over the ruins, `w`×`h` video pixels, under the logo. Returns its inside and
/// whether its close box was clicked.
fn window(title: &str, w: f32, h: f32) -> (Rect, bool) {
    let k = chrome::k();
    let r = window_layout::title_rect((w, h)).unwrap_or_else(|| {
        let (w, h) = (w * k, h * k);
        Rect::new((screen_width() - w) / 2.0, (chrome::canvas_top() + 190.0 * k).min(screen_height() - h), w, h)
    });
    chrome::window(r, title, chrome::Skin::Marble, true)
}

/// A window over the map, centred over the view above the bottom bar, as the original's map
/// windows are (over its 1024×682 view), its foot never on the bar. On a phone held upright it
/// is centred between the top inset and the bar at its own scale (`window_layout::over_map_rect`,
/// the caller's `window_layout::window_scale` guard).
fn map_window(title: &str, w: f32, h: f32, shrink: f32) -> (Rect, bool) {
    let k = chrome::k();
    let r = window_layout::over_map_rect((w, h)).map(|r| shrink_about_centre(r, shrink)).unwrap_or_else(|| {
        let (w, h) = (w * k, h * k);
        let view = screen_height() - chrome::bar_height();
        Rect::new((screen_width() - w) / 2.0, ((view - h) / 2.0).max(0.0), w, h)
    });
    chrome::window(r, title, chrome::Skin::Marble, true)
}

/// "Информация об авторах": the splash of scattered drawings with the credits rolling up
/// over it (`started` is when the window opened). A click or Esc closes it.
pub fn authors(started: f64) -> bool {
    backdrop();
    let _scale = window_layout::title_scale((594.0, 480.0));
    let title = own("Authors", "Title", n_("About the authors"));
    // The standard window, as the original's (4c82c4): the splash in a framed page, the
    // marble under it with «Ок» in its middle.
    let (page, closed) = window(&title, 594.0, 480.0);
    let k = chrome::k();
    // Razdor's own (the owner's decision, 2026-10-31): the OK button grows with the text size
    // (`button_grow`), its bottom edge where it was and the picture's frame above it.
    let g = super::display::button_grow();
    let inner = Rect::new(page.x + 2.0 * k, page.y + 2.0 * k, page.w - 4.0 * k, page.h - (22.0 + 32.0 * g) * k);
    let ok = Rect::new(page.center().x - 44.0 * k * g, page.y + page.h - (12.0 + 32.0 * g) * k, 89.0 * k * g, 32.0 * k * g);
    let over_ok = ok.contains(crate::ui::widgets::pointer().into()) && !input_blocked();
    let ok_label = own("Buttons", "Ok", n_("OK"));
    chrome::marble_button(ok, &ok_label, true, over_ok);
    match chrome::win("Authors-Splash") {
        Some(t) => chrome::tex(&t, inner, WHITE),
        None => chrome::text_box(inner),
    }
    if let Some(c) = credits() {
        // As the original (0x4c82c4): the picture's top at the page's top to begin with (its
        // own blank start lets the first lines rise from below), 35 of its pixels a second,
        // and it stays on its last view once the end is in sight. The roll is the original's
        // alone; Razdor's names stand beside the window (`thanks_column`), the wheel and the
        // arrow keys scroll by hand, and the scroll goes on from there.
        let px = k * 0.9375;
        let w = c.letters.width() * px;
        let total = c.letters.height();
        let most = (total - inner.h / px).max(0.0);
        let (opened, mut nudge) = CREDITS_NUDGE.with(|n| n.get());
        if opened != started {
            nudge = 0.0;
        }
        let over = inner.contains(crate::ui::widgets::pointer().into());
        let step = 48.0;
        swipe_rows(inner, step);
        nudge -= if over { wheel() * step } else { 0.0 };
        if key(KeyCode::Down) {
            nudge += step;
        }
        if key(KeyCode::Up) {
            nudge -= step;
        }
        if key(KeyCode::PageDown) {
            nudge += inner.h / px * 0.8;
        }
        if key(KeyCode::PageUp) {
            nudge -= inner.h / px * 0.8;
        }
        let timed = (crate::ui::clock::now() - started) as f32 * 35.0;
        // The clock while the credits roll on their own (Credits_OnOpen 0x4cfc6c calls
        // 0x48ecf0); the arrow once their time is up (0x4c84e7), whatever the hand scroll.
        if timed < most {
            super::cursor::set(super::cursor::Shape::Clock);
        }
        let scrolled = (timed + nudge).clamp(0.0, most);
        // Held at an end, the scroll owes nothing: turning back moves at once.
        CREDITS_NUDGE.with(|n| n.set((started, scrolled - timed)));
        let _clip = Clip::new(inner);
        // The picture's part from row `from` (its pixels), drawn from page row `at`.
        let picture = |from: f32, to: f32, at: f32| {
            let top = (inner.y + (at - scrolled) * px).max(inner.y);
            let bottom = (inner.y + (at + to - from - scrolled) * px).min(inner.y + inner.h);
            if bottom > top {
                let skip = (top - (inner.y + (at - scrolled) * px)) / px;
                let src = Rect::new(0.0, from + skip, c.letters.width(), (bottom - top) / px);
                let dst = Rect::new(inner.center().x - w / 2.0, top, w, bottom - top);
                chrome::tex_src(&c.shadow, src, dst, WHITE);
                chrome::additive(|| chrome::tex_src(&c.letters, src, dst, WHITE));
            }
        };
        picture(0.0, c.letters.height(), 0.0);
    }
    thanks_column(page);
    chrome::silver_frame(inner, 1.0);
    closed || key(KeyCode::Escape) || key(KeyCode::Enter) || (over_ok && clicked()) || (clicked() && inner.contains(crate::ui::widgets::pointer().into()))
}

/// A horizontal slider of the original (`HSTexture` track, `HSlider` knob): returns the
/// new value (0..1) while dragged or clicked.
fn slider(r: Rect, value: f32) -> Option<f32> {
    let k = chrome::k();
    match chrome::win("HSTexture") {
        Some(t) => chrome::three_slice(&t, r, 12.0, WHITE),
        None => draw_rectangle(r.x, r.y + r.h / 3.0, r.w, r.h / 3.0, chrome::SILVER_DARK),
    }
    let knob_w = 32.0 * k * r.h / (18.0 * k);
    let x = r.x + (r.w - knob_w) * value.clamp(0.0, 1.0);
    match chrome::win("HSlider") {
        Some(t) => chrome::tex(&t, Rect::new(x, r.y, knob_w, r.h), WHITE),
        None => draw_rectangle(x, r.y, knob_w, r.h, chrome::SILVER),
    }
    let (mx, my) = crate::ui::widgets::pointer();
    // A phone's drag area is 40 dp high (the track is 17 dp; the mobile check's touch-target rule), centred on it.
    let pad = super::display::dp_px().map_or(4.0 * k, |u| ((40.0 * u - r.h) / 2.0).max(4.0 * k));
    let over = !input_blocked() && Rect::new(r.x, r.y - pad, r.w, r.h + 2.0 * pad).contains(vec2(mx, my));
    (over && is_mouse_button_down(MouseButton::Left)).then(|| ((mx - r.x - knob_w / 2.0) / (r.w - knob_w)).clamp(0.0, 1.0))
}

/// The battle AI's level: the player's choice, else the install's "improved enemy AI in
/// battle" (`[Options] OptValue9`), else easy.
pub fn expert_ai(audio: &super::audio::Settings) -> bool {
    audio.expert_ai.unwrap_or_else(install_expert_ai)
}

/// The install's improved enemy AI in battle (`OptValue9`).
fn install_expert_ai() -> bool {
    chrome::ui_text("Options", "OptValue9").is_some_and(|v| razdor::dt::ini::loose_int(&v) == 1)
}

/// Razdor's «Сила ИИ в бою» (the owner's request): the original's AI, its improved level
/// (`OptValue9`, [`expert_ai`]) or Razdor's «Максимум» for the enemy of the player's battles
/// (`razdor::rules::battle::Battle::max_choice`), which plays on the improved level's base.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AiStrength {
    Original,
    Improved,
    Max,
}

impl AiStrength {
    pub fn next(self) -> AiStrength {
        match self {
            AiStrength::Original => AiStrength::Improved,
            AiStrength::Improved => AiStrength::Max,
            AiStrength::Max => AiStrength::Original,
        }
    }
}

/// The battle AI's strength now: «Максимум» if chosen, else by the improved AI's checkbox.
pub fn ai_strength(audio: &super::audio::Settings) -> AiStrength {
    match (audio.max_ai, expert_ai(audio)) {
        (true, _) => AiStrength::Max,
        (false, true) => AiStrength::Improved,
        (false, false) => AiStrength::Original,
    }
}

/// Chooses the battle AI's strength; the improved AI's checkbox (`OptValue9`) follows it.
pub fn set_ai_strength(audio: &mut super::audio::Settings, s: AiStrength) {
    audio.expert_ai = Some(s != AiStrength::Original);
    audio.max_ai = s == AiStrength::Max;
}

/// The settings a game follows that its saves do not keep (the battle AI's strength, the
/// walk, the options of passing armies): every frame, and at once on a game just restored,
/// before the battle it may start (a pending foe, a battle's «Рестарт»). Before #19 a
/// restored battle began with the defaults, the original's AI on its normal level: with
/// «Максимум» chosen, its «Рестарт» was played by another AI than the battle itself.
/// The run's mark reads the settings only while the settings window is closed (`options_open`):
/// a value cycled through or cancelled in it marks nothing (2026-11-23).
pub fn follow_settings(audio: &super::audio::Settings, g: &mut razdor::rules::game::Game) {
    // The rule settings go through the game (a change is an action, recorded: `Game::set_rule_settings`).
    // «Опыт при повышении» is the game's own rule (`ExperimentalRules::keep_xp`), not a setting: it is kept as it is.
    let keep_xp = g.experimental.keep_xp;
    g.set_rule_settings(razdor::rules::recording::snapshot::Settings {
        improved_ai: expert_ai(audio),
        max_ai: ai_strength(audio) == AiStrength::Max,
        max_guard: audio.max_guard,
        keep_xp_on_promotion: keep_xp,
        keep_formation: audio.keep_formation,
        // Sitting out («Не участвует в боях») is normal play (2026-11-15): always honoured.
        allow_unit_benching: true,
        pursue: pursue(audio),
        walk_pace: walk_pace(audio),
    });
    g.battle_marks = audio.battle_marks;
    g.army_list = audio.army_list;
    g.leader_caption = audio.leader_caption;
    // The run's mark follows what it uses now: «Максимум» (`Game::note_settings`; the rules and the
    // cheats are read from the game itself). Not while the settings window is open: it shows values
    // that are not chosen yet.
    if !options_open() {
        g.note_settings(&audio.gameplay_differs_from_original());
    }
}

/// The battle animation speed (percent): the player's choice, else the install's
/// `[Options] AnimationSpeed` (the Community's); `None` without either (the vanilla game).
pub fn anim_speed(audio: &super::audio::Settings) -> Option<f32> {
    audio.anim_speed.or_else(|| chrome::options_value("AnimationSpeed").and_then(|v| v.trim().parse::<f32>().ok()).map(|s| s.clamp(0.0, 99.0)))
}

/// The front row's width for new games: the player's choice, else the install's "wide
/// front row in battle" (`[Options] OptValue11`).
pub fn wide_row(audio: &super::audio::Settings, install: bool) -> bool {
    audio.wide_row.unwrap_or(install)
}

/// An `[Options]` number of the install, `default` without it.
fn install_int(key: &str, default: i32) -> i32 {
    chrome::install_option(key).map_or(default, |v| razdor::dt::ini::loose_int(&v))
}

/// An `[Options]` checkbox of the install: on when its value reads 1 (interface.md §16);
/// `no_install` when Razdor runs without the install's texts.
fn install_on(key: &str, no_install: bool) -> bool {
    if !chrome::has_texts() {
        return no_install;
    }
    install_int(key, 0) == 1
}

/// "Скорость скроллинга карты" (`ScrollSpeed`, 0..100).
pub fn scroll_speed(audio: &super::audio::Settings) -> f32 {
    audio.scroll_speed.unwrap_or_else(|| install_int("ScrollSpeed", 100).clamp(0, 100) as f32)
}

/// "Скорость перемещения героя": the install's `WalkSpeed` (0..100, the original's range) until
/// the player sets one; the player's own value is 0..`WALK_SPEED_MAX` (200).
pub fn walk_speed(audio: &super::audio::Settings) -> f32 {
    let max = razdor::rules::game::WALK_SPEED_MAX as f32;
    audio.walk_speed.map(|v| v.clamp(0.0, max)).unwrap_or_else(|| install_int("WalkSpeed", 100).clamp(0, 100) as f32)
}

/// The world's real-time pace for the hero's speed (`Game::walk_pace`).
pub fn walk_pace(audio: &super::audio::Settings) -> f32 {
    razdor::rules::game::walk_pace(walk_speed(audio).round() as i32)
}

/// "Автоматически преследовать выбранную армию" (`OptValue7`); on without an install.
pub fn pursue(audio: &super::audio::Settings) -> bool {
    audio.pursue.unwrap_or_else(|| install_on("OptValue7", true))
}

/// "Отключить всплывающие подсказки" (`OptValue6`): hints off.
pub fn hints_off(audio: &super::audio::Settings) -> bool {
    audio.hints_off.unwrap_or_else(|| install_on("OptValue6", false))
}

/// "Автоматически сохранять текущую игру" (`OptValue8`); on without an install.
pub fn autosave(audio: &super::audio::Settings) -> bool {
    audio.autosave.unwrap_or_else(|| super::saves::autosaves_on(chrome::has_texts().then(|| chrome::install_option("OptValue8")).flatten().as_deref()))
}

/// "Невозможный уровень сложности игры" (`OptValue10`), read at start.
pub fn impossible(audio: &super::audio::Settings) -> bool {
    audio.impossible.unwrap_or_else(|| install_on("OptValue10", false))
}

/// Puts the settings window's choices where the interface reads the install's `[Options]`
/// (the original writes them back into its ini): the scroll speed, the autosave, the hints.
pub fn apply_options(audio: &super::audio::Settings) {
    super::world_view::set_tilt_view(audio.map_tilt);
    super::world_view::set_first_person(audio.map_first_person);
    super::world_view::set_far_ground(audio.far_ground());
    super::world_view::set_eyes(audio.map_eyes);
    super::world_view::set_tunes(audio.map_third_tune, audio.map_first_tune);
    super::world_view::set_auto_turn(audio.map_auto_turn);
    super::world_view::set_sprite_size(audio.map_sprite_size);
    super::world_view::set_map_render_scale(audio.map_render_scale);
    super::frame_cap::set_setting(audio.frame_cap);
    super::crt::set_settings(audio.crt, audio.crt_quality, audio.crt_curve);
    super::frame_cap::set_battery(audio.battery_saver);
    super::gestures::set_twist(audio.map_twist);
    chrome::set_option_override("ScrollSpeed", audio.scroll_speed.map(|v| (v.round() as i32).to_string()));
    chrome::set_option_override("OptValue8", audio.autosave.map(|on| if on { "1" } else { "0" }.to_string()));
    set_hints(!hints_off(audio));
    super::unit_drag::set_controls(audio.formation_controls);
    // The touchpad mode takes effect on «Принять», not when its box is ticked: while the window
    // is open the mode stays as it opened (see `touchpad_in_effect`).
    let opened_with = OPENED_WITH.with(|o| o.borrow().as_ref().map(|before| before.touchpad));
    super::touchpad::set_setting(touchpad_in_effect(audio.touchpad, opened_with));
}

/// The touchpad mode the game runs with: while the settings window is open (`opened_with` holds
/// the settings as the window found them) the value it opened with, so a ticked box applies on
/// «Принять» only; once closed, the live setting.
fn touchpad_in_effect(live: Option<bool>, opened_with: Option<Option<bool>>) -> Option<bool> {
    opened_with.unwrap_or(live)
}

/// "Настройки звука, графики и геймплея", with what Razdor lets the player change: the
/// music and sound volumes (saved at once) and the interface language. Returns true when
/// closed.
pub fn options(audio: &mut super::audio::Settings, install_wide: bool) -> bool {
    backdrop();
    let _scale = window_layout::title_scale((OPTIONS_W, options_h()));
    options_window(audio, install_wide, false)
}

/// The settings window's height on the desktop in video px: the original's rows (ending 425 px
/// down, the General tab's last checkbox just above the rule), 12 px to the rule, then «Принять» and
/// «Отмена» with their margin (`32 × g` high; the window's inner top is 27 px down).
fn options_h() -> f32 {
    let g = super::display::button_grow();
    484.0 + 32.0 * g
}

/// The widths of a settings window's bottom buttons in `avail` px, with `gap` between them: as
/// given when they and the gaps fit, else all scaled down together so they do (their labels then
/// fit in the narrower buttons, not over each other).
fn bottom_row_widths(avail: f32, widths: &[f32], gap: f32) -> Vec<f32> {
    let total: f32 = widths.iter().sum();
    let gaps = (widths.len() as f32 - 1.0) * gap;
    if total + gaps <= avail {
        return widths.to_vec();
    }
    let f = ((avail - gaps) / total).max(0.0);
    widths.iter().map(|w| w * f).collect()
}

local! {
    /// The settings window's tab shown: `None` is the General tab (the original's rows), else the group's.
    static GROUP: std::cell::Cell<Option<Group>> = const { std::cell::Cell::new(None) };
    /// The settings as the window found them: «Отмена» puts them back (the original's
    /// Cancel drops what was changed, its Apply keeps it).
    static OPENED_WITH: std::cell::RefCell<Option<super::audio::Settings>> = const { std::cell::RefCell::new(None) };
}

local! {
    /// The keys window («Клавиши») is open over the advanced settings.
    static KEYS_OPEN: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// The F1 list's «Изменить клавиши…» was pressed (`take_keys_request` takes it).
    static KEYS_ASKED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// The keys window was opened from the F1 list: closing it closes the settings too, back to the list.
    static KEYS_FROM_HELP: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// The settings closed from the keys window opened from the F1 list: the list reopens over the map
    /// (`take_back_to_help`, read by the map's frame).
    static BACK_TO_HELP: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

local! {
    /// The settings pane's scroll on a phone: px of its content above the top of the pane.
    static ADV_SCROLL: std::cell::Cell<f32> = const { std::cell::Cell::new(0.0) };
    /// Where the advanced window's content ends on a phone, px below the window's content top (as
    /// the last frame drew it, unscrolled): the scroll's range is this less the view.
    static ADV_BOTTOM: std::cell::Cell<f32> = const { std::cell::Cell::new(0.0) };
    /// The area the advanced window's rows show in on a phone (screen px); None elsewhere.
    static ADV_VIEW: std::cell::Cell<Option<Rect>> = const { std::cell::Cell::new(None) };
    /// The phone's sideways tab column's scroll, px: it runs only when the tabs do not fit its height.
    static TAB_SCROLL: std::cell::Cell<f32> = const { std::cell::Cell::new(0.0) };
}

/// A snapshot scene's scroll (`RAZDOR_SCENE_SCROLL`): the settings pane starts `px` down (clamped
/// to its end when drawn).
pub fn scene_scroll(px: f32) {
    ADV_SCROLL.with(|s| s.set(px));
}

/// Selects a settings group's tab (the snapshot scenes, the keys row).
pub fn open_group(group: Group) {
    GROUP.with(|g| g.set(Some(group)));
    reset_pane();
}

/// Opens the keys window over the advanced settings (a snapshot scene, and the keys row).
pub fn open_keys() {
    open_group(Group::Other);
    KEYS_OPEN.with(|o| o.set(true));
    KEYS_FROM_HELP.with(|f| f.set(false));
}

/// Opens the keys window for the F1 list's «Изменить клавиши…»: as `open_keys`, but closing it
/// returns to the list over the map (`take_back_to_help`), not to the advanced settings.
pub fn open_keys_from_help() {
    open_keys();
    KEYS_FROM_HELP.with(|f| f.set(true));
}

/// True once after the keys window opened from the F1 list closed the settings (`open_keys_from_help`).
pub fn take_back_to_help() -> bool {
    BACK_TO_HELP.with(|b| b.replace(false))
}

/// The keys window has closed (its own «Принять», «Отмена» or Esc). From the F1 list the whole
/// settings close with the changes kept, back to the list; otherwise the advanced settings stay.
/// True when the settings close.
fn after_keys_closed() -> bool {
    KEYS_OPEN.with(|o| o.set(false));
    if !KEYS_FROM_HELP.with(|f| f.replace(false)) {
        return false;
    }
    GROUP.with(|g| g.set(None));
    OPENED_WITH.with(|o| *o.borrow_mut() = None);
    BACK_TO_HELP.with(|b| b.set(true));
    true
}

/// The F1 list (over the map) asks for the keys window: the map's frame then opens the settings
/// over the map with the keys window on top, as the bar's gears and «Ещё…» → «Клавиши…» do.
pub fn ask_keys() {
    KEYS_ASKED.with(|a| a.set(true));
}

/// True once after `ask_keys`.
pub fn take_keys_request() -> bool {
    KEYS_ASKED.with(|a| a.replace(false))
}

/// The orientation row's value: Auto (None), Landscape or Portrait.
fn orientation_label(orientation: Option<super::audio::Orientation>) -> &'static str {
    match orientation {
        None => tr("Auto"),
        Some(super::audio::Orientation::Landscape) => tr("Landscape"),
        Some(super::audio::Orientation::Portrait) => tr("Portrait"),
    }
}

/// The settings groups under the original's settings window (the owner's design, 2026-11-08,
/// backlog 1559): each button opens its own window with that group's rows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Group {
    Map,
    Battle,
    Screen,
    Other,
    /// «Облако»: the cloud saves' rows; its tab shows only while `remote_config::cloud_allowed`.
    Cloud,
}

impl Group {
    /// The groups, in the settings window's tab order (after the General tab).
    pub const ALL: [Group; 5] = [Group::Map, Group::Battle, Group::Screen, Group::Other, Group::Cloud];

    /// The group's tab label.
    fn tab(self) -> &'static str {
        match self {
            Group::Map => tr("Map"),
            Group::Battle => tr("Game and battle"),
            Group::Screen => tr("Screen"),
            Group::Other => tr("Other"),
            Group::Cloud => tr("Cloud"),
        }
    }

    /// The group named in a snapshot scene (`options:<group>`).
    pub fn from_name(name: &str) -> Option<Group> {
        Group::ALL.into_iter().find(|g| g.name() == name)
    }

    /// The group's name in the snapshot scenes.
    fn name(self) -> &'static str {
        match self {
            Group::Map => "map",
            Group::Battle => "battle",
            Group::Screen => "screen",
            Group::Other => "other",
            Group::Cloud => "cloud",
        }
    }

    /// The rows the group shows, top to bottom. Every row is in exactly one group (a test checks it).
    pub fn rows(self) -> &'static [Row] {
        match self {
            Group::Map => &[Row::GraphicsQuality, Row::MapZoom, Row::ScrollSpeed, Row::MapResolution, Row::FrameCap, Row::MapView, Row::SpriteSize, Row::TwoFingerTurn, Row::FarGround, Row::AutoTurn, Row::CurveStart, Row::CurveStrength, Row::CameraHeight, Row::CameraPitch, Row::CameraFov, Row::CurveReset, Row::MapEdge, Row::Lighting, Row::SteadyBrightness, Row::LightCycle, Row::LightHour, Row::Shadows, Row::LightQuality, Row::MapAnim, Row::GroundBlend, Row::NaturalGround, Row::MapDecor, Row::Mist, Row::LiveWater, Row::WaterRate, Row::WaterQuality, Row::Weather, Row::CloudShadows, Row::LivingMap, Row::Holiday, Row::Snowfall, Row::DepthModel, Row::MapBattles, Row::ArmyList, Row::LeaderName, Row::MinimapCorner, Row::MinimapReset],
            Group::Battle => &[Row::AiStrength, Row::Impossible, Row::WideFront, Row::WalkSpeed, Row::AnimSpeed, Row::KeepFormation, Row::MaxGuard, Row::ArmyArrangement, Row::HitShake],
            Group::Screen => &[Row::Screen, Row::InterfaceScale, Row::BottomBar, Row::Font, Row::TextSize, Row::LargeWindows, Row::MenuFrame, Row::CrtEffect, Row::CrtQuality, Row::CrtCurve, Row::Orientation],
            Group::Other => &[Row::Keys, Row::Updates, Row::Import, Row::OldSaves, Row::SendLog, Row::ChronicleSummary, Row::BatterySaver, Row::RecordGame, Row::DebugMode, Row::Bench, Row::Telemetry, Row::TelemetryId, Row::TelemetryDelete, Row::TelemetryNewId],
            Group::Cloud => &[Row::CloudSaves, Row::CloudState, Row::CloudSpace, Row::CloudSync, Row::CloudLink, Row::CloudEnter, Row::CloudPhrase, Row::CloudDelete],
        }
    }
}

/// One setting's row in a settings pane (its label, its button or slider, its hint).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Row {
    GraphicsQuality,
    MapZoom,
    ScrollSpeed,
    MapResolution,
    FrameCap,
    MapView,
    SpriteSize,
    TwoFingerTurn,
    FarGround,
    AutoTurn,
    CurveStart,
    CurveStrength,
    CameraHeight,
    CameraPitch,
    CameraFov,
    CurveReset,
    MapEdge,
    Lighting,
    SteadyBrightness,
    LightCycle,
    LightHour,
    Shadows,
    LightQuality,
    MapAnim,
    GroundBlend,
    NaturalGround,
    MapDecor,
    Mist,
    LiveWater,
    WaterRate,
    WaterQuality,
    Weather,
    CloudShadows,
    LivingMap,
    /// Advanced, Razdor's, off by default: «Новогодний вид» (`holiday`): the winter and holiday look. Style only.
    Holiday,
    /// Razdor's, on by default: «Снегопад» (`map_snowfall`): the falling snow of the holiday look on the map and in
    /// the main menu, and the weather's snow spells. Off: no falling snow; the snow on the land stays.
    Snowfall,
    DepthModel,
    MapBattles,
    ArmyList,
    LeaderName,
    MinimapCorner,
    MinimapReset,
    WalkSpeed,
    AnimSpeed,
    AiStrength,
    /// Razdor's «Невозможная сложность» (`audio::Settings::impossible`, DT's option, read at the next start).
    Impossible,
    /// Razdor's «Широкий первый ряд» (`audio::Settings::wide_row`, DT's option, from the next battle).
    WideFront,
    KeepFormation,
    MaxGuard,
    ArmyArrangement,
    HitShake,
    Screen,
    InterfaceScale,
    BottomBar,
    Font,
    TextSize,
    LargeWindows,
    /// Razdor's «Фон меню» (`audio::Settings::menu_frame`): the menu's picture stretched or cropped. Look only.
    MenuFrame,
    /// Razdor's «ЭЛТ-эффект» (`audio::Settings::crt`): an old monitor's look over the whole screen. Look only.
    CrtEffect,
    /// Razdor's «Качество ЭЛТ» (`audio::Settings::crt_quality`): the cost of the CRT look. Look only.
    CrtQuality,
    /// Razdor's «Скруглённый экран» (`audio::Settings::crt_curve`): a curved screen with rounded corners. Look only.
    CrtCurve,
    Orientation,
    Language,
    Keys,
    Updates,
    Import,
    OldSaves,
    ChronicleSummary,
    BatterySaver,
    RecordGame,
    Bench,
    /// Razdor's «Режим отладки» (`audio::Settings::debug_mode`): the performance log and the strip on every screen.
    DebugMode,
    /// Razdor's «Отправить журнал…» (Android: the log through the document creator; desktop: its folder).
    SendLog,
    /// «Помогать Раздору» (`telemetry`): the statistics, crash reports and battle records, on or off.
    Telemetry,
    /// «Мой идентификатор»: the install id, shown and copied.
    TelemetryId,
    /// «Удалить мои данные»: the server deletes the install id's data; a new id is made.
    TelemetryDelete,
    /// «Новый идентификатор»: a new install id, the old one's queued data not sent.
    TelemetryNewId,
    /// «Облачные сохранения» (`cloud_view`): on or off; on creates the account.
    CloudSaves,
    /// The cloud's state line (`cloud_view::state_line`).
    CloudState,
    /// The cloud space in use (`cloud_view::space_line`).
    CloudSpace,
    /// «Синхронизировать сейчас».
    CloudSync,
    /// «Привязать устройство»: the code for another device.
    CloudLink,
    /// «Ввести код»: the code from another device.
    CloudEnter,
    /// «Фраза восстановления»: shown; a phrase typed there restores the account.
    CloudPhrase,
    /// «Удалить аккаунт».
    CloudDelete,
}

impl Row {
    /// Every row (the group table's test checks each is in one group; `scene_help` looks rows up).
pub const ALL: [Row; 85] = [
        Row::GraphicsQuality,
        Row::MapZoom,
        Row::ScrollSpeed,
        Row::MapResolution,
        Row::FrameCap,
        Row::MapView,
        Row::SpriteSize,
        Row::TwoFingerTurn,
        Row::FarGround,
        Row::AutoTurn,
        Row::CurveStart,
        Row::CurveStrength,
        Row::CameraHeight,
        Row::CameraPitch,
        Row::CameraFov,
        Row::CurveReset,
        Row::MapEdge,
        Row::Lighting,
        Row::SteadyBrightness,
        Row::LightCycle,
        Row::LightHour,
        Row::Shadows,
        Row::LightQuality,
        Row::MapAnim,
        Row::GroundBlend,
        Row::NaturalGround,
        Row::MapDecor,
        Row::Mist,
        Row::LiveWater,
        Row::WaterRate,
        Row::WaterQuality,
        Row::Weather,
        Row::CloudShadows,
        Row::LivingMap,
        Row::Holiday,
        Row::Snowfall,
        Row::DepthModel,
        Row::MapBattles,
        Row::ArmyList,
        Row::LeaderName,
        Row::MinimapCorner,
        Row::MinimapReset,
        Row::WalkSpeed,
        Row::AnimSpeed,
        Row::AiStrength,
        Row::Impossible,
        Row::WideFront,
        Row::KeepFormation,
        Row::MaxGuard,
        Row::ArmyArrangement,
        Row::HitShake,
        Row::Screen,
        Row::InterfaceScale,
        Row::BottomBar,
        Row::Font,
        Row::TextSize,
        Row::LargeWindows,
        Row::MenuFrame,
        Row::CrtEffect,
        Row::CrtQuality,
        Row::CrtCurve,
        Row::Orientation,
        Row::Language,
        Row::Keys,
        Row::Updates,
        Row::Import,
        Row::OldSaves,
        Row::ChronicleSummary,
        Row::BatterySaver,
        Row::RecordGame,
        Row::Bench,
        Row::DebugMode,
        Row::SendLog,
        Row::Telemetry,
        Row::TelemetryId,
        Row::TelemetryDelete,
        Row::TelemetryNewId,
        Row::CloudSaves,
        Row::CloudState,
        Row::CloudSpace,
        Row::CloudSync,
        Row::CloudLink,
        Row::CloudEnter,
        Row::CloudPhrase,
        Row::CloudDelete,
    ];

    /// The long hint a «?» pop-up shows (backlog 1508), for the rows whose hint runs past a line.
    fn help_text(self) -> Option<&'static str> {
        match self {
            Row::MenuFrame => Some(tr("Stretched: the menu's picture is stretched over the whole screen, as before. Cropped: the picture keeps its proportions and fills the screen; what does not fit is cut off.")),
            Row::Telemetry => Some(tr("Sent anonymously: game statistics (launches, maps, events), crash reports, performance figures and battle records. Nothing you type is sent: no names of heroes or saves, no chat. The full list is on the page «What we send», linked from the question «Help Razdor?».")),
            Row::CrtEffect => Some(tr("An old monitor's look over the whole screen: scanlines, a soft glow and darker edges. Quality: Fast for weak phones, High adds a glow around bright areas.")),
            Row::GraphicsQuality => Some(tr("Original: as the original game, with no new effects. Sets the map's resolution, light, shadows, mist, water, weather and animation at once. Custom: when something was changed by hand.")),
            Row::MapZoom => Some(tr("The zoom the map plays at. The wheel steps away from it and the 0 key comes back to it; locked, the map always shows it.")),
            Row::FarGround => Some(tr("Up: the far ground rolls up to a top-down map. Horizon: the ground curves down like the earth's horizon, with the sky above it. Globe: the ground curves away on every side, like a small planet.")),
            Row::MapView => Some(tr("Third person: the camera behind the hero's back. First person: the view through the hero's eyes.")),
            Row::AutoTurn => Some(tr("Camera follows the hero: the camera turns by itself to where the hero walks.")),
            Row::CurveStart => Some(tr("Curve start: how much ground in front of the hero stays flat before it starts to bend.")),
            Row::CurveStrength => Some(tr("Curve strength: how fast the ground bends up, down or around (the Globe).")),
            Row::CameraHeight => Some(tr("Camera height: for the third person, how far and high the camera stands behind the hero (100% is as before); for the first person, the eyes' height above the ground in cells (0.70 is as before).")),
            Row::CameraPitch => Some(tr("Camera tilt: the angle the view looks down at. Third person 5 to 60 degrees; first person -5 (up) to 30.")),
            Row::CameraFov => Some(tr("Field of view: how much is seen across the frame's height, 35 to 90 degrees. Wider shows more ground, and the edges bend more.")),
            Row::MapEdge => Some(tr("Off: past the map's edges is black, as in the original. On: a short stretch of ground goes on past the edges, then thickens into the same black fog as the unexplored map.")),
            Row::Lighting => Some(tr("Razdor's: the map's light follows the time of day. Style only.")),
            Row::SteadyBrightness => Some(tr("Razdor's: the time of day changes the light's colour, not the map's brightness: at night the map does not darken, at noon it does not glare. Style only.")),
            Row::Shadows => Some(tr("Razdor's: Painted keeps the original's shadows; From the sun removes them, and every building, tree and rock casts its own shadow that turns and lengthens with the hour.")),
            Row::LightQuality => Some(tr("Razdor's: high lights up to eight buildings and figures' torches: their shadows and the glowing windows; medium up to four; low keeps the warm glows only. The default is high on the desktop, medium on a phone.")),
            Row::MapAnim => Some(tr("Map animation: On moves everything on the map. Near only: the movement stops when the map is zoomed out. Off: the map stays still, less load on the graphics card.")),
            Row::GroundBlend => Some(tr("Smooth transitions between the ground's cells. Turn it off on weak phones: the map draws faster, but the edges of roads and fields become stepped.")),
            Row::NaturalGround => Some(tr("Razdor's: uneven edges of fields, shores and roads; Strong also tints the meadows, adds a fine grain and turns roads into winding paths. Only the look: cells, passability and water stay the same. Does not work without «Ground blending».")),
            Row::Mist => Some(tr("Razdor's: none is the original's black fog of war; Simple is a plain mist; Clouds drifts soft clouds over the unexplored land; Billows is a rolling mist, heavier on weak devices. Style only.")),
            Row::LiveWater => Some(tr("Razdor's: the water ripples, foam runs along the shores, rivers flow and ships leave a wake. Style only.")),
            Row::Weather => Some(tr("Razdor's: weather by the land: snow on snow and ice, rain on swamps and lowlands, heat haze over deserts, ash over fire lands, cloud shadows everywhere. Style only.")),
            Row::CloudShadows => Some(tr("Razdor's: soft cloud shadows drift slowly over the map, and faster, about three times, while game time runs. Black, not blue; none at night. Without «Map animation» they stand still.")),
            Row::MapDecor => Some(tr("Razdor's: grass, flowers, reeds by the water and bushes at the forest's edge, from the game's own sprites. Only the look: nothing is written into the map and nothing blocks the way.")),
            Row::LivingMap => Some(tr("Razdor's: smoke rises from chimneys, flags wave, birds cross the sky. Style only.")),
            Row::Holiday => Some(tr("Razdor's: snow on the land, roofs and trees, frozen water, snowfall, garlands and festive hats on the heroes, and a Christmas menu theme from the Hub. Style only.")),
            Row::Snowfall => Some(tr("Razdor's: the falling snow of the holiday look on the map and in the menu, and the weather's snow. Off makes the map and the menu lighter on phones; the snow on the land stays. Style only.")),
            Row::DepthModel => Some(tr("Razdor's: buildings from mods that bring their own art stand in 2.5D on their own ground too. The model (Depth Anything V2 Small, Apache-2.0) is downloaded once, about 50 MB, and runs on this device.")),
            Row::AiStrength => Some(tr("Maximum: before each move the enemy of your battles weighs every move and answer ahead and plays each out to the end of the battle. Maximum is a Razdor rule: the mark will carry the letter R.")),
            Row::Impossible | Row::WideFront => Some(tr("A setting of DT itself. It does not affect the run's mark.")),
            Row::ArmyArrangement => Some(tr("Clicks: the first click picks a unit or an item, the second places it. Dragging: a click selects a unit, and a click on an empty cell places the selected one; units and items are also moved by dragging. Both: clicks and dragging at once.")),
            Row::HitShake => Some(tr("Razdor's: a short shake of the battlefield when a unit takes a hit. Stronger on a heavy hit and when a unit dies. Style only.")),
            Row::Language => Some(super::language::hint()),
            Row::ChronicleSummary => Some(tr("Razdor's: after a map ends or the hero falls, a page sums up the map: the route, battles, highlights and totals.")),
            Row::BatterySaver => Some(tr("When nothing moves on the map, the game draws new frames rarely, to save the battery. The map stands still: no falling snow, weather or moving trees and water.")),
            Row::RecordGame => Some(tr("Records the game, so it can be watched later as a replay. Takes almost no space.")),
            Row::DebugMode => Some(tr("Writes the performance log (slow frames and loads) and shows a strip on every screen. Takes effect at once; the frame rate may drop.")),
            Row::SendLog => Some(tr("The game's log, with the last play log and performance report, for a bug report.")),
            Row::Updates => Some(if updates_phone() {
                tr(UPDATES_PHONE_HINT)
            } else {
                tr("Ask: a newer release is offered in a window. Always: it is downloaded and starts the next time. The check never holds up the game.")
            }),
            _ => None,
        }
    }

    /// Whether the row is drawn now: the 2.5D rows only with the 2.5D view on, the screen
    /// orientation on Android, the touchpad mode where it exists.
    fn shown(self, audio: &super::audio::Settings) -> bool {
        match self {
            Row::SpriteSize | Row::TwoFingerTurn => audio.map_tilt,
            // The far ground's shape is the first-person view's only.
            Row::FarGround | Row::CurveStart | Row::CurveStrength | Row::CameraHeight | Row::CameraPitch | Row::CameraFov | Row::CurveReset => {
                audio.map_tilt && audio.map_first_person
            }
            // The third person only: the eyes' camera is the hero's own.
            Row::AutoTurn => audio.map_tilt && audio.map_first_person && !audio.map_eyes,
            Row::LightCycle => audio.map_light == LightMode::Cycle,
            // The picker is Android's (`ui::saves_move`).
            Row::OldSaves => cfg!(target_os = "android"),
            // The cloud saves' rows: only while the remote config's `cloud` switch is on (`cloud_view::rows_visible`).
            Row::CloudSaves | Row::CloudState | Row::CloudSpace | Row::CloudSync | Row::CloudLink | Row::CloudEnter | Row::CloudPhrase | Row::CloudDelete => {
                super::cloud_view::rows_visible(razdor::remote_config::cloud_allowed())
            }
            // The log goes out on Android (the document creator) and opens its folder on the desktop; none on iPhone.
            Row::SendLog => !cfg!(target_os = "ios"),
            Row::LightHour => audio.map_light == LightMode::Fixed,
            // The shadows and the steady brightness are the light's: shown only with the light on.
            Row::SteadyBrightness | Row::Shadows | Row::LightQuality => audio.map_light != LightMode::Off,
            // The water's rate and size are the moving water's: shown only with it on.
            Row::WaterRate | Row::WaterQuality => audio.map_live_water,
            // Razdor's (the owner's decision, 2026-11-10): the 2.5D view, while a building of the
            // install still has no cut (`depth`). Hidden with the building cards off (the default, 2026-11-12):
            // the model then does nothing (`dt_art::building_cards_on`).
            Row::DepthModel => super::dt_art::building_cards_on() && audio.map_tilt && depth::available() && depth::unknown() > 0,
            Row::Orientation => cfg!(target_os = "android"),
            // The bottom bar's size is a phone's (Razdor's; the desktop has no such row).
            Row::BottomBar => bottom_bar_row_shown(super::display::dp_px().is_some(), window_layout::portrait()),
            _ => true,
        }
    }
}

/// The settings window's width on the desktop, video px: the tab column and the original's 594 px
/// pane beside it (the pane starts at `PANE_X` and stops `PANE_R` short of the right edge).
const OPTIONS_W: f32 = 774.0;

/// The tab column's left edge and width on the desktop, video px.
const TAB_X: f32 = 12.0;
const TAB_W: f32 = 150.0;

/// The pane's left edge on the desktop, video px from the window's left, and its right margin.
const PANE_X: f32 = 172.0;
const PANE_R: f32 = 10.0;

/// The label size of the tabs and the group rows' buttons on the desktop (video px at Normal).
const GROUP_LABEL: f32 = 14.0;

/// The settings window's tabs, top to bottom: the General one (`None`, the original's rows), then
/// the groups. The «Облако» tab is there only while the remote config's cloud switch is on, so the
/// bar has no empty tab (`tabs().len()` is what the layouts count).
fn tabs() -> Vec<Option<Group>> {
    let mut tabs = vec![None, Some(Group::Map), Some(Group::Battle), Some(Group::Screen), Some(Group::Other)];
    if razdor::remote_config::cloud_allowed() {
        tabs.push(Some(Group::Cloud));
    }
    tabs
}

/// A tab's label: the General tab is «Основное».
fn tab_label(tab: Option<Group>) -> &'static str {
    match tab {
        None => tr("General settings"),
        Some(g) => g.tab(),
    }
}

/// How the settings window ends: «Принять» (or Enter) keeps what was changed, «Отмена» (the close
/// box, Esc) puts the settings back as the window found them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Close {
    Apply,
    Cancel,
}

/// Whether the bottom bar's size row shows: only on a phone held sideways, where the size changes
/// the bar (upright the bar is the main's size whatever it is set to; a player's report).
fn bottom_bar_row_shown(phone: bool, portrait: bool) -> bool {
    phone && !portrait
}

/// The phone's tab column in `col` (dp at `u` px per dp) of `count` tabs: 44 dp tabs with 6 dp gaps.
/// When they do not fit the column's height the gaps shrink first (2 dp at least), then the tabs,
/// never under 40 dp; the column does not scroll.
fn tab_column_rects(col: Rect, u: f32, count: usize) -> Vec<Rect> {
    let n = count as f32;
    let (mut h, mut gap) = (44.0 * u, 6.0 * u);
    if n * h + (n - 1.0) * gap > col.h {
        gap = ((col.h - n * h) / (n - 1.0)).max(2.0 * u);
        if n * h + (n - 1.0) * gap > col.h {
            h = ((col.h - (n - 1.0) * gap) / n).max(40.0 * u);
        }
    }
    (0..count).map(|i| Rect::new(col.x, col.y + i as f32 * (h + gap), col.w, h)).collect()
}

/// The tab buttons, the selected one drawn pressed (the marble's «down» art). A tab pressed that
/// is not the selected one becomes it, and its pane starts at the top. True when a tab was pressed
/// that changed the selection.
fn tab_buttons(rects: &[Rect], size: f32, clip: Option<Rect>) -> bool {
    let mut switched = false;
    for (tab, r) in tabs().into_iter().zip(rects.iter().copied()) {
        // A tab of a scrolled column only partly in it is neither drawn nor pressed (as the scroll views' rows).
        if clip.is_some_and(|c| !inside(r, c)) {
            continue;
        }
        let selected = GROUP.with(|g| g.get()) == tab;
        let (_, down, pressed) = super::widgets::button_state(r, true);
        chrome::marble_button_sized(r, tab_label(tab), true, down || selected, size);
        if selected {
            // A gold frame as well: the pressed art alone reads too like the other tabs at this size.
            draw_rectangle_lines(r.x + 1.0, r.y + 1.0, r.w - 2.0, r.h - 2.0, 2.0 * chrome::k(), chrome::GOLD);
        }
        if pressed {
            cue(Cue::Button);
            if !selected {
                GROUP.with(|g| g.set(tab));
                reset_pane();
                switched = true;
            }
        }
    }
    switched
}

/// The sideways tab column's scroll (px) for `most` px of tabs running past its bottom: the wheel and a
/// finger's slide over the column move it, clamped to that range; `u` px per dp.
fn tab_column_scroll(col: Rect, most: f32, u: f32) -> f32 {
    if most <= 0.0 {
        return 0.0;
    }
    super::widgets::swipe_rows(col, 24.0 * u);
    let mut scroll = TAB_SCROLL.with(|s| s.get()).clamp(0.0, most);
    if crate::ui::widgets::mouse_in(col.x, col.y, col.w, col.h) {
        scroll = (scroll - wheel() * 24.0 * u).clamp(0.0, most);
    }
    TAB_SCROLL.with(|s| s.set(scroll));
    scroll
}

/// Puts the selected pane back at its top (a tab was picked, or the window opened or closed).
fn reset_pane() {
    ADV_SCROLL.with(|s| s.set(0.0));
    ADV_BOTTOM.with(|b| b.set(0.0));
}

/// A row's layout in a settings pane (px at its scale): the desktop's and the phone's.
struct RowGeo {
    k: f32,
    /// A button's height.
    row_h: f32,
    /// The gap under a row.
    gap: f32,
    /// A row's label size.
    size: f32,
    /// The line pitch of a wrapped label or hint.
    lh: f32,
    /// The narrowest value button.
    min_w: f32,
    /// The buttons' label size (the phone's); None: the marble's own (the desktop's).
    btn_size: Option<f32>,
}

impl RowGeo {
    /// The desktop's: the original's 28 px rows and 14 px labels, the hints at 12.
    fn desktop(k: f32, g: f32) -> RowGeo {
        RowGeo { k, row_h: 28.0 * k * g, gap: 8.0 * k, size: 14.0 * k, lh: 17.0 * k, min_w: 170.0 * k, btn_size: None }
    }

    /// The phone's compact rows, in dp (`k` px per dp), for the settings tabs: 44 dp buttons, 14 sp
    /// labels and hints (the owner's design, 2026-11-09), 8 dp gaps.
    fn phone_compact(k: f32) -> RowGeo {
        RowGeo { k, row_h: 44.0 * k, gap: 8.0 * k, size: 14.0 * k, lh: 18.0 * k, min_w: 120.0 * k, btn_size: Some(14.0 * k) }
    }
}

/// A column of a settings pane: its left, width and the next row's top (px).
struct RowCol {
    x: f32,
    w: f32,
    y: f32,
}

/// A button's drawing and its press (`widgets::button_state`); `size` is its label's size (None:
/// the marble's own).
fn button_draw(r: Rect, label: &str, size: Option<f32>) -> bool {
    let (_, down, pressed) = super::widgets::button_state(r, true);
    match size {
        Some(s) => chrome::marble_button_sized(r, label, true, down, s),
        None => chrome::marble_button(r, label, true, down),
    }
    if pressed {
        cue(Cue::Button);
    }
    pressed
}

/// A button in a settings pane's scroll view: drawn where it shows, clicked only where it shows.
/// On a phone (`size` given) a button only partly in the view is neither drawn nor clicked: the
/// view's cut does not reach a button's art (backlog 1509; the frame ignores the scissor, so it
/// showed under «Ок»).
fn scroll_button(r: Rect, label: &str, size: Option<f32>) -> bool {
    if let Some(view) = ADV_VIEW.with(|v| v.get()) {
        if !overlaps(r, view) || (size.is_some() && !inside(r, view)) {
            return false;
        }
        let pressed = button_draw(r, label, size);
        let (mx, my) = crate::ui::widgets::pointer();
        return pressed && in_rect((mx, my), view);
    }
    button_draw(r, label, size)
}

// The «?» pop-up's states (backlog 1508): the pinned one (a click), the one under the pointer on the
// desktop, and the buttons drawn this frame (the next frame's outside-click test).
local! {
    /// The «?» pop-up a click pinned: its text, until a click outside it or Esc.
    static HELP_PINNED: std::cell::RefCell<Option<String>> = const { std::cell::RefCell::new(None) };
    /// The «?» buttons drawn this frame: the next frame's click test takes them.
    static HELP_SPOTS: std::cell::RefCell<Vec<Rect>> = const { std::cell::RefCell::new(Vec::new()) };
    /// The «?» under the pointer this frame (the desktop shows its pop-up without a click).
    static HELP_HOVER: std::cell::RefCell<Option<String>> = const { std::cell::RefCell::new(None) };
}

/// A «?» button's size: the row's button height, at least 44 dp on a phone.
fn help_size(geo: &RowGeo) -> f32 {
    if geo.btn_size.is_some() { geo.row_h.max(44.0 * geo.k) } else { geo.row_h }
}

/// A row's «?» button (backlog 1508) at the row's right end, its top at `y`: pressed, it pins its
/// pop-up (pressed again, it unpins); on the desktop the pointer over it shows the pop-up too.
fn help_button(c: &RowCol, geo: &RowGeo, y: f32, text: &str) {
    let s = help_size(geo);
    let r = Rect::new(c.x + c.w - s, y, s, s);
    HELP_SPOTS.with(|h| h.borrow_mut().push(r));
    let (mx, my) = crate::ui::widgets::pointer();
    if geo.btn_size.is_none() && in_rect((mx, my), r) && in_adv_view(r) {
        HELP_HOVER.with(|h| *h.borrow_mut() = Some(text.to_string()));
    }
    if scroll_button(r, "?", geo.btn_size) {
        let opened = HELP_PINNED.with(|p| {
            let mut p = p.borrow_mut();
            let next = if p.as_deref() == Some(text) { None } else { Some(text.to_string()) };
            let open = next.is_some();
            *p = next;
            open
        });
        if opened {
            super::analytics::hint_opened();
        }
    }
}

/// A row: its label on the left (wrapped to the room beside the button, or on its own line above
/// the button when a word does not fit) and its button on the right. Returns whether the button
/// was clicked, and its rectangle.
fn labelled_row(c: &mut RowCol, geo: &RowGeo, label: &str, value: &str) -> (bool, Rect) {
    labelled_row_help(c, geo, label, value, None)
}

local! {
    /// While set (the General tab's language row): `labelled_row_help` draws its label as the original's
    /// checkboxes do, in their face and ink at this size, instead of the Razdor rows' cream.
    static CHECK_LABEL: Cell<Option<f32>> = Cell::new(None);
}

/// A settings row's label line at `(x, y)`: the Razdor rows' cream at `size`, or the checkbox style
/// while [`CHECK_LABEL`] is set.
fn row_label(line: &str, x: f32, y: f32, size: f32) {
    match CHECK_LABEL.with(|s| s.get()) {
        Some(check) => super::dt_font::with_face(super::dt_font::Face::Subtitle, || chrome::shadow_text(line, x, y, check, CHECK_INK)),
        None => chrome::shadow_text(line, x, y, size, chrome::CREAM),
    }
}

/// [`labelled_row`] with a «?» button after its value (backlog 1508) when `help` is given: the
/// long hint that the row would otherwise show under it.
fn labelled_row_help(c: &mut RowCol, geo: &RowGeo, label: &str, value: &str, help: Option<&'static str>) -> (bool, Rect) {
    let help_w = if help.is_some() { help_size(geo) + geo.gap } else { 0.0 };
    let vw = super::typography::Role::Button.with(|| super::dt_font::legacy_metrics_if(true, || measure(value, geo.size).width));
    let bw = (vw + 28.0 * geo.k).max(geo.min_w);
    let room = c.w - bw - 10.0 * geo.k - help_w;
    let right = c.x + c.w - help_w;
    let beside = wrap_label(label, room, geo.size);
    if beside.iter().any(|l| measure(l, geo.size).width > room) {
        let lines = wrap_label(label, c.w - help_w, geo.size);
        for (i, line) in lines.iter().enumerate() {
            row_label(line, c.x, c.y + i as f32 * geo.lh + geo.size * 0.9, geo.size);
        }
        let top = c.y + lines.len() as f32 * geo.lh + 4.0 * geo.k;
        let r = Rect::new(right - bw, top, bw, geo.row_h);
        c.y = top + geo.row_h + geo.gap;
        if let Some(text) = help {
            help_button(c, geo, r.y, text);
        }
        return (scroll_button(r, value, geo.btn_size), r);
    }
    let h = geo.row_h.max(beside.len() as f32 * geo.lh);
    let centre = c.y + h / 2.0;
    for (i, line) in beside.iter().enumerate() {
        let base = centre - (beside.len() as f32 - 1.0) * geo.lh / 2.0 + i as f32 * geo.lh + geo.size * 0.36;
        row_label(line, c.x, base, geo.size);
    }
    let r = Rect::new(right - bw, c.y + (h - geo.row_h) / 2.0, bw, geo.row_h);
    c.y += h + geo.gap;
    if let Some(text) = help {
        help_button(c, geo, r.y, text);
    }
    (scroll_button(r, value, geo.btn_size), r)
}

/// A settings row whose value is plain text, not a button (the cloud's state): beside the label when
/// both fit, else under it, left-aligned. Its «?» help sits at the right, as in [`labelled_row_help`].
fn value_text_row(c: &mut RowCol, geo: &RowGeo, label: &str, value: &str, help: Option<&str>) {
    let help_w = if help.is_some() { help_size(geo) + geo.gap } else { 0.0 };
    let vw = measure(value, geo.size).width;
    let lw = measure(label, geo.size).width;
    let room = c.w - help_w - 10.0 * geo.k;
    let top = c.y;
    let beside = lw + vw + 10.0 * geo.k <= room;
    let help_y = if beside {
        let base = top + geo.row_h / 2.0 + geo.size * 0.36;
        chrome::shadow_text(label, c.x, base, geo.size, chrome::CREAM);
        chrome::shadow_text(value, c.x + c.w - help_w - vw, base, geo.size, chrome::CREAM);
        c.y += geo.row_h + geo.gap;
        top + (geo.row_h - help_size(geo)) / 2.0
    } else {
        chrome::shadow_text(label, c.x, top + geo.size * 0.9, geo.size, chrome::CREAM);
        chrome::shadow_text(value, c.x, top + geo.lh + geo.size * 0.9, geo.size, chrome::CREAM);
        c.y += 2.0 * geo.lh + geo.gap;
        top + (geo.lh - help_size(geo)) / 2.0
    };
    if let Some(text) = help {
        help_button(c, geo, help_y, text);
    }
}

/// The language row (Razdor's «Язык»): the picker's button, on the General tab (`general_desktop`,
/// `general_phone`). The list: Russian, English and the translations found in the install.
fn language_row(c: &mut RowCol, geo: &RowGeo) {
    let current = super::language::current_label();
    // On the General tab the label reads like the original's checkboxes beside it: their face, ink and
    // size (`option_check`), not the Razdor rows' cream (the owner's request, 2026-11-22).
    let check_size = 15.0 * geo.k;
    CHECK_LABEL.with(|s| s.set(Some(check_size)));
    let (clicked, lr) = labelled_row_help(c, geo, tr("Language"), &current, Row::Language.help_text());
    CHECK_LABEL.with(|s| s.set(None));
    if clicked || super::snapshot::open_language_list() {
        super::language::open_list(lr, geo.k);
    }
}

/// One row of a settings pane (the same widgets the settings window had them in).
fn draw_row(row: Row, c: &mut RowCol, geo: &RowGeo, audio: &mut super::audio::Settings, over_map: bool, install_wide: bool) {
    let yes_no = |on: bool| -> &'static str {
        if on {
            tr("On")
        } else {
            tr("Off")
        }
    };
    match row {
        Row::MapZoom => {
            // The map's own zoom (Razdor's): the wheel steps from it, 0 comes back to it; locked,
            // the wheel and +/- leave it alone. The slider sits under the row.
            let lock = if audio.zoom_locked { tr("Locked") } else { tr("Wheel and +/-") };
            if labelled_row_help(c, geo, tr("Map zoom"), lock, Row::MapZoom.help_text()).0 {
                audio.zoom_locked = !audio.zoom_locked;
            }
            // The zoom's slider is a row like the other sliders (the owner's request, backlog 1592): its
            // value («×1.00») is its label, and the arrows step the zoom by 0.05, as the wheel does.
            let (lo, hi) = super::world_view::ZOOM_RANGE;
            let label = format!("×{:.2}", audio.map_zoom);
            if let Some(v) = slider_row_at(c, geo, &label, (audio.map_zoom - lo) / (hi - lo), 0.05 / (hi - lo)) {
                audio.map_zoom = ((lo + v * (hi - lo)) / 0.05).round() * 0.05;
            }
        }
        // The speed sliders moved here from the General tab (backlog 1591).
        Row::ScrollSpeed => slider_draw(c, geo, audio, 2),
        Row::WalkSpeed => slider_draw(c, geo, audio, 3),
        Row::AnimSpeed => slider_draw(c, geo, audio, 4),
        Row::GraphicsQuality => {
            // Razdor's (the owner's decision, 2026-11-12): one row sets the map's look in one go («Своё» when a
            // setting differs from every preset). A click steps low, medium, high.
            let value = super::quality_preset::label(super::quality_preset::current(audio));
            if labelled_row_help(c, geo, tr("Graphics quality"), value, Row::GraphicsQuality.help_text()).0 {
                let next = super::quality_preset::next(audio);
                super::quality_preset::set(audio, next);
            }
        }
        Row::MapResolution => {
            // Razdor's (the owner's request, 2026-11-10): the map's drawing resolution for low-end phones.
            let value = super::map_scale::label(audio.map_render_scale);
            if labelled_row(c, geo, tr("Map resolution"), &value).0 {
                audio.map_render_scale = super::map_scale::next(audio.map_render_scale);
            }
        }
        Row::FrameCap => {
            // Razdor's (the owner's request, 2026-11-10): a frame rate cap, to save heat and battery.
            let value = match audio.frame_cap {
                0 => tr("No cap").to_string(),
                cap => cap.to_string(),
            };
            if labelled_row(c, geo, tr("Frame rate cap"), &value).0 {
                audio.frame_cap = super::frame_cap::next(audio.frame_cap);
            }
        }
        Row::MapView => {
            // Razdor's (the owner's decision, 2026-11-02): the world map's 2.5D view, and the two
            // first-person views within it (2026-11-10): flat, 2.5D, third person, first person, flat.
            if labelled_row_help(c, geo, tr("Map view"), map_view_label(audio), Row::MapView.help_text()).0 {
                use super::audio::MapView;
                audio.set_map_view(match audio.map_view() {
                    MapView::Flat => MapView::TwoAndHalfD,
                    MapView::TwoAndHalfD => MapView::Third,
                    MapView::Third => MapView::First,
                    MapView::First => MapView::Flat,
                });
            }
        }
        Row::FarGround => {
            if labelled_row_help(c, geo, tr("Far ground"), far_ground_label(audio), Row::FarGround.help_text()).0 {
                // Up, Horizon, Globe, then Up. The horizon bit stays on for the globe, so a version that
                // does not know «Шар» shows the horizon.
                (audio.map_horizon, audio.map_globe) = match audio.far_ground() {
                    super::view25::FarGround::Up => (true, false),
                    super::view25::FarGround::Horizon => (true, true),
                    super::view25::FarGround::Globe => (false, false),
                };
            }
        }
        Row::AutoTurn => {
            // Razdor's (the owner's request, 2026-11-11): the third person's camera turns toward the hero's walk.
            if labelled_row_help(c, geo, tr("Camera follows the hero"), yes_no(audio.map_auto_turn), Row::AutoTurn.help_text()).0 {
                audio.map_auto_turn = !audio.map_auto_turn;
            }
        }
        Row::CurveStart => {
            // Razdor's (the owner's request, 2026-11-11): the curve's flat part, per camera (the active one).
            let tune = *active_tune_mut(audio);
            let value = format!("{} {}", tune.flat, tr("cells"));
            if let Some(v) = tune_slider(c, geo, tr("Curve start"), &value, CameraTune::flat_pos(tune.flat), Row::CurveStart.help_text()) {
                active_tune_mut(audio).flat = CameraTune::flat_at(v);
            }
        }
        Row::CurveStrength => {
            // The strength is a multiplier on the arc radius, on a log2 scale: each slider step doubles or halves
            // the curve by the same amount, and 1 (100%) is its middle.
            let tune = *active_tune_mut(audio);
            let value = format!("{}%", (tune.strength * 100.0).round());
            if let Some(v) = tune_slider(c, geo, tr("Curve strength"), &value, CameraTune::strength_pos(tune.strength), Row::CurveStrength.help_text()) {
                active_tune_mut(audio).strength = CameraTune::strength_at(v);
            }
        }
        Row::CameraHeight => {
            // Razdor's (the owner's request, 2026-11-11): the camera's height, per camera: the third person's
            // distance from the hero as a share of the constants', the first person's eye height in cells.
            let eyes = audio.map_view() == super::audio::MapView::First;
            let tune = *active_tune_mut(audio);
            let value = if eyes { format!("{:.2} {}", tune.height, tr("cells")) } else { format!("{}%", (tune.height * 100.0).round()) };
            if let Some(v) = tune_slider(c, geo, tr("Camera height"), &value, CameraTune::height_pos(tune.height, eyes), Row::CameraHeight.help_text()) {
                active_tune_mut(audio).height = CameraTune::height_at(v, eyes);
            }
        }
        Row::CameraPitch => {
            let eyes = audio.map_view() == super::audio::MapView::First;
            let tune = *active_tune_mut(audio);
            let value = format!("{}°", tune.pitch.round());
            if let Some(v) = tune_slider(c, geo, tr("Camera tilt"), &value, CameraTune::pitch_pos(tune.pitch, eyes), Row::CameraPitch.help_text()) {
                active_tune_mut(audio).pitch = CameraTune::pitch_at(v, eyes);
            }
        }
        Row::CameraFov => {
            let tune = *active_tune_mut(audio);
            let value = format!("{}°", tune.fov.round());
            if let Some(v) = tune_slider(c, geo, tr("Field of view"), &value, CameraTune::fov_pos(tune.fov), Row::CameraFov.help_text()) {
                active_tune_mut(audio).fov = CameraTune::fov_at(v);
            }
        }
        Row::CurveReset => {
            // Razdor's: the view the settings show goes back to the constants (its curve and camera).
            if labelled_row(c, geo, tr("Curve and camera"), tr("Defaults")).0 {
                let eyes = audio.map_view() == super::audio::MapView::First;
                *active_tune_mut(audio) = if eyes { FIRST_TUNE } else { THIRD_TUNE };
            }
        }
        Row::SpriteSize => {
            let value = sprite_size_label(audio.map_sprite_size);
            if labelled_row(c, geo, tr("Sprite size"), &value).0 {
                audio.map_sprite_size = super::world_view::next_sprite_size(audio.map_sprite_size);
            }
        }
        Row::TwoFingerTurn => {
            if labelled_row(c, geo, tr("Two-finger turn"), yes_no(audio.map_twist)).0 {
                audio.map_twist = !audio.map_twist;
            }
        }
        Row::MapEdge => {
            // «Продолжать карту за краем» (Razdor's, off by default).
            if labelled_row_help(c, geo, tr("Extend the map past its edges"), yes_no(audio.map_extended), Row::MapEdge.help_text()).0 {
                audio.map_extended = !audio.map_extended;
            }
        }
        Row::Lighting => {
            // Razdor's, off by default: the map's light (`daylight`), cycled through its modes.
            let value = match audio.map_light {
                LightMode::Off => tr("Off"),
                LightMode::GameClock => tr("Game clock"),
                LightMode::Cycle => tr("Real-time cycle"),
                LightMode::Fixed => tr("Fixed hour"),
            };
            if labelled_row_help(c, geo, tr("Lighting"), value, Row::Lighting.help_text()).0 {
                audio.map_light = audio.map_light.next();
            }
        }
        Row::SteadyBrightness => {
            // Razdor's, off by default, under «Освещение»: the light's colour changes, its brightness does not.
            if labelled_row_help(c, geo, tr("Steady brightness"), yes_no(audio.map_steady), Row::SteadyBrightness.help_text()).0 {
                audio.map_steady = !audio.map_steady;
            }
        }
        Row::Shadows => {
            // Razdor's, painted by default: the shadows of the original, or cast by the sun (`shadow`).
            let value = match audio.map_shadows {
                ShadowMode::Painted => tr("Painted"),
                ShadowMode::Sun => tr("From the sun"),
            };
            if labelled_row_help(c, geo, tr("Shadows"), value, Row::Shadows.help_text()).0 {
                audio.map_shadows = match audio.map_shadows {
                    ShadowMode::Painted => ShadowMode::Sun,
                    ShadowMode::Sun => ShadowMode::Painted,
                };
            }
        }
        Row::LightQuality => {
            // Razdor's, with the light: how many point lights light the map (`lights::Quality`); the
            // device's level until the row is clicked.
            let quality = audio.map_light_quality.unwrap_or_else(|| super::lights::default_quality(super::display::dp_px().is_some()));
            let value = match quality {
                super::lights::Quality::High => tr("High"),
                super::lights::Quality::Medium => tr("Medium"),
                super::lights::Quality::Low => tr("Low"),
            };
            if labelled_row(c, geo, tr("Light quality"), value).0 {
                audio.map_light_quality = Some(quality.next());
            }
        }
        Row::MapAnim => {
            // Razdor's (the owner's decision 2026-11-11): the map's animations on, near only, or off (`map_anim`).
            let value = match audio.map_anim {
                super::map_anim::Mode::On => tr("Animation: all"),
                super::map_anim::Mode::Near => tr("Animation: near only"),
                super::map_anim::Mode::Off => tr("Animation: off"),
            };
            if labelled_row_help(c, geo, tr("Map animation"), value, Row::MapAnim.help_text()).0 {
                audio.map_anim = audio.map_anim.next();
            }
        }
        Row::GroundBlend => {
            // Razdor's, on by default: the ground's cells blend (`terrain::blend_on`); off draws the cheap ground.
            // Not in any «Качество графики» preset (`quality_preset`).
            if labelled_row_help(c, geo, tr("Ground blending"), yes_no(audio.map_ground_blend), Row::GroundBlend.help_text()).0 {
                audio.map_ground_blend = !audio.map_ground_blend;
            }
        }
        Row::NaturalGround => {
            // Razdor's, off by default: the field edges, shores and roads are uneven (Soft), and Strong also tints the
            // meadows (`terrain::NaturalGround`). A click takes the next level. Only «Оригинал» sets it (`quality_preset`).
            use super::terrain::NaturalGround;
            let value = match audio.map_natural_ground {
                NaturalGround::Off => tr("Natural ground: off"),
                NaturalGround::Soft => tr("Natural ground: soft"),
                NaturalGround::Strong => tr("Natural ground: strong"),
            };
            if labelled_row_help(c, geo, tr("Natural ground"), value, Row::NaturalGround.help_text()).0 {
                audio.map_natural_ground = match audio.map_natural_ground {
                    NaturalGround::Off => NaturalGround::Soft,
                    NaturalGround::Soft => NaturalGround::Strong,
                    NaturalGround::Strong => NaturalGround::Off,
                };
            }
        }
        Row::MapDecor => {
            // Razdor's, off by default: the map's decorations (`world_view::decor`), from the game's own sprites. A click
            // takes the next level. Only «Среднее» and «Высокое» set it (`quality_preset`).
            use super::world_view::decor::DecorLevel;
            let value = match audio.map_decor {
                DecorLevel::Off => tr("Map decor: off"),
                DecorLevel::Few => tr("Map decor: few"),
                DecorLevel::Normal => tr("Map decor: normal"),
            };
            if labelled_row_help(c, geo, tr("Map decorations"), value, Row::MapDecor.help_text()).0 {
                audio.map_decor = match audio.map_decor {
                    DecorLevel::Off => DecorLevel::Few,
                    DecorLevel::Few => DecorLevel::Normal,
                    DecorLevel::Normal => DecorLevel::Off,
                };
            }
        }
        Row::Mist => {
            // Razdor's, off by default: the unexplored land is the original's black, a plain mist, soft
            // clouds or the billows (`mist`). A click takes the next one.
            use super::mist::MistMode;
            let value = match audio.map_mist {
                MistMode::Off => tr("No"),
                MistMode::Flat => tr("Simple"),
                MistMode::Clouds => tr("Clouds"),
                MistMode::Billows => tr("Billows"),
            };
            if labelled_row_help(c, geo, tr("Mist instead of black"), value, Row::Mist.help_text()).0 {
                audio.map_mist = match audio.map_mist {
                    MistMode::Off => MistMode::Flat,
                    MistMode::Flat => MistMode::Clouds,
                    MistMode::Clouds => MistMode::Billows,
                    MistMode::Billows => MistMode::Off,
                };
            }
        }
        Row::LightCycle => {
            // The real minutes of one game day: 12, 24 or 48.
            let value = trf!("{minutes} min", minutes = audio.map_light_cycle);
            if labelled_row(c, geo, tr("Day length"), &value).0 {
                audio.map_light_cycle = match audio.map_light_cycle {
                    12 => 24,
                    24 => 48,
                    _ => 12,
                };
            }
        }
        Row::LightHour => {
            // The fixed hour, in steps of three.
            let value = format!("{}:00", audio.map_light_hour);
            if labelled_row(c, geo, tr("Hour"), &value).0 {
                audio.map_light_hour = (audio.map_light_hour / 3 * 3 + 3) % 24;
            }
        }
        Row::DepthModel => {
            // Razdor's: the model is downloaded only on this row's click, once (`depth::fetch`).
            let value: String = match depth::fetch::status() {
                depth::fetch::Status::Installed => tr("Installed").to_string(),
                depth::fetch::Status::Downloading(percent) => trf!("Downloading {percent}%", percent = percent).to_string(),
                depth::fetch::Status::Failed => tr("Download failed").to_string(),
                depth::fetch::Status::Absent => tr("Download (50 MB)").to_string(),
            };
            if labelled_row_help(c, geo, tr("Depth model for mods"), &value, Row::DepthModel.help_text()).0 {
                depth::fetch::start();
            }
        }
        Row::LiveWater => {
            // Razdor's, off by default: the water moves (`water`), style only.
            if labelled_row_help(c, geo, tr("Moving water"), yes_no(audio.map_live_water), Row::LiveWater.help_text()).0 {
                audio.map_live_water = !audio.map_live_water;
            }
        }
        Row::WaterRate => {
            // Razdor's, with the moving water: how often the water is redrawn (`water::FrameRate`).
            let value = match audio.map_water_rate {
                super::water::FrameRate::EveryFrame => tr("Every frame"),
                super::water::FrameRate::EveryOther => tr("Every other frame"),
                super::water::FrameRate::EveryThird => tr("Every third frame"),
            };
            if labelled_row(c, geo, tr("Water animation rate"), value).0 {
                audio.map_water_rate = audio.map_water_rate.next();
            }
        }
        Row::WaterQuality => {
            // Razdor's, with the moving water: the water's picture at full, three-quarter or half size.
            let value = match audio.map_water_quality {
                super::water::Quality::High => tr("High"),
                super::water::Quality::Medium => tr("Medium"),
                super::water::Quality::Low => tr("Low"),
            };
            if labelled_row(c, geo, tr("Water quality"), value).0 {
                audio.map_water_quality = audio.map_water_quality.next();
            }
        }
        Row::Weather => {
            // Razdor's, off by default: the weather follows the land (`weather`), style only.
            if labelled_row_help(c, geo, tr("Weather"), yes_no(audio.map_weather), Row::Weather.help_text()).0 {
                audio.map_weather = !audio.map_weather;
            }
        }
        Row::CloudShadows => {
            // Razdor's, off by default: the drifting cloud shadows (`cloud_shadow`), style only. «Среднее» and «Высокое» set it.
            if labelled_row_help(c, geo, tr("Cloud shadows"), yes_no(audio.map_cloud_shadows), Row::CloudShadows.help_text()).0 {
                audio.map_cloud_shadows = !audio.map_cloud_shadows;
            }
        }
        Row::LivingMap => {
            // Razdor's, off by default: the map lives (`living`), style only.
            if labelled_row_help(c, geo, tr("Living map"), yes_no(audio.map_living), Row::LivingMap.help_text()).0 {
                audio.map_living = !audio.map_living;
            }
        }
        Row::Holiday => {
            // Razdor's, off by default: the winter and holiday look (`holiday`), style only.
            if labelled_row_help(c, geo, tr("Holiday look"), yes_no(audio.map_holiday), Row::Holiday.help_text()).0 {
                audio.map_holiday = !audio.map_holiday;
            }
        }
        Row::Snowfall => {
            // Razdor's, on by default: the falling snow (`holiday::snowfall`); the snow on the land is the look's own.
            if labelled_row_help(c, geo, tr("Snowfall"), yes_no(audio.map_snowfall), Row::Snowfall.help_text()).0 {
                audio.map_snowfall = !audio.map_snowfall;
            }
        }
        Row::MapBattles => {
            if labelled_row(c, geo, tr("Battles on the map"), yes_no(audio.battle_marks)).0 {
                audio.battle_marks = !audio.battle_marks;
            }
        }
        Row::ArmyList => {
            if labelled_row(c, geo, tr("Minimap army list"), yes_no(audio.army_list)).0 {
                audio.army_list = !audio.army_list;
            }
        }
        Row::LeaderName => {
            if labelled_row(c, geo, tr("Leader's name"), yes_no(audio.leader_caption)).0 {
                audio.leader_caption = !audio.leader_caption;
            }
        }
        Row::ChronicleSummary => {
            if labelled_row(c, geo, tr("Summary after a map"), yes_no(audio.chronicle_summary)).0 {
                audio.chronicle_summary = !audio.chronicle_summary;
            }
        }
        Row::BatterySaver => {
            // Razdor's (the owner's request, 2026-11-11): the map's idle frames are rarely drawn (`frame_cap`).
            if labelled_row_help(c, geo, tr("Battery saver"), yes_no(audio.battery_saver), Row::BatterySaver.help_text()).0 {
                audio.battery_saver = !audio.battery_saver;
            }
        }
        Row::RecordGame => {
            if labelled_row(c, geo, tr("Record the game"), yes_no(audio.record_game)).0 {
                audio.record_game = !audio.record_game;
            }
        }
        Row::MinimapCorner => {
            // Razdor's (a player's report): the minimap's corner, cycled clockwise.
            let corner = match minimap::corner() {
                minimap::Corner::TopRight => tr("Top right"),
                minimap::Corner::BottomRight => tr("Bottom right"),
                minimap::Corner::BottomLeft => tr("Bottom left"),
                minimap::Corner::TopLeft => tr("Top left"),
            };
            if labelled_row(c, geo, tr("Minimap corner"), corner).0 {
                minimap::set_corner(minimap::corner().next());
            }
        }
        Row::MinimapReset => {
            if labelled_row(c, geo, tr("Minimap size and place"), tr("Reset")).0 {
                minimap::reset();
            }
        }
        Row::AiStrength => {
            let strength = ai_strength(audio);
            let label = match strength {
                AiStrength::Original => tr("As in the original"),
                AiStrength::Improved => tr("Improved"),
                AiStrength::Max => tr("Maximum (Razdor)"),
            };
            if labelled_row_help(c, geo, tr("Battle AI strength"), label, Row::AiStrength.help_text()).0 {
                set_ai_strength(audio, strength.next());
            }
        }
        Row::KeepFormation => {
            // Razdor's deviation (the owner's request): units go back to their cells after a battle.
            if labelled_row(c, geo, tr("Keep formation after battle"), yes_no(audio.keep_formation)).0 {
                audio.keep_formation = !audio.keep_formation;
            }
        }
        Row::MaxGuard => {
            if labelled_row(c, geo, tr("Max guards casters"), yes_no(audio.max_guard)).0 {
                audio.max_guard = !audio.max_guard;
            }
        }
        Row::ArmyArrangement => {
            // Razdor's (the owner's decision after players' reports): clicks, dragging or both.
            let label = match audio.formation_controls {
                super::unit_drag::Controls::Clicks => tr("Clicks"),
                super::unit_drag::Controls::Drag => tr("Dragging"),
                super::unit_drag::Controls::Both => tr("Both"),
            };
            if labelled_row_help(c, geo, tr("Army arrangement"), label, Row::ArmyArrangement.help_text()).0 {
                audio.formation_controls = audio.formation_controls.next();
            }
        }
        Row::Impossible => {
            // DT's own option («Невозможный уровень сложности»), read at the next start: None follows the install.
            let on = impossible(audio);
            if labelled_row_help(c, geo, tr("Impossible difficulty"), if on { tr("Yes") } else { tr("No") }, Row::Impossible.help_text()).0 {
                audio.impossible = Some(!on);
            }
        }
        Row::WideFront => {
            // DT's own option («Широкий первый ряд»), from the next battle: None follows the install.
            let on = wide_row(audio, install_wide);
            if labelled_row_help(c, geo, tr("Wide front row"), if on { tr("Yes") } else { tr("No") }, Row::WideFront.help_text()).0 {
                audio.wide_row = Some(!on);
            }
        }
        Row::HitShake => {
            // Razdor's, off by default: the battle field shakes on a hit (`battle_view::Shake`), style only.
            if labelled_row_help(c, geo, tr("Hit shake"), yes_no(audio.hit_shake), Row::HitShake.help_text()).0 {
                audio.hit_shake = !audio.hit_shake;
            }
        }
        Row::Screen => {
            // Windowed, borderless or full screen, set at once (`display::follow_settings`); a phone has two.
            let phone = super::display::dp_px().is_some();
            let label = if phone { tr("Screen") } else { tr("Screen (Alt+Enter)") };
            if labelled_row(c, geo, label, audio.display.for_device(phone).label()).0 {
                audio.display = audio.display.next_on(phone);
            }
        }
        Row::BottomBar => {
            // «Размер нижней панели» (Razdor's, phones only): the bar's size as the phone shows it.
            if labelled_row(c, geo, tr("Bottom bar size"), super::display::bar_size_label(audio.bottom_bar_size)).0 {
                audio.bottom_bar_size = super::display::next_bar_size(audio.bottom_bar_size);
            }
        }
        Row::InterfaceScale => {
            let fit = chrome::fit_k();
            let value = super::display::scale_label(audio.ui_scale, fit);
            if labelled_row(c, geo, tr("Interface scale"), &value).0 {
                audio.ui_scale = super::display::next_scale(audio.ui_scale, fit);
            }
        }
        Row::Font => {
            let label = match audio.font {
                super::dt_font::FontMode::Original => tr("As in the original"),
                super::dt_font::FontMode::Modern => tr("Modern"),
            };
            if labelled_row(c, geo, tr("Font"), label).0 {
                audio.font = audio.font.next();
            }
        }
        Row::TextSize => {
            if labelled_row(c, geo, tr("Text size"), super::display::text_size_label(audio.text_size)).0 {
                audio.text_size = super::display::next_text_size(audio.text_size);
            }
        }
        Row::LargeWindows => {
            if labelled_row(c, geo, tr("Large message windows"), yes_no(audio.large_windows)).0 {
                audio.large_windows = !audio.large_windows;
            }
        }
        Row::MenuFrame => {
            // Razdor's (the contributor's change, merged with the owner's yes 2026-11-22): the menu's picture stretched or cropped. Look only.
            if labelled_row_help(c, geo, tr("Menu background"), audio.menu_frame.label(), Row::MenuFrame.help_text()).0 {
                audio.menu_frame = audio.menu_frame.next();
            }
        }
        Row::CrtEffect => {
            // Razdor's (the owner's request, 2026-11-21): an old monitor's look over the whole screen. Look only.
            if labelled_row_help(c, geo, tr("CRT effect"), audio.crt.label(), Row::CrtEffect.help_text()).0 {
                audio.crt = audio.crt.next();
            }
        }
        Row::CrtQuality => {
            let quality = audio.crt_quality.unwrap_or_else(super::crt::platform_default);
            if labelled_row(c, geo, tr("CRT quality"), quality.label()).0 {
                audio.crt_quality = Some(quality.next());
            }
        }
        Row::CrtCurve => {
            if labelled_row(c, geo, tr("Curved screen"), yes_no(audio.crt_curve)).0 {
                audio.crt_curve = !audio.crt_curve;
            }
        }
        Row::Orientation => {
            if labelled_row(c, geo, tr("Screen orientation"), orientation_label(audio.orientation)).0 {
                audio.orientation = match audio.orientation {
                    None => Some(super::audio::Orientation::Landscape),
                    Some(super::audio::Orientation::Landscape) => Some(super::audio::Orientation::Portrait),
                    Some(super::audio::Orientation::Portrait) => None,
                };
            }
        }
        Row::Language => language_row(c, geo),
        Row::Keys => {
            // The keys window (Razdor's, the owner's request): every action's key, rebound by a click.
            if labelled_row(c, geo, tr("Keyboard shortcuts"), tr("Keys…")).0 {
                KEYS_OPEN.with(|o| o.set(true));
                KEYS_FROM_HELP.with(|f| f.set(false));
            }
        }
        Row::Updates => {
            // Updates from the GitHub releases (`razdor::update`); on a phone Ask and Off only.
            let phone_ui = updates_phone();
            if labelled_row_help(c, geo, tr("Updates"), updates_label(audio.updates, phone_ui), Row::Updates.help_text()).0 {
                audio.updates = audio.updates.next_on(phone_ui);
            }
            let state = super::update_view::status_label();
            if labelled_row(c, geo, &state, tr("Check now")).0 {
                super::update_view::check_by_hand();
            }
        }
        Row::Bench => bench_row(c, geo, over_map),
        Row::DebugMode => {
            // Razdor's «Режим отладки»: the performance log and the strip, at once (`diag::set_debug`, each frame).
            if labelled_row_help(c, geo, tr("Debug mode"), yes_no(audio.debug_mode), Row::DebugMode.help_text()).0 {
                audio.debug_mode = !audio.debug_mode;
            }
        }
        Row::SendLog => send_log_row(c, geo),
        Row::Telemetry => {
            // «Помогать Раздору»: the answer as yes or no; a click flips it (`telemetry_view`).
            if labelled_row_help(c, geo, tr("Help Razdor"), yes_no(super::telemetry_view::consent_yes()), Row::Telemetry.help_text()).0 {
                super::telemetry_view::toggle_consent();
            }
        }
        Row::TelemetryId => {
            if labelled_row(c, geo, tr("My id"), tr("Show")).0 {
                super::telemetry_view::open(super::telemetry_view::Panel::Id);
            }
        }
        Row::TelemetryDelete => {
            if labelled_row(c, geo, tr("Delete my data"), tr("Delete…")).0 {
                super::telemetry_view::open(super::telemetry_view::Panel::Delete);
            }
        }
        Row::TelemetryNewId => {
            if labelled_row(c, geo, tr("New id"), tr("New…")).0 {
                super::telemetry_view::open(super::telemetry_view::Panel::NewId);
            }
        }
        Row::CloudSaves => {
            // «Облачные сохранения»: on creates the account (or syncs the one there); off stops the sync.
            let v = super::cloud_view::view();
            if labelled_row(c, geo, tr("Cloud saves"), if v.on { tr("On") } else { tr("Off") }).0 {
                super::cloud_view::toggle();
            }
        }
        Row::CloudState => {
            let v = super::cloud_view::view();
            let help = super::cloud_view::state_help(v.detail.as_deref());
            value_text_row(c, geo, tr("Cloud state"), &v.state, Some(&help));
        }
        Row::CloudSpace => {
            let v = super::cloud_view::view();
            labelled_row(c, geo, tr("Cloud space"), &v.space);
        }
        Row::CloudSync => {
            if labelled_row(c, geo, tr("Sync now"), tr("Sync")).0 {
                super::cloud_view::sync_now();
            }
        }
        Row::CloudLink => {
            if labelled_row(c, geo, tr("Link a device"), tr("Show")).0 && super::cloud_view::view().on {
                super::cloud_view::open(super::cloud_view::Panel::Link);
            }
        }
        Row::CloudEnter => {
            if labelled_row(c, geo, tr("Enter a code"), tr("Enter…")).0 && super::cloud_view::view().on {
                super::cloud_view::open(super::cloud_view::Panel::Enter);
            }
        }
        Row::CloudPhrase => {
            if labelled_row(c, geo, tr("Recovery phrase"), tr("Show…")).0 && super::cloud_view::view().has_account {
                super::cloud_view::open(super::cloud_view::Panel::Phrase);
            }
        }
        Row::CloudDelete => {
            if labelled_row(c, geo, tr("Delete the account"), tr("Delete…")).0 && super::cloud_view::view().has_account {
                super::cloud_view::open(super::cloud_view::Panel::Delete);
            }
        }
        Row::OldSaves => {
            // Razdor's (the owner's request, 2026-11-12): the saves of an older release come in through the picker.
            if labelled_row(c, geo, tr("Move saves from the old Razdor folder…"), tr("Choose")).0 {
                super::saves_move::open_from_settings();
            }
        }
        Row::Import => {
            // «Обновить игру из архива…» (Razdor's): the button, or why it is not offered.
            super::game_import::settings_row(Rect::new(c.x, c.y, c.w, geo.row_h), over_map);
            c.y += geo.row_h + geo.gap;
        }
    }
}

/// Razdor's «Отправить журнал…» (the owner's request, 2026-11-12): the log for a bug report. Android: the
/// same export as the Load window's «Перенос…» (`transfer::start_log_export`: the log, the play log and
/// the last performance report, through the document creator). Desktop: opens the folder with the log.
fn send_log_row(c: &mut RowCol, geo: &RowGeo) {
    #[cfg(target_os = "android")]
    {
        if labelled_row(c, geo, tr("Send the log…"), tr("Send")).0 {
            super::transfer::start_log_export();
        }
    }
    #[cfg(not(target_os = "android"))]
    {
        if labelled_row(c, geo, tr("Open the log folder"), tr("Open")).0 {
            match razdor::diag::log_path().and_then(|p| p.parent().map(std::path::Path::to_path_buf)) {
                Some(dir) => {
                    let _ = std::fs::create_dir_all(&dir);
                    if !open_folder(&dir) {
                        razdor::diag!("log folder: could not open {}", dir.display());
                    }
                }
                None => razdor::diag!("log folder: there is no log folder"),
            }
        }
    }
}

/// Razdor's «Тест производительности» (the owner's request, 2026-11-12): a button that opens the test's choice
/// window (`bench::open_choice`). Over a game it is off, with the reason under it: the test starts from the main
/// menu's settings only.
fn bench_row(c: &mut RowCol, geo: &RowGeo, over_map: bool) {
    if !over_map {
        if labelled_row(c, geo, tr("Performance test"), tr("Run")).0 {
            super::bench::open_choice();
        }
        return;
    }
    let bw = geo.min_w.max(120.0 * geo.k);
    chrome::shadow_text(tr("Performance test"), c.x, c.y + geo.row_h * 0.5 + geo.size * 0.35, geo.size, chrome::CREAM);
    chrome::marble_button(Rect::new(c.x + c.w - bw, c.y, bw, geo.row_h), tr("Run"), false, false);
    chrome::shadow_text(tr("Available from the main menu"), c.x + 4.0 * geo.k, c.y + geo.row_h + geo.size, geo.size * 0.85, Color::new(0.93, 0.87, 0.75, 0.75));
    c.y += geo.row_h + geo.lh + geo.gap;
}

/// Starts a settings pane's scroll view (`view`, screen px): the scroll the last frame settled
/// (`ADV_SCROLL`, clamped to what its content ran past the view by, `ADV_BOTTOM`), the wheel and a
/// finger's slide over it, and its bar at the right edge (24 × `list_k` wide, as the new-game
/// list's). Returns the content's top for this frame (the view's top less the scroll). The content
/// is clipped to the view and drawn and clicked only where it shows (`ADV_VIEW`, `in_adv_view`).
fn pane_begin(view: Rect, step: f32, list_k: f32) -> f32 {
    let most = scroll_most(ADV_BOTTOM.with(|b| b.get()), view.h);
    let mut scroll = ADV_SCROLL.with(|s| s.get()).clamp(0.0, most);
    if most > 0.0 {
        super::widgets::swipe_rows(view, step);
        if crate::ui::widgets::mouse_in(view.x, view.y, view.w, view.h) {
            scroll = pane_wheel_scroll(scroll, wheel(), step, most);
        }
        let bar = Rect::new(view.x + view.w - 24.0 * list_k, view.y, 24.0 * list_k, view.h);
        super::widgets::scrollbar_px(bar, &mut scroll, most, view.h, step);
        // Kept while the content's height is unknown (the first frame): a snapshot's start scroll waits for it.
        ADV_SCROLL.with(|s| s.set(scroll));
    }
    phone_clip(Some(view));
    ADV_VIEW.with(|v| v.set(Some(view)));
    view.y - scroll
}

/// A pane's scroll after `notches` of the wheel (up is positive): `step` px a notch, within `0..=most`.
fn pane_wheel_scroll(scroll: f32, notches: f32, step: f32, most: f32) -> f32 {
    (scroll - notches * step).clamp(0.0, most)
}

/// Ends a pane's scroll view (`pane_begin`): the clip is lifted and the content's height, from the
/// top `top` (screen px) down to `content_bottom`, is kept for the next frame's scroll range.
fn pane_end(top: f32, content_bottom: f32) {
    phone_clip(None);
    ADV_VIEW.with(|v| v.set(None));
    ADV_BOTTOM.with(|b| b.set(content_bottom - top));
}

/// Starts a settings frame's «?» pop-up state: a click outside the «?» buttons closes the pinned
/// pop-up (the click is taken), and Esc closes it and not the window (the press is swallowed, so
/// the window's own Esc check sees none). The buttons drawn last frame are the click test's.
fn help_frame_start() {
    let spots = HELP_SPOTS.with(|h| std::mem::take(&mut *h.borrow_mut()));
    HELP_HOVER.with(|h| *h.borrow_mut() = None);
    if HELP_PINNED.with(|p| p.borrow().is_some()) {
        let (mx, my) = crate::ui::widgets::pointer();
        if key(KeyCode::Escape) {
            HELP_PINNED.with(|p| *p.borrow_mut() = None);
            swallow_input();
        } else if clicked() && !spots.iter().any(|r| in_rect((mx, my), *r)) {
            HELP_PINNED.with(|p| *p.borrow_mut() = None);
            swallow_input();
        }
    }
}

/// The «?» pop-up to draw this frame, last (over the rows): the pinned one, or the one under the
/// pointer on the desktop.
fn draw_help_pop(k: f32, phone: bool) {
    let shown = HELP_PINNED.with(|p| p.borrow().clone()).or_else(|| HELP_HOVER.with(|h| h.borrow().clone()));
    if let Some(text) = shown {
        help_popup(&text, k, phone);
    }
}

/// A group's rows in the pane `view`: one column, scrolling when they run past the view.
#[allow(clippy::too_many_arguments)]
fn group_pane(audio: &mut super::audio::Settings, over_map: bool, group: Group, view: Rect, geo: &RowGeo, step: f32, list_k: f32, install_wide: bool) {
    let top = pane_begin(view, step, list_k);
    let pad = 12.0 * geo.k;
    let mut c = RowCol { x: view.x + pad, w: view.w - 2.0 * pad - 28.0 * list_k, y: top + pad };
    // A phone's labels and hints take their requested size under every font (backlog 1509).
    super::dt_font::legacy_metrics_if(geo.btn_size.is_some(), || {
        for row in group.rows() {
            if row.shown(audio) {
                draw_row(*row, &mut c, geo, audio, over_map, install_wide);
            }
        }
    });
    pane_end(top, c.y);
}

/// The slider row `i` of the settings (0..5): the label (the install's own name for it, as the
/// original's window had) and the value (0..1). Rows 0 and 1, the volumes, are on the General tab;
/// 2, the map's scroll speed, on «Карта»; 3, the hero's walking speed, and 4, the battle animation
/// speed, on «Бой и армия» (the owner's request, backlog 1591).
fn slider_row(audio: &super::audio::Settings, i: usize) -> (String, f32) {
    // The Evolution Mod has four slider rows, labelled `Option0`…`Option3` (its exe builds the key from
    // `Option` and the row number); the Community's five are `OptionSld0`…`OptionSld4`.
    let mod_rows = chrome::install_option("Option0").is_some() && chrome::install_option("OptionSld0").is_none();
    let slider_label = |n: usize, ours: &'static str| own("Options", &if mod_rows { format!("Option{n}") } else { format!("OptionSld{n}") }, ours);
    match i {
        0 => (slider_label(0, n_("Background music volume")), audio.music_volume),
        1 => (slider_label(1, n_("Sound effects volume")), audio.sfx_volume),
        2 => (slider_label(2, n_("Map scroll speed")), scroll_speed(audio) / 100.0),
        3 => (slider_label(3, n_("Hero's walking speed")), walk_speed(audio) / razdor::rules::game::WALK_SPEED_MAX as f32),
        // The Community's "Скорость анимаций в битве" (`AnimationSpeed`); the Evolution Mod's window has
        // no such row, and Razdor shows it for every install under its own label (the owner, 2026-10-29).
        _ => {
            let label = if mod_rows { tr(n_("Battle animation speed")).to_string() } else { slider_label(4, n_("Battle animation speed")) };
            (label, anim_speed(audio).unwrap_or(0.0) / 99.0)
        }
    }
}

/// A slider row of the General tab moved to `v` from `old`: the volumes step (1% each), the others
/// are set at once.
fn set_slider(audio: &mut super::audio::Settings, i: usize, old: f32, v: f32) {
    match i {
        0 | 1 => {
            let steps = ((v - old) / super::audio::VOLUME_STEP).round() as i32;
            if i == 0 {
                audio.music_muted = false;
                audio.step_music(steps);
            } else {
                audio.sfx_muted = false;
                audio.step_sfx(steps);
            }
        }
        2 => audio.scroll_speed = Some((v * 100.0).round()),
        3 => audio.walk_speed = Some((v * razdor::rules::game::WALK_SPEED_MAX as f32).round()),
        _ => audio.anim_speed = Some((v * 99.0).round()),
    }
}

/// A slider row at `c` in a settings pane, in the style of the General tab's sliders: the label on the
/// left (`label`), ◀ track ▶ on the right, 30 px high on the desktop and 40 dp on a phone. Returns the
/// new value (0..1) when moved, and moves `c` down past the row. `step` is what an arrow moves it.
fn slider_row_at(c: &mut RowCol, geo: &RowGeo, label: &str, value: f32, step: f32) -> Option<f32> {
    let (h, size) = if geo.btn_size.is_some() { (40.0 * geo.k, geo.size) } else { (30.0 * geo.k, 15.0 * geo.k) };
    let r = Rect::new(c.x, c.y, c.w, h);
    c.y += h + geo.gap;
    // On a phone a row only partly in the scroll view is neither drawn nor moved (as its buttons).
    let shown = geo.btn_size.is_none() || ADV_VIEW.with(|v| v.get()).is_none_or(|view| inside(r, view));
    option_slider_step(r, label, value, size, step).filter(|_| shown && in_adv_view(r))
}

/// The settings slider `i` (see [`slider_row`]) as a row of a pane: moved, it sets its setting at once.
fn slider_draw(c: &mut RowCol, geo: &RowGeo, audio: &mut super::audio::Settings, i: usize) {
    let (label, value) = slider_row(audio, i);
    if let Some(v) = slider_row_at(c, geo, &label, value, 0.05) {
        set_slider(audio, i, value, v);
    }
}

/// The checkboxes of the General tab, top to bottom, as (key, label, on, ink): the original's seven
/// (`Option5`…`Option11`; the original's `Option4`, «Не загружать музыку и звуки», is removed, the
/// owner's decision, 2026-11-10), and on a phone the touchpad mode after them.
fn general_checks(audio: &super::audio::Settings) -> Vec<(&'static str, String, bool, Color)> {
    let mut checks = vec![
        ("Option5", own("Options", "Option5", n_("Show FPS")), audio.show_fps, CHECK_INK),
        ("Option6", own("Options", "Option6", n_("Turn off hints")), hints_off(audio), CHECK_INK),
        ("Option7", own("Options", "Option7", n_("Automatically pursue the chosen army")), pursue(audio), CHECK_INK),
        ("Option8", own("Options", "Option8", n_("Automatically save the current game")), autosave(audio), CHECK_INK),
    ];
    if super::touchpad::MOBILE {
        checks.push(("Touchpad", own("Options", "RazdorTouchpad", n_("Touchpad mode (the screen moves a cursor)")), audio.touchpad.unwrap_or(false), CHECK_INK));
    }
    checks
}

/// A checkbox of the General tab clicked while it was `on`: it takes the other state. The touchpad
/// mode takes effect on «Принять» only (`apply_options`).
fn toggle_check(audio: &mut super::audio::Settings, key: &str, on: bool) {
    match key {
        "Option5" => audio.show_fps = !on,
        "Option6" => audio.hints_off = Some(!on),
        "Option7" => audio.pursue = Some(!on),
        "Option8" => audio.autosave = Some(!on),
        "Touchpad" => audio.touchpad = Some(!on),
        _ => {}
    }
}

/// The General tab on the desktop: the original's two volume rows and seven checkboxes at their
/// places in `pane` (they fit it, so it does not scroll), then Razdor's language picker below them.
/// The speed sliders are on their tabs now.
fn general_desktop(audio: &mut super::audio::Settings, pane: Rect, k: f32) {
    let row = |i: usize| Rect::new(pane.x + 10.0 * k, pane.y + i as f32 * 37.5 * k, pane.w - 20.0 * k, 30.0 * k);
    for i in 0..2 {
        let (label, value) = slider_row(audio, i);
        if let Some(v) = option_slider(row(i), &label, value) {
            set_slider(audio, i, value, v);
        }
    }
    let cx = pane.x + 14.0 * k;
    let cy = |i: usize| row(2).y + 4.0 * k + i as f32 * 27.0 * k;
    let checks = general_checks(audio);
    let n = checks.len();
    for (i, (key, label, on, ink)) in checks.into_iter().enumerate() {
        if option_check(cx, cy(i), &label, on, ink) {
            toggle_check(audio, key, on);
        }
    }
    // Razdor's language picker (Row::Language, the Screen tab's before): under the checkboxes, after the
    // same gap as the battle group, in the desktop's row height. The original's rows are not moved.
    // Its label lines up with the checkboxes' boxes (8 px in from `cx`); the right edge stays as the sliders'.
    let mut c = RowCol { x: cx + 8.0 * k, w: pane.w - 36.0 * k, y: cy(n) + 11.0 * k };
    language_row(&mut c, &RowGeo::desktop(k, super::display::button_grow()));
}

/// The General tab on a phone (dp at `u`): each slider on one line (its label, then its track),
/// 40 dp high at a 44 dp pitch; each checkbox 34 dp for one line of its label, more when it wraps.
/// The pane scrolls, and a row only partly in the view is drawn and clicked where it shows.
fn general_phone(audio: &mut super::audio::Settings, view: Rect, u: f32, list_k: f32) {
    let first = pane_begin(view, 24.0 * u, list_k);
    let x0 = view.x + 4.0 * u;
    let cw = view.w - 28.0 * list_k - 8.0 * u;
    // Razdor's language picker first, at the column's top (the first thing a new player looks for); the
    // sliders and checkboxes follow it, below.
    let mut lang = RowCol { x: x0, w: cw, y: first };
    super::dt_font::legacy_metrics_if(true, || language_row(&mut lang, &RowGeo::phone_compact(u)));
    let top = lang.y;
    let (slider_h, pitch) = (40.0 * u, 44.0 * u);
    let rows: Vec<(String, f32)> = (0..2).map(|i| slider_row(audio, i)).collect();
    let checks = general_checks(audio);
    let lines: Vec<Vec<String>> = checks.iter().map(|c| wrap_label(&c.1, cw - 34.0 * u, 14.0 * u)).collect();
    let check_h: Vec<f32> = lines.iter().map(|l| (10.0 + l.len() as f32 * 18.0).max(34.0) * u).collect();
    let mut y = rows.len() as f32 * pitch + 6.0 * u;
    let mut check_y = Vec::with_capacity(checks.len());
    for h in &check_h {
        check_y.push(y);
        y += h;
    }
    let content_bottom = top + y + 8.0 * u;
    let on_view = |sy: f32, h: f32| sy + h > view.y && sy < view.y + view.h;
    for (i, (label, value)) in rows.iter().enumerate() {
        let sy = top + i as f32 * pitch;
        if !on_view(sy, slider_h) {
            continue;
        }
        let r = Rect::new(x0, sy, cw, slider_h);
        if let Some(v) = option_slider_sized(r, label, *value, 14.0 * u).filter(|_| in_adv_view(r)) {
            set_slider(audio, i, *value, v);
        }
    }
    for (i, (key, _, on, ink)) in checks.iter().enumerate() {
        let (sy, h) = (top + check_y[i], check_h[i]);
        if !on_view(sy, h) {
            continue;
        }
        if option_check_lines(x0, sy, cw, &lines[i], *on, *ink, u) && in_adv_view(Rect::new(x0, sy, cw, h)) {
            toggle_check(audio, key, *on);
        }
    }
    pane_end(first, content_bottom);
}

/// The «?» pop-up (backlog 1508): the game's hint box (`widgets::hint_box_always`) with the text
/// wrapped to its width. On a phone it is 80% of the screen's width (420 dp at most).
fn help_popup(text: &str, k: f32, phone: bool) {
    let w = if phone { (screen_width() * 0.8).min(420.0 * k) } else { 340.0 * k };
    // On a phone the text takes its requested size under «Как в оригинале» too (backlog 1509: the
    // font sheet's native size read 12.9 sp); the desktop keeps the native size.
    super::dt_font::legacy_metrics_if(phone, || {
        let size = super::typography::Role::Hint.size(17.0 * k);
        let lines = super::typography::Role::Hint.with(|| wrap(text, w - 16.0 * k, size));
        let lines: Vec<(String, Color)> = lines.into_iter().map(|l| (l, chrome::CREAM)).collect();
        super::widgets::hint_box_always(&lines, w);
    });
}

/// A snapshot scene's «?» pop-up pinned (`RAZDOR_SCENE_HELP=<row>`, the row's name as `Row` spells it).
pub fn scene_help(row: &str) {
    if let Some(text) = Row::ALL.iter().find(|r| format!("{r:?}") == row).and_then(|r| r.help_text()) {
        HELP_PINNED.with(|p| *p.borrow_mut() = Some(text.to_string()));
    }
}

/// Whether two rectangles share a point.
fn overlaps(a: Rect, b: Rect) -> bool {
    a.x < b.x + b.w && b.x < a.x + a.w && a.y < b.y + b.h && b.y < a.y + a.h
}

/// Whether `r` lies wholly inside `view`.
fn inside(r: Rect, view: Rect) -> bool {
    r.x >= view.x && r.y >= view.y && r.x + r.w <= view.x + view.w && r.y + r.h <= view.y + view.h
}

/// Whether the point is inside the rectangle.
fn in_rect(p: (f32, f32), r: Rect) -> bool {
    p.0 >= r.x && p.0 < r.x + r.w && p.1 >= r.y && p.1 < r.y + r.h
}

/// Whether a control at `r` may take input now: in a settings pane's scroll view only where it shows.
fn in_adv_view(r: Rect) -> bool {
    ADV_VIEW.with(|v| v.get()).is_none_or(|view| overlaps(r, view))
}

/// A scroll range: how far content that ends `bottom` px down goes past a `view` px high window
/// (0 when it fits).
fn scroll_most(bottom: f32, view: f32) -> f32 {
    (bottom - view).max(0.0)
}

/// `r` scaled by `s` about its centre (the same centre, so the window stays centred in its room).
fn shrink_about_centre(r: Rect, s: f32) -> Rect {
    let (w, h) = (r.w * s, r.h * s);
    let (cx, cy) = (r.x + r.w / 2.0, r.y + r.h / 2.0);
    Rect::new(cx - w / 2.0, cy - h / 2.0, w, h)
}

/// The «Обновления» row's hint on a phone (the row cycles Ask and Off there, `Mode::next_on`).
const UPDATES_PHONE_HINT: &str = n_("Ask: at start a newer version is offered in a window. Off: Razdor does not check for updates.");

/// The update row is the phone's (Ask and Off, the phone's hint) on a phone, held upright or
/// sideways, and on a phone-sized layout (`display::dp_px`).
fn updates_phone() -> bool {
    razdor::platform::MOBILE || super::display::dp_px().is_some()
}

/// The «Обновления» row's value: the mode the row acts on (a stored "Always" reads as "Ask" on a phone).
fn updates_label(mode: razdor::update::Mode, phone: bool) -> &'static str {
    match razdor::update::effective_on(mode, phone) {
        razdor::update::Mode::Ask => tr("Ask"),
        razdor::update::Mode::Always => tr("Always"),
        razdor::update::Mode::Off => tr("Off"),
    }
}

/// The world map's view row: «Плоский», «2.5D», «От третьего лица» or «От первого лица».
fn map_view_label(audio: &super::audio::Settings) -> &'static str {
    use super::audio::MapView;
    match audio.map_view() {
        MapView::Flat => tr("Flat"),
        MapView::TwoAndHalfD => "2.5D",
        MapView::Third => tr("Third person"),
        MapView::First => tr("First person"),
    }
}

/// The curve and camera of the view the settings show: the first person's with that view on, else the third
/// person's (the rows show with either first-person view).
fn active_tune_mut(audio: &mut super::audio::Settings) -> &mut CameraTune {
    if audio.map_view() == super::audio::MapView::First {
        &mut audio.map_first_tune
    } else {
        &mut audio.map_third_tune
    }
}

/// A curve slider row (the zoom row's pattern): its label and value on one line, and under it a track of
/// the value's position `pos` (0..1). Returns the new position when the track is moved.
fn tune_slider(c: &mut RowCol, geo: &RowGeo, label: &str, value: &str, pos: f32, help: Option<&'static str>) -> Option<f32> {
    let help_w = if help.is_some() { help_size(geo) + geo.gap } else { 0.0 };
    let base = c.y + geo.row_h / 2.0 + geo.size * 0.36;
    chrome::shadow_text(label, c.x, base, geo.size, chrome::CREAM);
    let vw = measure(value, geo.size).width;
    chrome::shadow_text(value, c.x + c.w - help_w - vw, base, geo.size, chrome::GOLD);
    if let Some(text) = help {
        help_button(c, geo, c.y + (geo.row_h - help_size(geo)) / 2.0, text);
    }
    c.y += geo.row_h + geo.gap;
    // A phone's track is a 40 dp touch target; the desktop's the zoom row's 32 px.
    let track_h = if geo.btn_size.is_some() { 40.0 * geo.k } else { 32.0 * geo.k };
    let track = Rect::new(c.x, c.y, c.w, track_h);
    // On a phone a slider only partly in the scroll view is neither drawn nor moved (as the zoom row's).
    let shown = geo.btn_size.is_none() || ADV_VIEW.with(|v| v.get()).is_none_or(|view| inside(track, view));
    c.y += track_h + geo.gap;
    shown.then(|| slider(track, pos)).flatten().filter(|_| in_adv_view(track))
}

/// The far ground row's value: «Вверх», «Горизонт» or «Шар» (the first-person view's only).
fn far_ground_label(_audio: &super::audio::Settings) -> &'static str {
    match super::world_view::far_ground() {
        super::view25::FarGround::Up => tr("Up"),
        super::view25::FarGround::Horizon => tr("Horizon"),
        super::view25::FarGround::Globe => tr("Globe"),
    }
}

/// The sprites' size as its row shows it: `1×`, `1.5×`, `2×`, or a stored value.
fn sprite_size_label(f: f32) -> String {
    format!("{}×", (f * 100.0).round() / 100.0)
}

/// A row button of the keys window and the settings (Razdor's own rows), true when clicked.
fn row_button(r: Rect, label: &str) -> bool {
    // In a settings pane's scroll view a row outside it is neither drawn nor clicked, and one half in it
    // is clicked only where the pointer is in it.
    if let Some(view) = ADV_VIEW.with(|v| v.get()) {
        if !overlaps(r, view) {
            return false;
        }
        let pressed = settings_button(r, label);
        let (mx, my) = crate::ui::widgets::pointer();
        return pressed && in_rect((mx, my), view);
    }
    settings_button(r, label)
}

fn settings_button(r: Rect, label: &str) -> bool {
    let (_, down, pressed) = super::widgets::button_state(r, true);
    chrome::marble_button(r, label, true, down);
    if pressed {
        cue(Cue::Button);
    }
    pressed
}

/// One of the original's slider rows (0x4d01c9: 32 px boxes 40 apart from 45 px under the
/// window's top, 18 px in from its sides, a dark fill and a frame, the label 8 px in): the
/// label on the left, ◀ the track ▶ on the right. Returns the new value (0..1) when moved.
fn option_slider(r: Rect, label: &str, value: f32) -> Option<f32> {
    option_slider_sized(r, label, value, 15.0 * chrome::k())
}

/// [`option_slider`] with its label at `size` px (the phone's 14 sp).
fn option_slider_sized(r: Rect, label: &str, value: f32, size: f32) -> Option<f32> {
    option_slider_step(r, label, value, size, 0.05)
}

/// [`option_slider_sized`] whose ◀ ▶ arrows move the value by `step` (0..1) at a click.
fn option_slider_step(r: Rect, label: &str, value: f32, size: f32, step: f32) -> Option<f32> {
    let k = chrome::k();
    draw_rectangle(r.x, r.y, r.w, r.h, Color::new(0.0, 0.0, 0.0, 0.35));
    chrome::silver_frame(r, 1.0);
    // The label takes at most 60% of the row: a longer one wraps to two lines (a phone's compact row
    // is 40 dp high, so two lines fit). The arrows sit at the row's middle, or after the label when it
    // runs past the middle, and never closer than 40 px to the right arrow.
    let a = 17.0 * k;
    let (lines, label_w) = super::dt_font::with_face(super::dt_font::Face::Subtitle, || {
        let max_w = r.w * 0.6 - 8.0 * k;
        let lines = if measure(label, size).width <= max_w { vec![label.to_string()] } else { wrap_label(label, max_w, size) };
        let w = lines.iter().map(|l| measure(l, size).width).fold(0.0_f32, f32::max);
        (lines, w)
    });
    let line_h = size * 1.1;
    let base = r.y + r.h * 0.5 + 6.0 * k;
    super::dt_font::with_face(super::dt_font::Face::Subtitle, || {
        for (i, line) in lines.iter().enumerate() {
            chrome::shadow_text(line, r.x + 8.0 * k, base + (i as f32 - (lines.len() as f32 - 1.0) / 2.0) * line_h, size, OPTION_INK);
        }
    });
    let left_x = (r.x + r.w * 0.505).max(r.x + 8.0 * k + label_w + 12.0 * k).min(r.x + r.w - 6.0 * k - a - 40.0 * k);
    let left = Rect::new(left_x, r.y + (r.h - a) / 2.0, a, a);
    let right = Rect::new(r.x + r.w - 6.0 * k - a, left.y, a, a);
    let track = Rect::new(left.x + left.w, left.y, right.x - left.x - left.w, a);
    for (art, ar) in [("HArrowLeft", left), ("HArrowRight", right)] {
        match chrome::win(art) {
            Some(t) => chrome::tex(&t, ar, WHITE),
            None => draw_rectangle(ar.x, ar.y, ar.w, ar.h, chrome::SILVER),
        }
    }
    // On a phone an arrow's hit area is a finger's 40 dp square around it, cut to the row (the drawing
    // stays as it is; the mobile check's rule for touch targets). The desktop's is the arrow itself.
    let over = |ar: Rect| {
        let hit = match super::display::dp_px() {
            Some(u) => {
                let (cx, cy, s) = (ar.x + ar.w / 2.0, ar.y + ar.h / 2.0, 40.0 * u);
                let (x0, y0) = ((cx - s / 2.0).max(r.x), (cy - s / 2.0).max(r.y));
                Rect::new(x0, y0, (cx + s / 2.0).min(r.x + r.w) - x0, (cy + s / 2.0).min(r.y + r.h) - y0)
            }
            None => ar,
        };
        hit.contains(crate::ui::widgets::pointer().into()) && !input_blocked()
    };
    if over(left) && clicked() {
        return Some((value - step).max(0.0));
    }
    if over(right) && clicked() {
        return Some((value + step).min(1.0));
    }
    slider(track, value)
}

/// The labels of the settings window's slider rows: pale green, as the original's.
const OPTION_INK: Color = Color::new(0.78, 0.95, 0.55, 1.0);
/// A checkbox's label (the ae24a0 tint), as the original's.
const CHECK_INK: Color = Color::new(0.98, 0.92, 0.35, 1.0);

/// One of the original's checkboxes (`CBoxChecked` / `CBoxUn` with their alpha masks): true
/// when clicked (on the box or its label).
fn option_check(x: f32, y: f32, label: &str, on: bool, ink: Color) -> bool {
    let k = chrome::k();
    // The art is 28 px square, drawn at its size (as the original's 0x4d0334 widgets).
    let b = Rect::new(x, y - 4.0 * k, 26.0 * k, 26.0 * k);
    let (art, mask) = if on { ("CBoxChecked", "CBoxChecked-Alpha") } else { ("CBoxUn", "CBoxUn-Alpha") };
    match chrome::win_masked(art, mask) {
        Some(t) => chrome::tex(&t, b, WHITE),
        None => {
            draw_rectangle(b.x, b.y, b.w, b.h, Color::new(0.0, 0.0, 0.0, 0.5));
            chrome::silver_frame(b, 1.0);
            if on {
                draw_line(b.x + 3.0 * k, b.y + 9.0 * k, b.x + 8.0 * k, b.y + 15.0 * k, 2.5 * k, GREEN);
                draw_line(b.x + 8.0 * k, b.y + 15.0 * k, b.x + 16.0 * k, b.y + 2.0 * k, 2.5 * k, GREEN);
            }
        }
    }
    let size = 15.0 * k;
    let w = super::dt_font::with_face(super::dt_font::Face::Subtitle, || {
        chrome::shadow_text(label, b.x + b.w + 6.0 * k, b.y + b.h * 0.5 + 6.0 * k, size, ink);
        measure(label, size).width
    });
    let hit = Rect::new(b.x, b.y, b.w + 6.0 * k + w, b.h);
    let clicked_it = hit.contains(crate::ui::widgets::pointer().into()) && !input_blocked() && clicked();
    if clicked_it {
        cue(Cue::Button);
    }
    clicked_it
}

/// «Клавиши» (Razdor's keys window): every action with its key, in two columns. A click on
/// a key waits for the new one (`keymap::listen`); Esc or a click elsewhere cancels, and a
/// key another action has goes to that action (`keymap::set`). «По умолчанию» puts every key
/// back; «Ок» (or Esc, when not waiting) closes it. Returns true when closed.
/// The keys window's rows (nine to a column), its hint and its height in video px at the text
/// size's growth `g` (Razdor's own, the owner's decision of 2026-10-31): a row's button is 28 × g
/// high and keeps its 4 px gap, the hint and the bottom buttons (30 × g) follow the rows down.
/// At Normal: 32 px pitch, the hint at 318, a 420 px window.
fn keys_layout(g: f32) -> (f32, f32, f32) {
    let row_h = 28.0 * g;
    let pitch = row_h + 4.0;
    let hint_y = 16.0 + 8.0 * pitch + row_h + 18.0;
    let height = 420.0 + (hint_y + 45.0 + 30.0 * g) - (318.0 + 45.0 + 30.0);
    (pitch, row_h, height)
}

// The keys window's scroll on a phone, in dp (sideways the rows run past the window's height).
local! {
    static KEYS_SCROLL: std::cell::Cell<f32> = const { std::cell::Cell::new(0.0) };
}

/// A key button of the phone keys window: in its scroll view (`view`, when the rows scroll) it is
/// drawn and clicked only when it lies wholly in the view (backlog 1509, as [`scroll_button`]).
fn key_button(r: Rect, label: &str, view: Option<Rect>) -> bool {
    if view.is_some_and(|v| !inside(r, v)) {
        return false;
    }
    settings_button(r, label)
}

/// The keys window on a phone (the owner's notes, 2026-11-02; Razdor's own, not in the original):
/// it takes the phone's width and is laid out in dp (`dp` px per dp, so one unit is one dp and a 14
/// px label is 14 sp). Two columns of actions, each with its key button (52 × 44 dp), the hint under
/// the rows, «По умолчанию» and «Ok» (44 dp) at the bottom. A label is set at 14, else 13 px (see
/// `upright_label`); a row grows to fit a three-line label. Where the window is shorter than its rows (a phone held sideways, backlog
/// 1509), the rows and the hint scroll above the bottom buttons, between the bar and the top. The
/// desktop keeps [`keys_window`]'s layout.
fn keys_window_upright(audio: &mut super::audio::Settings, over_map: bool, dp: f32) -> bool {
    let _scale = super::display::enter_window_scale(Some(dp));
    let k = chrome::k();
    let g = super::display::button_grow();
    let (sw, sh) = (screen_width(), screen_height());
    let margin = 8.0 * k;
    let w = sw - 2.0 * margin;
    let col_gap = 12.0 * k;
    let key_w = 52.0 * k;
    // Each action's label: its size and lines at the column's width, with the scroll bar's room always
    // taken off (so the labels stay the same whether or not the rows scroll). A row is as tall as the
    // tallest label (44 dp at least), so a three-line label fits its row.
    let label_w = (w - 4.0 * k - 20.0 * k - 28.0 * k - col_gap) / 2.0 - key_w - 8.0 * k;
    let labels: Vec<(f32, Vec<String>)> = super::dt_font::legacy_metrics_if(true, || keymap::ALL.into_iter().map(|a| upright_label(tr(a.label()), label_w, k)).collect());
    let label_h = labels.iter().map(|(size, lines)| lines.len() as f32 * size * 1.15).fold(0.0, f32::max);
    let row_h = (44.0 * g * k).max(label_h);
    let pitch = row_h + 4.0 * k;
    let bh = 44.0 * g * k;
    let hint = tr("Click a key, then press the new one. Esc cancels; a key another action has goes to that action.");
    let hint_size = 14.0 * k;
    let hint_lines = super::dt_font::legacy_metrics_if(true, || wrap(hint, w - 4.0 * k - 20.0 * k, hint_size));
    let rows_h = 9.0 * pitch - 4.0 * k;
    let hint_h = hint_lines.len().max(1) as f32 * 19.0 * k;
    let content = 10.0 * k + rows_h + 12.0 * k + hint_h + 12.0 * k + bh + 10.0 * k;
    let h = content + 44.0 * k;
    // Between the top inset and the bottom bar (over the map) or the title screen's footer. The bar's
    // real height: sideways it grows with the bar's size (backlog 1509), upright it is the same.
    let safe = super::display::safe_area();
    let top = safe.top + 8.0 * k;
    let bottom = if over_map { sh - chrome::bar_top_height() - 8.0 * k } else { window_layout::title_bottom() - 8.0 * k };
    // Where the window is shorter than its rows, they scroll above «По умолчанию» and «Ок»; where
    // they fit (upright, as before), nothing scrolls.
    let scrolls = h > bottom - top;
    let h = h.min(bottom - top);
    let y = top + ((bottom - top - h) / 2.0).max(0.0);
    let (inner, closed) = chrome::window(Rect::new(margin, y, w, h), tr("Keys"), chrome::Skin::Marble, true);
    let by = inner.bottom() - 10.0 * k - bh;
    let view = scrolls.then(|| Rect::new(inner.x, inner.y, inner.w, by - 8.0 * k - inner.y));
    // At the most, the hint's last line stands 4 dp above the view's bottom.
    let rows_end = inner.y + 10.0 * k + rows_h + 12.0 * k + hint_h;
    let most = view.map_or(0.0, |v| (rows_end - (v.bottom() - 4.0 * k)).max(0.0));
    let mut scroll = KEYS_SCROLL.with(|s| s.get()).clamp(0.0, most);
    if let Some(v) = view.filter(|_| most > 0.0) {
        super::widgets::swipe_rows(v, 40.0 * k);
        if crate::ui::widgets::mouse_in(v.x, v.y, v.w, v.h) {
            scroll = (scroll - wheel() * 40.0 * k).clamp(0.0, most);
        }
        let bar = Rect::new(inner.x + inner.w - 28.0 * k, inner.y, 24.0 * k, v.h);
        super::widgets::scrollbar_px(bar, &mut scroll, most, v.h, 40.0 * k);
    }
    KEYS_SCROLL.with(|s| s.set(scroll));
    let rows_top = inner.y - scroll;
    let waiting = keymap::listening();
    let was_waiting = waiting.is_some();
    // The scroll bar's room on the right, only where the rows scroll.
    let reserve = if view.is_some() { 28.0 * k } else { 0.0 };
    let col_w = (inner.w - 20.0 * k - reserve - col_gap) / 2.0;
    let mut started = false;
    // The rows' labels and hint are cut at the scroll view's edges (the phone's scissor).
    if view.is_some() {
        phone_clip(view);
    }
    super::dt_font::legacy_metrics_if(true, || {
        for (i, (size, lines)) in labels.iter().enumerate() {
            let (size, lines) = (*size, lines);
            let x = inner.x + 10.0 * k + (i / 9) as f32 * (col_w + col_gap);
            let y = rows_top + 10.0 * k + (i % 9) as f32 * pitch;
            if lines.len() == 1 {
                text_fit(&lines[0], x, y + row_h / 2.0 + size * 0.35, col_w - key_w - 8.0 * k, size, chrome::CREAM);
            } else {
                let top = y + (row_h - lines.len() as f32 * size * 1.15) / 2.0 + size * 0.85;
                for (n, line) in lines.iter().enumerate() {
                    chrome::shadow_text(line, x, top + n as f32 * size * 1.15, size, chrome::CREAM);
                }
            }
        }
    });
    for (i, a) in keymap::ALL.into_iter().enumerate() {
        let x = inner.x + 10.0 * k + (i / 9) as f32 * (col_w + col_gap);
        let y = rows_top + 10.0 * k + (i % 9) as f32 * pitch;
        let br = Rect::new(x + col_w - key_w, y, key_w, row_h);
        let shown = if waiting == Some(a) { tr("press a key…").to_string() } else { keymap::display(keymap::key(a)) };
        if key_button(br, &shown, view) && waiting != Some(a) {
            keymap::listen(Some(a));
            started = true;
        }
    }
    super::dt_font::legacy_metrics_if(true, || {
        for (n, line) in hint_lines.iter().enumerate() {
            chrome::shadow_text(line, inner.x + 10.0 * k, rows_top + 10.0 * k + rows_h + 12.0 * k + hint_size * 0.85 + n as f32 * 19.0 * k, hint_size, WHITE);
        }
    });
    take_new_key(audio, waiting, started);
    if view.is_some() {
        phone_clip(None);
    }
    let ok_w = 120.0 * k;
    let defaults = Rect::new(inner.x + 10.0 * k, by, inner.w - 20.0 * k - ok_w - 10.0 * k, bh);
    let ok = Rect::new(inner.right() - 10.0 * k - ok_w, by, ok_w, bh);
    if settings_button(defaults, tr("Defaults")) {
        reset_keys(audio);
    }
    let ok_label = own("Buttons", "Ok", n_("OK"));
    let ok_pressed = settings_button(ok, &ok_label);
    let done = closed || ok_pressed || (!was_waiting && key(KeyCode::Escape));
    if done {
        KEYS_SCROLL.with(|s| s.set(0.0));
    }
    done
}

/// A key action's label on a phone's keys window: 14 px (sp at one unit per dp) in at most two lines of
/// `width`; else 13 px in at most two lines; else 13 px in three lines (its row grows to fit them, see
/// `keys_window_upright`). Never under 13 px (the mobile check's floor is 12 sp; Razdor's aim is 13).
/// Returns the size and the lines.
fn upright_label(s: &str, width: f32, k: f32) -> (f32, Vec<String>) {
    for (n, max_lines) in [(14.0, 2), (13.0, 2), (13.0, 3)] {
        let size = n * k;
        let lines = wrap(s, width, size);
        if lines.len() <= max_lines {
            return (size, lines);
        }
    }
    (13.0 * k, wrap(s, width, 13.0 * k))
}

/// The new key for the action waiting for one (`keymap::listen`): the key pressed, unless the
/// click on a key button just started the wait (`started`) or Esc or a click cancels it. The keys
/// are swallowed while waiting.
fn take_new_key(audio: &mut super::audio::Settings, waiting: Option<keymap::Action>, started: bool) {
    if let Some(a) = waiting {
        // The key pressed is the new binding: no shortcut fires on it (`hotkeys`, `mod`).
        if !started {
            if key(KeyCode::Escape) || clicked() {
                keymap::listen(None);
            } else if let Some(pressed) = get_keys_pressed().into_iter().find(|&k| keymap::bindable(k)) {
                keymap::set(a, pressed);
                keymap::listen(None);
                audio.keys = keymap::overrides();
            }
        }
        swallow_input();
    }
}

/// «По умолчанию»: every key back to its default, and no wait.
fn reset_keys(audio: &mut super::audio::Settings) {
    keymap::reset();
    keymap::listen(None);
    audio.keys = keymap::overrides();
}

fn keys_window(audio: &mut super::audio::Settings, over_map: bool) -> bool {
    // A phone takes the phone layout in both orientations (backlog 1509: sideways its rows scroll).
    if let Some(dp) = super::display::dp_px() {
        return keys_window_upright(audio, over_map, dp);
    }
    // The rows grow with the text size, unless that only makes the window's scale smaller (a phone
    // held sideways fits the window to its height): then they keep their Normal size, and the
    // window's text stays as large as before.
    let g = {
        let k_at = |h: f32| {
            let _scale = window_layout::window_scale(over_map, (760.0, h));
            chrome::k()
        };
        let g = super::display::button_grow();
        if g > 1.0 && k_at(keys_layout(g).2) < k_at(keys_layout(1.0).2) * 0.999 { 1.0 } else { g }
    };
    let (pitch, row_h, keys_h) = keys_layout(g);
    let _scale = window_layout::window_scale(over_map, (760.0, keys_h));
    let k = chrome::k();
    let (w, h) = (760.0 * k, keys_h * k);
    let r = window_layout::window_rect(over_map, (760.0, keys_h)).unwrap_or_else(|| Rect::new((screen_width() - w) / 2.0, ((screen_height() - h) / 2.0).max(0.0), w, h));
    let (inner, closed) = chrome::window(r, tr("Keys"), chrome::Skin::Marble, true);
    let waiting = keymap::listening();
    let was_waiting = waiting.is_some();
    let col_w = (inner.w - 60.0 * k) / 2.0;
    let mut started = false;
    for (i, a) in keymap::ALL.into_iter().enumerate() {
        let x = inner.x + 20.0 * k + (i / 9) as f32 * (col_w + 20.0 * k);
        let y = inner.y + 16.0 * k + (i % 9) as f32 * pitch * k;
        text_fit(tr(a.label()), x, y + row_h * k / 2.0 + 4.0 * k, col_w - 170.0 * k, 14.0 * k, chrome::CREAM);
        let br = Rect::new(x + col_w - 150.0 * k, y, 150.0 * k, row_h * k);
        let shown = if waiting == Some(a) { tr("press a key…").to_string() } else { keymap::display(keymap::key(a)) };
        if row_button(br, &shown) && waiting != Some(a) {
            keymap::listen(Some(a));
            started = true;
        }
    }
    take_new_key(audio, waiting, started);
    let hint = tr("Click a key, then press the new one. Esc cancels; a key another action has goes to that action.");
    let hint_y = 16.0 + 8.0 * pitch + row_h + 18.0;
    text_fit(hint, inner.x + 20.0 * k, inner.y + hint_y * k, inner.w - 40.0 * k, 12.0 * k, WHITE);
    let bh = 30.0 * g * k;
    let defaults = Rect::new(inner.x + 20.0 * k, inner.y + inner.h - 14.0 * k - bh, 150.0 * k, bh);
    let ok = Rect::new(inner.x + inner.w - 120.0 * k, inner.y + inner.h - 14.0 * k - bh, 96.0 * k, bh);
    if settings_button(defaults, tr("Defaults")) {
        reset_keys(audio);
    }
    let ok_label = own("Buttons", "Ok", n_("OK"));
    let ok_pressed = settings_button(ok, &ok_label);
    closed || ok_pressed || (!was_waiting && key(KeyCode::Escape))
}

/// Cuts the drawing off outside `clip` (screen px), or lifts the cut (`None`).
fn phone_clip(clip: Option<Rect>) {
    let dpi = screen_dpi_scale();
    let clip = clip.map(|r| ((r.x * dpi) as i32, (r.y * dpi) as i32, (r.w * dpi).ceil() as i32, (r.h * dpi).ceil() as i32));
    super::sharp::note_clip(clip);
    super::render_cache::scissor(clip);
}

/// The words of `label` in lines of at most `max_w` px at `size` (a word never splits).
fn wrap_label(label: &str, max_w: f32, size: f32) -> Vec<String> {
    let mut lines = Vec::new();
    let mut cur = String::new();
    for word in label.split(' ') {
        let cand = if cur.is_empty() { word.to_string() } else { format!("{cur} {word}") };
        if !cur.is_empty() && measure(&cand, size).width > max_w {
            lines.push(std::mem::take(&mut cur));
            cur = word.to_string();
        } else {
            cur = cand;
        }
    }
    if !cur.is_empty() {
        lines.push(cur);
    }
    lines
}

/// A checkbox row whose label may wrap: the box stays on the first line. True when clicked.
fn option_check_lines(x: f32, y: f32, width: f32, lines: &[String], on: bool, ink: Color, u: f32) -> bool {
    let b = Rect::new(x, y, 26.0 * u, 26.0 * u);
    let (art, mask) = if on { ("CBoxChecked", "CBoxChecked-Alpha") } else { ("CBoxUn", "CBoxUn-Alpha") };
    match chrome::win_masked(art, mask) {
        Some(t) => chrome::tex(&t, b, WHITE),
        None => {
            draw_rectangle(b.x, b.y, b.w, b.h, Color::new(0.0, 0.0, 0.0, 0.5));
            chrome::silver_frame(b, 1.0);
            if on {
                draw_line(b.x + 3.0 * u, b.y + 9.0 * u, b.x + 8.0 * u, b.y + 15.0 * u, 2.5 * u, GREEN);
                draw_line(b.x + 8.0 * u, b.y + 15.0 * u, b.x + 16.0 * u, b.y + 2.0 * u, 2.5 * u, GREEN);
            }
        }
    }
    let tx = x + 34.0 * u;
    for (i, line) in lines.iter().enumerate() {
        chrome::shadow_text(line, tx, y + 19.0 * u + i as f32 * 18.0 * u, 14.0 * u, ink);
    }
    let h = (10.0 + lines.len() as f32 * 18.0) * u;
    let hit = Rect::new(x, y, width, h.max(26.0 * u));
    let clicked_it = hit.contains(crate::ui::widgets::pointer().into()) && !input_blocked() && clicked();
    if clicked_it {
        cue(Cue::Button);
    }
    clicked_it
}

/// The settings window on a phone, in dp (`u` px per dp): it takes the phone's width and the room
/// from the top inset to the bar (over a map) or to the title's foot. Sideways its tabs are a column
/// at the left (`tab_column_rects`, 14 sp labels) and the pane is at its right; upright they are a
/// 3 × 2 grid above the pane. The pane shows the General rows or a group's rows and scrolls (a
/// finger, the wheel, its bar). «Принять» and «Отмена» (44 dp) are at the bottom right. Returns how
/// the window ended, if it did. The desktop keeps [`desktop_options`]'s layout.
fn phone_options(audio: &mut super::audio::Settings, install_wide: bool, over_map: bool, u: f32) -> Option<Close> {
    super::dt_font::legacy_metrics_if(true, || {
        let (sw, sh) = (screen_width(), screen_height());
        let top = super::display::safe_area().top + 8.0 * u;
        // Over the map the window stops 8 dp above the bar's real top (`bar_top_height`: the bar's buttons
        // sit there, the readouts' strip under them is not the window's to cover).
        let bottom = if over_map { sh - chrome::bar_top_height() - 8.0 * u } else { window_layout::title_bottom() - 8.0 * u };
        // The scale the window came in with (the title's or the map's), which the scroll bars take
        // (`new_game::list_track`): their size comes from it, not from `u`.
        let list_k = chrome::k();
        let _scale = super::display::enter_window_scale(Some(u));
        let title = own("Options", "Title", n_("Sound, graphics and gameplay settings"));
        // Sideways the window is at most 80% of the safe width (and 760 dp), centred in the safe area, so
        // it keeps margins on a wide phone; upright it takes the phone's width as before.
        let rect = if window_layout::portrait() {
            Rect::new(8.0 * u, top, sw - 16.0 * u, (bottom - top).max(200.0 * u))
        } else {
            let safe = super::display::safe_area();
            let safe_w = sw - safe.left - safe.right;
            let w = (safe_w * 0.8).min(760.0 * u);
            Rect::new(safe.left + (safe_w - w) / 2.0, top, w, (bottom - top).max(200.0 * u))
        };
        let (inner, closed) = chrome::window(rect, &title, chrome::Skin::Marble, true);
        let pad = 12.0 * u;
        // The buttons row: «Принять» and «Отмена» at the right, 44 dp high, 12 dp above the window's foot.
        let bh = 44.0 * u;
        let by = inner.y + inner.h - 12.0 * u - bh;
        let (tab_rects, pane, tab_clip) = if window_layout::portrait() {
            let cw = inner.w - 2.0 * pad;
            // Three tabs a row; a last row with fewer (no «Облако») takes the row's width, so no empty tab shows.
            let count = tabs().len();
            let rects: Vec<Rect> = (0..count)
                .map(|i| {
                    let (col, row) = (i % 3, i / 3);
                    let in_row = (count - row * 3).min(3) as f32;
                    let tw = (cw - (in_row - 1.0) * 6.0 * u) / in_row;
                    Rect::new(inner.x + pad + col as f32 * (tw + 6.0 * u), inner.y + 8.0 * u + row as f32 * (44.0 * u + 6.0 * u), tw, 44.0 * u)
                })
                .collect();
            let pane_top = inner.y + 8.0 * u + 2.0 * 44.0 * u + 6.0 * u + 10.0 * u;
            (rects, Rect::new(inner.x + pad, pane_top, cw, (by - 8.0 * u - pane_top).max(40.0 * u)), None)
        } else {
            let col_top = inner.y + 8.0 * u;
            let col_bottom = by - 8.0 * u;
            let col = Rect::new(inner.x + pad, col_top, 150.0 * u, (col_bottom - col_top).max(40.0 * u));
            let x = col.x + col.w + 10.0 * u;
            let pane = Rect::new(x, col_top, (inner.x + inner.w - pad - x).max(40.0 * u), col.h);
            // A short window (over the map, a phone held sideways) may not hold six tabs of 40 dp: the
            // column then scrolls, the tabs past its foot neither drawn nor pressed.
            let mut rects = tab_column_rects(col, u, tabs().len());
            let foot = rects.last().map_or(col.y, |r| r.y + r.h);
            let scroll = tab_column_scroll(col, foot - (col.y + col.h), u);
            for r in rects.iter_mut() {
                r.y -= scroll;
            }
            (rects, pane, Some(col))
        };
        let switched = tab_buttons(&tab_rects, 14.0 * u, tab_clip);
        match GROUP.with(|g| g.get()) {
            None => general_phone(audio, pane, u, list_k),
            Some(group) => group_pane(audio, over_map, group, pane, &RowGeo::phone_compact(u), 24.0 * u, list_k, install_wide),
        }
        // The two scale down together when their widths would overlap (`bottom_row_widths`).
        let w = bottom_row_widths(inner.w - 2.0 * pad, &[110.0 * u, 110.0 * u], 8.0 * u);
        let cancel = Rect::new(inner.x + inner.w - pad - w[1], by, w[1], bh);
        let apply = Rect::new(cancel.x - 8.0 * u - w[0], by, w[0], bh);
        let (apply_label, cancel_label) = (own("Buttons", "Apply", n_("Apply")), own("Buttons", "Cancel", n_("Cancel")));
        let apply_pressed = settings_button(apply, &apply_label);
        let cancel_pressed = settings_button(cancel, &cancel_label);
        draw_help_pop(u, true);
        if switched {
            return None;
        }
        if apply_pressed || key(KeyCode::Enter) {
            return Some(Close::Apply);
        }
        if cancel_pressed || closed || key(KeyCode::Escape) {
            return Some(Close::Cancel);
        }
        None
    })
}

/// The settings window on the desktop: the tab column at its left (`TAB_X`, `TAB_W`, tabs of
/// 28 × g high) and the original's 594 px pane at its right, under the window's top frame and above
/// the rule over «Принять» and «Отмена». Returns how the window ended, if it did.
fn desktop_options(audio: &mut super::audio::Settings, install_wide: bool, over_map: bool) -> Option<Close> {
    let title = own("Options", "Title", n_("Sound, graphics and gameplay settings"));
    let (w, h) = (OPTIONS_W, options_h());
    let g = super::display::button_grow();
    // In game, the window at its own scale (`map_window`, `window_layout::over_map_scale`).
    let _scale = over_map.then(|| window_layout::over_map_scale((w, h)));
    // Razdor's own: grown by the text size, the window may be taller than the room it has (above
    // the bar over the map); it is then drawn at the scale that fits it. Never at Normal.
    let _fit = (g > 1.0).then(|| {
        let room = if over_map { screen_height() - chrome::bar_height() } else { screen_height() };
        let need = (h + 30.0) * chrome::k();
        (need > room).then(|| super::display::enter_window_scale(Some(chrome::k() * room / need)))
    });
    let (inner, closed) = if over_map { map_window(&title, w, h, 1.0) } else { window(&title, w, h) };
    let k = chrome::k();
    let outer = Rect::new(inner.x - 2.0 * k, inner.y - (26.0 * k).round() - 1.0, w * k, h * k);
    // A window with 0x48d710's inner frames (the options window is c2953a, 634×556, 4d2f48).
    chrome::window_inner_frames(outer, chrome::opx());
    let tab_h = 28.0 * g * k;
    let tab_rects: Vec<Rect> = (0..tabs().len()).map(|i| Rect::new(outer.x + TAB_X * k, outer.y + 35.0 * k + i as f32 * (tab_h + 6.0 * k), TAB_W * k, tab_h)).collect();
    // The pane's top is the original's first row (8 px under the frame's top); its foot stops 60 px
    // above the window's foot, above the rule over the buttons.
    let pane = Rect::new(outer.x + PANE_X * k, outer.y + 35.0 * k, (w - PANE_X - PANE_R) * k, (h - 95.0) * k);
    let switched = tab_buttons(&tab_rects, GROUP_LABEL * k * g, None);
    match GROUP.with(|c| c.get()) {
        None => general_desktop(audio, pane, k),
        Some(group) => group_pane(audio, over_map, group, pane, &RowGeo::desktop(k, g), 40.0 * k, k, install_wide),
    }
    // «Принять» keeps what was changed, «Отмена» (the close box and Esc too) puts it back.
    let bh = 32.0 * g;
    let button_y = outer.y + (h - 10.0 - bh) * k;
    let bw = bottom_row_widths(inner.w - 28.0 * k, &[89.0 * k * g, 89.0 * k * g], 8.0 * k);
    let cancel = Rect::new(inner.x + inner.w - 14.0 * k - bw[1], button_y, bw[1], bh * k);
    let apply = Rect::new(cancel.x - 8.0 * k - bw[0], cancel.y, bw[0], bh * k);
    let (apply_label, cancel_label) = (own("Buttons", "Apply", n_("Apply")), own("Buttons", "Cancel", n_("Cancel")));
    // Both act when the button is let go over it (PR #5's buttons).
    let apply_pressed = settings_button(apply, &apply_label);
    let cancel_pressed = settings_button(cancel, &cancel_label);
    draw_help_pop(k, false);
    if switched {
        return None;
    }
    if apply_pressed || key(KeyCode::Enter) {
        return Some(Close::Apply);
    }
    if cancel_pressed || closed || key(KeyCode::Escape) {
        return Some(Close::Cancel);
    }
    None
}

/// The settings window (the original's sound, graphics and gameplay rows, then the tabs' groups)
/// with «Принять» and «Отмена» at the bottom, as the one window of the settings: its tabs on the
/// left choose the pane. The keys window stands over it while open. Returns true when closed.
pub fn options_window(audio: &mut super::audio::Settings, install_wide: bool, over_map: bool) -> bool {
    // The keys window (the Other tab's «Клавиши…») stands alone while it is open.
    if KEYS_OPEN.with(|o| o.get()) {
        if keys_window(audio, over_map) && after_keys_closed() {
            return true;
        }
        return false;
    }
    help_frame_start();
    if OPENED_WITH.with(|o| o.borrow().is_none()) {
        OPENED_WITH.with(|o| *o.borrow_mut() = Some(audio.clone()));
    }
    // A phone (held upright or sideways): its own layout, in dp (`phone_options`).
    let closed = match super::display::dp_px() {
        Some(u) => phone_options(audio, install_wide, over_map, u),
        None => desktop_options(audio, install_wide, over_map),
    };
    let Some(close) = closed else {
        return false;
    };
    GROUP.with(|g| g.set(None));
    reset_pane();
    TAB_SCROLL.with(|s| s.set(0.0));
    HELP_PINNED.with(|p| *p.borrow_mut() = None);
    match close {
        Close::Apply => OPENED_WITH.with(|o| *o.borrow_mut() = None),
        Close::Cancel => {
            if let Some(before) = OPENED_WITH.with(|o| o.take()) {
                *audio = before;
            }
        }
    }
    true
}

/// Whether the settings window is open (from its opening to «Принять» or «Отмена»).
pub fn options_open() -> bool {
    OPENED_WITH.with(|o| o.borrow().is_some())
}

/// Closes the in-game settings window with its changes kept, as «Принять» does (the bar's
/// settings button, a second press: the owner's request). The group and keys windows close
/// with it; the settings already set in `audio` stay.
pub fn close_options_kept() {
    OPENED_WITH.with(|o| *o.borrow_mut() = None);
    GROUP.with(|g| g.set(None));
    KEYS_OPEN.with(|o| o.set(false));
    KEYS_FROM_HELP.with(|f| f.set(false));
    BACK_TO_HELP.with(|b| b.set(false));
    OPENED_WITH.with(|o| *o.borrow_mut() = None);
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The run's mark reads the settings only while the settings window is closed (2026-11-23): the
    /// window's opening keeps its snapshot, «Принять» and the bar's close end it.
    #[test]
    fn the_settings_window_is_open_until_it_closes() {
        assert!(!options_open());
        OPENED_WITH.with(|o| *o.borrow_mut() = Some(super::super::audio::Settings::default()));
        assert!(options_open(), "a window open is not a mark's moment");
        close_options_kept();
        assert!(!options_open(), "the bar's close ends it too, so the next frame marks the kept values");
    }

    /// `Castle.lit`'s size.
    const CASTLE: (f32, f32) = (512.0, 512.0);

    #[test]
    fn the_menu_layers_are_filtered_as_the_original_filters_them() {
        use chrome::Filter::{Sharp, Smooth};
        // LINEAR (0x4c77b4–0x4c77d6, the words 0x4c7e65): bilinear.
        for layer in [Layer::Background, Layer::TitleFlame, Layer::MenuFire, Layer::Words] {
            assert_eq!(layer_filter(layer), Smooth, "{layer:?}");
        }
        // POINT (0x4c7bab–0x4c7be1): the logo's tiles and the ovals' frames stay sharp.
        for layer in [Layer::Logo, Layer::Frames] {
            assert_eq!(layer_filter(layer), Sharp, "{layer:?}");
        }
    }

    #[test]
    fn the_stretched_menu_frame_is_the_frame_as_before() {
        // Today's frame: the desktop's and a phone held sideways stretch the whole picture, a phone in
        // portrait covers with its centre.
        for screen in [(1920.0, 1080.0), (1024.0, 768.0), (2560.0, 1080.0), (1280.0, 800.0), (800.0, 800.0), (1080.0, 2160.0), (720.0, 1280.0)] {
            assert_eq!(menu_source(MenuFrame::Stretched, CASTLE, screen), chrome::cover_source(CASTLE, screen), "{screen:?}");
        }
        assert_eq!(menu_source(MenuFrame::Stretched, CASTLE, (1920.0, 1080.0)), None, "the desktop: stretched");
        assert_eq!(menu_source(MenuFrame::Stretched, CASTLE, (1080.0, 2160.0)), Some(Rect::new(128.0, 0.0, 256.0, 512.0)));
    }

    #[test]
    fn the_cropped_menu_frame_keeps_the_aspect_fills_the_screen_and_keeps_the_towers() {
        // 16:9: the whole width and the rows 30 to 318, the band picked by looking at the picture.
        assert_eq!(menu_source(MenuFrame::Cropped, CASTLE, (1920.0, 1080.0)), Some(Rect::new(0.0, 30.0, 512.0, 288.0)));
        for screen in [(1920.0, 1080.0), (1024.0, 768.0), (2560.0, 1080.0), (1280.0, 800.0), (3840.0, 2160.0), (1366.0, 768.0)] {
            let r = menu_source(MenuFrame::Cropped, CASTLE, screen).expect("a landscape screen is cropped");
            // The picture's own aspect (within a rounded row), the whole width, inside the picture.
            assert!(((r.w / r.h) - screen.0 / screen.1).abs() < 0.01, "{screen:?}: {r:?}");
            assert_eq!((r.x, r.w), (0.0, 512.0), "{screen:?}");
            assert!(r.y >= 0.0 && r.y + r.h <= 512.0, "{screen:?}: {r:?}");
            // Nearer the top than the middle: the towers' roofs stay.
            let cut = 512.0 - r.h;
            assert!(r.y < cut / 4.0, "{screen:?}: {r:?}");
            assert_eq!(r.y, (cut * MENU_CROP_TOP).round(), "{screen:?}");
        }
        // A phone in portrait: the centre strip of the width, all the rows.
        assert_eq!(menu_source(MenuFrame::Cropped, CASTLE, (1080.0, 2160.0)), Some(Rect::new(128.0, 0.0, 256.0, 512.0)));
        // A square screen: the whole picture; an empty one: nothing to crop.
        assert_eq!(menu_source(MenuFrame::Cropped, CASTLE, (800.0, 800.0)), Some(Rect::new(0.0, 0.0, 512.0, 512.0)));
        assert_eq!(menu_source(MenuFrame::Cropped, CASTLE, (0.0, 0.0)), None);
    }

    #[test]
    fn the_menu_frame_row_switches_between_the_two() {
        assert_eq!(MenuFrame::Stretched.next(), MenuFrame::Cropped);
        assert_eq!(MenuFrame::Cropped.next(), MenuFrame::Stretched);
        assert!(Group::Screen.rows().contains(&Row::MenuFrame));
        assert!(Row::MenuFrame.help_text().is_some());
    }

    #[test]
    fn a_windows_wheel_notch_scrolls_the_settings_pane_one_step() {
        use crate::ui::input::{wheel_notches, WINDOWS_WHEEL_DELTA};
        // A player's report (Windows, 1.5.4): one notch down in «Настройки» ran the pane to its end.
        let (step, most) = (30.0, 900.0);
        let down = wheel_notches(-WINDOWS_WHEEL_DELTA, WINDOWS_WHEEL_DELTA);
        assert_eq!(pane_wheel_scroll(0.0, down, step, most), step);
        let up = wheel_notches(WINDOWS_WHEEL_DELTA, WINDOWS_WHEEL_DELTA);
        assert_eq!(pane_wheel_scroll(2.0 * step, up, step, most), step);
    }

    #[test]
    fn the_bottom_row_scales_down_to_its_room_and_keeps_its_gaps() {
        // Fits: as given.
        assert_eq!(bottom_row_widths(400.0, &[120.0, 89.0, 89.0], 8.0), vec![120.0, 89.0, 89.0]);
        // Too wide: scaled together, the buttons and the gaps fill the room exactly, none overlaps.
        let w = bottom_row_widths(300.0, &[120.0, 110.0, 110.0], 8.0);
        assert!((w.iter().sum::<f32>() + 16.0 - 300.0).abs() < 1e-3, "{w:?}");
        assert!(w.iter().all(|x| *x > 0.0));
        assert!((w[0] / 120.0 - w[1] / 110.0).abs() < 1e-4 && (w[1] - w[2]).abs() < 1e-4, "{w:?}");
        // No room at all: never negative.
        assert!(bottom_row_widths(10.0, &[120.0, 110.0, 110.0], 8.0).iter().all(|x| *x == 0.0));
    }

    #[test]
    fn the_corner_clearance_is_the_radius_at_the_edge_and_none_above_the_curve() {
        assert_eq!(corner_clearance(110.0, 0.0), 110.0);
        assert_eq!(corner_clearance(110.0, 110.0), 0.0);
        assert_eq!(corner_clearance(110.0, 300.0), 0.0);
        assert_eq!(corner_clearance(0.0, 0.0), 0.0);
        // At depth r - r/sqrt(2) the curve is at 45 degrees: the inset is r - r/sqrt(2).
        let r = 110.0_f32;
        let mid = corner_clearance(r, r - r / 2.0_f32.sqrt());
        assert!((mid - (r - r / 2.0_f32.sqrt())).abs() < 1e-3, "{mid}");
        // Higher up the curve the inset is smaller, never negative.
        let mut last = f32::MAX;
        for i in 0..=110 {
            let c = corner_clearance(r, i as f32);
            assert!(c <= last + 1e-4 && c >= 0.0, "depth {i}: {c} after {last}");
            last = c;
        }
    }

    /// The bar's settings button closes the window with what was changed kept: the state the
    /// window opened with is dropped (no revert), and the sub-windows close with it.
    #[test]
    fn closing_from_the_bar_keeps_the_changes() {
        OPENED_WITH.with(|o| *o.borrow_mut() = Some(super::super::audio::Settings::default()));
        GROUP.with(|a| a.set(Some(Group::Map)));
        KEYS_OPEN.with(|o| o.set(true));
        close_options_kept();
        assert!(OPENED_WITH.with(|o| o.borrow().is_none()));
        assert!(!GROUP.with(|a| a.get().is_some()) && !KEYS_OPEN.with(|o| o.get()));
    }

    /// The keys window opened from the F1 list: its close closes the settings too (the advanced
    /// window and the keys with them, the changes kept), and the list reopens once.
    #[test]
    fn keys_from_the_help_list_close_back_to_it() {
        open_keys_from_help();
        assert!(after_keys_closed());
        assert!(!GROUP.with(|a| a.get().is_some()) && !KEYS_OPEN.with(|o| o.get()));
        assert!(OPENED_WITH.with(|o| o.borrow().is_none()));
        assert!(take_back_to_help());
        assert!(!take_back_to_help());
    }

    /// Keys opened any other way (the advanced window's row, the snapshot scene) close to the
    /// advanced window, as before: the list does not come back.
    #[test]
    fn plain_keys_close_to_the_advanced_window() {
        open_keys();
        assert!(!after_keys_closed());
        assert!(GROUP.with(|a| a.get().is_some()) && !KEYS_OPEN.with(|o| o.get()));
        assert!(!take_back_to_help());
    }

    /// Closing the settings from the bar clears the list's return with the rest.
    #[test]
    fn closing_from_the_bar_forgets_the_list_return() {
        open_keys_from_help();
        close_options_kept();
        assert!(!take_back_to_help());
        assert!(!KEYS_FROM_HELP.with(|f| f.get()));
    }

    /// A phone of 1080×2376 px at 2.625 px per dp, its interface scale the fit (1.125).
    /// The device the owner's screenshot came from (OnePlus): 1080×2376 at 2.75 px per dp.
    const PHONE: (f32, f32, f32, f32) = (1080.0, 2376.0, 1.125, 2.75);

    fn close(a: f32, b: f32) -> bool {
        (a - b).abs() < 1e-3
    }

    /// The menu's fire is one, for the whole column, and drawn before the logo and every button, so it
    /// never lies over a frame (a player's report, 2026-11-22: orange frames; the original: 0x4c7a02
    /// before 0x4c7d40). The other title screens have no fire.
    #[test]
    fn the_menus_one_fire_goes_under_the_logo_and_every_button() {
        use Backdrop::*;
        assert_eq!(backdrop_layers(true, false, true), vec![Ruins, MenuFire, Logo, Foot]);
        assert_eq!(backdrop_layers(false, false, true), vec![Ruins, Logo, Foot]);
    }

    /// The holiday snow lies over the ruins and under the fire and the logo, and only on the main
    /// menu while the look is on (the other title screens never have it).
    #[test]
    fn the_holiday_snow_is_between_the_ruins_and_the_fire_on_the_main_menu_only() {
        use Backdrop::*;
        assert_eq!(backdrop_layers(true, true, true), vec![Ruins, Snow, MenuFire, Logo, Foot]);
        assert_eq!(backdrop_layers(false, true, true), vec![Ruins, Logo, Foot]);
        assert_eq!(backdrop_layers(true, false, true), vec![Ruins, MenuFire, Logo, Foot]);
    }

    /// «Снегопад» off: the look's menu has no falling snow (the other layers stay).
    #[test]
    fn with_snowfall_off_the_menu_has_no_falling_snow() {
        use Backdrop::*;
        assert_eq!(backdrop_layers(true, true, false), vec![Ruins, MenuFire, Logo, Foot]);
    }

    /// The fire's rect is the original's 400 × 590 at x 312, y 150 (of 1024 × 768) on the desktop's
    /// column, and covers every oval wherever the column is (desktop, phone upright and sideways).
    #[test]
    fn the_menus_fire_is_the_originals_rect_behind_the_whole_column() {
        let u = VIDEO_PER_ORIGINAL;
        let f = fire_rect(&landscape_buttons(960.0, 720.0, 1.0), 1.0);
        for (got, want) in [(f.x, 312.0 * u), (f.y, 150.0 * u), (f.w, 400.0 * u), (f.h, 590.0 * u)] {
            assert!((got - want).abs() < 0.1, "fire {f:?}: {got} for {want}");
        }
        let (sw, sh, k, dp) = PHONE;
        let columns = [
            (landscape_buttons(1920.0, 1080.0, 1.5), 1.5),
            (portrait_menu(sw, sh, k, dp, 0.0, 0.0).buttons, k * PORTRAIT_SCALE),
            (landscape_menu(sh, sw, k, dp, 0.0).buttons, k),
        ];
        for (buttons, k) in columns {
            let f = fire_rect(&buttons, k);
            for b in buttons {
                assert!(f.x <= b.x && b.x + b.w <= f.x + f.w && f.y <= b.y && b.y + b.h <= f.y + f.h, "{b:?} outside the fire {f:?}");
            }
        }
    }

    /// `MenuFlame`'s frames run down the columns of its 4×4 sheet (0x4c7a64–0x4c7ac5), and the last
    /// fades into the first.
    #[test]
    fn the_menus_fire_frames_run_down_the_columns() {
        assert_eq!(flame_frame(0), Rect::new(0.0, 0.0, 128.0, 128.0));
        assert_eq!(flame_frame(1), Rect::new(0.0, 128.0, 128.0, 128.0));
        assert_eq!(flame_frame(4), Rect::new(128.0, 0.0, 128.0, 128.0));
        assert_eq!(flame_frame(15), Rect::new(384.0, 384.0, 128.0, 128.0));
        let (current, next, ..) = fire_frames(1.55);
        assert_eq!((current, next), (15, 0));
    }

    /// The fire adds each frame at `d + d · (1 − d)` of its vertex alpha `d` (`BLENDDIFFUSEALPHA` over
    /// the opaque `MenuFlame`), not at `d`: 0.75 of a frame at the start of its 100 ms, 0.44 of each
    /// halfway (0x4c7a02–0x4c7a4b).
    #[test]
    fn the_menus_fire_is_as_strong_as_the_originals() {
        let close = |a: f32, b: f32| (a - b).abs() < 1e-3;
        let (f, next, a, b) = fire_frames(0.0);
        assert_eq!((f, next), (0, 1));
        let d = 128.0 / 255.0;
        assert!(close(a, d + d * (1.0 - d)) && close(b, 0.0), "{a} {b}");
        let (f, _, a, b) = fire_frames(3.0505);
        let d = 64.0 / 255.0;
        assert_eq!(f, 14);
        assert!(close(a, d + d * (1.0 - d)) && close(b, d + d * (1.0 - d)), "{a} {b}");
    }

    /// An oval keeps the original's vertex colours (0x4c7d40): white and opaque (the texture's alpha
    /// squared keeps what is below), and under the mouse 0xC4 grey with alpha 0 (added: lighter), not
    /// a gold tint.
    #[test]
    fn the_button_under_the_mouse_is_added_lighter_as_in_the_original() {
        assert_eq!(frame_colour(false), WHITE);
        let h = frame_colour(true);
        assert_eq!((h.r, h.g, h.b, h.a), (196.0 / 255.0, 196.0 / 255.0, 196.0 / 255.0, 0.0));
    }

    /// The words' colours are the original's: 0x96AADC, under the mouse 0xE6E68C (0x4c7e22, 0x4c7dc5).
    #[test]
    fn the_words_are_the_originals_colours() {
        assert_eq!(word_colour(false), Color::from_rgba(0x96, 0xAA, 0xDC, 255));
        assert_eq!(word_colour(true), Color::from_rgba(0xE6, 0xE6, 0x8C, 255));
    }

    /// A word's quad is the original's (0x4dbb0c, the loop over 0x65a2c0): 138 × 25.875 original px,
    /// 45 and 35 px inside the frame, and its band of `SMText_RUS` (128 × 120, a 128 × 128 texture) is
    /// 24 rows, so each word is whole and none of its neighbours shows.
    #[test]
    fn a_word_is_the_originals_quad_and_its_own_band_of_the_sheet() {
        let c = vec2(500.0, 300.0);
        let (src, dst) = word_quad(2, c, 1.0 / VIDEO_PER_ORIGINAL, (128.0, 120.0));
        assert_eq!(src, Rect::new(0.0, 48.0, 128.0, 24.0));
        let close = |a: f32, b: f32| (a - b).abs() < 1e-3;
        assert!(close(dst.x, c.x - 69.0) && close(dst.y, c.y - 11.0), "{dst:?}");
        assert!(close(dst.w, 138.0) && close(dst.h, 25.875), "{dst:?}");
        // The five words' rows in the sheet (first and last row with ink): each inside its band.
        for (i, (first, last)) in [(4.0, 23.0), (27.0, 46.0), (51.0, 70.0), (75.0, 94.0), (99.0, 117.0)].into_iter().enumerate() {
            let (src, _) = word_quad(i, c, 1.0, (128.0, 120.0));
            assert!(src.y <= first && last + 1.0 <= src.y + src.h, "word {i}: {src:?}");
        }
    }

    #[test]
    fn oval_pieces_tile_the_picture_with_no_gap() {
        // `mb2.ugs` is 228 × 251 texels; the two pieces cover it exactly.
        let (w, h) = (228.0, 251.0);
        for s in [0.9375, 0.9375 * 1.125, 0.9375 * PORTRAIT_SCALE * 1.125] {
            let c = vec2(540.0, 900.0);
            let (rs, _) = oval_picture(c, s, w, h, false);
            let (ps, _) = oval_picture(c, s, w, h, true);
            assert!(close(rs.y, 0.0) && close(rs.y + rs.h, ps.y) && close(ps.y + ps.h, h), "{rs:?} {ps:?}");
            // The round piece's dst is its texels at `s`, with no stray rows of the pointed one.
            let (_, rd) = oval_picture(c, s, w, h, false);
            assert!(close(rd.h, MB2_SPLIT * s), "{rd:?}");
            // The pointed piece's dst maps its texels 1:1 at `s` and its body keeps the old place:
            // the texel row the half cut used (h / 2) still lands 46 texels above `c`'s row offset.
            let (_, pd) = oval_picture(c, s, w, h, true);
            assert!(close(pd.h, (h - MB2_SPLIT) * s), "{pd:?}");
            assert!(close(pd.y + (h / 2.0 - MB2_SPLIT) * s, c.y - 46.0 * s), "{pd:?}");
        }
    }

    #[test]
    fn upright_buttons_are_a_column_of_touch_sized_ovals_above_the_chips() {
        let (sw, sh, k, dp) = PHONE;
        let m = portrait_menu(sw, sh, k, dp, 0.0, 0.0);
        for r in &m.buttons {
            assert!(close(r.h, OVAL.y * PORTRAIT_SCALE * k), "{r:?}");
            assert!(close(r.w, OVAL.x * PORTRAIT_SCALE * k), "{r:?}");
            assert!(r.h >= TOUCH_DP * dp, "{r:?} is under 48 dp");
            assert!(r.x >= 0.0 && r.x + r.w <= sw, "{r:?} leaves the screen");
        }
        for pair in m.buttons.windows(2) {
            assert!(pair[0].y + pair[0].h <= pair[1].y, "{pair:?} overlap");
        }
        // Above the version and notice lines.
        let last = m.buttons[4];
        assert!(last.y + last.h <= m.notice_y(k) - 16.0 * k, "{last:?} runs into the lines");
        // The not-found block sits above the logo, clear of the column.
        assert!(m.block_bottom(k) < m.logo_top && m.block_bottom(k) > 0.0, "block over the logo");
    }

    #[test]
    fn upright_column_is_centred_between_the_top_and_the_lines() {
        // 1080×2376 and 1080×1920 (the owner's phone and a shorter one): the column's middle is
        // the middle of the area above the foot lines, within 4 px.
        for (sh, dp) in [(2376.0, 2.75), (1920.0, 2.75)] {
            let m = portrait_menu(1080.0, sh, 1.125, dp, 0.0, 0.0);
            let first = m.buttons[0];
            let last = m.buttons[4];
            let centre = (first.y + last.y + last.h) / 2.0;
            // The column keeps the place of the old, shorter link row (`portrait_menu`'s `column_foot`).
            let column_foot = sh - 16.0 * 1.125 - TOUCH_DP * dp - 12.0 * 1.125;
            assert!((centre - column_foot / 2.0).abs() <= 4.0, "{sh}: column centre {centre}, target {}", column_foot / 2.0);
            // The logo's bottom is 24 px above the first button and its top is below the inset.
            let logo_bottom = m.logo_top + 840.0 * 128.0 / 896.0 * 1.125;
            assert!(close(logo_bottom + 24.0 * 1.125, first.y), "logo {} over the column", m.logo_top);
            assert!(m.logo_top > 0.0);
        }
    }

    #[test]
    fn upright_logo_never_goes_above_the_safe_inset() {
        // A cutout of 120 px: the logo's top is at the inset, and the column moves down to suit.
        let (sw, sh, k, dp) = PHONE;
        let m = portrait_menu(sw, sh, k, dp, 120.0, 0.0);
        assert!(m.logo_top >= 120.0, "logo at {} is above the inset", m.logo_top);
        assert!(m.buttons[0].y >= m.logo_top + 840.0 * 128.0 / 896.0 * k);
        // And with the logo on the inset the column still ends above the lines.
        let last = m.buttons[4];
        assert!(last.y + last.h <= m.notice_y(k) - 16.0 * k, "{last:?} runs into the lines");
    }

    #[test]
    fn upright_chips_are_touch_sized_and_on_the_bottom_of_the_screen() {
        let (sw, sh, k, dp) = PHONE;
        let m = portrait_menu(sw, sh, k, dp, 0.0, 0.0);
        assert!(m.chip_h >= TOUCH_DP * dp, "chips are {} px tall", m.chip_h);
        assert!(m.chip_top + m.chip_h <= sh, "chips leave the screen");
        assert!(m.foot_y <= m.chip_top, "the lines run into the chips");
        assert!(m.version_y(k) < m.foot_y && m.notice_y(k) < m.version_y(k));
    }

    #[test]
    fn the_mods_tile_is_the_last_of_the_bottom_row_at_the_margin() {
        // The link tiles in one row at the bottom; the last (the Mods tile, where the language
        // tile was) ends at the margin.
        let (sw, sh, k, dp) = PHONE;
        let m = portrait_menu(sw, sh, k, dp, 0.0, 0.0);
        let a = m.chips[0];
        let d = m.chips[LINKS - 1];
        assert!(m.chips.windows(2).all(|p| p[0].x < p[1].x), "left to right");
        assert!(m.chips.iter().all(|t| close(t.y, m.chip_top) && close(t.w, a.w) && close(t.h, m.chip_h)), "one row of equal tiles");
        assert!(close(d.x + d.w, sw - CHIP_MARGIN_DP * dp), "the last tile ends at the margin");
        assert!(m.chip_h >= TOUCH_DP * dp, "tiles are {} px tall", m.chip_h);
        assert!(m.chip_top + m.chip_h <= sh, "tiles leave the screen");
    }

    #[test]
    fn the_buttons_end_above_the_version_line_on_every_phone() {
        for (sw, sh, k, dp) in [PHONE, (720.0, 1600.0, 0.75, 2.0)] {
            let m = portrait_menu(sw, sh, k, dp, 0.0, 0.0);
            let last = m.buttons[4];
            assert!(last.y + last.h <= m.notice_y(k), "{sh}: the last button runs into the foot line");
            assert!(m.logo_top >= 0.0, "{sh}: the logo leaves the screen");
        }
    }

    #[test]
    fn upright_geometry_fits_a_small_phone_too() {
        // 720×1600 at 2 px per dp: the fit is 0.75.
        let m = portrait_menu(720.0, 1600.0, 0.75, 2.0, 0.0, 0.0);
        for pair in m.buttons.windows(2) {
            assert!(pair[0].y + pair[0].h <= pair[1].y);
        }
        assert!(m.buttons[4].y + m.buttons[4].h <= m.notice_y(0.75));
        assert!(m.chip_h >= TOUCH_DP * 2.0);
    }

    #[test]
    fn the_promo_blocks_hold_their_picture_and_caption() {
        // Upright: the row ends on `bottom`, holds the picture (its centre inside) and a 60-px caption.
        let (row, pic) = upright_row(18.0, 1044.0, 2026.0, 412.5, 155.4, 60.0);
        assert!(close(row.y + row.h, 2026.0) && row.h >= 155.4 && row.h >= 60.0, "{row:?}");
        assert!(row.contains(pic.point()) && pic.x >= row.x && pic.x + pic.w <= row.x + row.w, "{pic:?} outside {row:?}");
        // Sideways: the block is centred on the screen and the picture is its bottom.
        let (block, pic) = sideways_block(24.0, 1080.0, 440.0, 165.0, 88.0, 8.0);
        assert!(close(block.y + block.h / 2.0, 540.0), "{block:?}");
        assert!(close(pic.y + pic.h, block.y + block.h) && block.contains(pic.point()), "{pic:?} outside {block:?}");
    }

    #[test]
    fn landscape_buttons_keep_the_original_column() {
        // 2376×1080 at the fit (1.5): the original's column, 1:1 video geometry, centred.
        let (sw, sh, k) = (2376.0, 1080.0, 1.5);
        let rects = landscape_buttons(sw, sh, k);
        let first = rects[0];
        assert!(close(first.w, 214.0 * k) && close(first.h, 112.0 * k));
        assert!(close(first.x, sw / 2.0 - 107.0 * k));
        assert!(close(first.y, 232.0 * k - 56.0 * k), "{first:?}");
        for pair in rects.windows(2) {
            assert!(close(pair[1].y - pair[0].y, 92.0 * k), "pitch of the column");
            assert!(close(pair[0].y + pair[0].h - pair[1].y, 20.0 * k), "the 20 px overlap");
        }
    }

    #[test]
    fn sideways_tiles_are_a_stack_on_the_right_beside_the_original_column() {
        // The two phones of the mobile check, held sideways (2400×1080 at 2.75, 3120×1440 at 3.5).
        for (sw, sh, dp, k) in [(2400.0, 1080.0, 2.75, 1.5), (3120.0, 1440.0, 3.5, 2.0)] {
            let m = landscape_menu(sw, sh, k, dp, 0.0);
            // The five ovals are the original's column, unchanged.
            assert!(m.buttons == landscape_buttons(sw, sh, k), "the column as before");
            assert!(m.scale == 1.0, "the ovals keep their size");
            let column_right = m.buttons[0].x + m.buttons[0].w;
            // The logo's right edge, as `logo` draws it.
            let logo_right = sw / 2.0 - 420.0 * k + 25.0 * k + 840.0 * k;
            let version_y = m.version_y(k);
            let tiles: Vec<Rect> = m.chips.to_vec();
            for (i, t) in tiles.iter().enumerate() {
                assert!(t.h >= 48.0 * dp, "a touch target of 48 dp: {t:?}");
                assert!(t.x >= column_right && t.x >= logo_right, "clear of the column and the logo: {t:?}");
                assert!(t.x + t.w <= sw - 12.0 * dp + 1e-3, "on the screen, the margin kept: {t:?}");
                assert!(t.y >= 0.0 && t.y + t.h <= version_y - 12.0 * k, "above the version line: {t:?}");
                if i > 0 {
                    assert!(t.y >= tiles[i - 1].y + tiles[i - 1].h - 1e-3, "stacked, not overlapping");
                }
            }
            assert!(tiles.windows(2).all(|p| close(p[0].x, p[1].x) && close(p[0].w, p[1].w)), "one column of tiles");
            assert!(close(m.logo_top, chrome::centred_top(sw, sh, 720.0 * k) + 50.0 * k), "the logo as before");
        }
    }

    #[test]
    fn the_touchpad_mode_takes_effect_on_apply_not_when_ticked() {
        // Window open: the value it opened with, whatever the box says now.
        assert_eq!(touchpad_in_effect(Some(true), Some(None)), None);
        assert_eq!(touchpad_in_effect(Some(true), Some(Some(false))), Some(false));
        assert_eq!(touchpad_in_effect(None, Some(Some(true))), Some(true));
        // Window closed: the live setting.
        assert_eq!(touchpad_in_effect(Some(true), None), Some(true));
        assert_eq!(touchpad_in_effect(Some(false), None), Some(false));
        assert_eq!(touchpad_in_effect(None, None), None);
    }

    /// On a phone the advanced window scrolls by what its content runs past the view above Ok;
    /// content that fits does not scroll at all (the desktop's case).
    #[test]
    fn the_advanced_window_scrolls_by_what_runs_past_its_view() {
        assert_eq!(scroll_most(700.0, 573.0), 127.0);
        assert_eq!(scroll_most(500.0, 573.0), 0.0);
        assert_eq!(scroll_most(573.0, 573.0), 0.0);
    }

    /// The first-person view is in the settings for players (the owner's decision, 2026-11-10): with the
    /// 2.5D view on and the first-person choice saved, the map view row reads «От первого лица» and the
    /// two first-person rows («Даль», «Камера») show; flat and 2.5D hide them. The tests run with
    /// `RAZDOR_VIEW` unset, as a player's game does.
    #[test]
    fn the_first_person_rows_show_in_the_map_group() {
        let first = super::super::audio::Settings { map_tilt: true, map_first_person: true, ..Default::default() };
        let tilted = super::super::audio::Settings { map_tilt: true, ..Default::default() };
        let flat = super::super::audio::Settings::default();
        assert!(Row::FarGround.shown(&first) && Row::AutoTurn.shown(&first), "the third person has the auto-turn");
        assert!(!Row::AutoTurn.shown(&super::super::audio::Settings { map_eyes: true, ..first.clone() }), "not the eyes");
        assert!(!Row::AutoTurn.shown(&tilted));
        assert!(!Row::FarGround.shown(&tilted));
        assert!(!Row::FarGround.shown(&flat));
        assert_eq!(map_view_label(&flat), tr("Flat"));
        assert_eq!(map_view_label(&tilted), "2.5D");
        let third = super::super::audio::Settings { map_tilt: true, map_first_person: true, map_eyes: false, ..Default::default() };
        let eyes = super::super::audio::Settings { map_eyes: true, ..first.clone() };
        assert_eq!(map_view_label(&third), tr("Third person"));
        assert_eq!(map_view_label(&eyes), tr("First person"));
        assert!(Row::MapView.shown(&first) && Row::SpriteSize.shown(&first));
    }

    /// Every setting row is in exactly one group or on the General tab, and the groups are the five the owner asked for.
    #[test]
    fn every_setting_row_belongs_to_exactly_one_group() {
        // The General tab's own row (not in a group): the language picker, drawn under the checkboxes.
        let general = [Row::Language];
        for row in Row::ALL {
            let groups = Group::ALL.iter().filter(|g| g.rows().contains(&row)).count() + general.contains(&row) as usize;
            assert_eq!(groups, 1, "{row:?} is in {groups} groups");
        }
        let listed: usize = Group::ALL.iter().map(|g| g.rows().len()).sum::<usize>() + general.len();
        assert_eq!(listed, Row::ALL.len());
        // The language picker moved from the Screen tab to the General one (the owner's request, 2026-11-22).
        assert!(!Group::Screen.rows().contains(&Row::Language));
        assert_eq!(Group::ALL.len(), 5);
        for g in Group::ALL {
            assert_eq!(Group::from_name(g.name()), Some(g));
        }
    }

    /// The cloud rows are not drawn while the remote config's `cloud` switch is off (the built-in default).
    #[test]
    fn the_cloud_rows_are_hidden_while_the_switch_is_off() {
        let audio = crate::ui::audio::Settings::default();
        assert!(!Row::CloudSaves.shown(&audio));
        assert!(!Row::CloudDelete.shown(&audio));
        assert!(Row::Telemetry.shown(&audio), "the other rows of the tab stay");
    }

    /// «Ровная яркость» is shown only under «Освещение» (on), and its hint is behind the «?».
    #[test]
    fn the_steady_brightness_row_shows_with_the_light_only() {
        use crate::ui::daylight::LightMode;
        let mut audio = crate::ui::audio::Settings::default();
        assert!(!Row::SteadyBrightness.shown(&audio), "the light off: no row");
        audio.map_light = LightMode::GameClock;
        assert!(Row::SteadyBrightness.shown(&audio), "the light on: the row");
        assert!(Row::SteadyBrightness.help_text().is_some());
    }

    /// The long hints sit behind a «?» (backlog 1508): the rows that have one, and no others.
    #[test]
    fn the_long_hints_are_behind_a_question_mark() {
        let with: Vec<Row> = Row::ALL.into_iter().filter(|r| r.help_text().is_some()).collect();
        assert_eq!(with, vec![Row::GraphicsQuality, Row::MapZoom, Row::MapView, Row::FarGround, Row::AutoTurn, Row::CurveStart, Row::CurveStrength, Row::CameraHeight, Row::CameraPitch, Row::CameraFov, Row::MapEdge, Row::Lighting, Row::SteadyBrightness, Row::Shadows, Row::LightQuality, Row::MapAnim, Row::GroundBlend, Row::NaturalGround, Row::MapDecor, Row::Mist, Row::LiveWater, Row::Weather, Row::CloudShadows, Row::LivingMap, Row::Holiday, Row::Snowfall, Row::DepthModel, Row::AiStrength, Row::Impossible, Row::WideFront, Row::ArmyArrangement, Row::HitShake, Row::MenuFrame, Row::CrtEffect, Row::Language, Row::Updates, Row::ChronicleSummary, Row::BatterySaver, Row::RecordGame, Row::DebugMode, Row::SendLog, Row::Telemetry]);
        scene_help("AiStrength");
        assert_eq!(HELP_PINNED.with(|p| p.borrow().clone()).as_deref(), Row::AiStrength.help_text());
        HELP_PINNED.with(|p| *p.borrow_mut() = None);
    }

    /// The depth model's row shows only with the 2.5D view, the building cards on, and while a building of the
    /// install still waits for its cut (`depth::unknown`).
    #[test]
    fn the_depth_model_row_shows_in_2_5d_while_a_building_waits() {
        if !depth::available() {
            return;
        }
        let tilted = super::super::audio::Settings { map_tilt: true, ..Default::default() };
        depth::set_unknown(0);
        assert!(!Row::DepthModel.shown(&tilted), "nothing waits");
        depth::set_unknown(3);
        // With the building cards off (the default, 2026-11-12) the model does nothing, so its row stays hidden.
        assert_eq!(Row::DepthModel.shown(&tilted), super::super::dt_art::building_cards_on());
        assert!(!Row::DepthModel.shown(&super::super::audio::Settings::default()), "the flat view");
        depth::set_unknown(0);
    }

    /// The settings tabs: the General one first (`None`), then the groups in their order; the «Облако»
    /// tab only while the cloud switch is on (the built-in config keeps it off).
    #[test]
    fn the_settings_tabs_are_the_general_one_then_the_groups() {
        assert!(!razdor::remote_config::cloud_allowed());
        let tabs = tabs();
        assert_eq!(tabs[0], None);
        assert_eq!(tabs[1..].iter().map(|t| t.expect("a group")).collect::<Vec<_>>(), Group::ALL[..4].to_vec());
        assert_eq!(Group::ALL[4], Group::Cloud, "the cloud group is the last one");
        assert_eq!(tab_label(None), tr("General settings"));
    }

    /// The keys row is the first row of «Прочее» (the owner's request, 2026-11-23).
    #[test]
    fn the_keys_row_heads_the_other_tab() {
        assert_eq!(Group::Other.rows()[0], Row::Keys);
        assert!(Group::Cloud.rows().iter().all(|r| format!("{r:?}").starts_with("Cloud")));
    }

    /// The phone's tab column: six 44 dp tabs with 6 dp gaps when they fit; else the gaps shrink
    /// (2 dp at least), then the tabs, never under 40 dp, and all six stay in the column.
    #[test]
    fn the_tab_column_shrinks_its_gaps_then_its_tabs_to_fit() {
        let fit = tab_column_rects(Rect::new(0.0, 0.0, 150.0, 294.0), 1.0, 6);
        assert!(fit.iter().all(|r| (r.h - 44.0).abs() < 1e-3), "{fit:?}");
        assert!(fit.windows(2).all(|p| (p[1].y - p[0].y - 50.0).abs() < 1e-3), "{fit:?}");
        let short = tab_column_rects(Rect::new(0.0, 0.0, 150.0, 250.0), 1.0, 6);
        assert_eq!(short.len(), 6);
        assert!(short.iter().all(|r| r.h >= 40.0 - 1e-3), "{short:?}");
        let last = short[5];
        assert!(last.y + last.h <= 250.0 + 1e-3, "{short:?} runs out of its column");
    }

    /// The speed sliders are on their tabs (backlog 1591): the map's scroll speed on «Карта», the hero's
    /// walking speed and the battle animation speed on «Бой и армия»; the General tab keeps the volumes.
    #[test]
    fn the_speed_sliders_are_on_the_map_and_battle_tabs() {
        assert!(Group::Map.rows().contains(&Row::ScrollSpeed));
        assert!(Group::Battle.rows().contains(&Row::WalkSpeed));
        assert!(Group::Battle.rows().contains(&Row::AnimSpeed));
        let audio = super::super::audio::Settings::default();
        assert_eq!(slider_row(&audio, 0).1, audio.music_volume);
        assert_eq!(slider_row(&audio, 1).1, audio.sfx_volume);
    }

    /// The bottom bar's size row shows on a phone held sideways only (a player's report).
    #[test]
    fn the_bottom_bar_size_row_is_for_a_phone_held_sideways() {
        assert!(bottom_bar_row_shown(true, false));
        assert!(!bottom_bar_row_shown(true, true));
        assert!(!bottom_bar_row_shown(false, false));
        assert!(!bottom_bar_row_shown(false, true));
    }

    #[test]
    fn the_mod_list_holds_the_base_game_then_the_installed_mods_then_the_hub_last() {
        // No mod installed: the base game alone, then «Скачать моды…» as the last entry.
        let none = super::super::new_game::mod_choice(&[], None, false);
        let e = mod_menu_entries(&none.labels);
        assert_eq!(e.len(), 2, "{e:?}");
        assert_eq!(e[0].0, 0);
        assert_eq!(e[1], (1, tr("Get mods…").to_string()));
        // Two mods installed: the base game, the two mods, then the hub as the fourth entry.
        let mods = vec![
            ("evolution".to_string(), razdor::hub::Text { ru: "Эволюция".into(), en: String::new() }),
            ("community".to_string(), razdor::hub::Text { ru: "Сообщество".into(), en: String::new() }),
        ];
        let two = super::super::new_game::mod_choice(&mods, Some("community"), false);
        let e = mod_menu_entries(&two.labels);
        assert_eq!(e.len(), 4, "{e:?}");
        assert_eq!(e.iter().map(|(i, _)| *i).collect::<Vec<_>>(), vec![0, 1, 2, 3]);
        assert_eq!(e[3].1, tr("Get mods…"));
        assert_eq!(two.current, 2, "the mod played is the second mod");
    }

    #[test]
    fn the_last_entry_is_the_hub_and_never_a_mod() {
        // With no mod installed: index 0 is the base game, the last index (1) is the hub.
        assert_eq!(mod_menu_pick(0, 1), Some(ModMenuPick::Mod(0)));
        assert_eq!(mod_menu_pick(1, 1), Some(ModMenuPick::GetMods));
        // With two mods: 0 base, 1 and 2 the mods, 3 the hub. The hub never maps to a mod id.
        assert_eq!(mod_menu_pick(2, 3), Some(ModMenuPick::Mod(2)));
        assert_eq!(mod_menu_pick(3, 3), Some(ModMenuPick::GetMods));
        let mods = vec![
            ("evolution".to_string(), razdor::hub::Text::default()),
            ("community".to_string(), razdor::hub::Text::default()),
        ];
        assert_eq!(super::super::new_game::mod_id_at(&mods, 2).as_deref(), Some("community"));
        // Nothing past the hub, nothing negative.
        assert_eq!(mod_menu_pick(4, 3), None);
        assert_eq!(mod_menu_pick(-1, 3), None);
    }

    #[test]
    fn the_loader_head_is_brightest_and_the_dots_behind_fade_to_a_fifth() {
        let n = 8;
        for k in 0..20 {
            let t = k as f64 / 6.0;
            let alphas: Vec<f32> = (0..n).map(|i| spinner_alpha(i, n, t)).collect();
            let head = alphas.iter().cloned().fold(f32::MIN, f32::max);
            assert!((head - 1.0).abs() < 1e-5, "the head is full at t={t}");
            assert!(alphas.iter().all(|a| (0.2 - 1e-5..=1.0 + 1e-5).contains(a)), "every dot is 0.2 to 1 at t={t}");
        }
        assert!((spinner_alpha(0, n, 0.0) - 1.0).abs() < 1e-6, "at t=0 dot 0 is the head");
        assert!((spinner_alpha(n - 1, n, 0.0) - (1.0 - 0.8 * 7.0 / 8.0)).abs() < 1e-6, "the dot just behind the head is the faintest");
    }
}
