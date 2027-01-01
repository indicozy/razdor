//! The battle screen, laid out as the original's (video notes §3, refs 09 and 10): a red
//! marble window over the map titled with both armies, the acting (or hovered) unit's panel
//! on the left, and on the right the enemy's formation on top, a hint strip, and the
//! player's formation below, front rows facing each other in the middle. Each card is the
//! unit's portrait with the original's stat strip ("A: 45 D: 35/40 / Mnvr: 1 Ini: 12 /
//! Hits: 70"); empty cells show where each kind of unit belongs. Cards and cells are lit as
//! the original's (`chrome::card_highlight`, 4c57bc): the acting unit green, the cells on its
//! side it can step to or act on blue, its hostile targets red (orange under the mouse).
//! Hovering a target previews the action ("Click to curse X" / "Initiative -5 Actions -1");
//! a click does it. As in the original each cell has one action: a hostile mage curses a
//! target without a negative modifier and strikes the others, a friendly one heals the
//! wounded and blesses the rest.

use razdor::local;
use std::collections::VecDeque;

use macroquad::prelude::*;

use razdor::i18n::tr;
use razdor::rules::battle::{patch_globals, set_patch_globals, ActionKind, Battle, EndReason, Fighter, Hit, MaxPoll, MaxThinker, Outcome, PatchGlobals, Preview, Step, Team, XpAward, MAX_QUICK_BUDGET};
use razdor::av::Echo;
use razdor::rules::content::{HeroClass, ItemId, Stat};
use razdor::rules::custom::{self, Control, Session};
use razdor::rules::custom_code;
use razdor::rules::recording::actions::{apply_battle, BattleAct};
use razdor::rules::recording::play::{plays_turn, recorded_max_move};
use razdor::rules::formation::{Formation, Row, Slot};
use razdor::rules::game::{BattleResult, Foe, Game};

use super::assets::Assets;
use super::audio::{cue, Cue};
use super::chrome::{self, shadow_centered, shadow_right, CellIcon, Skin, BLUE_TEXT, CREAM, GOLD, RED_TEXT};
use super::dialog::Dialog;
use super::unit_sheet::{self, Sheet};
use super::widgets::*;
use super::window_layout;
use super::world_view;
use super::gpu_probe::gpu_wait;
use super::Screen;

/// `[Battle] ExitHint` in the strip (4c3dcc): the bold sheet in its red tint, font ae24f8
/// (SanSerif_Bold with green −152 and blue −159, 4dc051), so white ink becomes 255, 103, 96.
const EXIT_HINT_INK: Color = Color::new(1.0, 103.0 / 255.0, 96.0 / 255.0, 1.0);
/// The outline of a cell under the mouse that is not framed otherwise (Razdor's choice).
const HOVER_EDGE: Color = Color::new(0.80, 0.80, 0.84, 0.85);
/// The experience cards' font (ae24a8): Benguiat with red −200, green −75.
const XP_INK: Color = Color::new(55.0 / 255.0, 180.0 / 255.0, 1.0, 1.0);
/// The paces of the watched battle.
const SPEEDS: [u8; 3] = [1, 2, 4];
/// Seconds the battle code's copy message stays in the leave window (the custom battle's note).
const CODE_NOTE_SECONDS: f64 = 10.0;

/// The battle's code («Код боя», backlog 1677): the armies and battle AI of `battle`, as the custom
/// battle reads them (`rules::custom_code`).
fn battle_code(battle: &Battle) -> String {
    custom_code::encode(&custom::from_battle(battle), battle.content(), custom::battle_ai(battle))
}

local! {
    /// The pace last chosen for watching: the next battle watches at it too.
    static SPEED: std::cell::Cell<u8> = const { std::cell::Cell::new(1) };
}

/// How a custom battle's result box is left.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CustomEnd {
    /// The same armies again.
    Again,
    /// Back to the setup.
    Setup,
    MainMenu,
}

/// Window, panel and grid geometry, in screen pixels (from the 960×720 reference × `k`).
#[derive(Clone, Copy)]
struct Layout {
    k: f32,
    win: Rect,
    /// The unit's card: the landscape column at the left, or the band on top when stacked.
    panel: Rect,
    /// Under the panel: the quick battle buttons.
    quick: Rect,
    strip: Rect,
    card: Vec2,
    pitch: Vec2,
    grid_x: f32,
    formation: Formation,
    /// The stacked layout (a phone held upright).
    stacked: bool,
}

/// The stacked battle window's design width: 590 px, as the other stacked windows.
const STACK_W: f32 = 590.0;
/// The stacked rows, design px from the window's top: the close row over the band (the close box
/// lives there), the unit band (`window_layout::BAND_H`), the quick buttons under it (3 px gap,
/// 30 px tall), the enemy's grid, the strip and the player's grid, the landscape's gaps (9 and 10 px).
const STACK_BAND_Y: f32 = 76.0;
const STACK_QUICK_GAP: f32 = 3.0;
const STACK_QUICK_H: f32 = 30.0;
/// A custom battle's stacked quick buttons: 68 design px, about 44 dp on the reference phone
/// (2.75 px per dp at the window's scale); the custom battle's own, the battle screen keeps 30.
const STACK_QUICK_H_CUSTOM: f32 = 68.0;
const STACK_GRID_GAP: f32 = 9.0;
const STRIP_H: f32 = 20.0;
const STRIP_GAP: f32 = 10.0;
const STACK_BOTTOM: f32 = 8.0;

/// The card's scale on the formation's lines and columns (the landscape's rule, kept as it is).
fn card_scale(f: Formation) -> f32 {
    1.0f32.min(2.0 / f.display_lines() as f32).min(6.0 / f.display_cols() as f32)
}

/// One army's grid in design px: its card and the lines behind the front one.
fn grid_height(f: Formation) -> f32 {
    let c = card_scale(f);
    128.0 * c + (f.display_lines() as f32 - 1.0) * 133.0 * c
}

/// The stacked quick buttons' height in design px: 30, grown with the text size (`button_grow`,
/// Razdor's own, the owner's decision of 2026-10-31); at Normal 30.
fn stack_quick_h(custom: bool) -> f32 {
    let h = if custom { STACK_QUICK_H_CUSTOM } else { STACK_QUICK_H };
    h * super::display::button_grow()
}

/// The stacked window's strip top and its height, in design px (see [`STACK_BAND_Y`]).
fn stacked_rows(f: Formation, custom: bool) -> (f32, f32) {
    let g = grid_height(f);
    let enemy_top = STACK_BAND_Y + window_layout::BAND_H + STACK_QUICK_GAP + stack_quick_h(custom) + STACK_GRID_GAP;
    let strip_y = enemy_top + g + STACK_GRID_GAP;
    (strip_y, strip_y + STRIP_H + STRIP_GAP + g + STACK_BOTTOM)
}

/// The stacked window's size for `f` in design px: what `window_layout::game_rect` fits.
fn stacked_video(f: Formation, custom: bool) -> (f32, f32) {
    (STACK_W, stacked_rows(f, custom).1)
}

impl Layout {
    fn new(battle: &Battle, custom: bool) -> Layout {
        let (f, k) = (battle.formation, chrome::k());
        let dp = super::display::dp_px();
        match (window_layout::game_rect(stacked_video(f, custom)), dp) {
            (Some(win), Some(_)) => Layout::upright(k, win, f, custom),
            _ => {
                let (sw, safe) = (screen_width(), super::display::safe_area());
                Layout::landscape(k, (sw, screen_height()), chrome::fit_bar_height(), f, dp, safe.top)
            }
        }
    }

    /// The landscape window: 836×600 at `k`, centred over the view above the `bar` px bottom bar,
    /// the unit's column at the left and the formations on the right. On a phone (`dp`) its title
    /// strip is taller and grows upward (`chrome::phone_title_grow`), so the window sits below the
    /// safe top `safe_top` plus that growth; the close cross is the title bar's own, inside the strip.
    fn landscape(k: f32, screen: (f32, f32), bar: f32, f: Formation, dp: Option<f32>, safe_top: f32) -> Layout {
        let (sw, sh) = screen;
        let (ww, wh) = ((836.0 * k).round(), (600.0 * k).round());
        let x = ((sw - ww) / 2.0).round();
        let grow = chrome::phone_title_grow(k, chrome::FIXED_TITLE, dp);
        let y = ((sh - bar - wh) / 2.0).max(safe_top.max(2.0) + grow).round();
        let win = Rect::new(x, y, ww, wh);
        // Razdor's own (the owner's decision, 2026-10-31): the quick buttons grow with the text size
        // (`button_grow`); the unit's column gives up their growth, so the buttons keep the window's bottom.
        let quick_grow = 30.0 * k * (super::display::button_grow() - 1.0);
        let panel = Rect::new(x + 2.0 * k, y + 27.0 * k, 244.0 * k, 534.0 * k - quick_grow);
        let quick = Rect::new(panel.x + 10.0 * k, panel.y + panel.h + 3.0 * k, panel.w - 20.0 * k, 30.0 * k + quick_grow);
        let (rx, rw) = (x + 248.0 * k, 586.0 * k);
        let strip = Rect::new(rx, y + 302.0 * k, rw, 20.0 * k);
        let c = card_scale(f);
        let card = vec2(88.0 * c * k, 128.0 * c * k).round();
        let pitch = vec2(96.0 * c * k, 133.0 * c * k);
        let grid_w = f.display_cols() as f32 * pitch.x - 8.0 * c * k;
        Layout { k, win, panel, quick, strip, card, pitch, grid_x: (rx + (rw - grid_w) / 2.0).round(), formation: f, stacked: false }
    }

    /// The stacked window (a phone held upright) at `k`, `win` as `window_layout::game_rect` fits
    /// it: the unit's band on top, the quick buttons under it, the enemy's grid, the strip, and the
    /// player's grid. Its title strip is the window's own (taller on a phone, growing upward).
    fn upright(k: f32, win: Rect, f: Formation, custom: bool) -> Layout {
        let c = card_scale(f);
        let (strip_y, _) = stacked_rows(f, custom);
        let band = Rect::new(win.x + 2.0 * k, win.y + STACK_BAND_Y * k, 586.0 * k, window_layout::BAND_H * k);
        let quick = Rect::new(band.x + 10.0 * k, band.bottom() + STACK_QUICK_GAP * k, band.w - 20.0 * k, stack_quick_h(custom) * k);
        let strip = Rect::new(win.x + 2.0 * k, win.y + strip_y * k, 586.0 * k, STRIP_H * k);
        let card = vec2(88.0 * c * k, 128.0 * c * k).round();
        let pitch = vec2(96.0 * c * k, 133.0 * c * k);
        let grid_w = f.display_cols() as f32 * pitch.x - 8.0 * c * k;
        Layout { k, win, panel: band, quick, strip, card, pitch, grid_x: (strip.x + (strip.w - grid_w) / 2.0).round(), formation: f, stacked: true }
    }

    /// Whether the window is stacked (a phone held upright).
    fn is_stacked(&self) -> bool {
        self.stacked
    }

    /// Whether the hover box is drawn after the quick buttons. Held upright, the enemy's back row
    /// lies right under them and a box above a back-row card covers them (a player's report: its
    /// damage line hid under «Доиграть самим» and «Смотреть»). Landscape's buttons are in the column
    /// at the left, far below the grid's back row, so its order stays as it was.
    fn hint_after_buttons(&self) -> bool {
        self.stacked
    }

    /// The ground under the unit's card: the landscape column down to the window's bottom, or the band.
    fn column(&self) -> Rect {
        if self.is_stacked() {
            self.panel
        } else {
            Rect::new(self.panel.x, self.panel.y, self.panel.w, self.win.bottom() - 2.0 * self.k - self.panel.y)
        }
    }

    /// Top-left of a cell. Display line 0 is the front row: the enemy's is just above the
    /// strip, the player's just below it.
    fn cell_pos(&self, team: Team, slot: Slot) -> Vec2 {
        let (line, col) = self.formation.display(slot);
        let x = self.grid_x + col as f32 * self.pitch.x;
        let y = match team {
            Team::Enemy => self.strip.y - 9.0 * self.k - self.card.y - line as f32 * self.pitch.y,
            Team::Player => self.strip.y + self.strip.h + 10.0 * self.k + line as f32 * self.pitch.y,
        };
        vec2(x, y).round()
    }

    fn portrait(&self, p: Vec2) -> Rect {
        Rect::new(p.x, p.y, self.card.x, self.card.x)
    }
}

/// An action being animated.
enum FxKind {
    /// The action's sprite slides from the actor's card to the target's (`slide` seconds,
    /// 0x4afbd8), then the target shows the action's effect (`effect` seconds, 0x4afe7c) with
    /// its sound; then, for a counterblow, the slide back and the same effect on the actor, or,
    /// for a `DeathCurse` death of the killer, the sorcery on the actor (`echo`, 0x4c43e8).
    Act { hit: Hit, echo: Option<Echo>, slide: f32, effect: f32, cued: bool, echo_cued: bool },
    /// The actor's card slides between two cells (`secs` seconds, 0x4b0284).
    Move { from: Vec2, to: Vec2, secs: f32 },
    /// A pass: a short pause (0x4afb54).
    Pass,
}

struct Fx {
    actor: usize,
    kind: FxKind,
    t: f32,
    /// The fighters as they were before the action (an `Act`'s; empty otherwise): the rules
    /// are applied first, the cards show the change only as its effect ends.
    before: Vec<Fighter>,
}

impl Fx {
    /// `actor`'s action `hit`; `px` the distance between the two cards in the original's
    /// pixels; `before` the fighters before the action was applied.
    fn act(battle: &Battle, actor: usize, hit: Hit, px: f32, before: Vec<Fighter>) -> Fx {
        let echo = razdor::av::echo(battle, actor, &hit);
        let speed = anim_speed();
        let kind = FxKind::Act { hit, echo, slide: slide_secs(px, speed), effect: effect_secs(speed), cued: false, echo_cued: false };
        Fx { actor, kind, t: 0.0, before }
    }

    /// A move or a pass.
    fn plain(actor: usize, kind: FxKind) -> Fx {
        Fx { actor, kind, t: 0.0, before: Vec::new() }
    }

    /// `actor`'s card sliding from cell `from` to cell `to` of `team`'s side.
    fn card_move(l: &Layout, actor: usize, team: Team, from: Slot, to: Slot) -> Fx {
        let (from, to) = (l.cell_pos(team, from), l.cell_pos(team, to));
        let secs = move_secs(from.distance(to) * 92.0 / l.card.x);
        Fx::plain(actor, FxKind::Move { from, to, secs })
    }

    /// When the first effect ends and when the echo's starts (after its slide back).
    fn marks(&self) -> (f32, f32) {
        match self.kind {
            FxKind::Act { slide, effect, echo, .. } => {
                let first = slide + effect;
                (first, first + if echo == Some(Echo::Counter) { slide } else { 0.0 })
            }
            _ => (0.0, 0.0),
        }
    }

    fn duration(&self) -> f32 {
        match self.kind {
            FxKind::Act { echo: Some(_), effect, .. } => self.marks().1 + effect,
            FxKind::Act { .. } => self.marks().0,
            FxKind::Move { secs, .. } => secs,
            FxKind::Pass => razdor::av::BATTLE_PASS_MS as f32 / 1000.0,
        }
    }

    /// The echo's half of an action is playing.
    fn echoing(&self) -> bool {
        matches!(self.kind, FxKind::Act { echo: Some(_), .. }) && self.t >= self.marks().0
    }

    /// Fighter `id` as its card shows it now, when that is not as it is: the sides are
    /// written back as the effect on the target ends (interface.md §12, step 5), so until
    /// then every card is as before the action, its HP, wounds and death included. Razdor
    /// keeps the actor's card as it was until the echo's effect on it ends too, so a
    /// counterblow's damage shows as it lands (the original refreshes the cards at the
    /// first effect's end). The rules apply the whole action first, so the units it removed
    /// on the rest of the field (a side that gives up after the counterblow's kill) also
    /// stay on their cards until the echo has played: they leave after its kill, not before.
    fn shown(&self, id: usize) -> Option<&Fighter> {
        let FxKind::Act { hit, echo, .. } = &self.kind else { return None };
        let pending = self.t < self.marks().0 || (echo.is_some() && id != hit.target && self.t < self.duration());
        if pending { self.before.get(id) } else { None }
    }
}

local! {
    static ANIM_SPEED: std::cell::Cell<Option<f32>> = const { std::cell::Cell::new(None) };
}

/// The battle animation speed from the settings (`main_menu::anim_speed`), for the next
/// actions.
pub fn set_anim_speed(speed: Option<f32>) {
    ANIM_SPEED.with(|c| c.set(speed));
}

/// The Community animation speed (`AnimationSpeed`, percent): the settings', else the
/// install's; `None` without either.
fn anim_speed() -> Option<f32> {
    ANIM_SPEED.with(|c| c.get())
}

local! {
    /// The setting «Тряска от ударов» (`Settings::hit_shake`), taken in every frame (`set_hit_shake`).
    static HIT_SHAKE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// `RAZDOR_HIT_SHAKE=1` turns the shake on whatever the setting says (read once).
    static ENV_HIT_SHAKE: bool = std::env::var("RAZDOR_HIT_SHAKE").is_ok_and(|v| v.trim() == "1");
}

/// Takes the setting «Тряска от ударов» in, for the next hits.
pub fn set_hit_shake(on: bool) {
    HIT_SHAKE.with(|c| c.set(on));
}

/// Whether a hit shakes the field: the setting, or `RAZDOR_HIT_SHAKE=1`.
fn hit_shake_on() -> bool {
    HIT_SHAKE.with(|c| c.get()) || ENV_HIT_SHAKE.with(|e| *e)
}

/// «Тряска от ударов» (Razdor's, off by default; style only, no rule reads it). A hit's
/// strength is its damage as a share of the target's max HP, `SHAKE_BASE` plus `SHAKE_SHARE`
/// times that share, and a kill adds `SHAKE_KILL`; strengths of hits that land together add up,
/// to `SHAKE_CAP` at most. At full strength the field moves `SHAKE_FRAC` of the screen's height
/// (about 6 px at 1080p), so a small hit moves it a pixel or two.
const SHAKE_BASE: f32 = 0.2;
const SHAKE_SHARE: f32 = 0.8;
const SHAKE_KILL: f32 = 0.25;
const SHAKE_CAP: f32 = 1.0;
const SHAKE_FRAC: f32 = 0.006;
/// A shake lasts `SHAKE_SECS` at the normal effect length (`effect_secs`); a faster animation
/// shortens it, to `SHAKE_MIN_SECS` at least.
const SHAKE_SECS: f32 = 0.2;
const SHAKE_MIN_SECS: f32 = 0.06;

/// The shake's length for the animation speed `speed` (`SHAKE_SECS`, scaled with the effect).
fn shake_secs(speed: Option<f32>) -> f32 {
    (SHAKE_SECS * effect_secs(speed) / effect_secs(None)).clamp(SHAKE_MIN_SECS, SHAKE_SECS)
}

/// The strength of one hit of `damage` on a unit with `max_hp`, 0 when nothing is damaged.
fn hit_strength(damage: i32, max_hp: i32, killed: bool) -> f32 {
    if damage <= 0 {
        return 0.0;
    }
    let share = (damage as f32 / max_hp.max(1) as f32).min(1.0);
    let kill = if killed { SHAKE_KILL } else { 0.0 };
    (SHAKE_BASE + SHAKE_SHARE * share + kill).min(SHAKE_CAP)
}

/// Whether an action of `kind` takes HP from its target (a blow, a shot, a strike), as opposed
/// to a heal, a blessing or a curse.
fn deals_damage(kind: ActionKind) -> bool {
    matches!(kind, ActionKind::Melee | ActionKind::LongStrike | ActionKind::Shot | ActionKind::Strike)
}

/// The field's shake (`BattleView::shake`): each hit adds its strength to what still shakes and
/// the shake starts over; the strength decays with the square of the time left, to nothing at
/// `len`. The offset is two sines per axis at incommensurate rates, a smooth wobble rather than
/// per-frame jitter, and it depends on the time only, so it is the same at any frame rate.
#[derive(Clone, Copy, Debug, Default)]
struct Shake {
    /// The strength at the last hit, 0 to `SHAKE_CAP`.
    amp: f32,
    /// The shake's length and the seconds since the last hit, in seconds.
    len: f32,
    t: f32,
}

impl Shake {
    /// A hit of `strength` lands: it adds to what still shakes, and the shake lasts `len` seconds.
    fn hit(&mut self, strength: f32, len: f32) {
        if strength <= 0.0 {
            return;
        }
        self.amp = (self.strength() + strength).min(SHAKE_CAP);
        self.len = len;
        self.t = 0.0;
    }

    /// The strength now.
    fn strength(&self) -> f32 {
        if self.t >= self.len {
            return 0.0;
        }
        let left = 1.0 - self.t / self.len;
        self.amp * left * left
    }

    /// The clock moves on `dt` seconds (the battle's pace, as the animations').
    fn step(&mut self, dt: f32) {
        self.t = (self.t + dt).min(self.len);
    }

    /// The offset in pixels at full strength `max_px`; zero when nothing shakes.
    fn offset(&self, max_px: f32) -> Vec2 {
        let a = self.strength() * max_px;
        if a <= 0.0 {
            return Vec2::ZERO;
        }
        let (w, t) = (std::f32::consts::TAU, self.t);
        let x = 0.5 * ((w * 13.0 * t).sin() + (w * 19.0 * t + 1.7).sin());
        let y = 0.5 * ((w * 15.0 * t + 0.6).sin() + (w * 23.0 * t + 0.3).sin());
        vec2(x, y) * a
    }
}

/// Feeds the field's shake with what an action that has just landed does: the blow's damage on
/// its target and on the Splash neighbours (`first`: the blow's effect has ended), the
/// counterblow on the actor (`last`: the echo's effect has ended). Nothing with the setting off.
fn feel(shake: &mut Shake, battle: &Battle, actor: usize, hit: &Hit, first: bool, last: bool, len: f32) {
    if !hit_shake_on() {
        return;
    }
    if first && deals_damage(hit.kind) {
        let target = &battle.fighters[hit.target];
        shake.hit(hit_strength(hit.amount, target.max_hp(), hit.killed), len);
        for &(id, amount) in &hit.splash {
            let f = &battle.fighters[id];
            shake.hit(hit_strength(amount, f.max_hp(), !f.alive()), len);
        }
    }
    if let Some(c) = hit.counter.filter(|_| last) {
        shake.hit(hit_strength(c, battle.fighters[actor].max_hp(), hit.actor_died), len);
    }
}

/// A slide's length over `px` of the original's pixels (0x4afbd8): 1.8 ms a pixel, at most
/// `(100 − speed) × 5` ms with the Community patch (the vanilla cap is unknown).
fn slide_secs(px: f32, speed: Option<f32>) -> f32 {
    let ms = (1.8 * px).round();
    speed.map_or(ms, |s| ms.min((100.0 - s) * 5.0)) / 1000.0
}

/// A battle effect's length (0x4afe7c): 350 ms, `(100 − speed) × 3` ms with the Community patch.
fn effect_secs(speed: Option<f32>) -> f32 {
    speed.map_or(350.0, |s| (100.0 - s) * 3.0) / 1000.0
}

/// A card slide's length over `px` of the original's pixels (0x4b0284): 0.7 ms a pixel
/// (0x4b059c), at most 200 ms.
fn move_secs(px: f32) -> f32 {
    (0.7 * px).round().min(200.0) / 1000.0
}

/// Fighter `id` as its card shows it: as it was before the action while the action's effect
/// on it has not ended ([`Fx::shown`]), else as it is in `now`.
fn shown_cell<'a>(fx: Option<&'a Fx>, now: &'a [Fighter], id: usize) -> &'a Fighter {
    fx.and_then(|fx| fx.shown(id)).unwrap_or(&now[id])
}

/// The distance between the centres of `a`'s and `b`'s cards as they are shown, before the
/// action (`fighters`: the fighters before it), in the original's pixels (its card is 92 wide).
fn card_distance(l: &Layout, fighters: &[Fighter], a: usize, b: usize) -> f32 {
    let centre = |id: usize| {
        let f = &fighters[id];
        l.portrait(l.cell_pos(f.team, f.slot)).center()
    };
    centre(a).distance(centre(b)) * 92.0 / l.card.x
}

/// The sprite sliding for an action (0x4afbd8): crossed swords for melee, arrows up for the
/// player's shot and down for the enemy's, a skull for hostile magic, stars for a friendly
/// spell (`army-1..5`, cut out by `army-alpha`).
fn slide_sprite(kind: ActionKind, team: Team) -> &'static str {
    match kind {
        ActionKind::Melee | ActionKind::LongStrike => "army-1",
        ActionKind::Shot if team == Team::Player => "army-2",
        ActionKind::Shot => "army-3",
        ActionKind::Strike | ActionKind::Curse => "army-5",
        ActionKind::Heal | ActionKind::Bless => "army-4",
    }
}

pub struct BattleView {
    battle: Battle,
    fx: Option<Fx>,
    /// XP shares, computed once the battle is over.
    xp: Option<Vec<XpAward>>,
    /// The result box has shown and its music started (once).
    result_cued: bool,
    /// A won battle's hold (0x4b09e8): seconds since it began. The screen stays up with the
    /// experience on the cards, then closes; the report follows.
    hold: Option<f32>,
    /// The last line of the log shown in the strip, and for how long more.
    news: Option<(String, f32)>,
    /// The battle was just played out by a quick battle: the result box waits a frame, so
    /// the key that started it does not also close it.
    quick_played: bool,
    /// Esc opened "Варианты выхода из битвы" (and its restart question is open).
    exiting: bool,
    /// Razdor's package feature: the battle stands still while the dialogs of a `battle_round` moment are
    /// open (`story_step`); `story_called_off` when one of them called the battle off (the game has put it back).
    story_held: bool,
    story_called_off: bool,
    /// The package's stop round as the frame last read it (`quick_battle` plays step by step to it).
    story_stop: Option<u32>,
    /// The quick battle stopped at a package moment: it goes on once the dialogs are read (`story_resume`).
    quick_story: bool,
    story_resume: bool,
    /// The screen an answer asked for while the battle stands for its dialogs: it goes once they are read.
    story_next: Option<Box<Screen>>,
    /// The window's red close button was clicked: the ways out open at the next frame, as
    /// with Esc (interface.md §12).
    close_clicked: bool,
    exit_asking: bool,
    /// What that window chose, for the app to carry out.
    pub exit: Option<super::saves::ExitChoice>,
    /// The game as the battle began, its foe pending: «Рестарт» plays this battle again from
    /// it (Razdor's, on the user's word; the original's button restarts the scenario).
    pub restart_state: Option<(razdor::rules::save::SaveMeta, Vec<u8>)>,
    /// The battle as it began (the log's length, who acts, his actions left, the turn):
    /// until one changes nobody has acted, and the quick battle of Razdor's old deploy
    /// screen (Q / Enter) is offered.
    begun: (usize, Option<usize>, i32, u32),
    /// Who plays each side, by [`Team::index`]: in a campaign the player his own and the AI
    /// the enemy; a custom battle's setup chooses.
    control: [Control; 2],
    /// The watched quick battle (W): the AI plays the player's side too, on screen, at
    /// `speed` times the pace, until W gives the control back.
    watch: bool,
    speed: u8,
    /// A custom battle: no campaign behind it, no experience, its own result box.
    custom: bool,
    /// The cards' curse and blessing signs by fighter: set as a magic or a blessing effect
    /// ends on the card, kept to the end of the battle (unit +0xc5 / +0xc9, 4b00c1).
    signs: Vec<Signs>,
    /// Razdor's «Максимум» (the owner's request) for each side the computer plays, by
    /// [`Team::index`]: the enemy's, and while the player watches (W) his own too. Its
    /// searches run on a worker thread ahead of the need, so the frame never waits
    /// (`MaxThinker`).
    max: [Option<MaxThinker>; 2],
    /// The quick battle (Q) with «Максимум» played out on a worker: the battle at its end
    /// and the patch's globals then. The window waits for it with the clock pointer.
    quick: Option<std::sync::mpsc::Receiver<(Battle, PatchGlobals)>>,
    /// The battle's moment the last look ahead was for.
    pondered: Option<(usize, Option<usize>, i32, u32)>,
    /// The field's shake from the hits that landed (`Shake`, «Тряска от ударов»).
    shake: Shake,
    /// The map behind the battle, drawn once (`world_view::battle_backdrop`); dropped with the battle.
    backdrop: super::render_cache::Cached,
    /// A replayed battle (`ui::watch`): the player's turns are the recorded actions, taken in
    /// order from this queue, and the battle's own strip (pause, speed, skip) is the watching
    /// screen's, so `paused` stops the battle's time there.
    feed: Option<VecDeque<BattleAct>>,
    pub paused: bool,
    /// A trailer shot's pace (`battle_speed`), times the game's animations; `None` outside a run.
    trailer_pace: Option<f32>,
    /// The leave window offers «Отступить» (`with_retreat`, when the game allows the retreat; backlog 1607).
    retreat: bool,
    /// The battle's code as it began (`battle_code`, made when the view is built): the leave window's «Код боя» copies it.
    start_code: String,
    /// The battle code's copy message (`copy_battle_code`): its text and when it was copied.
    code_note: Option<(String, f64)>,
}

/// A card's curse and blessing signs.
#[derive(Clone, Copy, Default)]
struct Signs {
    curse: bool,
    bless: bool,
}

impl BattleView {
    /// The battle under way, for the cheat console (`win`, `lose`, `god`).
    pub fn battle_mut(&mut self) -> &mut Battle {
        &mut self.battle
    }

    /// The interface language changed while the battle is on the screen: its names are the
    /// install's in the data language `data` (as `Content::retitled`), the rest kept.
    pub fn retitle(&mut self, dt: &razdor::dt::install::DtInstall, data: Option<&str>) {
        let names = std::sync::Arc::new(self.battle.content().retitled(dt, data));
        self.battle.retitle(names);
    }
}

/// The experience card's promotion sign (4b0684): the unit's level after the award is past
/// its first (Razdor's level 2, the original's L > 0) and its type has a next one (492dd4).
/// Whether the battle screen shows the end: the battle is decided and no animation (a slide,
/// an effect, its echo, a pass's pause, a card's slide) still plays. The original handles the
/// end only in Battle_Step (0x4c57bc → 0x4c50ec), called as the last queued animation ends
/// (0x4b0135, 0x4afbcc, 0x4b0591).
fn end_shows(outcome: Outcome, animating: bool) -> bool {
    outcome != Outcome::Ongoing && !animating
}

fn promotable_after(level: i32, has_next: bool) -> bool {
    level >= 2 && has_next
}

/// The card's «+» after the award: promotable, unless the player switched the sign off
/// («Не напоминать», `Unit::sign_off`).
fn sign_after(level: i32, has_next: bool, sign_off: bool) -> bool {
    promotable_after(level, has_next) && !sign_off
}

fn all_cells(battle: &Battle) -> Vec<(Team, Slot)> {
    [Team::Enemy, Team::Player].into_iter().flat_map(|t| battle.formation.slots().map(move |s| (t, s))).collect()
}


/// "Click to curse X" and the effect below it, as the original's hover box.
fn preview_lines(p: Preview, kind: ActionKind, name: &str, hp: i32) -> (String, String) {
    let head = match kind {
        ActionKind::Melee | ActionKind::LongStrike | ActionKind::Shot | ActionKind::Strike => {
            razdor::trf!("Click to attack \"{name}\"", name)
        }
        ActionKind::Curse => razdor::trf!("Click to curse \"{name}\"", name),
        ActionKind::Heal => razdor::trf!("Click to heal \"{name}\"", name),
        ActionKind::Bless => razdor::trf!("Click to bless \"{name}\"", name),
    };
    let effect = match p {
        Preview::Damage(d) if d >= hp => razdor::trf!("Damage -{d} hits (kills)", d),
        Preview::Damage(d) if kind == ActionKind::LongStrike => razdor::trf!("Long strike: damage -{d} hits", d),
        Preview::Damage(d) => razdor::trf!("Damage -{d} hits", d),
        Preview::Heal(h) => razdor::trf!("Heals +{h} hits", h),
        Preview::Buff(b) => {
            let parts: Vec<String> =
                [(tr("Attack"), b.attack), (tr("Defence"), b.defence), (tr("Initiative"), b.initiative), (tr("Actions"), b.actions)]
                    .iter()
                    .filter(|(_, v)| *v != 0)
                    .map(|(n, v)| format!("{n}: {v:+}"))
                    .collect();
            if parts.is_empty() {
                tr("No effect").to_string()
            } else {
                parts.join("  ")
            }
        }
    };
    (head, effect)
}

/// The sound of `actor`'s action `kind` (`razdor::av::BattleSound`): shooters whose unit type
/// has a base ranged attack of at least `ShotWeaponRange` fire cannon (0x4c453c).
fn action_cue(battle: &Battle, actor: usize, kind: ActionKind) -> Cue {
    use razdor::av::BattleSound;
    match BattleSound::of(battle, actor, kind) {
        BattleSound::Fight => Cue::Fight,
        BattleSound::Cannon => Cue::Cannon,
        BattleSound::Shoot => Cue::Shoot,
        BattleSound::Cure => Cue::Cure,
        BattleSound::Bless => Cue::Bless,
        BattleSound::Sorcery => Cue::Sorcery,
    }
}

/// The original's effect number for `actor`'s action `kind` (`[BattleEffects] EffectN`,
/// 0x4c4477): 0 a shot, 1 melee or a cannon's shot (as its sound, `Battle-Strike`), 2 hostile
/// magic, 3 a blessing, 4 a cure.
fn effect_number(battle: &Battle, actor: usize, kind: ActionKind) -> usize {
    match kind {
        ActionKind::Shot if action_cue(battle, actor, kind) == Cue::Cannon => 1,
        ActionKind::Shot => 0,
        ActionKind::Melee | ActionKind::LongStrike => 1,
        ActionKind::Strike | ActionKind::Curse => 2,
        ActionKind::Bless => 3,
        ActionKind::Heal => 4,
    }
}

/// The numbers of the battle effects this battle's fighters can cause, sorted and without
/// duplicates: every action kind of every fighter present ([`effect_number`]). Only these are warmed.
fn battle_effect_numbers(battle: &Battle) -> Vec<usize> {
    const KINDS: [ActionKind; 7] = [ActionKind::Melee, ActionKind::LongStrike, ActionKind::Shot, ActionKind::Strike, ActionKind::Curse, ActionKind::Heal, ActionKind::Bless];
    let mut out: Vec<usize> = Vec::new();
    for actor in 0..battle.fighters.len() {
        for kind in KINDS {
            let n = effect_number(battle, actor, kind);
            if !out.contains(&n) {
                out.push(n);
            }
        }
    }
    out.sort_unstable();
    out
}

/// Draws battle effect `n` over the card `sq` at `t` (0..1 of its 350 ms): its 25 frames
/// (`elapsed × 24 / 350`) of 220 × 110 drawn at double height, 220 × 220 original pixels,
/// centred on the card and moved down by the effect's own `y` (0x4afe7c); blended as the
/// original's 5-bit alpha masks. False without the picture.
pub(super) fn draw_effect(content: &razdor::rules::content::Content, n: usize, sq: Rect, t: f32) -> bool {
    let Some(e) = content.options.battle_effects.get(n) else { return false };
    let Some(frames) = chrome::battle_effect(e) else { return false };
    let i = ((t.clamp(0.0, 1.0) * 24.0) as usize).min(frames.len() - 1);
    // The original's card is 92 px wide.
    let px = sq.w / 92.0;
    let size = 220.0 * px;
    let (cx, cy) = (sq.x + sq.w / 2.0, sq.y + sq.h / 2.0 + e.y as f32 * px);
    chrome::premultiplied(|| {
        super::sharp::draw(&frames[i], cx - size / 2.0, cy - size / 2.0, WHITE, DrawTextureParams { dest_size: Some(vec2(size, size)), ..Default::default() });
    });
    razdor::frame_probe::mark_effect();
    true
}

/// "Battle: the army of hero Stings against Castle Morgen!"
fn battle_title(game: &Game) -> String {
    let enemy = match game.foe {
        Some(Foe::Army(i)) => game.world.armies.get(i).map(|a| if a.shown_name().trim().is_empty() { a.leader_name.clone() } else { a.shown_name().to_string() }),
        Some(Foe::Garrison(l)) => game.world.locations.get(l).map(|l| l.name.clone()),
        None => None,
    }
    .filter(|n| !n.trim().is_empty())
    .unwrap_or_else(|| tr("the enemy").to_string());
    // The install's own words in Russian: "Сражаются: армия героя #HERONAME и #ARMYNAME!".
    let own = (razdor::i18n::lang() == razdor::i18n::Lang::Ru).then(|| chrome::ui_text("Battle", "Title")).flatten();
    match own {
        Some(t) => t.replace("#HERONAME", &game.hero_name()).replace("#ARMYNAME", enemy.trim()),
        None => razdor::trf!("Battle: the army of hero {hero} against {enemy}!", hero = game.hero_name(), enemy = enemy.trim()),
    }
}

impl BattleView {

    /// The battle starts as the window opens: there is no deployment step, the formation is
    /// the one set in the army window beforehand (interface.md §12, 0x4daa80).
    pub fn new(mut battle: Battle) -> Self {
        battle.begin();
        Self::unbegun(battle)
    }

    /// The leave window offers «Отступить» (backlog 1607): `retreat` is `Game::can_retreat` read before the start.
    pub fn with_retreat(mut self, retreat: bool) -> Self {
        self.retreat = retreat;
        self
    }

    /// The view of a battle as it stands (begun or not): the screen's state at its start.
    fn unbegun(battle: Battle) -> Self {
        // The battle's effects are decoded in the background, so that their first use does not stall.
        let effects: Vec<_> = battle_effect_numbers(&battle).into_iter().filter_map(|n| battle.content().options.battle_effects.get(n).cloned()).collect();
        chrome::warm_battle_effects(&effects);
        let begun = Self::moment(&battle);
        let start_code = battle_code(&battle);
        BattleView {
            battle,
            fx: None,
            xp: None,
            result_cued: false,
            news: None,
            quick_played: false,
            exiting: false,
            story_held: false,
            story_called_off: false,
            story_stop: None,
            quick_story: false,
            story_resume: false,
            story_next: None,
            close_clicked: false,
            exit_asking: false,
            exit: None,
            restart_state: None,
            hold: None,
            signs: Vec::new(),
            begun,
            control: [Control::Player, Control::Ai],
            watch: false,
            speed: SPEED.with(|s| s.get()),
            custom: false,
            max: [None, None],
            quick: None,
            pondered: None,
            shake: Shake::default(),
            backdrop: Default::default(),
            feed: None,
            paused: false,
            trailer_pace: None,
            retreat: false,
            start_code,
            code_note: None,
        }
    }

    /// A battle the replay plays (`ui::watch`): both sides are the computer's (the enemy by its
    /// recorded «Максимум» moves, the player's by `actions` in order), at the speed the screen
    /// sets. The battle has begun (`Battle::begin` is idempotent).
    pub fn replay(battle: Battle, actions: Vec<BattleAct>) -> Self {
        // Not begun here: the recorded deployment and its `Begin` play first (`replay_deploy`).
        BattleView { watch: true, feed: Some(actions.into()), ..BattleView::unbegun(battle) }
    }

    /// The replayed battle's pace: the screen's speed (1, 2, 4, 8 or 16 times the normal).
    pub fn set_pace(&mut self, times: u8) {
        self.speed = times;
    }

    /// The battle and the recorded actions the view did not play (the skip or the end), for the
    /// playback to finish from there.
    pub fn take_replay(self) -> (Battle, Vec<BattleAct>) {
        (self.battle, self.feed.map(Vec::from).unwrap_or_default())
    }

    /// The replayed battle's frame: the window as the battle draws it, its turns played on. True
    /// once the battle has ended and its last animation has played.
    pub fn frame_replay(&mut self, game: &mut Game, assets: &Assets) -> bool {
        let _window = window_layout::game_scale(stacked_video(self.battle.formation, self.custom));
        let l = Layout::new(&self.battle, self.custom);
        let (over, _) = self.advance(&l);
        game.battle_write_back(&self.battle);
        razdor::frame_probe::set_kind(razdor::frame_probe::Kind::Battle { tilt: world_view::tilt_view() });
        super::display::with_window_scale(None, || world_view::battle_backdrop(game, assets, &mut self.backdrop));
        super::sharp::session(|| {
            self.draw(&l, &battle_title(game), game.clock.total_minutes() as u64, assets);
        });
        super::cursor::set(self.pointer());
        over
    }

    /// Whether the replayed battle waits for a recorded action it does not have (the recording
    /// and the rules disagree): the player's turn with nothing left to play.
    pub fn replay_stuck(&self) -> bool {
        self.feed.as_ref().is_some_and(VecDeque::is_empty) && self.battle.outcome() == Outcome::Ongoing && self.battle.active().is_some_and(|a| self.battle.commander(a) == Some(Team::Player)) && self.fx.is_none()
    }

    /// A custom battle (`rules::custom`), each side played as `control` says.
    pub fn custom(battle: Battle, control: [Control; 2]) -> Self {
        BattleView { control, custom: true, ..BattleView::new(battle) }
    }

    /// The player plays `team`'s units now (not while he watches).
    fn human(&self, team: Team) -> bool {
        !self.watch && self.control[team.index()] == Control::Player
    }

    /// Who plays the unit `id` now: the side its mark gives it (beta 1.2.1's Control,
    /// 0x47a6813), else its own. An Amok unit belongs to no side, so the computer plays it.
    fn human_plays(&self, id: usize) -> bool {
        self.battle.commander(id).is_some_and(|team| self.human(team))
    }

    /// Nobody human plays: the watched quick battle, or a custom battle of AI against AI.
    fn watching(&self) -> bool {
        !Team::BOTH.into_iter().any(|t| self.human(t))
    }

    /// W: starts watching the AI play both sides, or stops and gives the player his side
    /// back (in a custom battle of AI against AI, the side below).
    fn toggle_watch(&mut self) {
        // A replayed battle still waiting for its recorded first action begins with it (`start_play`).
        self.battle.start_play();
        if self.watching() {
            self.watch = false;
            // A quick battle that stopped for a package moment does not go on by itself once the player has the watch.
            self.quick_story = false;
            if !self.control.contains(&Control::Player) {
                self.control[Team::Player.index()] = Control::Player;
            }
        } else {
            self.watch = true;
        }
    }

    /// The watched battle at `speed` times the pace, 4× by default (the `custom-battle:watch[:<speed>]`
    /// snapshot scene; 1 for the pace of a shake's frames).
    pub fn watch_for_snapshot(&mut self, speed: u8) {
        self.watch = true;
        self.speed = speed;
    }

    /// S: the next pace, 1× → 2× → 4× → 1×.
    fn next_speed(&mut self) {
        let i = SPEEDS.iter().position(|&s| s == self.speed).unwrap_or(0);
        self.speed = SPEEDS[(i + 1) % SPEEDS.len()];
        SPEED.with(|s| s.set(self.speed));
    }

    /// How much faster than normal the AI's moves and their animations run.
    fn pace(&self) -> f32 {
        if self.watching() { self.trailer_pace.unwrap_or(self.speed as f32) } else { 1.0 }
    }

    /// A trailer shot's battle: the AI plays both sides on screen at `pace` times the game's
    /// animations (`battle_speed`), until the battle ends. Dev-only: only `ui::trailer` calls it.
    pub(crate) fn set_trailer_pace(&mut self, pace: f32) {
        self.watch = true;
        self.trailer_pace = Some(pace);
    }

    /// The battle's state as a trailer's log line: the round, the living units and their hit
    /// points on each side, and the outcome. The same at the same time in every render.
    pub(crate) fn state_line(&self) -> String {
        let side = |team: Team| {
            let living: Vec<&Fighter> = self.battle.fighters.iter().filter(|f| f.team == team && f.hp > 0).collect();
            format!("{:?} {} alive, {} hp", team, living.len(), living.iter().map(|f| f.hp).sum::<i32>())
        };
        format!("round {}, {}, {}, {:?}", self.battle.round, side(Team::Player), side(Team::Enemy), self.battle.outcome())
    }

    /// Nobody has acted yet: the battle's first moment, where Razdor's deploy screen stood
    /// before the parity pass. Its quick battle is offered there (Q or Enter, the button
    /// "Quick battle"); afterwards Q and "Finish automatically" play out the rest.
    /// A trailer shot's `battles show`: the battle is played to its end by the battle AI on both
    /// sides (`Battle::auto_play_to_end`, the quick battle's end), and its result is shown.
    pub(crate) fn play_to_end_for_trailer(&mut self) {
        self.fx = None;
        self.battle.auto_play_to_end();
        self.quick_played = true;
    }

    fn untouched(&self) -> bool {
        Self::moment(&self.battle) == self.begun && self.fx.is_none() && self.battle.outcome() == Outcome::Ongoing
    }

    /// The screen shows the battle's end (the strip's "The battle is over", the window without
    /// its close button, the hold and the result): only once the last action's animation has
    /// played out. The rules apply an action at once (0x48a5c4), so the battle is over while
    /// its killing blow still plays; the original handles the end in Battle_Step (0x4c57bc →
    /// 0x4c50ec), which runs only as the queued animations finish: the action effect's end
    /// (0x4b0135, after writing the sides back and popping the queue), a pass's pause (0x4afbcc)
    /// or a card's slide (0x4b0591).
    fn end_shown(&self) -> bool {
        end_shows(self.battle.outcome(), self.fx.is_some())
    }

    fn moment(b: &Battle) -> (usize, Option<usize>, i32, u32) {
        (b.log.len(), b.active(), b.actions_left(), b.round)
    }

    /// The battle is won and its result is up: the triumph has started.
    pub fn won(&self) -> bool {
        self.result_cued && self.battle.outcome() == Outcome::Victory
    }

    fn cell_under_mouse(&self, l: &Layout) -> Option<(Team, Slot)> {
        all_cells(&self.battle).into_iter().find(|&(t, s)| {
            let p = l.cell_pos(t, s);
            mouse_in(p.x, p.y, l.card.x, l.card.y)
        })
    }

    fn fighter_under_mouse(&self, l: &Layout) -> Option<usize> {
        let (team, slot) = self.cell_under_mouse(l)?;
        self.battle.at(team, slot)
    }

    /// Quick battle (Razdor extra): the rest of the battle is played at once by the battle AI
    /// on both sides, the hero's units by the hero's rules (`Battle::hero_auto_play_to_end`);
    /// the result box follows. While watching it skips to the end, with the result the
    /// watching would have reached. With «Максимум» chosen, Max plays both sides
    /// (`Battle::max_play_to_end`, the owner's and the players' reports, 2026-10-18): the
    /// enemy as it plays against the player's own moves, the player's units by the same
    /// search; that takes a while, so it runs on a worker and the window waits for it.
    fn quick_battle(&mut self) {
        super::analytics::battle_autobattle();
        self.fx = None;
        self.news = None;
        self.rest_max();
        // Razdor's package feature: with a package moment pending, the battle plays step by step to its
        // round (the watched battle's way) and the quick battle goes on once the moment's dialogs are read.
        if self.story_stop.is_some() {
            self.quick_story = true;
            self.watch = true;
            return;
        }
        if self.battle.max_ai() {
            let (mut b, globals) = (self.battle.clone(), patch_globals());
            let (tx, rx) = std::sync::mpsc::channel();
            let spawned = std::thread::Builder::new().name("max-quick".into()).spawn(move || {
                set_patch_globals(globals);
                b.max_play_to_end(MAX_QUICK_BUDGET);
                let _ = tx.send((b, patch_globals()));
            });
            if spawned.is_ok() {
                self.quick = Some(rx);
                return;
            }
        }
        self.battle.hero_auto_play_to_end();
        self.quick_played = true;
    }

    /// The quick battle on the worker has ended: its battle replaces the one on screen. True
    /// while it still runs. A worker that failed leaves the quick battle to the original's AI.
    fn quick_waits(&mut self) -> bool {
        let Some(rx) = &self.quick else { return false };
        match rx.try_recv() {
            Err(std::sync::mpsc::TryRecvError::Empty) => return true,
            Ok((b, globals)) => {
                self.battle = b;
                set_patch_globals(globals);
            }
            Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                self.battle.hero_auto_play_to_end();
            }
        }
        self.quick = None;
        self.quick_played = true;
        self.note_log();
        false
    }

    /// One move of the AI for the active unit, whichever side it is on: «Максимум»'s when it
    /// is chosen, else the quick battle's step ([`Battle::hero_auto_step`]), so a watched
    /// battle plays exactly as the instant one.
    fn ai_move(&mut self) -> Option<Step> {
        // A replayed battle's computer turn that the record plays itself (`plays_turn`) is the
        // recorded act, not the AI's: the same rule as the playback's `run_enemy`. A recorded
        // «Максимум» move of this turn comes first.
        let step = if self.feed_plays_turn() {
            match self.feed.as_mut().and_then(VecDeque::pop_front) {
                Some(BattleAct::HeroAutoStep) => self.battle.hero_auto_step(),
                Some(act) => {
                    apply_battle(&mut self.battle, &act);
                    None
                }
                None => None,
            }
        } else if self.max_plays() {
            self.max_move()?
        } else {
            self.battle.hero_auto_step()
        };
        self.note_log();
        step
    }

    /// Whether the replayed battle's next recorded act plays the computer's turn (`plays_turn`), and no
    /// «Максимум» move is recorded for it.
    fn feed_plays_turn(&self) -> bool {
        self.feed.as_ref().and_then(VecDeque::front).is_some_and(plays_turn) && !(self.battle.max_ai() && recorded_max_move(&self.battle))
    }

    /// Razdor's «Максимум» plays the unit to act: chosen, and the computer plays its side
    /// (the enemy's; while watching, the player's too: before the 2026-10-18 reports W and Q
    /// left both sides to the original's AI, so the enemy turned easier as soon as the
    /// player handed his side over).
    fn max_plays(&self) -> bool {
        let b = &self.battle;
        b.max_ai() && b.active().is_some_and(|a| !self.human_plays(a))
    }

    /// The side whose next decision «Максимум» thinks about now: the acting unit's when the
    /// computer plays it, else (the player acts) the computer's side, after his expected reply.
    fn max_side(&self) -> Option<Team> {
        let b = &self.battle;
        if !b.max_ai() || b.outcome() != Outcome::Ongoing {
            return None;
        }
        // A thinker serves the units that stand on its side (`MaxThinker::poll`), whoever a mark
        // of beta 1.2.1 makes their player (0x47a6813): the same side `max_move` asks.
        let active = b.active()?;
        let acting = b.fighters[active].team;
        if !self.human_plays(active) {
            return Some(acting);
        }
        [acting, acting.other()].into_iter().find(|&t| !self.human(t))
    }

    /// Stops every search under way.
    fn rest_max(&mut self) {
        for m in self.max.iter_mut().flatten() {
            m.rest();
        }
    }

    /// «Максимум» looks ahead once per moment of the battle: its next decision starts on the
    /// worker as soon as the action before it is applied (during that action's animation),
    /// or, while the player is to act, the one after his expected reply. The other side's
    /// thinker rests meanwhile (one search at a time).
    fn max_think_ahead(&mut self) {
        // A replayed battle's «Максимум» moves are the recorded ones: no search runs.
        if self.feed.is_some() {
            return;
        }
        let Some(side) = self.max_side().filter(|_| self.quick.is_none()) else {
            self.rest_max();
            return;
        };
        let now = Self::moment(&self.battle);
        if self.pondered == Some(now) {
            return;
        }
        self.pondered = Some(now);
        if let Some(m) = &mut self.max[side.other().index()] {
            m.rest();
        }
        self.max[side.index()].get_or_insert_with(|| MaxThinker::new(side)).think_ahead(&self.battle);
    }

    /// «Максимум»'s move: `None` while its search for this position runs (the clock pointer
    /// shows meanwhile, the animations run on); then the move is played. A search for another
    /// position is dropped; a worker that failed leaves the move to the original's AI.
    fn max_move(&mut self) -> Option<Option<Step>> {
        let side = self.battle.fighters[self.battle.active()?].team;
        let t = self.max[side.index()].get_or_insert_with(|| MaxThinker::new(side));
        Some(match t.poll(&self.battle) {
            MaxPoll::Thinking => return None,
            MaxPoll::Ready(r) => self.battle.apply_max(r),
            MaxPoll::Failed => self.battle.hero_auto_step(),
        })
    }

    /// Remembers the newest log line for the strip.
    fn note_log(&mut self) {
        if let Some(line) = self.battle.log.last() {
            if !line.starts_with("--") && self.news.as_ref().is_none_or(|(n, _)| n != line) {
                self.news = Some((line.clone(), 2.5));
            }
        }
    }

    /// The fight's own part of a frame, the same in a campaign and in a custom battle: the
    /// animations run, the keys and the AI act. Returns whether the battle is over (its last
    /// animation played) and whether the ways out opened this frame.
    fn advance(&mut self, l: &Layout) -> (bool, bool) {
        if self.paused {
            return (self.end_shown(), false);
        }
        let dt = crate::ui::clock::frame_dt() * self.pace();
        if let Some(fx) = &mut self.fx {
            let before = fx.t;
            fx.t += dt;
            // An effect that ends marks its card: the magic effect (a strike or a curse) with
            // the curse sign, the blessing's with the blessing sign (4afe7c, effects 2 and 3).
            if let FxKind::Act { hit, echo, .. } = &fx.kind {
                let ended = |end: f32| before < end && fx.t >= end;
                let (first, _) = fx.marks();
                let last = fx.duration();
                // The blow shakes the field as it lands on its card (`feel`).
                feel(&mut self.shake, &self.battle, fx.actor, hit, ended(first), ended(last), shake_secs(anim_speed()));
                let mut marks = Vec::new();
                if ended(first) {
                    marks.push((hit.target, hit.kind));
                }
                match echo {
                    Some(Echo::Counter) if ended(last) => marks.push((fx.actor, hit.kind)),
                    Some(Echo::Curse) if ended(last) => marks.push((fx.actor, ActionKind::Strike)),
                    _ => {}
                }
                for (id, kind) in marks {
                    if self.signs.len() < self.battle.fighters.len() {
                        self.signs.resize(self.battle.fighters.len(), Signs::default());
                    }
                    match kind {
                        ActionKind::Strike | ActionKind::Curse => self.signs[id].curse = true,
                        ActionKind::Bless => self.signs[id].bless = true,
                        _ => {}
                    }
                }
            }
            // The action's sound as its effect begins (0x4afe7c), the echo's as its effect
            // begins: the action's own, or the sorcery.
            let echoing = fx.t >= fx.marks().1 && fx.echoing();
            if let FxKind::Act { hit, slide, cued, .. } = &mut fx.kind {
                if fx.t >= *slide && !*cued {
                    *cued = true;
                    cue(action_cue(&self.battle, fx.actor, hit.kind));
                }
            }
            if let FxKind::Act { hit, echo: Some(e), echo_cued, .. } = &mut fx.kind {
                if echoing && !*echo_cued {
                    *echo_cued = true;
                    cue(match e {
                        Echo::Counter => action_cue(&self.battle, fx.actor, hit.kind),
                        Echo::Curse => Cue::Sorcery,
                    });
                }
            }
            if fx.t >= fx.duration() {
                self.fx = None;
            }
        }
        self.shake.step(dt);
        if let Some((_, t)) = &mut self.news {
            *t -= dt;
            if *t <= 0.0 {
                self.news = None;
            }
        }

        self.quick_played = false;
        if std::mem::take(&mut self.story_resume) {
            self.quick_battle();
        }
        if self.quick_waits() {
            // The quick battle with «Максимум» plays out on its worker: the battle stands
            // still meanwhile, with the clock pointer and no input.
            return (false, false);
        }
        // Razdor's package feature: once the stop round is reached, or the battle is over before it, the
        // frame that ended an animation starts no action, reads no input and settles nothing; the moment
        // is raised first (`story_step`, next frame).
        if self.story_stop_reached() {
            return (false, false);
        }
        let ongoing = self.battle.outcome() == Outcome::Ongoing;
        // A replayed battle recorded with its deployment plays the deployment's moves first (`replay_deploy`).
        if self.feed.is_some() && self.battle.is_deploying() {
            self.replay_deploy();
        }
        // Esc opens the ways out, also while a strike or spell plays. The window opens on the
        // next frame, so the Esc that opened it does not also close it.
        let mut just_opened = false;
        if !self.exiting && ongoing && (key(KeyCode::Escape) || std::mem::take(&mut self.close_clicked)) {
            self.exiting = true;
            just_opened = true;
        }
        if self.exiting {
            // The battle stands still under the window.
            set_input_blocked(true);
        } else if ongoing && (key(KeyCode::Q) || (self.untouched() && (key(KeyCode::Enter) || key(KeyCode::KpEnter)))) {
            self.quick_battle();
        } else if ongoing && key(KeyCode::W) {
            self.toggle_watch();
        } else if ongoing && self.watching() && key(KeyCode::S) {
            self.next_speed();
        } else if self.fx.is_none() {
            if let Some(active) = self.battle.active() {
                if self.feed.is_some() && self.battle.commander(active) == Some(Team::Player) {
                    self.fx = self.replay_act(l, active);
                } else if self.human_plays(active) {
                    self.player_input(l, active);
                } else {
                    // The computer's unit acts as soon as the last animation ends: Battle_Step
                    // (0x4c57bc), called as each animation finishes, queues its action at once,
                    // a pass with the same 100 ms pause as the player's (0x4afb54).
                    let before = self.battle.fighters.clone();
                    self.fx = match self.ai_move() {
                        Some(Step::Act { actor, hit }) => {
                            let px = card_distance(l, &before, actor, hit.target);
                            Some(Fx::act(&self.battle, actor, hit, px, before))
                        }
                        Some(Step::Move { actor, from, to }) => {
                            cue(Cue::CardMove);
                            let team = self.battle.fighters[actor].team;
                            Some(Fx::card_move(l, actor, team, from, to))
                        }
                        Some(Step::Wait { actor }) => Some(Fx::plain(actor, FxKind::Pass)),
                        None => None,
                    };
                }
            }
        }

        self.max_think_ahead();
        let over = self.end_shown();
        if over && self.xp.is_none() && !self.custom {
            // What the player's units gain: only a victory pays (experience.md §3).
            self.xp = Some(self.battle.player_xp());
        }
        (over, just_opened)
    }

    /// The buttons under the panel while the battle goes on (a Razdor extra the players
    /// asked for): the quick battle, played out at once from its first moment or the rest of
    /// it, and the watched one; while watching, its pace, the skip to the end and the way
    /// back to playing.
    fn controls(&mut self, l: &Layout, over: bool) {
        if over || self.battle.outcome() != Outcome::Ongoing || self.quick.is_some() || self.story_held {
            return;
        }
        let (q, gap) = (l.quick, 4.0 * l.k);
        if self.watching() {
            let w = (q.w - 2.0 * gap) / 3.0;
            let x = |i: f32| q.x + i * (w + gap);
            if button(x(0.0), q.y, w, q.h, &razdor::trf!("Speed {n}x (S)", n = self.speed), true) {
                self.next_speed();
            }
            if button(x(1.0), q.y, w, q.h, tr("Skip (Q)"), true) {
                self.quick_battle();
            }
            if button(x(2.0), q.y, w, q.h, tr("Take over (W)"), true) {
                self.toggle_watch();
            }
            return;
        }
        let label = if self.untouched() { tr("Quick battle (Q)") } else { tr("Finish automatically (Q)") };
        let w = (q.w - gap) * 0.62;
        if button(q.x, q.y, w, q.h, label, true) {
            self.quick_battle();
        }
        if button(q.x + w + gap, q.y, q.w - w - gap, q.h, tr("Watch (W)"), true) {
            self.toggle_watch();
        }
    }

    /// Puts the battle's code as it began on the clipboard (the leave window's «Код боя», backlog 1677), with
    /// the message the custom battle screen shows; the message stays in the window for `CODE_NOTE_SECONDS`.
    fn copy_battle_code(&mut self) {
        let code = self.start_code.clone();
        macroquad::miniquad::window::clipboard_set(&code);
        let msg = razdor::trf!("Battle code copied ({n} characters): paste it in a chat or in «Custom battle».", n = code.chars().count());
        self.code_note = Some((msg, crate::ui::clock::now()));
    }

    /// The snapshot's `RAZDOR_SCENE_BATTLE_CODE=1`: the «Код боя» press, so the window shows its message.
    pub fn press_battle_code(&mut self) {
        self.copy_battle_code();
    }

    /// The copy message while it shows (the leave window draws it in place of the warning).
    fn live_code_note(&self) -> Option<String> {
        let (msg, at) = self.code_note.as_ref()?;
        (crate::ui::clock::now() - at < CODE_NOTE_SECONDS).then(|| msg.clone())
    }

    /// «Отступить» is offered in the leave-battle window at any moment of the battle, when the game allows
    /// the retreat (`with_retreat`, backlog 1607).
    fn retreat_offered(&self) -> bool {
        // A battle a package moment called off is undone already: no retreat from it.
        self.retreat && !self.story_called_off
    }

    /// The replayed battle's deployment: its moves and its `Begin` play as the recording has them,
    /// before any turn. A battle recorded before the deployment step has no `Begin`: its first
    /// action began it, so the battle begins here.
    fn replay_deploy(&mut self) {
        while let Some(act) = self.feed.as_mut().and_then(|f| f.front().cloned()) {
            match act {
                BattleAct::MoveCard { .. } | BattleAct::Begin => {
                    if let Some(f) = self.feed.as_mut() {
                        f.pop_front();
                    }
                    apply_battle(&mut self.battle, &act);
                }
                _ => {
                    self.battle.begin();
                    break;
                }
            }
        }
    }

    /// The result box shows: the first time, a victory's triumph starts (it carries on over
    /// the map afterwards, a sting is not cut by the move to the map). True that first time.
    fn result_shown(&mut self) -> bool {
        if self.result_cued {
            return false;
        }
        self.result_cued = true;
        if self.battle.outcome() == Outcome::Victory {
            cue(Cue::Triumph);
        }
        true
    }

    pub fn frame(&mut self, game: &mut Game, assets: &Assets, message: &mut Option<String>, dialogs: &mut VecDeque<Dialog>) -> Option<Screen> {
        // A phone held upright stacks the window at its own scale (`window_layout::game_scale`).
        let _window = window_layout::game_scale(stacked_video(self.battle.formation, self.custom));
        let l = Layout::new(&self.battle, self.custom);
        // Input the app holds back (the cheat console) stays held for the exit window too.
        let outer = input_blocked();
        let (held, screen) = self.story_step(game, message, dialogs);
        if screen.is_some() {
            return screen;
        }
        let (over, just_opened) = if held { (false, false) } else { self.advance(&l) };
        // Every action is written back into the armies as it is taken (0x4c4f8c after the
        // player's, 0x4c57bc after each of the enemy's). A called-off battle is the game's again.
        if !self.story_called_off {
            game.battle_write_back(&self.battle);
        }
        // The frame probe's kind: a battle frame, in the view the map is drawn in.
        razdor::frame_probe::set_kind(razdor::frame_probe::Kind::Battle { tilt: world_view::tilt_view() });
        razdor::frame_probe::time(razdor::frame_probe::Stage::Backdrop, || super::display::with_window_scale(None, || world_view::battle_backdrop(game, assets, &mut self.backdrop)));
        gpu_wait(razdor::frame_probe::Stage::GpuBackdrop);
        // The leave-battle window stands alone over the map: the original hides the battle
        // window while it is open (86b of the UI audit; 4d3620 is its own window).
        // The window's sharp art (cards, effects, the text's face) shares one material switch:
        // its plain draws go between them (`sharp::session`).
        razdor::frame_probe::time(razdor::frame_probe::Stage::BattleWindow, || {
            if !self.exiting || just_opened {
                super::sharp::session(|| {
                    self.close_clicked |= self.draw(&l, &battle_title(game), game.clock.total_minutes() as u64, assets);
                    self.controls(&l, over);
                    if l.hint_after_buttons() {
                        self.hint(&l);
                    }
                });
            }
        });
        gpu_wait(razdor::frame_probe::Stage::GpuWindow);
        super::cursor::set(self.pointer());
        if over && !self.quick_played {
            self.result_shown();
            let outcome = self.battle.outcome();
            if outcome == Outcome::Victory {
                // The won battle's hold: 2.5 s with the experience on the cards and no input,
                // then the screen closes and the report follows (interface.md §9.9, §12);
                // the clock meanwhile (0x4b0a17).
                super::cursor::set(super::cursor::battle_pointer(false, false, true));
                let held = self.hold.get_or_insert(0.0);
                *held += crate::ui::clock::frame_dt();
                let done = *held * 1000.0 >= razdor::av::BATTLE_END_HOLD_MS as f32;
                return done.then(|| self.close_won(game, message, dialogs));
            }
            if outcome == Outcome::Defeat {
                return Some(self.close_lost(game, message, dialogs));
            }
            return self.result_overlay(&l, game, message, dialogs, outcome);
        }
        if self.exiting && !just_opened {
            set_input_blocked(outer);
            let retreat = self.retreat_offered();
            let note = self.live_code_note();
            match super::display::with_window_scale(None, || super::saves::battle_exit_dialog(&mut self.exit_asking, retreat, note.as_deref())) {
                // «Код боя»: the window stays open, with the copy's message in it.
                (Some(super::saves::ExitChoice::BattleCode), _) => self.copy_battle_code(),
                (Some(choice), _) => {
                    self.exiting = false;
                    match choice {
                        // «Отступить»: the battle is undone (`Game::retreat_battle`) and the map shows at once.
                        super::saves::ExitChoice::Retreat => {
                            if game.retreat_battle(&self.battle) {
                                return Some(Screen::WorldMap);
                            }
                        }
                        _ => self.exit = Some(choice),
                    }
                }
                (None, true) => self.exiting = false,
                (None, false) => {}
            }
        }
        None
    }

    /// Razdor's package feature: the package's `battle_round` moment is raised when the battle reaches
    /// its stop round (`Game::story_stop_round`) and no animation plays, or when it is already over
    /// before that round. Its dialogs queue; the battle stands still while they are open. A battle
    /// one of them called off leaves for the map once they are read, with no result window. Returns
    /// whether the battle stands still this frame, and a screen to show instead of the battle.
    fn story_step(&mut self, game: &mut Game, message: &mut Option<String>, dialogs: &mut VecDeque<Dialog>) -> (bool, Option<Screen>) {
        self.story_stop = game.story_stop_round();
        if self.story_held {
            if !dialogs.is_empty() {
                return (true, None);
            }
            self.story_held = false;
            if self.story_called_off {
                return (true, Some(self.story_next.take().map_or(Screen::WorldMap, |s| *s)));
            }
            if let Some(s) = self.story_next.take() {
                return (true, Some(*s));
            }
            self.story_resume = std::mem::take(&mut self.quick_story);
            return (false, None);
        }
        let Some(n) = self.story_stop else { return (false, None) };
        // The battle is not moved while its window is open, nor while an animation or a worker plays.
        if self.exiting || self.fx.is_some() || self.quick.is_some() {
            return (false, None);
        }
        if self.battle.outcome() == Outcome::Ongoing && self.battle.round < n {
            return (false, None);
        }
        let (events, off) = game.story_battle_round(n);
        self.story_held = true;
        self.story_called_off = off;
        let after = world_view::handle_events(game, events, message, dialogs);
        if let Some(s) = after {
            self.defer_screen(s);
        }
        (true, None)
    }

    /// Razdor's package feature: the stop round the game reads when the battle begins (`Game::story_stop_round`),
    /// as the view would read it at its first frame.
    pub fn with_story_stop(mut self, stop: Option<u32>) -> Self {
        self.story_stop = stop;
        self
    }

    /// The package's stop round is reached (`story_step` raises its moment): the round is there, or the
    /// battle is over before it.
    fn story_stop_reached(&self) -> bool {
        self.story_stop.is_some_and(|n| self.battle.round >= n || self.battle.outcome() != Outcome::Ongoing)
    }

    /// Whether the battle stands for its package's dialogs (`story_step`): the app keeps it until they are read.
    pub fn story_holds(&self) -> bool {
        self.story_held
    }

    /// Keeps a screen an answer asked for until the battle's package dialogs are read. The first one
    /// waits, unless the later one is a story's end (the victory or the defeat summary).
    pub fn defer_screen(&mut self, screen: Screen) {
        let end = match &screen {
            Screen::Victory => true,
            Screen::Summary(v) => matches!(v.after, super::summary::After::Victory | super::summary::After::Defeat),
            _ => false,
        };
        if self.story_next.is_none() || end {
            self.story_next = Some(Box::new(screen));
        }
    }

    /// A frame of a custom battle, over the main menu's ruins: the round is counted in
    /// `session` when its result shows. Esc asks before leaving for the setup.
    pub fn frame_custom(&mut self, assets: &Assets, session: &mut Session) -> Option<CustomEnd> {
        let _window = window_layout::game_scale(stacked_video(self.battle.formation, self.custom));
        let l = Layout::new(&self.battle, self.custom);
        // Input the app holds back (the cheat console) stays held for the exit window too.
        let outer = input_blocked();
        let (over, just_opened) = self.advance(&l);
        razdor::frame_probe::set_kind(razdor::frame_probe::Kind::Battle { tilt: world_view::tilt_view() });
        razdor::frame_probe::time(razdor::frame_probe::Stage::Backdrop, || super::display::with_window_scale(None, super::main_menu::backdrop));
        gpu_wait(razdor::frame_probe::Stage::GpuBackdrop);
        razdor::frame_probe::time(razdor::frame_probe::Stage::BattleWindow, || {
            super::sharp::session(|| {
                self.close_clicked |= self.draw(&l, tr("Custom battle"), 0, assets);
                self.controls(&l, over);
                if l.hint_after_buttons() {
                    self.hint(&l);
                }
            });
        });
        gpu_wait(razdor::frame_probe::Stage::GpuWindow);
        super::cursor::set(self.pointer());
        if over && !self.quick_played {
            if self.result_shown() {
                session.record(self.battle.outcome());
            }
            return self.custom_result(&l, session);
        }
        if self.exiting && !just_opened {
            set_input_blocked(outer);
            match super::display::with_window_scale(None, || super::saves::question(tr("Leave the battle"), tr("The battle is not over. Leave it for the setup of the armies?"))) {
                Some(true) => {
                    self.exiting = false;
                    return Some(CustomEnd::Setup);
                }
                Some(false) => self.exiting = false,
                None => {}
            }
        }
        None
    }

    /// The pointer (`cursor::battle_pointer`): the clock while the side the computer plays
    /// acts and during a pass's pause; the arrow over the ways out.
    fn pointer(&self) -> super::cursor::Shape {
        let b = &self.battle;
        if self.exiting {
            return super::cursor::Shape::Arrow;
        }
        if self.quick.is_some() {
            return super::cursor::battle_pointer(true, false, false);
        }
        // The pointer changes only as Battle_Step runs (the clock for the computer's turn
        // 0x4c5fee, the arrow for the player's 0x4c5ab0): while the battle's last action
        // plays, the clock stays if the computer's unit made it.
        let enemy = match &self.fx {
            Some(fx) if b.outcome() != Outcome::Ongoing => !self.human_plays(fx.actor),
            _ => b.outcome() == Outcome::Ongoing && b.active().is_some_and(|a| !self.human_plays(a)),
        };
        let pausing = self.fx.as_ref().is_some_and(|f| matches!(f.kind, FxKind::Pass));
        super::cursor::battle_pointer(enemy, pausing, self.hold.is_some())
    }

    /// The next recorded action of a replayed battle, played on the player's unit `active` as the
    /// screen plays a player's own (its strike or move animates, its sound and log follow). A
    /// bulk action (the rest of the battle played at once) has no animation: None.
    fn replay_act(&mut self, l: &Layout, active: usize) -> Option<Fx> {
        let act = self.feed.as_mut()?.pop_front()?;
        let before = self.battle.fighters.clone();
        let from = self.battle.fighters[active].slot;
        let team = self.battle.fighters[active].team;
        let fx = match act {
            BattleAct::ActWith { target, kind } => {
                let kind = ActionKind::from_code(kind)?;
                let hit = self.battle.act_with(target as usize, kind).ok()?;
                let px = card_distance(l, &before, active, hit.target);
                Some(Fx::act(&self.battle, active, hit, px, before))
            }
            BattleAct::MoveActive { to } => {
                if self.battle.move_active(to).is_ok() {
                    cue(Cue::CardMove);
                    Some(Fx::card_move(l, active, team, from, to))
                } else {
                    None
                }
            }
            BattleAct::Pass => {
                self.battle.pass();
                Some(Fx::plain(active, FxKind::Pass))
            }
            other => {
                apply_battle(&mut self.battle, &other);
                None
            }
        };
        self.note_log();
        fx
    }

    fn player_input(&mut self, l: &Layout, active: usize) {
        // The space key does what a click on the active unit's own card does (4c4f8c): one
        // action, a self-cast or a pass.
        let space = key(KeyCode::Space);
        if !space && !clicked() {
            return;
        }
        let under = if space { Some(active) } else { self.fighter_under_mouse(l) };
        if let Some(t) = under {
            let opts = self.battle.options(active, t);
            if let Some(&kind) = opts.first() {
                let before = self.battle.fighters.clone();
                if let Ok(hit) = self.battle.act_with(t, kind) {
                    let px = card_distance(l, &before, active, hit.target);
                    self.fx = Some(Fx::act(&self.battle, active, hit, px, before));
                    self.note_log();
                }
            } else if t == active {
                // A click on its own card passes one action, with its short pause, as in the
                // original.
                self.battle.pass();
                self.fx = Some(Fx::plain(active, FxKind::Pass));
            }
        } else if let Some((team, to)) = self.cell_under_mouse(l).filter(|&(t, _)| t == self.battle.fighters[active].team) {
            let from = self.battle.fighters[active].slot;
            if self.battle.move_active(to).is_ok() {
                cue(Cue::CardMove);
                self.fx = Some(Fx::card_move(l, active, team, from, to));
            }
        }
    }

    /// Draws the battle; true when the window's close button was clicked.
    fn draw(&self, l: &Layout, title: &str, now: u64, assets: &Assets) -> bool {
        let b = &self.battle;
        let k = l.k;
        let active = b.active();
        // The side the active unit stands on, and whether the player plays it now (its own
        // side, or the side its mark gives it: beta 1.2.1's Control, 0x47a6813).
        let acting = active.map(|a| b.fighters[a].team);
        let player_turn = active.is_some_and(|a| self.human_plays(a)) && self.fx.is_none();
        let (targets, moves) = match (player_turn, active) {
            // `moves` keeps the player's side to the cells the screen shows (Battle::shows_move).
            (true, Some(a)) => (b.targets(a), b.moves(a)),
            _ => (Vec::new(), Vec::new()),
        };
        let hovered_cell = self.cell_under_mouse(l);
        // The highlights pulse with the clock (4cd2a2).
        let pulse_ms = (crate::ui::clock::now() * 1000.0) as u64;
        // The field's offset this frame (zero with the setting off): the cells, the cards, the
        // effects and their highlights take it; the strip, the panel and the window do not.
        let shake = self.shake_offset(macroquad::window::screen_height() * SHAKE_FRAC);

        // The window: red marble, the title with both armies, the turn in the corner.
        // Its red close button asks to leave the battle, as Esc does (4daa80).
        let ongoing = b.outcome() == Outcome::Ongoing;
        let closable = !self.end_shown();
        let (_, title_close) = chrome::window(l.win, title, Skin::Red, closable);
        let close = title_close && !self.exiting && !input_blocked();
        // The frame between the panel and the formations (stacked, the band's seam is drawn last).
        if !l.is_stacked() {
            draw_line(l.panel.x + l.panel.w + 1.0, l.panel.y, l.panel.x + l.panel.w + 1.0, l.panel.y + l.panel.h, 1.5 * k, chrome::SILVER);
        }

        // Empty cells, with the lit cells a step can go to.
        for (team, slot) in all_cells(b) {
            let p = l.cell_pos(team, slot) + shake;
            if self.shown_at(team, slot).is_some() {
                continue;
            }
            chrome::empty_cell(Rect::new(p.x, p.y, l.card.x, l.card.y), CellIcon::of(b.formation, slot), true);
            let is_move = Some(team) == acting && moves.contains(&slot);
            let sq = l.portrait(p);
            if is_move {
                // A cell to step to is lit "can act" as the original's own cells (4c57bc).
                chrome::card_highlight(sq, chrome::Lit::CanAct, pulse_ms);
            }
            let lit = is_move && hovered_cell == Some((team, slot));
            if lit {
                draw_rectangle(sq.x, sq.y, sq.w, sq.h, Color::new(0.4, 0.6, 1.0, 0.18));
            }
        }

        // The strip between the formations: what to do, or what just happened.
        let (hint, color) = self.strip_text(player_turn, &targets, &moves);
        chrome::army_divider(l.strip);
        let text_r = Rect { w: l.strip.w - 60.0 * k, x: l.strip.x + 30.0 * k, ..l.strip };
        if color == EXIT_HINT_INK {
            super::dt_font::with_face(super::dt_font::Face::Bold, || chrome::hint_text(text_r, &hint, color));
        } else {
            chrome::hint_text(text_r, &hint, color);
        }
        let limit = b.content().options.battle_end_turn;
        let size = (11.0 * k).round();
        shadow_right(&razdor::trf!("Turn {round}/{limit}", round = b.round, limit), l.strip.x + l.strip.w - 6.0 * k, l.strip.y + l.strip.h * 0.5 + size * 0.36, size, GOLD);

        // Cards: the order of the next units after the active one, as small numbers.
        let queue: Vec<usize> = if b.outcome() == Outcome::Ongoing { b.queue().skip(1).take(3).collect() } else { Vec::new() };
        for i in 0..b.fighters.len() {
            let f = self.fighter(i);
            let in_fx = self.fx.as_ref().is_some_and(|fx| matches!(&fx.kind, FxKind::Act { hit, .. } if hit.target == i) || fx.actor == i);
            if !f.alive() && !in_fx {
                continue;
            }
            let mut p = l.cell_pos(f.team, f.slot);
            if let Some(fx) = &self.fx {
                if let FxKind::Move { from, to, secs } = &fx.kind {
                    if fx.actor == i {
                        p = from.lerp(*to, (fx.t / secs).min(1.0));
                    }
                }
            }
            let p = p + shake;
            let hovered = hovered_cell == Some((f.team, f.slot));
            // The original's highlight states (4c57bc): the actor "current" (also while its
            // action plays); on the player's turn the targets light by their action's kind, not by
            // side (a mark lets a unit act on its own: beta 1.2.1's Control, 0x47a6813) — friendly
            // "can act", the hostile ones "enemy" and the one under the mouse "aimed" (4c3e58); on
            // the AI's turn its target "aimed" when the action is hostile, "own target" when
            // friendly.
            let current = self.fx.as_ref().map(|fx| fx.actor).or(active);
            let fx_hit = self.fx.as_ref().and_then(|fx| match &fx.kind {
                FxKind::Act { hit, .. } => Some((hit.target, hit.kind.is_hostile())),
                _ => None,
            });
            // What a click on this target does, by its action's kind rather than by side: a mark
            // lets a unit act on its own side (beta 1.2.1's Control, 0x47a6813).
            let hostile = targets.contains(&i) && active.is_some_and(|a| b.options(a, i).first().is_some_and(|k| k.is_hostile()));
            let lit = if Some(i) == current {
                Some(chrome::Lit::Current)
            } else if targets.contains(&i) {
                Some(match (hostile, hovered) {
                    (false, _) => chrome::Lit::CanAct,
                    (true, true) => chrome::Lit::Aimed,
                    (true, false) => chrome::Lit::Enemy,
                })
            } else if let Some((_, hostile_kind)) = fx_hit.filter(|&(t, _)| t == i) {
                Some(if hostile_kind { chrome::Lit::Aimed } else { chrome::Lit::OwnTarget })
            } else {
                None
            };
            let order = queue.iter().position(|&q| q == i);
            let aimed_friend = hovered && targets.contains(&i) && !hostile;
            self.draw_card(l, assets, i, p, lit, aimed_friend, order, now, pulse_ms);
        }
        // The units sitting out this fight (`Battle::sitting`, «Не участвует в этом бою»): their portrait under
        // the army window's dark veil for «Не участвует в боях» (`items_view`), in their own cells, so the
        // player can pick them again while arranging.
        for f in self.battle.sitting() {
            let sq = l.portrait(l.cell_pos(f.team, f.slot) + shake);
            assets.draw_portrait(f.unit, f.team, sq);
            draw_rectangle(sq.x, sq.y, sq.w, sq.h, Color::new(0.0, 0.0, 0.0, 0.48));
        }
        // Any other cell under the mouse, a card or an empty cell, gets a thin outline
        // (Razdor's choice, a player's wish, as Razdor's first battle grid had): the original
        // frames only a target under the mouse.
        if let Some((team, slot)) = hovered_cell.filter(|_| ongoing && !input_blocked()) {
            let framed = match self.shown_at(team, slot) {
                Some(i) => targets.contains(&i) || Some(i) == active,
                None => Some(team) == acting && moves.contains(&slot),
            };
            if !framed {
                let sq = l.portrait(l.cell_pos(team, slot) + shake);
                draw_rectangle_lines(sq.x, sq.y, sq.w, sq.h, 1.5 * k, HOVER_EDGE);
            }
        }

        if let Some(fx) = &self.fx {
            self.draw_fx(l, fx, shake);
        }
        if let Some(xp) = &self.xp {
            // The experience cards of the won battle's hold (4b0684), for a unit that gained:
            // the darkened portrait with the running `exp` strip, «Опыт» at y + 31 and "+ N"
            // at y + 47 centred in the light blue Benguiat (font ae24a8), and `Sign-Upgrade`
            // at (+3, +3) once the unit has a level to spend on a next type.
            let row = chrome::xp_strip_row((self.hold.unwrap_or(0.0) * 1000.0) as i64);
            for a in xp.iter().filter(|a| a.xp > 0) {
                let f = &b.fighters[a.fighter];
                let sq = l.portrait(l.cell_pos(f.team, f.slot) + shake);
                let s = sq.w / 92.0;
                if chrome::xp_veil(sq, row) {
                    let label = chrome::ui_text("Battle", "Expirience").filter(|_| razdor::i18n::lang() == razdor::i18n::Lang::Ru).unwrap_or_else(|| tr("Experience").to_string());
                    let size = (14.0 * s).round();
                    // The card is 1 px up and left of the portrait; the text's top at y + 31, y + 47.
                    super::dt_font::with_face(super::dt_font::Face::Subtitle, || {
                        shadow_centered(&label, sq.x + sq.w / 2.0, sq.y - s + 31.0 * s + size * 0.8, size, XP_INK);
                        shadow_centered(&format!("+ {}", a.xp), sq.x + sq.w / 2.0, sq.y - s + 47.0 * s + size * 0.8, size, XP_INK);
                    });
                } else {
                    let y = sq.y + sq.h * 0.38;
                    draw_rectangle(sq.x + 4.0 * k, y, sq.w - 8.0 * k, 20.0 * k, Color::new(0.0, 0.12, 0.16, 0.8));
                    shadow_centered(&razdor::trf!("XP +{xp}", xp = a.xp), sq.x + sq.w / 2.0, y + 15.0 * k, (15.0 * k).round(), XP_COLOR);
                }
                if self.can_promote_after(a) {
                    chrome::badge("Sign-Upgrade", sq.x - s + 3.0 * s + 11.0 * s, sq.y - s + 3.0 * s + 11.0 * s, 22.0 * s, GREEN);
                }
            }
        }
        // The left panel: the unit hovered, else the one acting.
        if let Some(id) = self.fighter_under_mouse(l).filter(|&i| self.fighter(i).alive()).or(active).or_else(|| b.fighters.iter().position(|f| f.is_hero)) {
            self.draw_panel(l, assets, self.fighter(id), b.active() == Some(id));
        } else {
            chrome::parchment(l.column(), true);
        }
        // The battle window's frame and title line (4daab3: 0x48d710, 896×640) and the
        // 2 px line right of the panel from under the title line (4cd330: x 264, y 29).
        let px = chrome::opx();
        // On a phone the window's strip grew upward (`chrome::window`): the frame follows it.
        chrome::window_frames_titled(l.win, px);
        if l.is_stacked() {
            // The band's seam, across the window under the band.
            let y = l.panel.bottom();
            chrome::silver_line(vec2(l.win.x + 2.0 * l.k, y), vec2(l.win.right() - 2.0 * px, y), 2.0 * px);
        } else {
            let separator = l.win.x + 247.0 * l.k;
            chrome::silver_line(vec2(separator, l.win.y + 29.0 * px), vec2(separator, l.win.bottom() - 2.0 * px), 2.0 * px);
        }
        // The hover box comes after the quick buttons on a phone held upright (`hint`, `frame`).
        if !l.hint_after_buttons() {
            self.hint(l);
        }
        close
    }

    /// The hover box of the player's turn: one at a time, a spell badge's hint replaces it (49e710).
    fn hint(&self, l: &Layout) {
        if let Some(active) = self.player_turn_unit() {
            if !super::spell_badges::hovered() {
                self.draw_preview(l, active);
            }
        }
    }

    /// The unit the player moves now: the active unit the player plays (its own side, or the
    /// side its mark gives it: beta 1.2.1's Control, 0x47a6813), while no action animates (the
    /// same test `draw` makes for the targets and the strip's text).
    fn player_turn_unit(&self) -> Option<usize> {
        let a = self.battle.active()?;
        (self.human_plays(a) && self.fx.is_none()).then_some(a)
    }

    /// The strip's text: the last action, or what the player can do.
    fn strip_text(&self, player_turn: bool, targets: &[usize], moves: &[Slot]) -> (String, Color) {
        let b = &self.battle;
        if self.end_shown() {
            return (tr("The battle is over").into(), GOLD);
        }
        if let Some((line, _)) = &self.news {
            if !player_turn || self.fx.is_some() {
                return (line.clone(), CREAM);
            }
        }
        if player_turn {
            // The original's line while the player's unit waits; the hover box says what a
            // click does. With nothing to do at all, how to pass.
            if targets.is_empty() && moves.is_empty() {
                return (tr("Nothing to do: press SPACE to pass an action").into(), Color::new(1.0, 0.55, 0.25, 1.0));
            }
            let own = (razdor::i18n::lang() == razdor::i18n::Lang::Ru).then(|| chrome::ui_text("Battle", "ExitHint")).flatten();
            return (own.unwrap_or_else(|| tr("To leave the battle, press ESC").to_string()), EXIT_HINT_INK);
        }
        let waiting = if self.watching() {
            tr("The AI plays both sides (W: take over)")
        } else if b.active().is_some_and(|a| b.fighters[a].team == Team::Player) {
            tr("The AI moves your army...")
        } else {
            tr("The enemy moves...")
        };
        (waiting.into(), Color::new(1.0, 0.55, 0.25, 1.0))
    }

    /// Opens the leave-battle window, as Esc does (the off-screen scene of it).
    pub fn open_exit_window(&mut self) {
        self.exiting = true;
    }

    /// The leave-battle window with its «Рестарт» question open (the debug snapshots only).
    pub fn open_restart_question(&mut self) {
        self.exiting = true;
        self.exit_asking = true;
    }

    /// XP needed for fighter `f`'s next level, as the battle began.
    fn need(&self, f: &Fighter) -> i32 {
        self.battle.content().xp_to_next(f.unit, f.level)
    }

    /// Levels the award `a` will add to its fighter.
    fn levels_gained(&self, a: &XpAward) -> i32 {
        let f = &self.battle.fighters[a.fighter];
        let c = self.battle.content();
        razdor::rules::experience::add_xp(f.level, f.xp, a.xp, |l| c.xp_to_next(f.unit, l)).2
    }

    /// The experience card's `Sign-Upgrade` (4b0684): after the award the unit is past its
    /// first level (the original's L > 0) and its type has a next one (492dd4). The «Не
    /// напоминать» switch hides it too (Razdor's own). The hero never has it (experience.md
    /// §4, «The player»).
    fn can_promote_after(&self, a: &XpAward) -> bool {
        let f = &self.battle.fighters[a.fighter];
        let c = self.battle.content();
        let level = f.level + self.levels_gained(a);
        !f.is_hero && sign_after(level, c.unit(f.unit).upgrades.iter().any(|u| u.target.is_some()), f.sign_off)
    }

    /// Fighter `id` as the screen shows it: as it was until the action's effect lands on it
    /// ([`Fx::shown`]).
    fn fighter(&self, id: usize) -> &Fighter {
        shown_cell(self.fx.as_ref(), &self.battle.fighters, id)
    }

    /// The living fighter shown in a cell: while an action plays, where the fighters stood
    /// before it ([`BattleView::fighter`]), so a shooter that steps up as it ends does not
    /// empty its new cell early.
    fn shown_at(&self, team: Team, slot: Slot) -> Option<usize> {
        (0..self.battle.fighters.len()).find(|&i| {
            let f = self.fighter(i);
            f.listed() && f.alive() && f.team == team && f.slot == slot
        })
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_card(&self, l: &Layout, assets: &Assets, id: usize, p: Vec2, lit: Option<chrome::Lit>, aimed_friend: bool, order: Option<usize>, now: u64, pulse_ms: u64) {
        let f = self.fighter(id);
        // Against the start of the battle, so every gain or loss shows (blue or red), with
        // the building's defence in the D values.
        let s = &self.battle.shown_stats_of(f);
        let base = &f.at_start;
        let k = l.k;
        let p = p.round();
        let (w, h) = (l.card.x, l.card.y);
        // The card's shadow, the portrait, the stat strip.
        chrome::unit_shadow(Rect::new(p.x, p.y, w, h));
        let sq = l.portrait(p);
        assets.draw_portrait(f.unit, f.team, sq);
        chrome::wounds(sq, f.hp, f.max_hp());
        // A friendly target under the mouse (a heal or blessing) gets Razdor's blue tint; the
        // hostile one is told by its "aimed" highlight, as the original's.
        if aimed_friend {
            draw_rectangle(sq.x, sq.y, sq.w, sq.h, Color::new(0.3, 0.5, 1.0, 0.22));
        }
        draw_rectangle_lines(sq.x, sq.y, sq.w, sq.h, 1.0, Color::new(0.85, 0.85, 0.85, 0.8));
        // The highlight over the portrait, under the signs (493a64).
        if let Some(lit) = lit {
            chrome::card_highlight(sq, lit, pulse_ms);
        }
        let strip = Rect::new(p.x, p.y + w, w, h - w);
        let row2 = if f.slot.row == Row::Back { self.battle.content().options.row2_def } else { 0 };
        let (caster, place) = (unit_sheet::caster(self.battle.content(), f.unit), unit_sheet::strip_place(self.battle.formation, f.slot));
        // The hero's and the enemy's first unit's strip is red, a named character's blue
        // (0x49462c, in battle for both sides).
        let first_enemy = f.team == Team::Enemy && self.battle.fighters.iter().position(|x| x.team == Team::Enemy) == Some(id);
        let panel = if f.is_hero || first_enemy {
            unit_sheet::StripPanel::Hero
        } else if f.named > 0 {
            unit_sheet::StripPanel::Named
        } else {
            unit_sheet::StripPanel::Plain
        };
        unit_sheet::battle_stat_strip(strip, s, base, f.power, caster, place, f.hp, row2, lit == Some(chrome::Lit::Current), panel);

        // The original's signs (493a64): a drunk potion, then the blessing, from the top
        // left; poison (a negative regeneration), then the curse, from the top right; 23 px
        // apart, 1 px below the portrait's top. The spell badges along its bottom.
        // The original keeps the blessing and curse signs to the battle's end; Razdor shows
        // them only while the effect lasts, until the round start clears the modifiers (a
        // choice of the user's, 2026-10-09).
        let signs = self.signs.get(id).copied().unwrap_or_default();
        let m = f.mods;
        let blessed = signs.bless && (m.attack > 0 || m.defence > 0 || m.initiative > 0 || m.actions > 0);
        let cursed = signs.curse && (m.attack < 0 || m.defence < 0 || m.initiative < 0 || m.actions < 0);
        chrome::card_signs(sq, true, &[(f.potion, "sign-potion", GREEN), (blessed, "sign-bless", BLUE_TEXT)]);
        chrome::card_signs(sq, false, &[(f.poisoned(), "sign-poison", GREEN), (cursed, "sign-curse", PURPLE)]);
        // The turn order (Razdor's) in the bottom right corner, clear of the spell badges.
        if let Some(n) = order {
            let (ox, oy) = (sq.x + sq.w - 16.0 * k, sq.y + sq.h - 16.0 * k);
            draw_rectangle(ox, oy, 13.0 * k, 13.0 * k, Color::new(0.0, 0.0, 0.0, 0.55));
            shadow_centered(&(n + 1).to_string(), ox + 6.5 * k, oy + 11.0 * k, (11.0 * k).round(), CREAM);
        }
        // In battle a dead unit's card shows no badges (493a64: HP 0).
        if f.alive() {
            super::spell_badges::draw(sq, &f.spells, f.drain, now, self.battle.content());
        }
    }

    fn draw_fx(&self, l: &Layout, fx: &Fx, shake: Vec2) {
        let FxKind::Act { hit, echo, slide, effect, .. } = &fx.kind else { return };
        let (first, echo_at) = fx.marks();
        // Where the cards are shown (before the action): a back row that stepped forward stays
        // in its old cells until the effect ends.
        let card = |id: usize| {
            let f = self.fighter(id);
            l.portrait(l.cell_pos(f.team, f.slot) + shake).center()
        };
        // The slide (0x4afbd8): the action's sprite from one card's centre to the other's.
        let sprite = |from: usize, to: usize, s: f32| {
            let team = self.battle.fighters[from].team;
            if let Some(t) = chrome::win_masked(slide_sprite(hit.kind, team), "army-alpha") {
                let size = 56.0 * l.card.x / 92.0;
                let p = card(from).lerp(card(to), s.clamp(0.0, 1.0));
                super::sharp::draw(&t, p.x - size / 2.0, p.y - size / 2.0, WHITE, DrawTextureParams { dest_size: Some(vec2(size, size)), ..Default::default() });
            }
        };
        if fx.t < *slide {
            sprite(fx.actor, hit.target, fx.t / slide);
            return;
        }
        if fx.echoing() {
            if fx.t < echo_at {
                sprite(hit.target, fx.actor, (fx.t - first) / slide);
                return;
            }
            // The echo on the actor: the action's own picture for a counterblow, the sorcery
            // for a curse.
            let k = (fx.t - echo_at) / effect;
            let a = self.fighter(fx.actor);
            let q = l.portrait(l.cell_pos(a.team, a.slot) + shake);
            let n = match echo {
                Some(Echo::Curse) => 2,
                _ => effect_number(&self.battle, fx.actor, hit.kind),
            };
            razdor::frame_probe::time(razdor::frame_probe::Stage::Effect, || draw_effect(self.battle.content(), n, q, k));
            draw_rectangle(q.x, q.y, q.w, q.h, Color::new(1.0, 0.1, 0.1, 0.35 * (1.0 - k)));
            if let Some(c) = hit.counter {
                shadow_centered(&razdor::trf!("-{c} counter", c), q.x + q.w / 2.0, q.y + q.h * 0.45 - 26.0 * l.k * k, (18.0 * l.k).round(), RED);
            }
            return;
        }
        let k = (fx.t - slide) / effect;
        let f = self.fighter(hit.target);
        let sq = l.portrait(l.cell_pos(f.team, f.slot) + shake);
        let drawn = razdor::frame_probe::time(razdor::frame_probe::Stage::Effect, || draw_effect(self.battle.content(), effect_number(&self.battle, fx.actor, hit.kind), sq, k));
        let (flash, label, color) = match hit.kind {
            ActionKind::Heal => (Color::new(0.2, 1.0, 0.3, 0.4 * (1.0 - k)), format!("+{}", hit.amount), GREEN),
            ActionKind::Bless => (Color::new(0.4, 0.7, 1.0, 0.4 * (1.0 - k)), tr("blessed").into(), BLUE_TEXT),
            ActionKind::Curse => (Color::new(0.7, 0.2, 0.9, 0.4 * (1.0 - k)), tr("cursed").into(), PURPLE),
            ActionKind::LongStrike => (Color::new(1.0, 0.1, 0.1, 0.45 * (1.0 - k)), razdor::trf!("-{amount} long!", amount = hit.amount), WHITE),
            ActionKind::Strike => (Color::new(1.0, 0.5, 0.1, 0.45 * (1.0 - k)), format!("-{}", hit.amount), ORANGE),
            _ => (Color::new(1.0, 0.1, 0.1, 0.45 * (1.0 - k)), format!("-{}", hit.amount), WHITE),
        };
        if !drawn || hit.kind.is_hostile() {
            draw_rectangle(sq.x, sq.y, sq.w, sq.h, Color { a: flash.a * if drawn { 0.5 } else { 1.0 }, ..flash });
        }
        let y = sq.y + sq.h * 0.45 - 26.0 * l.k * k;
        shadow_centered(&label, sq.x + sq.w / 2.0, y, (22.0 * l.k).round(), color);
    }

    /// The field's offset this frame, in whole pixels (`Shake`); zero with the setting off.
    /// `max_px` is the offset at full strength.
    fn shake_offset(&self, max_px: f32) -> Vec2 {
        if !hit_shake_on() {
            return Vec2::ZERO;
        }
        self.shake.offset(max_px).round()
    }

    /// The hover box over a target (or the acting unit's own card, or a cell to step to):
    /// what a click would do.
    fn draw_preview(&self, l: &Layout, active: usize) {
        let b = &self.battle;
        let (head, effect, effect_color) = if let Some(t) = self.fighter_under_mouse(l) {
            let opts = b.options(active, t);
            match opts.first() {
                Some(&kind) => {
                    let (h, e) = preview_lines(b.preview(active, t, kind), kind, &b.fighters[t].name, b.fighters[t].hp);
                    let c = if kind.is_hostile() { Color::new(0.75, 0.05, 0.02, 1.0) } else { Color::new(0.05, 0.25, 0.75, 1.0) };
                    (h, Some(e), c)
                }
                None if t == active => (razdor::trf!("Click (or press SPACE) to pass one action of \"{name}\"", name = b.fighters[t].name), None, BLACK),
                None => return,
            }
        } else if let Some((_, slot)) = self.cell_under_mouse(l).filter(|&(t, _)| t == b.fighters[active].team) {
            if !b.moves(active).contains(&slot) {
                return;
            }
            (razdor::trf!("Click to move \"{name}\" here", name = b.fighters[active].name), None, BLACK)
        } else {
            return;
        };
        let k = l.k;
        let size = (13.0 * k).round();
        let lh = 16.0 * k;
        let w = measure(&head, size).width.max(effect.as_ref().map_or(0.0, |e| measure(e, size).width)) + 14.0 * k;
        let h = lh * if effect.is_some() { 2.0 } else { 1.0 } + 8.0 * k;
        let (mx, my) = crate::ui::widgets::pointer();
        let desktop = Rect::new((mx - w * 0.4).clamp(2.0, (screen_width() - w - 2.0).max(2.0)), (my - h - 6.0 * k).max(2.0), w, h);
        // On a phone the preview goes above the finger, clear of it (`popup::placed`).
        let placed = super::popup::placed(desktop, (mx, my), (w, h));
        let (x, y) = (placed.x, placed.y);
        draw_rectangle(x, y, w, h, Color::new(0.93, 0.89, 0.72, 0.95));
        draw_rectangle_lines(x, y, w, h, 1.0, Color::new(0.2, 0.15, 0.1, 1.0));
        text(&head, x + 7.0 * k, y + lh, size, Color::new(0.08, 0.05, 0.02, 1.0));
        if let Some(e) = effect {
            text(&e, x + 7.0 * k, y + 2.0 * lh, size, effect_color);
        }
    }

    /// The unit panel on the left, as the original's.
    fn draw_panel(&self, l: &Layout, assets: &Assets, f: &Fighter, acting: bool) {
        let b = &self.battle;
        // What it wears, an enemy's too (an army wears its items, `ai::army_units`).
        let items: [Option<ItemId>; razdor::rules::items::MAX_SLOTS] = f.items;
        let mut status = Vec::new();
        if acting {
            status.push((razdor::trf!("Acting: {left} of {total} actions left", left = b.actions_left(), total = f.stats[Stat::Manevres].max(b.actions_left())), Color::new(0.5, 1.0, 0.5, 1.0)));
        }
        if !f.mods.is_empty() {
            status.push((razdor::trf!("This turn: {mods}", mods = f.mods.describe()), BLUE_TEXT));
        }
        if f.poisoned() {
            status.push((tr("Poisoned").into(), Color::new(0.5, 1.0, 0.4, 1.0)));
        }
        if f.bleed > 0 {
            status.push((tr("Bleeding").into(), RED_TEXT));
        }
        let hero = f.is_hero.then(|| HeroClass::ALL.into_iter().find(|h| h.unit() == f.unit)).flatten();
        // The battle values the panel compares with carry the building's defence too, as the
        // shown stats do (`shown_stats_of`); `at_start` leaves it out.
        let mut start = f.at_start.clone();
        start[Stat::DefenceBlow] += b.building_defence(f.team);
        start[Stat::DefenceShot] += b.building_defence(f.team);
        let sheet = Sheet {
            kind: f.unit,
            name: &f.name,
            named: f.named > 0,
            level: f.level,
            xp: f.xp,
            need: self.need(f),
            hp: f.hp,
            now: &self.battle.shown_stats_of(f),
            start: &start,
            bleed: f.bleed,
            power: f.power,
            // The recruit wage of the type's Cost for either side, none for a hero class, a
            // named character or the Undead (491a58 → 4a163c; the original showed 49 on an
            // enemy «Атаманша»).
            wage: if f.is_hero || f.named > 0 || self.custom { 0 } else { super::items_view::class_wage(b.content(), f.unit) },
            items,
            back_row: f.slot.row == Row::Back,
            // No payment line in battle (492f24: 4ed424).
            unpaid: false,
            building: b.building_defence(f.team),
            hero,
            status,
        };
        let mut hover = None;
        if l.is_stacked() {
            // Stacked: the unit's band, its picture and its text, as the army windows' (no items to pick).
            unit_sheet::draw_band(assets, b.content(), l.panel, &sheet, false, &mut hover);
        } else {
            unit_sheet::draw_extended(assets, b.content(), l.panel, l.column(), &sheet, &mut hover);
        }
    }

    /// The won battle's hold is over: the battle is settled and the screen closes; the
    /// victory report follows on the map 250 ms later (a level gained has no sound here:
    /// `Unit-Upgrade` is the promotion screen's).
    fn close_won(&self, game: &mut Game, message: &mut Option<String>, dialogs: &mut VecDeque<Dialog>) -> Screen {
        let result = game.resolve_battle(&self.battle);
        super::analytics::battle_ended(game, &self.battle, &result);
        if game.won() {
            return Screen::Victory;
        }
        // The report is the chained step 250 ms after the screen closes (0x4af658).
        let due = crate::ui::clock::now() + razdor::av::BATTLE_REPORT_GAP_MS as f64 / 1000.0;
        dialogs.extend(Dialog::victory(&result).map(|d| Dialog { not_before: Some(due), ..d }));
        *message = None;
        Screen::WorldMap
    }

    /// The lost battle: the screen closes at once, the defeat music starts and the defeat
    /// report follows on the map 250 ms later (4c575b → the chained step 0x4af658); its OK
    /// ends the game ([`Dialog::defeat`]).
    fn close_lost(&self, game: &mut Game, message: &mut Option<String>, dialogs: &mut VecDeque<Dialog>) -> Screen {
        let result = game.resolve_battle(&self.battle);
        super::analytics::battle_ended(game, &self.battle, &result);
        if game.defeat_off {
            // The beta's function 22 (0x47a261c): with the defeat off the lost battle only
            // takes the way back to the map; the events ran with the settling, no defeat
            // report follows.
            *message = None;
            return Screen::WorldMap;
        }
        let due = crate::ui::clock::now() + razdor::av::BATTLE_REPORT_GAP_MS as f64 / 1000.0;
        dialogs.push_back(Dialog { not_before: Some(due), ..Dialog::defeat(super::last_save_path().is_some()) });
        *message = None;
        Screen::WorldMap
    }

    /// The result box over the unit panel (a battle nobody won), so the XP
    /// badges on the cards stay visible.
    fn result_overlay(&self, l: &Layout, game: &mut Game, message: &mut Option<String>, dialogs: &mut VecDeque<Dialog>, outcome: Outcome) -> Option<Screen> {
        let k = l.k;
        // Razdor's own: the OK button grows with the text size (`button_grow`), and the box with it.
        let g = super::display::button_grow();
        let r = Rect::new(l.panel.x + 8.0 * k, l.panel.y + 150.0 * k, l.panel.w - 16.0 * k, (200.0 + 30.0 * (g - 1.0)) * k);
        let (title, sub, color) = match (outcome, self.battle.end_reason()) {
            (Outcome::Victory, Some(EndReason::Surrender(_))) => (tr("Victory!"), tr("The enemy surrenders."), GOLD),
            (Outcome::Victory, Some(EndReason::TurnLimit)) => (tr("Victory!"), tr("The turns run out; the field is yours."), GOLD),
            (Outcome::Victory, _) => (tr("Victory!"), "", GOLD),
            (_, Some(EndReason::Surrender(_))) => (tr("Defeat"), tr("Your army surrenders."), RED_TEXT),
            _ => (tr("Defeat"), tr("Your whole army has fallen."), RED_TEXT),
        };
        let window_title = if outcome == Outcome::Victory { tr("Victory over the enemy!") } else { tr("Defeat in battle!") };
        let (inner, _) = chrome::window(r, window_title, Skin::Marble, false);
        shadow_centered(title, inner.x + inner.w / 2.0, inner.y + 40.0 * k, (32.0 * k).round(), color);
        for (i, line) in wrap(sub, inner.w - 16.0 * k, (13.0 * k).round()).iter().enumerate() {
            shadow_centered(line, inner.x + inner.w / 2.0, inner.y + 64.0 * k + i as f32 * 15.0 * k, (13.0 * k).round(), CREAM);
        }
        let total: i32 = self.xp.iter().flatten().map(|a| a.xp).sum();
        if total > 0 {
            shadow_centered(&razdor::trf!("Experience gained: {total}", total), inner.x + inner.w / 2.0, inner.y + 100.0 * k, (14.0 * k).round(), XP_COLOR);
        }
        let (bw, bh) = (120.0 * k * g, 30.0 * k * g);
        let pressed = button(inner.x + (inner.w - bw) / 2.0, inner.y + inner.h - bh - 10.0 * k, bw, bh, "OK", true) || key(KeyCode::Enter);
        if !pressed {
            return None;
        }
        let result = game.resolve_battle(&self.battle);
        super::analytics::battle_ended(game, &self.battle, &result);
        match result {
            BattleResult::Defeat => {
                if game.defeat_off {
                    // The beta's function 22 (0x47a261c): no defeat report, the way back
                    // to the map as a withdrawal takes it.
                    *message = None;
                    return Some(Screen::WorldMap);
                }
                dialogs.push_back(Dialog::defeat(super::last_save_path().is_some()));
                Some(Screen::WorldMap)
            }
            BattleResult::Victory { .. } if game.won() => Some(Screen::Victory),
            victory @ BattleResult::Victory { .. } => {
                dialogs.extend(Dialog::victory(&victory));
                *message = None;
                Some(Screen::WorldMap)
            }
            BattleResult::Withdrew { lost } => {
                *message = Some(if lost > 0 {
                    razdor::trf!("Nobody breaks. You withdraw, {lost} fell; no experience without a victory.", lost)
                } else {
                    tr("Nobody breaks. You withdraw; no experience without a victory.").to_string()
                });
                Some(Screen::WorldMap)
            }
        }
    }
}

impl BattleView {
    /// A custom battle's result box over the unit panel: who won and how, the session's
    /// score, and the ways on: "Again" (Enter), "Change armies" (Esc), "Main menu".
    fn custom_result(&self, l: &Layout, session: &Session) -> Option<CustomEnd> {
        let k = l.k;
        // Razdor's own: the three buttons grow with the text size (`button_grow`), and the box with them.
        let g = super::display::button_grow();
        let r = Rect::new(l.panel.x + 8.0 * k, l.panel.y + 130.0 * k, l.panel.w - 16.0 * k, (250.0 + 3.0 * 28.0 * (g - 1.0)) * k);
        let won = self.battle.outcome() == Outcome::Victory;
        let (title, color) = if won { (tr("Your army wins!"), GOLD) } else { (tr("The enemy army wins!"), RED_TEXT) };
        let sub = match self.battle.end_reason() {
            Some(EndReason::Surrender(Team::Player)) => tr("Your army surrenders."),
            Some(EndReason::Surrender(Team::Enemy)) => tr("The enemy surrenders."),
            Some(EndReason::TurnLimit) => tr("The turns run out; the field is yours."),
            _ if won => tr("The whole enemy army has fallen."),
            _ => tr("Your whole army has fallen."),
        };
        let (inner, _) = chrome::window(r, tr("Custom battle"), Skin::Marble, false);
        let cx = inner.x + inner.w / 2.0;
        shadow_centered(title, cx, inner.y + 34.0 * k, fit_size(title, inner.w - 12.0 * k, (24.0 * k).round()), color);
        for (i, line) in wrap(sub, inner.w - 16.0 * k, (13.0 * k).round()).iter().enumerate() {
            shadow_centered(line, cx, inner.y + 58.0 * k + i as f32 * 15.0 * k, (13.0 * k).round(), CREAM);
        }
        let score = razdor::trf!("Rounds won: {won}, lost: {lost}", won = session.won, lost = session.lost);
        shadow_centered(&score, cx, inner.y + 96.0 * k, (13.0 * k).round(), GOLD);
        let (bw, bh) = (inner.w - 30.0 * k, 28.0 * k * super::display::button_grow());
        let bx = inner.x + 15.0 * k;
        let by = |i: f32| inner.y + inner.h - (3.0 - i) * (bh + 6.0 * k) - 4.0 * k;
        if button(bx, by(0.0), bw, bh, tr("Again (Enter)"), true) || key(KeyCode::Enter) || key(KeyCode::KpEnter) {
            return Some(CustomEnd::Again);
        }
        if button(bx, by(1.0), bw, bh, tr("Change armies (Esc)"), true) || key(KeyCode::Escape) {
            return Some(CustomEnd::Setup);
        }
        if button(bx, by(2.0), bw, bh, tr("Main menu"), true) {
            return Some(CustomEnd::MainMenu);
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::sync::Arc;

    use razdor::rules::content::{Bonus, Build, Content, GlobalOptions, HeroClass, Nature, StatMods, UnitDef, UnitId};
    use razdor::rules::game::{Foe, Game};
    use razdor::rules::units::Unit;

    use super::*;

    /// The stacked window of a 1080×2400 phone at 2.75 px per dp, a 60 px top inset and a 90 px bar.
    fn upright(f: Formation) -> Layout {
        let (k, win) = window_layout::portrait_game((1080.0, 2400.0), Some(2.75), 60.0, 90.0, 1.125, stacked_video(f, false)).expect("held upright");
        Layout::upright(k, win, f, false)
    }

    /// Every cell of both armies on `l`'s formation, with its team and rectangle.
    fn cell_rects(l: &Layout) -> Vec<(Team, Rect)> {
        let mut out = Vec::new();
        for team in [Team::Enemy, Team::Player] {
            for row in [Row::Front, Row::Back, Row::Reserve] {
                for col in 0..l.formation.cols {
                    let slot = Slot::new(row, col);
                    if l.formation.contains(slot) {
                        let p = l.cell_pos(team, slot);
                        out.push((team, Rect::new(p.x, p.y, l.card.x, l.card.y)));
                    }
                }
            }
        }
        out
    }

    fn overlaps(a: Rect, b: Rect) -> bool {
        a.x < b.right() && b.x < a.right() && a.y < b.bottom() && b.y < a.bottom()
    }

    #[test]
    fn the_landscape_battle_layout_is_as_before() {
        // 1280×800 at the interface scale 1, an 80 px bar: the window centred above the bar.
        let l = Layout::landscape(1.0, (1280.0, 800.0), 80.0, Formation::default(), None, 0.0);
        assert!(!l.is_stacked());
        assert_eq!(l.win, Rect::new(222.0, 60.0, 836.0, 600.0));
        assert_eq!(l.panel, Rect::new(224.0, 87.0, 244.0, 534.0));
        assert_eq!(l.quick, Rect::new(234.0, 624.0, 224.0, 30.0));
        assert_eq!(l.strip, Rect::new(470.0, 362.0, 586.0, 20.0));
        assert_eq!(l.card, vec2(88.0, 128.0));
        assert_eq!(l.pitch, vec2(96.0, 133.0));
        assert_eq!(l.grid_x, 479.0);
        assert_eq!(l.column(), Rect::new(224.0, 87.0, 244.0, 600.0 - 2.0 - 27.0));
    }

    /// Razdor's phone choice, not parity: a phone's title strip is 1.5× the desktop's and grows upward,
    /// so the landscape window sits below the safe top plus that growth (the strip's cross is the
    /// title bar's own, inside it); the window's size and its content are the desktop's.
    #[test]
    fn a_phone_in_landscape_leaves_room_above_the_window_for_its_taller_strip() {
        let dp = 2.75;
        let grow = chrome::phone_title_grow(1.0, chrome::FIXED_TITLE, Some(dp));
        assert_eq!(grow, (26.0f32 * 1.5).round() - 26.0, "half the strip is the growth");
        let l = Layout::landscape(1.0, (2400.0, 1080.0), 90.0, Formation::default(), Some(dp), 0.0);
        let win = l.win;
        assert!(win.y >= grow + 2.0 - 1e-3, "{win:?} leaves {grow} px above for the strip");
        assert_eq!((win.w, win.h), (836.0, 600.0), "the desktop's size");
        // Content unchanged: the strip of a phone's window sits above `win` by the growth only.
        let desktop = Layout::landscape(1.0, (2400.0, 1080.0), 90.0, Formation::default(), None, 0.0);
        assert_eq!(l.strip.y - l.win.y, desktop.strip.y - desktop.win.y, "the content is where the desktop's is, relative to the window");
    }

    /// No room above the window on the screen's top (a short landscape screen): the window sits below
    /// the safe top plus the growth, never above it.
    #[test]
    fn a_phone_in_landscape_with_a_safe_top_keeps_the_window_below_it() {
        let dp = 2.75;
        let grow = chrome::phone_title_grow(1.0, chrome::FIXED_TITLE, Some(dp));
        let l = Layout::landscape(1.0, (836.0, 1080.0), 90.0, Formation::default(), Some(dp), 150.0);
        assert!(l.win.y >= 150.0 + grow - 1e-3, "{:?} under the safe top 150 and the growth {grow}", l.win);
        assert!(l.win.bottom() <= 1080.0 - 90.0 + 1e-3, "{:?} above the bar", l.win);
    }

    /// A custom battle's quick buttons are 44 dp tall on a phone held upright; the battle screen's
    /// stay as they were (30 design px, the owner's note 22: no change to the battle).
    #[test]
    fn a_custom_battle_s_quick_buttons_are_44_dp_on_a_phone_and_the_battle_s_are_as_before() {
        let (k, win) = window_layout::portrait_game((1080.0, 2400.0), Some(2.75), 60.0, 90.0, 1.125, stacked_video(Formation::default(), true)).expect("held upright");
        let custom = Layout::upright(k, win, Formation::default(), true);
        assert!(custom.quick.h >= 44.0 * 2.75 - 0.5, "{:?}", custom.quick);
        let battle = upright(Formation::default());
        assert!((battle.quick.h - STACK_QUICK_H * k).abs() <= 0.5, "{:?}", battle.quick);
    }

    #[test]
    fn the_stacked_battle_window_spans_the_phone_with_the_band_the_armies_and_the_strip_in_order() {
        let l = upright(Formation::default());
        let (win, band, quick, strip) = (l.win, l.panel, l.quick, l.strip);
        assert!(l.is_stacked());
        // Spans the width less the 8 px margins, centred, below the inset and above the bar.
        assert!((win.w - 1064.0).abs() <= 1.0, "{win:?}");
        assert!((win.x + win.w / 2.0 - 540.0).abs() <= 1.0, "{win:?}");
        assert!(win.y >= 60.0 && win.bottom() <= 2400.0 - 90.0, "{win:?}");
        // The band, the quick buttons, the enemy's grid, the strip, the player's grid: top to bottom.
        let cells = cell_rects(&l);
        let span = |team: Team| {
            let rs: Vec<Rect> = cells.iter().filter(|(t, _)| *t == team).map(|(_, r)| *r).collect();
            let top = rs.iter().map(|r| r.y).fold(f32::MAX, f32::min);
            let bottom = rs.iter().map(|r| r.bottom()).fold(f32::MIN, f32::max);
            (top, bottom)
        };
        let (enemy_top, enemy_bottom) = span(Team::Enemy);
        let (player_top, player_bottom) = span(Team::Player);
        assert!(band.bottom() <= quick.y && quick.bottom() <= enemy_top, "band, quick, enemy");
        assert!(enemy_bottom <= strip.y && strip.bottom() <= player_top, "enemy, strip, player");
        assert!(player_bottom <= win.bottom(), "the player's grid inside the window");
        // Cards do not overlap, and every cell is inside the window.
        for (i, (_, a)) in cells.iter().enumerate() {
            assert!(a.x >= win.x && a.right() <= win.right() && a.y >= win.y && a.bottom() <= win.bottom(), "{a:?} outside");
            for (_, b) in &cells[i + 1..] {
                assert!(!overlaps(*a, *b), "{a:?} overlaps {b:?}");
            }
        }
        // The band starts under the title strip (the desktop's 26 px at this scale, the content's own top).
        assert!(band.y >= win.y + chrome::strip_height(l.k, chrome::FIXED_TITLE), "{band:?} under the strip of {win:?}");
    }

    /// A player's report: held upright, the enemy's back row lies right under the quick buttons, so
    /// the hover box of a unit aimed there (above the finger, a finger's width off) lands on them.
    /// Its box must be drawn after the buttons, or its damage line hides under them. Landscape's
    /// buttons sit in the column at the left, far below the enemy's back row, so its order stays.
    #[test]
    fn the_hover_box_of_an_upright_back_row_target_is_drawn_over_the_quick_buttons() {
        let up = upright(Formation::default());
        let back = up.cell_pos(Team::Enemy, Slot::new(Row::Back, 0));
        let finger = (back.x + up.card.x / 2.0, back.y + up.card.y / 2.0);
        let size = (200.0 * up.k, 2.0 * 16.0 * up.k + 8.0 * up.k);
        let screen = Rect::new(0.0, 0.0, 1080.0, 2400.0 - 90.0);
        let hint = super::super::popup::place_popup(finger, size, screen, FINGER_DP * 2.75);
        assert!(overlaps(hint, up.quick), "the box {hint:?} lies under the buttons {:?}", up.quick);
        assert!(up.hint_after_buttons(), "the upright box is drawn after the buttons");

        let land = Layout::landscape(1.0, (1280.0, 800.0), 80.0, Formation::default(), None, 0.0);
        assert!(!land.hint_after_buttons(), "landscape keeps its order");
    }

    #[test]
    fn the_xp_card_signs_a_promotion_past_the_first_level_with_a_next_type() {
        assert!(!promotable_after(1, true));
        assert!(promotable_after(2, true));
        assert!(!promotable_after(3, false));
    }

    /// The effects warmed are the ones the fighters can cause: the numbers are sorted, unique and
    /// in range, and a battle with fighters includes the melee effect.
    #[test]
    fn the_warmed_battle_effects_are_the_fighters_numbers() {
        let mut g = Game::new(Arc::new(Content::builtin()), HeroClass::Knight);
        g.foe = Some(Foe::Garrison(g.world.index_of("Bandit camp")));
        let battle = g.start_battle();
        let numbers = battle_effect_numbers(&battle);
        assert!(numbers.contains(&1), "melee is among the fighters' effects");
        assert!(numbers.windows(2).all(|w| w[0] < w[1]), "sorted and unique");
        assert!(numbers.iter().all(|&n| n < 7), "in range of the seven battle effects");
    }

    #[test]
    fn the_battle_starts_as_its_window_opens() {
        let mut g = Game::new(Arc::new(Content::builtin()), HeroClass::Knight);
        g.foe = Some(Foe::Garrison(g.world.index_of("Bandit camp")));
        let battle = g.start_battle();
        assert!(battle.is_deploying());
        let view = BattleView::new(battle);
        assert!(!view.battle.is_deploying(), "no deployment step");
        assert!(view.battle.active().is_some(), "the first unit acts at once");
    }

    /// A garrison battle as the screen gets it before its first action.
    fn garrison_battle() -> Battle {
        let mut g = Game::new(Arc::new(Content::builtin()), HeroClass::Knight);
        g.foe = Some(Foe::Garrison(g.world.index_of("Bandit camp")));
        g.start_battle()
    }

    #[test]
    fn the_quick_battle_is_offered_until_someone_acts() {
        let mut g = Game::new(Arc::new(Content::builtin()), HeroClass::Knight);
        g.foe = Some(Foe::Garrison(g.world.index_of("Bandit camp")));
        let mut view = BattleView::new(g.start_battle());
        assert!(view.untouched(), "the deploy screen's moment: Q / Enter for a quick battle");
        let active = view.battle.active().unwrap();
        if view.battle.fighters[active].team == Team::Player {
            view.battle.act_with(active, view.battle.options(active, active)[0]).unwrap();
        } else {
            view.battle.ai_step();
        }
        assert!(!view.untouched(), "once someone acted, Q finishes the rest");
        view.quick_battle();
        assert_ne!(view.battle.outcome(), Outcome::Ongoing);
    }

    fn bandit_camp() -> BattleView {
        let mut g = Game::new(Arc::new(Content::builtin()), HeroClass::Knight);
        g.foe = Some(Foe::Garrison(g.world.index_of("Bandit camp")));
        BattleView::new(g.start_battle())
    }

    #[test]
    fn a_trailer_pace_is_the_watched_pace_of_both_sides() {
        let mut view = bandit_camp();
        assert!(!view.watching(), "the player plays his side until a shot paces it");
        assert_eq!(view.pace(), 1.0);
        view.set_trailer_pace(0.25);
        assert!(view.watching(), "the AI plays both sides on the trailer's screen");
        assert_eq!(view.pace(), 0.25);
        assert!(view.state_line().starts_with("round "), "{}", view.state_line());
    }

    #[test]
    fn the_watched_quick_battle_ends_as_the_instant_one() {
        let mut instant = bandit_camp();
        let mut watched = bandit_camp();
        let mut skipped = bandit_camp();
        instant.quick_battle();
        assert_ne!(instant.battle.outcome(), Outcome::Ongoing);
        // W: the AI plays both sides, move by move as the screen shows them.
        watched.toggle_watch();
        assert!(watched.watching() && !watched.human(Team::Player));
        let mut moves = 0;
        while watched.battle.outcome() == Outcome::Ongoing {
            assert!(watched.ai_move().is_some());
            moves += 1;
        }
        assert_eq!(watched.battle.outcome(), instant.battle.outcome());
        assert_eq!(watched.battle.log, instant.battle.log);
        assert_eq!(watched.battle.player_results(), instant.battle.player_results());
        assert_eq!(watched.battle.player_xp(), instant.battle.player_xp());
        // Watched for a while, then skipped to the end (Q): the same result.
        skipped.toggle_watch();
        for _ in 0..moves / 2 {
            skipped.ai_move();
        }
        skipped.quick_battle();
        assert_eq!(skipped.battle.log, instant.battle.log);
        assert_eq!(skipped.battle.player_results(), instant.battle.player_results());
    }

    /// The input is held back and the frame clock is fixed (`clock::set_shot`): the battle advances in tests.
    fn story_start() {
        set_input_blocked(true);
        crate::ui::clock::set_shot(60);
    }

    /// Razdor package feature fixture: a battle against an army of two knights, with a story whose
    /// `battle_round` moment at `round` runs `then` (its dialog is `"d"`). The view starts at its stop.
    fn story_battle(round: u32, then: Vec<razdor::rules::triggers::Act>) -> (Game, BattleView) {
        use razdor::rules::triggers::{DialogDef, Story, Trigger, When};
        let mut g = Game::new(Arc::new(Content::builtin()), HeroClass::Knight);
        let trig = Trigger { id: "moment".into(), when: When::BattleRound { army: 201, round }, cond: Vec::new(), then, once: true, chance: 100 };
        let dialog = DialogDef { id: "d".into(), title: "t".into(), text: "x".into(), speaker: None, picture: None, scene: false, choices: Vec::new() };
        g.attach_story(Story { triggers: vec![trig], dialogs: vec![dialog], ..Default::default() });
        let knight = razdor::rules::content::UnitId(razdor::pack::aliases::resolve(razdor::pack::refs::DtKind::Unit, "knight").expect("alias"));
        let here = g.tile();
        let at = g.world.map.grid.neighbours(here).find(|&n| g.world.map.passable(n) && g.world.location_at(n).is_none()).unwrap();
        let troops = vec![
            razdor::rules::world::Troop::new(knight, 1, razdor::rules::formation::Slot::new(razdor::rules::formation::Row::Front, 0)),
            razdor::rules::world::Troop::new(knight, 1, razdor::rules::formation::Slot::new(razdor::rules::formation::Row::Front, 1)),
        ];
        let speed = razdor::rules::world::Army::speed_for(0, knight.0);
        g.world.spawn_army(201, at, 4, 5, troops, speed);
        g.foe = Some(Foe::Army(g.world.armies.len() - 1));
        let battle = g.start_battle();
        let stop = g.story_stop_round();
        (g, BattleView::new(battle).with_story_stop(stop))
    }

    /// One frame of the battle without its drawing: the moment is raised, or the battle advances as its
    /// frame does (`advance`, with the layout of an upright window and the fixed frame clock).
    /// Returns the screen a called-off battle leaves for.
    fn story_frame(view: &mut BattleView, g: &mut Game, dialogs: &mut VecDeque<Dialog>) -> Option<Screen> {
        let mut message = None;
        let (held, screen) = view.story_step(g, &mut message, dialogs);
        if screen.is_some() {
            return screen;
        }
        if !held {
            let l = upright(view.battle.formation);
            view.advance(&l);
        }
        view.fx = None;
        None
    }

    const STORY_LIMIT: usize = 100_000;

    /// Plays until the story's moment is raised and its dialogs are read (they are cleared at once).
    fn read_moment(view: &mut BattleView, g: &mut Game, dialogs: &mut VecDeque<Dialog>) {
        let mut raised = false;
        for _ in 0..STORY_LIMIT {
            let before = dialogs.len();
            story_frame(view, g, dialogs);
            raised |= dialogs.len() > before;
            dialogs.clear();
            if raised && !view.story_holds() {
                return;
            }
        }
        panic!("the moment is never raised and read");
    }

    #[test]
    fn a_quick_battle_stops_at_its_round_and_the_moment_is_raised_once() {
        story_start();
        let (mut g, mut view) = story_battle(3, vec![razdor::rules::triggers::Act::Dialog("d".into())]);
        let mut dialogs = VecDeque::new();
        view.quick_battle();
        let (mut raised, mut log_at_round, mut log_at_raise, mut round_at_raise) = (0, None, None, None);
        for _ in 0..STORY_LIMIT {
            if view.battle.round == 3 && log_at_round.is_none() {
                log_at_round = Some(view.battle.log.len());
            }
            let before = dialogs.len();
            story_frame(&mut view, &mut g, &mut dialogs);
            if dialogs.len() > before && raised == 0 {
                raised += 1;
                log_at_raise = Some(view.battle.log.len());
                round_at_raise = Some(view.battle.round);
            }
            dialogs.clear();
            if raised > 0 && !view.story_holds() {
                break;
            }
        }
        assert_eq!(raised, 1, "the moment is raised once");
        assert_eq!(round_at_raise, Some(3), "the battle stands at its round");
        assert_eq!(log_at_round, log_at_raise, "no fighter acted in round 3 before the moment");
    }

    #[test]
    fn a_battle_won_before_its_round_still_raises_the_moment() {
        story_start();
        let (mut g, mut view) = story_battle(50, vec![razdor::rules::triggers::Act::Dialog("d".into())]);
        let mut dialogs = VecDeque::new();
        view.quick_battle();
        let mut raised = None;
        for _ in 0..STORY_LIMIT {
            let before = dialogs.len();
            story_frame(&mut view, &mut g, &mut dialogs);
            if dialogs.len() > before && raised.is_none() {
                raised = Some((view.battle.outcome(), view.battle.round));
            }
            dialogs.clear();
            if raised.is_some() && !view.story_holds() {
                break;
            }
        }
        let (outcome, round) = raised.expect("the moment is raised");
        assert_ne!(outcome, Outcome::Ongoing, "the battle is over at the moment");
        assert!(round < 50, "the battle ended before its round");
    }

    #[test]
    fn a_called_off_battle_leaves_for_the_map_once_the_dialogs_are_read() {
        story_start();
        let (mut g, mut view) = story_battle(3, vec![razdor::rules::triggers::Act::CallOffBattle, razdor::rules::triggers::Act::Dialog("d".into())]);
        let squad = format!("{:?}", g.squad);
        let armies = format!("{:?}", g.world.armies);
        let before = g.world.armies.last().expect("the foe army").ignore_until;
        let mut dialogs = VecDeque::new();
        view.quick_battle();
        let mut screen = None;
        for _ in 0..STORY_LIMIT {
            let s = story_frame(&mut view, &mut g, &mut dialogs);
            if let Some(s) = s {
                assert!(dialogs.is_empty(), "the map comes once the dialogs are read");
                screen = Some(s);
                break;
            }
            if !dialogs.is_empty() {
                assert!(screen.is_none());
                dialogs.clear();
            }
        }
        assert!(matches!(screen, Some(Screen::WorldMap)), "the world map");
        assert_eq!(format!("{:?}", g.squad), squad, "the squad as before");
        // The one change: as after a retreat, the army leaves the hero alone for a while.
        let foe = g.world.armies.last_mut().expect("the foe army");
        assert!(foe.ignore_until > before, "the peace after a call-off");
        foe.ignore_until = before;
        assert_eq!(format!("{:?}", g.world.armies), armies, "the army as before");
        assert!(g.foe.is_none(), "no foe after the call-off");
    }

    #[test]
    fn a_battle_not_called_off_goes_on_as_the_quick_battle_unless_watch_was_turned_off() {
        story_start();
        let (mut g, mut view) = story_battle(3, vec![razdor::rules::triggers::Act::Dialog("d".into())]);
        let mut dialogs = VecDeque::new();
        view.quick_battle();
        read_moment(&mut view, &mut g, &mut dialogs);
        for _ in 0..STORY_LIMIT {
            story_frame(&mut view, &mut g, &mut dialogs);
            if view.battle.outcome() != Outcome::Ongoing {
                break;
            }
        }
        assert_ne!(view.battle.outcome(), Outcome::Ongoing, "the quick battle resumes after the dialogs");

        // With the watch turned off at the stop, the battle does not go on by itself.
        let (mut g, mut view) = story_battle(3, vec![razdor::rules::triggers::Act::Dialog("d".into())]);
        view.quick_battle();
        for _ in 0..STORY_LIMIT {
            story_frame(&mut view, &mut g, &mut dialogs);
            if !dialogs.is_empty() {
                break;
            }
        }
        assert!(!dialogs.is_empty(), "the moment is raised");
        view.toggle_watch();
        for _ in 0..STORY_LIMIT {
            dialogs.clear();
            story_frame(&mut view, &mut g, &mut dialogs);
            if !view.story_holds() {
                break;
            }
        }
        for _ in 0..1000 {
            story_frame(&mut view, &mut g, &mut dialogs);
        }
        assert_eq!(view.battle.outcome(), Outcome::Ongoing, "the battle waits for the player");
        assert!(!view.quick_story, "the quick battle does not go on");
    }

    #[test]
    fn defer_screen_keeps_the_first_screen_except_for_a_story_end() {
        let (_g, mut view) = story_battle(3, Vec::new());
        view.defer_screen(Screen::WorldMap);
        view.defer_screen(Screen::MainMenu);
        assert!(matches!(view.story_next.as_deref(), Some(Screen::WorldMap)), "the first screen waits");
        view.defer_screen(Screen::Victory);
        assert!(matches!(view.story_next.as_deref(), Some(Screen::Victory)), "a story's end replaces it");
    }

    #[test]
    fn without_a_story_there_is_no_stop_and_the_battle_ends_as_before() {
        story_start();
        let mut view = bandit_camp();
        assert!(view.story_stop.is_none());
        view.quick_battle();
        assert_ne!(view.battle.outcome(), Outcome::Ongoing);
    }

    /// «Максимум» thinks on a worker thread: asking never holds the frame, the answer is
    /// played once it comes, and the battle reaches its end.
    #[test]
    fn max_thinks_on_a_worker_and_the_frame_goes_on() {
        use std::time::Duration;
        use web_time::Instant;
        let mut view = bandit_camp();
        view.battle.set_max_ai(true);
        let t0 = Instant::now();
        let mut answered = 0;
        while view.battle.outcome() == Outcome::Ongoing && t0.elapsed() < Duration::from_secs(60) {
            let a = view.battle.active().unwrap();
            if view.human(view.battle.fighters[a].team) {
                assert!(!view.max_plays(), "never for the player's units");
                view.battle.auto_step();
                continue;
            }
            assert!(view.max_plays());
            let t = Instant::now();
            let step = view.ai_move();
            assert!(t.elapsed() < Duration::from_millis(100), "the frame never waits for the search");
            match step {
                Some(_) => answered += 1,
                None => std::thread::sleep(Duration::from_millis(2)),
            }
        }
        assert_ne!(view.battle.outcome(), Outcome::Ongoing);
        assert!(answered > 0);
    }

    /// The 2026-10-18 reports: with «Максимум» chosen, W and Q kept the original's AI on both
    /// sides, so the enemy played worse as soon as the player handed his side over, and the
    /// player's units were played by the original's AI. Now Max plays both sides there: the
    /// watched battle's every unit, and the quick battle on a worker, which ends as
    /// `Battle::max_play_to_end` does and never holds the frame.
    #[test]
    fn max_plays_both_sides_of_the_watched_and_the_quick_battle() {
        use std::time::Duration;
        use web_time::Instant;
        let mut watched = bandit_camp();
        watched.battle.set_max_ai(true);
        watched.toggle_watch();
        assert!(watched.max_plays(), "watching: Max plays the player's units too");
        let mut played = [0; 2];
        let t0 = Instant::now();
        while watched.battle.outcome() == Outcome::Ongoing && t0.elapsed() < Duration::from_secs(120) {
            let team = watched.battle.fighters[watched.battle.active().unwrap()].team;
            assert!(watched.max_plays());
            watched.max_think_ahead();
            match watched.ai_move() {
                Some(_) => played[team.index()] += 1,
                None => std::thread::sleep(Duration::from_millis(2)),
            }
        }
        assert_ne!(watched.battle.outcome(), Outcome::Ongoing);
        assert!(played[0] > 0 && played[1] > 0, "{played:?}");

        let mut quick = bandit_camp();
        quick.battle.set_max_ai(true);
        let mut expected = quick.battle.clone();
        let globals = patch_globals();
        expected.max_play_to_end(MAX_QUICK_BUDGET);
        set_patch_globals(globals);
        let t = Instant::now();
        quick.quick_battle();
        assert!(t.elapsed() < Duration::from_millis(100), "the frame never waits for it");
        assert!(quick.quick.is_some() && quick.battle.outcome() == Outcome::Ongoing);
        let t0 = Instant::now();
        while quick.quick_waits() {
            assert!(t0.elapsed() < Duration::from_secs(120));
            std::thread::sleep(Duration::from_millis(2));
        }
        assert!(quick.quick_played);
        assert_ne!(quick.battle.outcome(), Outcome::Ongoing);
        assert_eq!(quick.battle.log, expected.log);
        assert_eq!(quick.battle.player_results(), expected.player_results());
    }

    #[test]
    fn watching_stops_to_give_the_control_back() {
        let mut view = bandit_camp();
        assert!(!view.watching() && view.human(Team::Player) && !view.human(Team::Enemy));
        assert_eq!(view.pace(), 1.0, "a battle the player plays runs at the normal pace");
        view.toggle_watch();
        assert!(view.watching());
        view.speed = 1;
        view.next_speed();
        assert_eq!(view.pace(), 2.0);
        view.next_speed();
        assert_eq!(view.pace(), 4.0);
        view.next_speed();
        assert_eq!(view.pace(), 1.0, "4x wraps round to 1x");
        view.toggle_watch();
        assert!(!view.watching() && view.human(Team::Player), "W again: the player plays on");
        // A custom battle of AI against AI: stopping takes the side below.
        let battle = bandit_camp().battle;
        let mut view = BattleView::custom(battle, [Control::Ai, Control::Ai]);
        assert!(view.watching() && view.custom);
        view.toggle_watch();
        assert!(view.human(Team::Player) && !view.human(Team::Enemy));
        // Player against player: each side's units are the player's.
        let view = BattleView::custom(bandit_camp().battle, [Control::Player, Control::Player]);
        assert!(view.human(Team::Player) && view.human(Team::Enemy) && !view.watching());
    }

    /// The testkit's `unit` (the lib's test module is invisible to the bin crate): every field
    /// the rules read, as content.rs's testkit builds it.
    fn unit(id: u32, name: &str) -> UnitDef {
        UnitDef {
            id,
            name: name.to_string(),
            description: String::new(),
            icon_index: 0,
            cost: 50,
            cost_multiplier: 100,
            cost_gold_div: 1,
            start_experience: 60,
            level_multiplier: 140,
            hits: 50,
            attack_blow: 0,
            attack_shot: 0,
            magic_power: 0,
            defence_blow: 0,
            defence_shot: 0,
            protect_life: 0,
            protect_death: 0,
            protect_elemental: 0,
            initiative: 10,
            manevres: 1,
            regen: 0,
            vampirism: 0,
            magic: None,
            magic_direction: None,
            nature: Nature::Normal,
            bonus: None,
            surrender: 0,
            upgrades: Vec::new(),
            level_up: StatMods::new(),
            evasion: None,
            min_magic_power: None,
            mana_drain: None,
            always_first: false,
            force_row: 0,
            eternal_maneuvers: false,
            tent_no_buff: false,
            magic_moves: 0,
            ghost_limit: 0,
            extra: BTreeMap::new(),
        }
    }

    fn warrior(id: u32, atk: i32, def: i32) -> UnitDef {
        UnitDef { attack_blow: atk, defence_blow: def, defence_shot: def, ..unit(id, &format!("warrior{id}")) }
    }

    fn bonus(id: u32, b: Bonus, base: UnitDef) -> UnitDef {
        UnitDef { id, bonus: Some(b), ..base }
    }

    /// Beta 1.2.1 content of `units`: the build's rules, the mark rounds at 0 (a mark lasts
    /// to the battle's end).
    fn beta(units: Vec<UnitDef>) -> Arc<Content> {
        let mut opts = GlobalOptions::default();
        opts.build = Build::CommunityBeta121;
        opts.drain_rule = opts.build.drain_rule();
        Arc::new(Content::new(units, vec![], vec![], opts, Formation::WIDE))
    }

    /// The battle of the player's `(id, slot)` list against the enemies': the player's units
    /// first in squad order, then the enemies (the fighter indices), begun.
    fn beta_battle(c: &Arc<Content>, player: &[(u32, Slot)], enemies: &[(u32, Slot)]) -> Battle {
        let squad: Vec<Unit> = player.iter().map(|&(id, s)| Unit::new(c, UnitId(id), s)).collect();
        let p: Vec<_> = squad.iter().enumerate().collect();
        let e: Vec<Unit> = enemies.iter().map(|&(id, s)| Unit::new(c, UnitId(id), s)).collect();
        let mut bt = Battle::new(c.clone(), &p, &e, Team::Player);
        bt.begin();
        bt
    }

    /// Makes `id` the active fighter by skipping others (fails after a while).
    fn turn_of(bt: &mut Battle, id: usize) {
        for _ in 0..200 {
            if bt.active() == Some(id) {
                return;
            }
            bt.skip();
        }
        panic!("fighter {id} never gets a turn");
    }

    /// The player's Control warrior takes an enemy over (beta: 0x47a6813): the marked enemy
    /// unit is the player's to play — it strikes its own side within the melee's reach
    /// (0x47a610c), steps on its own side's grid and passes like any player's unit.
    #[test]
    fn the_players_control_takes_an_enemy_over() {
        // The Control warrior (30/5) beside the enemy punching bag (200 hits, 3 actions);
        // the second enemy stands within the melee's reach of both.
        let c = beta(vec![bonus(10, Bonus::Control, warrior(10, 30, 5)), UnitDef { hits: 200, manevres: 3, ..warrior(18, 10, 0) }, warrior(19, 1, 0)]);
        let mut view = BattleView::new(beta_battle(&c, &[(10, Slot::new(Row::Front, 2))], &[(18, Slot::new(Row::Front, 1)), (19, Slot::new(Row::Front, 2))]));
        // The warrior's initiative (11, the player's +1) takes turn 1; its blow marks the enemy.
        assert_eq!(view.battle.active(), Some(0));
        view.battle.act(1).unwrap();
        turn_of(&mut view.battle, 1);
        assert_eq!(view.battle.commander(1), Some(Team::Player), "the mark gives the side");
        assert!(view.human_plays(1), "the player plays the marked enemy unit");
        // The click on the second enemy's card acts: its own side within the melee's reach.
        assert_eq!(view.battle.options(1, 2), vec![ActionKind::Melee]);
        view.battle.act_with(2, ActionKind::Melee).unwrap();
        assert!(view.battle.fighters[2].hp < 50, "the blow on its own side lands");
        // The click on an empty cell of its own side moves it (the enemy grid keeps the
        // wide row's blocks); the click on its own card, with no option, passes.
        assert!(view.battle.moves(1).contains(&Slot::new(Row::Front, 0)));
        view.battle.move_active(Slot::new(Row::Front, 0)).unwrap();
        assert!(view.battle.options(1, 1).is_empty(), "its own card offers nothing");
        view.battle.pass();
        assert_eq!(view.battle.fighters[1].actions, 0, "its last action ends the turn");
        assert_eq!(view.battle.active(), Some(2), "the second enemy takes the turn");
    }

    /// «Максимум» plays a marked unit whoever its side is: the look-ahead and the move ask the
    /// same thinker, so the move comes (also where no side is the computer's).
    #[test]
    fn max_plays_an_amok_unit_where_the_player_plays_both_sides() {
        let c = beta(vec![warrior(90, 1, 0), bonus(91, Bonus::Amok, warrior(91, 30, 5))]);
        for control in [[Control::Player, Control::Ai], [Control::Player, Control::Player]] {
            let mut bt = beta_battle(&c, &[(90, Slot::new(Row::Front, 2))], &[(91, Slot::new(Row::Front, 1))]);
            bt.set_max_ai(true);
            let mut view = BattleView::custom(bt, control);
            turn_of(&mut view.battle, 1);
            view.battle.act(0).unwrap();
            turn_of(&mut view.battle, 0);
            assert!(view.max_plays());
            assert_eq!(view.max_side(), Some(Team::Player), "the side the unit stands on");
            let end = std::time::Instant::now() + std::time::Duration::from_secs(20);
            loop {
                view.max_think_ahead();
                if view.max_move().is_some() {
                    break;
                }
                assert!(std::time::Instant::now() < end, "the move never comes");
                std::thread::sleep(std::time::Duration::from_millis(2));
            }
        }
    }

    /// An Amok mark belongs to no side (beta: 0x47a6813): the computer plays the marked unit,
    /// even where the player plays both sides.
    #[test]
    fn an_amok_mark_belongs_to_no_side() {
        // The Amok warrior (30/5) marks the weak bystander with its blow (0x47a6531).
        let c = beta(vec![warrior(90, 1, 0), bonus(91, Bonus::Amok, warrior(91, 30, 5))]);
        let marked = |control: [Control; 2]| {
            let mut view = BattleView::custom(beta_battle(&c, &[(90, Slot::new(Row::Front, 2))], &[(91, Slot::new(Row::Front, 1))]), control);
            turn_of(&mut view.battle, 1);
            view.battle.act(0).unwrap();
            assert_eq!(view.battle.commander(0), None, "an Amok unit has no side");
            view
        };
        let view = marked([Control::Player, Control::Ai]);
        assert!(view.human(Team::Player), "the player plays his side");
        assert!(!view.human_plays(0), "the computer plays the marked unit");
        let view = marked([Control::Player, Control::Player]);
        assert!(view.human(Team::Player) && view.human(Team::Enemy));
        assert!(!view.human_plays(0), "not even where the player plays both sides");
    }

    /// A Control mark gives the side of the unit that marked it (beta: 0x47a6813): the
    /// player's unit under the enemy's Control is the enemy's to play.
    #[test]
    fn the_enemys_control_takes_the_players_unit_over() {
        let c = beta(vec![warrior(90, 1, 0), bonus(91, Bonus::Control, warrior(91, 30, 5))]);
        let mut view = BattleView::new(beta_battle(&c, &[(90, Slot::new(Row::Front, 2))], &[(91, Slot::new(Row::Front, 1))]));
        assert!(view.human_plays(0), "unmarked, the player plays his own unit");
        turn_of(&mut view.battle, 1);
        view.battle.act(0).unwrap();
        assert_eq!(view.battle.commander(0), Some(Team::Enemy), "the mark gives the marker's side");
        assert!(!view.human_plays(0), "the enemy's AI plays it now");
    }

    /// Without a mark every unit is played by its own side (beta: 0x47a6813): the screen
    /// behaves as before the beta's marks.
    #[test]
    fn without_a_mark_every_unit_is_played_by_its_own_side() {
        let c = beta(vec![warrior(10, 30, 5), warrior(11, 20, 0), warrior(18, 10, 0), warrior(19, 10, 0)]);
        let armies = || beta_battle(&c, &[(10, Slot::new(Row::Front, 2)), (11, Slot::new(Row::Back, 2))], &[(18, Slot::new(Row::Front, 1)), (19, Slot::new(Row::Front, 2))]);
        let view = BattleView::new(armies());
        for (id, f) in view.battle.fighters.iter().enumerate() {
            assert_eq!(view.human_plays(id), view.human(f.team), "fighter {id}");
        }
        let view = BattleView::custom(armies(), [Control::Player, Control::Player]);
        for (id, _) in view.battle.fighters.iter().enumerate() {
            assert!(view.human_plays(id), "both sides are the player's in a custom battle");
        }
    }

    /// РК1's ruins (`rk1-day1.jsonl` to step 29): the militia's blow on the swordsman at
    /// 2:1:2 is answered by a counterblow, so the action plays twice as long, the second half
    /// the swordsman's lunge back and the effect on the militia (interface.md §12).
    #[test]
    fn a_counterblow_adds_the_slide_back_and_the_effect_on_the_actor() {
        use razdor::difftest::{parse_actions, Runner, Source};
        let Some(dir) = std::env::var_os(razdor::dt::install::ENV_VAR) else { return };
        let dt = razdor::dt::install::DtInstall::load(std::path::Path::new(&dir)).unwrap();
        let actions = parse_actions(include_str!("../../tools/difftest/rk1-day1.jsonl")).unwrap();
        let mut r = Runner::new(Source::Install(&dt));
        for a in &actions[..30] {
            r.apply(a).unwrap();
        }
        let (_, Some(mut b), _) = r.into_view().unwrap() else { panic!("no battle at step 29") };
        let actor = b.active().unwrap();
        let target = b.at(Team::Enemy, Slot::new(Row::Front, 1)).unwrap();
        let kind = b.options(actor, target)[0];
        let before = b.fighters.clone();
        let hit = b.act_with(target, kind).unwrap();
        let mut fx = Fx::act(&b, actor, hit, 200.0, before);
        assert!(matches!(fx.kind, FxKind::Act { echo: Some(Echo::Counter), .. }));
        // Without the Community setting: a 360 ms slide, a 350 ms effect, twice.
        assert!((fx.duration() - 2.0 * (0.36 + 0.35)).abs() < 1e-5, "{}", fx.duration());
        assert!(!fx.echoing());
        fx.t = 0.36 + 0.35 + 0.01;
        assert!(fx.echoing());
    }

    /// A counterblow's whole action is applied before its animation, so a side that gives up
    /// after the counterblow's kill has its other units already at 0 HP. Their cards must stay
    /// as they were until the echo (the counterblow on the actor) has played, then leave; the
    /// target's card follows its own effect as before.
    #[test]
    fn units_a_counterblow_routs_leave_after_its_kill_plays() {
        let view = bandit_camp();
        let before = view.battle.fighters.clone();
        assert!(before.len() >= 3 && before[2].alive(), "the bandit camp has a third unit alive");
        let (actor, target, bystander) = (0, 1, 2);
        let hit = Hit { target, kind: ActionKind::Melee, amount: 10, buff: razdor::rules::battle::Buff::default(), killed: false, counter: Some(10), actor_died: true, splash: Vec::new() };
        let mut fx = Fx {
            actor,
            kind: FxKind::Act { hit, echo: Some(Echo::Counter), slide: 0.36, effect: 0.35, cued: false, echo_cued: false },
            t: 0.0,
            before,
        };
        let (first, end) = (fx.marks().0, fx.duration());
        fx.t = first - 0.01;
        assert!(fx.shown(bystander).is_some(), "the first effect is still playing");
        fx.t = first + 0.01;
        assert!(fx.shown(bystander).is_some_and(Fighter::alive), "the bystander waits for the counterblow's kill");
        assert!(fx.shown(target).is_none(), "the target shows its own effect as it ends");
        fx.t = end - 0.01;
        assert!(fx.shown(bystander).is_some(), "still waiting at the echo's end");
        fx.t = end;
        assert!(fx.shown(bystander).is_none(), "the bystander leaves once the echo has played");
    }

    /// The bandit camp: a damaging blow's target keeps its HP on its card until the blow's
    /// effect on it ends, then shows the damage (interface.md §12, step 5).
    #[test]
    fn a_blow_shows_on_the_target_as_its_effect_ends() {
        let mut view = bandit_camp();
        let (actor, hit, before) = loop {
            assert_eq!(view.battle.outcome(), Outcome::Ongoing, "no blow before the end");
            let before = view.battle.fighters.clone();
            if let Some(Step::Act { actor, hit }) = view.battle.auto_step() {
                if hit.amount > 0 && matches!(hit.kind, ActionKind::Melee | ActionKind::Shot | ActionKind::Strike) {
                    break (actor, hit, before);
                }
            }
        };
        let target = hit.target;
        let was = before[target].hp;
        assert!(view.battle.fighters[target].hp < was);
        view.fx = Some(Fx::act(&view.battle, actor, hit, 200.0, before));
        assert_eq!(view.fighter(target).hp, was, "the slide: not hit yet");
        let first = view.fx.as_ref().unwrap().marks().0;
        view.fx.as_mut().unwrap().t = first - 0.01;
        assert_eq!(view.fighter(target).hp, was, "the effect plays");
        view.fx.as_mut().unwrap().t = first;
        assert_eq!(view.fighter(target).hp, view.battle.fighters[target].hp, "the effect is over");
    }

    /// The bandit camp: a blow's effect plays in the cell its card is shown in. The fighters
    /// before the action have the target in the back row, the current ones in the front (as
    /// after a back row steps forward): the effect and the card stay in the back row until the
    /// effect ends, then move to the front.
    #[test]
    fn an_effect_plays_in_the_cell_its_card_is_shown_in() {
        let mut view = bandit_camp();
        let (actor, hit, mut before) = loop {
            assert_eq!(view.battle.outcome(), Outcome::Ongoing, "no blow before the end");
            let before = view.battle.fighters.clone();
            if let Some(Step::Act { actor, hit }) = view.battle.auto_step() {
                if hit.amount > 0 {
                    break (actor, hit, before);
                }
            }
        };
        let target = hit.target;
        let back = Slot::new(Row::Back, 0);
        let front = Slot::new(Row::Front, 0);
        before[target].slot = back;
        view.battle.fighters[target].slot = front;
        view.fx = Some(Fx::act(&view.battle, actor, hit, 200.0, before));
        let first = view.fx.as_ref().unwrap().marks().0;
        view.fx.as_mut().unwrap().t = first - 0.01;
        assert_eq!(view.fighter(target).slot, back, "the card is shown in the back row");
        assert_eq!(shown_cell(view.fx.as_ref(), &view.battle.fighters, target).slot, back);
        view.fx.as_mut().unwrap().t = first;
        assert_eq!(view.fighter(target).slot, front, "the effect is over: the card moves");
    }

    #[test]
    fn the_end_shows_once_no_animation_plays() {
        assert!(!end_shows(Outcome::Ongoing, false));
        assert!(!end_shows(Outcome::Ongoing, true));
        assert!(!end_shows(Outcome::Victory, true), "the killing blow still plays");
        assert!(!end_shows(Outcome::Defeat, true));
        assert!(end_shows(Outcome::Victory, false));
        assert!(end_shows(Outcome::Defeat, false));
    }

    /// The bandit camp played to its last blow: while that blow's slide and effect play, the
    /// strip keeps the blow's line and the window its close button; "The battle is over" and
    /// the result follow as the animation ends (Battle_Step 0x4c57bc → 0x4c50ec, run at
    /// 0x4b0135 as the effect ends).
    #[test]
    fn the_battle_is_over_only_after_the_last_blow_plays() {
        let mut view = bandit_camp();
        let (actor, hit, before) = loop {
            assert_eq!(view.battle.outcome(), Outcome::Ongoing, "the battle ends on a blow");
            let before = view.battle.fighters.clone();
            match view.battle.auto_step() {
                Some(Step::Act { actor, hit }) if view.battle.outcome() != Outcome::Ongoing => break (actor, hit, before),
                Some(_) => {}
                None => panic!("the battle stopped"),
            }
        };
        assert!(hit.killed, "the last blow kills");
        view.note_log();
        view.fx = Some(Fx::act(&view.battle, actor, hit, 200.0, before));
        let over = tr("The battle is over");
        for t in [0.0, 0.2, view.fx.as_ref().unwrap().duration() - 0.01] {
            view.fx.as_mut().unwrap().t = t;
            assert!(!view.end_shown(), "at {t} s the blow still plays");
            assert_ne!(view.strip_text(false, &[], &[]).0, over);
        }
        view.fx = None;
        assert!(view.end_shown());
        assert_eq!(view.strip_text(false, &[], &[]).0, over);
    }

    #[test]
    fn slides_and_effects_take_the_originals_time() {
        assert_eq!(slide_secs(100.0, None), 0.18);
        assert_eq!(slide_secs(400.0, Some(0.0)), 0.5, "the Community cap at speed 0");
        assert_eq!(slide_secs(400.0, Some(50.0)), 0.25);
        assert_eq!(effect_secs(None), 0.35);
        assert_eq!(effect_secs(Some(0.0)), 0.3);
        assert_eq!(move_secs(96.0), 0.067, "a card's slide to the next cell");
        assert_eq!(move_secs(400.0), 0.2, "capped at 200 ms");
        assert_eq!(slide_sprite(ActionKind::Shot, Team::Enemy), "army-3");
    }

    #[test]
    fn xp_card_sign_respects_dont_remind() {
        assert!(sign_after(3, true, false));
        assert!(!sign_after(3, true, true), "the switched-off sign stays hidden");
        assert!(!sign_after(4, true, true), "a level gained in this battle keeps it hidden");
        assert!(!sign_after(1, true, false), "first level: no sign");
        assert!(!sign_after(3, false, false), "no next type: no sign");
    }

    /// A hit's strength grows with its share of the max HP, a kill adds more, and no damage
    /// is no shake.
    #[test]
    fn a_hits_strength_grows_with_its_share_and_a_kill() {
        assert_eq!(hit_strength(0, 10, true), 0.0, "no damage, no shake");
        let small = hit_strength(1, 100, false);
        let half = hit_strength(5, 10, false);
        assert!(SHAKE_BASE < small && small < half, "{small} {half}");
        assert!(hit_strength(3, 10, true) > hit_strength(3, 10, false), "a kill shakes more");
        assert_eq!(hit_strength(50, 10, true), SHAKE_CAP, "capped");
        assert_eq!(hit_strength(10, 0, false), hit_strength(10, 1, false), "a max HP of 0 counts as 1");
    }

    /// At 1080p a small hit moves the field a pixel or two, the strongest about six.
    #[test]
    fn the_strongest_shake_is_about_six_pixels_at_1080p() {
        let max_px = 1080.0 * SHAKE_FRAC;
        let mut small = Shake::default();
        small.hit(hit_strength(2, 100, false), 0.2);
        assert!(small.offset(max_px).abs().max_element() <= 2.0, "{}", small.offset(max_px));
        let mut strong = Shake::default();
        strong.hit(hit_strength(10, 10, true), 0.2);
        let moved = strong.offset(max_px);
        assert!(moved.abs().max_element() <= max_px + 1e-3, "{moved}");
        assert!(moved.length() > 0.6 * max_px, "{moved}");
    }

    /// The shake decays to nothing over its length, and its offset depends on the time only:
    /// the same at any frame rate.
    #[test]
    fn the_shake_decays_and_does_not_depend_on_the_frame_rate() {
        let mut s = Shake::default();
        s.hit(1.0, 0.2);
        let start = s.strength();
        s.step(0.1);
        assert!(0.0 < s.strength() && s.strength() < start);
        s.step(0.1);
        assert_eq!(s.strength(), 0.0, "gone at its length");
        assert_eq!(s.offset(6.0), Vec2::ZERO);
        let (mut a, mut b) = (Shake::default(), Shake::default());
        a.hit(0.7, 0.2);
        b.hit(0.7, 0.2);
        for _ in 0..3 {
            a.step(0.05);
        }
        b.step(0.15);
        assert!((a.offset(6.0) - b.offset(6.0)).length() < 1e-5);
    }

    /// Hits that land together add up, to the cap at most; a new hit starts the decay over.
    #[test]
    fn hits_together_add_up_and_are_capped() {
        let mut s = Shake::default();
        s.hit(0.6, 0.2);
        s.hit(0.6, 0.2);
        assert_eq!(s.strength(), SHAKE_CAP, "two hits together: capped");
        let mut s = Shake::default();
        s.hit(0.3, 0.2);
        s.hit(0.3, 0.2);
        assert!((s.strength() - 0.6).abs() < 1e-6);
        s.step(0.1);
        s.hit(0.1, 0.2);
        assert!((s.strength() - 0.25).abs() < 1e-6, "{}", s.strength());
    }

    /// A faster animation shortens the shake, no shorter than its floor.
    #[test]
    fn a_faster_animation_shortens_the_shake() {
        assert_eq!(shake_secs(None), SHAKE_SECS);
        assert_eq!(shake_secs(Some(99.0)), SHAKE_MIN_SECS, "an effect of 3 ms: the floor");
        assert!(SHAKE_MIN_SECS < shake_secs(Some(50.0)) && shake_secs(Some(50.0)) < SHAKE_SECS);
    }

    /// A blow shakes the field only with the setting on, a kill more than a hit that leaves its
    /// target standing, and a heal, a blessing or a curse not at all.
    #[test]
    fn a_blow_shakes_the_field_only_with_the_setting_on() {
        let mut view = bandit_camp();
        let (actor, hit) = loop {
            assert_eq!(view.battle.outcome(), Outcome::Ongoing, "no blow before the end");
            if let Some(Step::Act { actor, hit }) = view.battle.auto_step() {
                if hit.amount > 0 && deals_damage(hit.kind) {
                    break (actor, hit);
                }
            }
        };
        let hit = Hit { counter: None, ..hit };
        let mut shake = Shake::default();
        set_hit_shake(false);
        feel(&mut shake, &view.battle, actor, &hit, true, true, 0.2);
        assert_eq!(shake.strength(), 0.0, "the setting is off");
        set_hit_shake(true);
        feel(&mut shake, &view.battle, actor, &hit, true, false, 0.2);
        assert!(shake.strength() > 0.0, "the blow shakes");
        let (mut calm, mut hard) = (Shake::default(), Shake::default());
        feel(&mut calm, &view.battle, actor, &Hit { killed: false, ..hit.clone() }, true, false, 0.2);
        feel(&mut hard, &view.battle, actor, &Hit { killed: true, ..hit.clone() }, true, false, 0.2);
        assert!(hard.strength() >= calm.strength(), "a kill shakes more");
        let mut none = Shake::default();
        feel(&mut none, &view.battle, actor, &Hit { kind: ActionKind::Heal, ..hit.clone() }, true, false, 0.2);
        assert_eq!(none.strength(), 0.0, "a heal does not shake");
        set_hit_shake(false);
    }

    /// The field takes the offset only with the setting on; the strip and the window never do.
    #[test]
    fn the_field_takes_the_shake_only_with_the_setting_on() {
        let mut view = bandit_camp();
        view.shake.hit(1.0, 0.2);
        set_hit_shake(false);
        assert_eq!(view.shake_offset(6.0), Vec2::ZERO);
        set_hit_shake(true);
        assert_ne!(view.shake_offset(6.0), Vec2::ZERO);
        set_hit_shake(false);
    }

    #[test]
    fn a_battle_begins_as_its_window_opens_with_no_arrangement() {
        // Before 1607 and after: the first click, key or auto-play is an action; nothing waits for a first press.
        let view = BattleView::new(garrison_battle());
        assert!(!view.battle.is_deploying(), "the battle begins at once");
        assert!(view.battle.active().is_some(), "the first unit acts at once");
    }

    #[test]
    fn retreat_is_offered_at_any_moment_of_a_battle_the_game_allows_it() {
        assert!(BattleView::new(garrison_battle()).with_retreat(true).retreat_offered());
        assert!(!BattleView::new(garrison_battle()).with_retreat(false).retreat_offered());
        assert!(!BattleView::new(garrison_battle()).retreat_offered(), "a battle the game gave no retreat");
    }
}
