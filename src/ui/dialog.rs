//! Modal message windows in the original's style: a title bar, a parchment text box, a row
//! of resource icons and an OK button (video notes §5: the noon report, the victory window,
//! story and quest dialogs). A scenario question has Yes and No instead of OK.

use crate::ui::input::{is_mouse_button_down, is_mouse_button_pressed};
use macroquad::prelude::*;

use razdor::i18n::tr;
use razdor::rules::battle::Team;
use razdor::trf;
use razdor::rules::content::{ItemId, UnitId};
use razdor::rules::game::{BattleResult, DayReport, Game};

use super::assets::Assets;
use super::chrome;
use super::widgets::*;

const MARBLE_EDGE: Color = Color::new(0.38, 0.58, 0.46, 1.0);
pub const MANA: Color = Color::new(0.55, 0.72, 1.0, 1.0);
/// The captions of the event window's icon rows and resources: the original's green font
/// ae249c, Benguiat less (100, 0, 100).
const CAPTION: Color = Color::new(155.0 / 255.0, 1.0, 155.0 / 255.0, 1.0);

/// The noon report's resource labels. Deviation (the owner's decision, 2026-10-19, a
/// player's request): the gold in yellow, the magic in blue, the income in green and the wages
/// in red, all four of about the same brightness; the original draws all four in the green
/// ae249c ([`CAPTION`]).
fn report_label_ink(r: Resource) -> Color {
    match r {
        Resource::Gold => Color::from_rgba(250, 222, 90, 255),
        Resource::Mana => Color::from_rgba(150, 215, 255, 255),
        Resource::Wages => Color::from_rgba(255, 170, 150, 255),
        _ => CAPTION,
    }
}

/// The height of one row of the noon report's labels, in the original's pixels: the label's
/// baseline 18 under the row's top and its icon 62 (70 across), the next row 104 lower.
const REPORT_ROW: f32 = 104.0;

/// Where the noon report's `n` labels stand in the box from `x` over `w`, at `cy` and scale `o`,
/// in rows of `cols` (one row: `cols == n`): each label's centre x and its baseline y (whole
/// pixels). A row's labels share its baseline, and no label sits lower than the one before it
/// in its row; the next row is [`REPORT_ROW`] lower. A short last row is centred in the box.
fn report_label_grid(n: usize, cols: usize, x: f32, w: f32, o: f32, cy: f32) -> Vec<(f32, f32)> {
    (0..n)
        .map(|i| {
            let (row, col) = (i / cols, i % cols);
            let k = (n - row * cols).min(cols);
            let step = (w - 60.0 * o) / k as f32;
            let cx = x + 30.0 * o + step * (col as f32 + 0.5);
            (cx, (cy + row as f32 * REPORT_ROW * o + 18.0 * o).round())
        })
        .collect()
}

/// The noon report's labels per row: Razdor's phone choice (the owner's request), a phone held
/// upright (`window_layout::portrait`) stacks more than two of them in rows of two, the box too
/// narrow for four in one row. Every other window, and a report of at most two, is one row as
/// the original's (0x4a9d29..0x4a9d74).
fn report_label_cols(report: bool, portrait: bool, n: usize) -> usize {
    if report && portrait && n > 2 { 2 } else { n.max(1) }
}

/// The rows the resource labels take: [`report_label_cols`] labels to a row.
fn report_label_rows(report: bool, portrait: bool, n: usize) -> usize {
    if n == 0 { 0 } else { n.div_ceil(report_label_cols(report, portrait, n)) }
}

/// A resource icon with its label.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Resource {
    Gold,
    Mana,
    Income,
    Wages,
    Experience,
}

/// A picture beside the text: a unit's portrait, or an event's own image.
#[derive(Clone, Debug)]
pub enum Picture {
    Unit(UnitId),
    Image(Texture2D),
    /// The original's event picture (the record's +0xa7, 0x4a9d88 / 0x4d1679): at its own
    /// size left of the text box, framed by a 1 px line; the box moves right by its width
    /// plus 14 and is at least as tall as it, the text centred in it (the village offers).
    Side(Texture2D),
    /// The defeat or victory still (`Stnd-1`, `Stnd-2`): in the place of [`Picture::Side`],
    /// drawn with its own alpha and no frame line (0x4d1686 → 0x476a3c).
    Still(Texture2D),
}

/// How the player closed a dialog.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Close {
    Ok,
    Yes,
    No,
    /// The defeat report's «Загрузить последнее сохранение» (Razdor's, the owner's request).
    LoadLast,
}

#[derive(Clone, Debug)]
pub struct Dialog {
    pub resource_report: bool,
    pub title: String,
    pub text: Vec<String>,
    /// The event's own text, read as the original's markup (0x4a9d88 → 0x48e438): drawn
    /// instead of [`Dialog::text`], line by line with its fonts, centred or justified.
    pub marked: Option<String>,
    /// Resource icons with a caption such as "Gold + 30".
    pub resources: Vec<(Resource, String)>,
    pub items: Vec<ItemId>,
    /// Spells the event teaches (shown as their pictures under «Выучены новые заклинания:»).
    pub spells: Vec<u32>,
    /// The item or spell a press on its icon shows while the button is held (0x4c1fec,
    /// 0x4c2048): (a spell, its id, where the press was).
    pub preview: std::cell::Cell<Option<(bool, u32, Vec2)>>,
    /// An extra line in blue (system notices).
    pub notice: Option<String>,
    /// The scenario event this dialog shows, if any.
    pub event: Option<u16>,
    /// The event's yes/no question: the dialog has Yes and No buttons.
    pub question: bool,
    /// The question is a village's offer (0x4aca80): its answer goes to the village
    /// (`building_view::answer_offer`), not to the event engine.
    pub offer: bool,
    /// Both the village's offer and its result use the same scaled picture/text layout.
    pub village_event: bool,
    pub picture: Option<Picture>,
    /// Razdor's package scene (`scene = true`, with its picture): the picture on top at up to twice
    /// its size, shrunk to fit the screen, the text under it full-width, then OK. No picture: the
    /// ordinary window.
    pub scene: bool,
    /// A caption under the picture, centred on it: the leader of the army an event was met on
    /// (`story::leader_caption`, Razdor's option). At most three lines, the picture's width.
    pub caption: Option<String>,
    /// Units that joined / left the army.
    pub joined: Vec<UnitId>,
    pub left: Vec<UnitId>,
    /// Artifacts the event took from the player, as the window's lost row shows them (only
    /// the ones really held: `EventOutcome::ItemsLost`, 0x4a8fe5).
    pub lost: Vec<ItemId>,
    /// It is shown in the original's event window, which opens with a chord (a draw of the
    /// game's generator, 0x4d15d0): the events' dialogs, the victory box and the noon report.
    pub chord: bool,
    /// Its opening sound has played.
    pub cued: bool,
    /// Not shown before this clock time (seconds, `get_time`): the won battle's report comes
    /// 250 ms after the battle screen closes (the chained step 0x4af658).
    pub not_before: Option<f64>,
    /// Drawn in the original's defeat look (the event window's mode 2, 0x4a8ae8 / 0x4ed458):
    /// the red marble; its OK ends the game for the main menu (0x4c206c → 0x4bfb34).
    pub defeat: bool,
    /// The plain defeat report has a save to load: its «Загрузить последнее сохранение» is
    /// enabled (Razdor's, the owner's request; the caller looks at the save folder once, when
    /// it shows the report).
    pub load_last: bool,
    /// Razdor's package feature: the window of a package story's ending (`package_victory`); its
    /// OK goes to the main menu (or the studio).
    pub package_end: bool,
    /// Razdor's package feature: the id of the package story's dialog this window shows (set for
    /// the windows `story::package_dialog` makes). Its answer goes to `Game::answer_story_dialog`.
    pub package: Option<String>,
    /// The choice ids of that dialog, in the story's order: Yes is the first, No the second
    /// (`story::package_answer`). Empty for a plain «OK» window.
    pub package_choices: Vec<String>,
    /// The launch's «Продолжить игру?» (`session`): a question whose Yes loads the session slot
    /// (`App::check_session`); not a scenario question.
    pub resume: bool,
    /// The first text line shown when the text is taller than the screen allows (Razdor's
    /// scrolling: the wheel over the text, the arrow and page keys).
    pub scroll: std::cell::Cell<usize>,
    /// A key that closes it went down while it was shown: its release presses OK (0x4cd558).
    /// A key already held as it opened does nothing (0x47f358).
    pub key_down: std::cell::Cell<bool>,
    /// The first pixel shown of the rewards when they are taller than the room under the text
    /// on a phone (Razdor's scrolling, see [`phone_fit`]).
    pub rewards_scroll: std::cell::Cell<f32>,
}

impl Dialog {
    pub fn new(title: impl Into<String>) -> Dialog {
        Dialog {
            resource_report: false,
            package_end: false,
            package: None,
            package_choices: Vec::new(),
            title: title.into(),
            text: Vec::new(),
            marked: None,
            resources: Vec::new(),
            items: Vec::new(),
            spells: Vec::new(),
            preview: std::cell::Cell::new(None),
            notice: None,
            event: None,
            question: false,
            offer: false,
            village_event: false,
            picture: None,
            scene: false,
            caption: None,
            joined: Vec::new(),
            left: Vec::new(),
            lost: Vec::new(),
            chord: false,
            cued: false,
            not_before: None,
            defeat: false,
            load_last: false,
            resume: false,
            scroll: std::cell::Cell::new(0),
            key_down: std::cell::Cell::new(false),
            rewards_scroll: std::cell::Cell::new(0.0),
        }
    }

    /// It still waits for its time ([`Dialog::not_before`]) at clock `now`.
    pub fn waiting(&self, now: f64) -> bool {
        self.not_before.is_some_and(|t| now < t)
    }

    /// Adds a line to the blue notice.
    pub fn add_notice(&mut self, line: &str) {
        self.notice = Some(match self.notice.take() {
            Some(n) => format!("{n}   {line}"),
            None => line.to_string(),
        });
    }

    /// The 12:00 report, the event window's slot after the victory's (0x4a9d1e..0x4a9d74):
    /// titled `[Event] ResourceTitle` (0x4ab12c), the text `[Event] ResourceReport`
    /// (0x4ab0d4) in the plain tint (font ae24a0) and, when the gold and the income do not
    /// cover the wages, an empty row and `[Event] ResourceFail` (0x4ab0ec) in the orange one
    /// (ae24a4); then the gold, mana, income and wages, the ones that are 0 left out
    /// ([`report_resources`]).
    /// Razdor's own lines (the mana paid to elementals, who left) follow in the plain tint.
    pub fn day_report(game: &Game, r: &DayReport) -> Dialog {
        use razdor::i18n::n_;
        let ini = |key: &str, ours: &'static str| {
            super::chrome::ui_text("Event", key).filter(|_| razdor::i18n::lang() == razdor::i18n::Lang::Ru).unwrap_or_else(|| tr(ours).to_string())
        };
        let plain = |s: String| s.chars().filter(|c| !matches!(c, '*' | '|' | '@' | '^')).collect::<String>();
        let mut d = Dialog::new(ini("ResourceTitle", n_("Report on resources, income and expenses")));
        d.resource_report = true;
        // The original shows it in the event window, which opens with its chord.
        d.chord = true;
        let mut text = format!("^{}", plain(ini("ResourceReport", n_("The report shows your gold, the daily income of your castles and the wages paid to your army."))));
        if r.gold + r.income < r.wages {
            text.push_str(&format!("\r\n\r\n^@{}", plain(ini("ResourceFail", n_("Your gold and income do not cover the wages.")))));
        }
        if r.mana_wages > 0 {
            text.push_str(&format!("\r\n^{}", trf!("Mana today: - {paid} paid to elementals.", paid = r.mana_wages)));
        }
        if !r.deserted.is_empty() {
            let names: Vec<&str> = r.deserted.iter().map(|&u| game.content.unit(u).name.as_str()).collect();
            text.push_str(&format!("\r\n^{}", trf!("Left the army unpaid: {names}.", names = names.join(", "))));
        }
        d.marked = Some(text);
        d.resources = report_resources(r.gold, r.mana_total, r.income, r.wages);
        if r.unpaid > 0 {
            d.add_notice(&trf!("{n} unpaid units refuse to fight until they are paid.", n = r.unpaid));
        }
        d
    }

    /// The report after the army was lost (events.md §11, 0x4c527d / 0x4906eb set the defeat
    /// mark 0xae6d23, the chained step 0x4af658 opens the battle-report slot): the event window
    /// in its defeat look, titled `[Event] DefeatTitle`, the `Stnd-1` picture at its side
    /// (0x674958, loaded at 0x4dc871; 0x4aa1ac), and two centred texts: `[Event] Defeat` in
    /// the plain tint (font ae24a0), an empty row, `[Event] DefeatInfo` in the orange one
    /// (ae24a4; 0x4aa76c). The texts are drawn as typed, their marks taken out. OK goes to the
    /// main menu (0x4c206c with the defeat mark → 0x4bfb34). Razdor's, the owner's request: next to
    /// it «Загрузить последнее сохранение» (`load_last`: a save exists); the OK is then
    /// «Выйти в главное меню».
    pub fn defeat(load_last: bool) -> Dialog {
        let ini = |key: &str, ours: &'static str| {
            super::chrome::ui_text("Event", key).filter(|_| razdor::i18n::lang() == razdor::i18n::Lang::Ru).unwrap_or_else(|| tr(ours).to_string())
        };
        let plain = |s: String| s.chars().filter(|c| !matches!(c, '*' | '|' | '@' | '^')).collect::<String>();
        let mut d = Dialog::new(ini("DefeatTitle", razdor::i18n::n_("Defeat in battle!")));
        let lost = plain(ini("Defeat", razdor::i18n::n_("Your enemy proved stronger than your army, and you lost this battle.")));
        let info = plain(ini("DefeatInfo", razdor::i18n::n_("You let your hero perish, and the game on this scenario cannot go on.")));
        d.marked = Some(format!("^{lost}\r\n\r\n^@{info}"));
        d.picture = super::chrome::win_ugs("Stnd-1").map(Picture::Still);
        d.chord = true;
        d.defeat = true;
        d.load_last = load_last;
        d
    }

    /// Razdor's package feature: the window of a package story's `victory` (the original's victory
    /// picture `Stnd-2`, as a scenario's ending shows it). `words` are the map's title and its
    /// `[victory]` message, when it has one: they replace the stock title, which speaks of an enemy.
    /// Its OK goes to the main menu.
    pub fn package_victory(words: Option<(String, String)>) -> Dialog {
        let ini = |key: &str, ours: &'static str| {
            super::chrome::ui_text("Event", key).filter(|_| razdor::i18n::lang() == razdor::i18n::Lang::Ru).unwrap_or_else(|| tr(ours).to_string())
        };
        let (title, text) = match words {
            Some((title, text)) => (title, vec![text]),
            None => (ini("VictoryTitle", razdor::i18n::n_("Victory over the enemy!")), Vec::new()),
        };
        let mut d = Dialog::new(title);
        d.text = text;
        d.picture = super::chrome::win_ugs("Stnd-2").map(Picture::Still);
        d.chord = true;
        d.package_end = true;
        d
    }

    /// The window after a won battle: gold and mana taken, the loot.
    pub fn victory(result: &BattleResult) -> Option<Dialog> {
        let BattleResult::Victory { reward, mana, loot, left_behind, over, .. } = result else {
            return None;
        };
        let ini = |key: &str, ours: &'static str| {
            super::chrome::ui_text("Event", key).filter(|_| razdor::i18n::lang() == razdor::i18n::Lang::Ru).unwrap_or_else(|| tr(ours).to_string())
        };
        let mut d = Dialog::new(ini("VictoryTitle", razdor::i18n::n_("Victory over the enemy!")));
        d.chord = true;
        d.marked = Some(victory_markup(over, *reward, loot.len(), *mana, &ini));
        d.resources = victory_resources(*reward, *mana);
        d.items = loot.clone();
        if *left_behind > 0 {
            d.notice = Some(trf!("{left_behind} items were left behind: the pack is full.", left_behind));
        }
        Some(d)
    }
}

/// The left edges of a question's Yes and No buttons `bw` wide in a window at `x`, `w` wide:
/// centred at 0.24 and 0.76 of its width, as the original's.
pub fn question_buttons_x(x: f32, w: f32, bw: f32) -> (f32, f32) {
    (x + w * 0.24 - bw / 2.0, x + w * 0.76 - bw / 2.0)
}

/// The plain defeat report's two buttons (Razdor's, the owner's request): «Загрузить последнее
/// сохранение» (left) and «Выйти в главное меню» (right), each as wide as its label needs
/// (`label_w`, padded) and at least 95·`o`, centred at a quarter and three quarters of the
/// window at `x`, `w` as a question's buttons are ([`question_buttons_x`]), `bh` tall at `by`.
/// Too wide for the window with the gap between them, both shrink by one factor: they never
/// overlap and stay inside the window.
pub fn defeat_button_rects(x: f32, w: f32, by: f32, bh: f32, o: f32, label_w: [f32; 2]) -> [Rect; 2] {
    let gap = 8.0 * o;
    let margin = 6.0 * o;
    let min_w = 95.0 * o * super::display::button_grow();
    let want = label_w.map(|l| (l + 24.0 * o).max(min_w));
    // A button centred at a quarter stays inside the window at half the window less the margins;
    // side by side, the two centres half a window apart leave the gap between their edges.
    let fits_window = (w / 2.0 - 2.0 * margin) / want[0].max(want[1]);
    let fits_gap = (w - 2.0 * gap) / (want[0] + want[1]);
    let s = fits_window.min(fits_gap).min(1.0);
    [0.25, 0.75].into_iter().zip(want).map(|(at, wd)| {
        let wd = wd * s;
        Rect::new(x + w * at - wd / 2.0, by, wd, bh)
    }).collect::<Vec<_>>().try_into().expect("two buttons")
}

/// A resource's word in the event window's captions, from the install's `[Event]
/// Resource0..3` (Деньги, Магия, Доход, Выплата), as the original labels «Деньги + 160»;
/// Razdor's own word in English or without the install's text.
pub fn resource_word(r: Resource) -> String {
    let (key, ours) = match r {
        Resource::Gold => ("Resource0", razdor::i18n::n_("Gold")),
        Resource::Mana => ("Resource1", razdor::i18n::n_("Mana")),
        Resource::Income => ("Resource2", razdor::i18n::n_("Income")),
        Resource::Wages => ("Resource3", razdor::i18n::n_("Wages")),
        Resource::Experience => return tr("Experience").to_string(),
    };
    super::chrome::ui_text("Event", key).filter(|_| razdor::i18n::lang() == razdor::i18n::Lang::Ru).unwrap_or_else(|| tr(ours).to_string())
}

/// The victory report's resource row (0x4a9ce1..0x4a9d19): the gold won in the first place,
/// the mana in the second, the income and wages places empty; the row then shows only the
/// places that are not 0 (0x4a9db6, 0x4a9deb), and none at all when every place is 0. So a
/// battle that brought nothing has no «Деньги + 0», and a captured building no income.
pub fn victory_resources(gold: i32, mana: i32) -> Vec<(Resource, String)> {
    [(Resource::Gold, gold), (Resource::Mana, mana)]
        .into_iter()
        .filter(|&(_, v)| v != 0)
        .map(|(r, v)| (r, format!("{} + {v}", resource_word(r))))
        .collect()
}

/// The noon report's resource row (0x4a9d29..0x4a9d74): the gold, the mana, the income and
/// the wages negated in its four places; only the places that are not 0 are shown
/// (0x4a9deb), the gold and the mana with " = " (0x4aaf7c), the income with " + "
/// (0x4aaf70), the wages with " - " (0x4aaf64) and their value without the sign.
pub fn report_resources(gold: i32, mana: i32, income: i32, wages: i32) -> Vec<(Resource, String)> {
    [(Resource::Gold, gold, "="), (Resource::Mana, mana, "="), (Resource::Income, income, "+"), (Resource::Wages, wages, "-")]
        .into_iter()
        .filter(|&(_, v, _)| v != 0)
        .map(|(r, v, sign)| (r, format!("{} {sign} {v}", resource_word(r))))
        .collect()
}

/// The victory report's text as the original builds it (0x4a9d88), each line centred: a
/// beaten garrison's line (`VictoryBuilding` / `VictoryRuines` with `#NAME2` its owner, the
/// `NoName` ones without an owner) or `Victory` with `#NAME1` the army's name
/// (`NoNameArmy` when it has none), in white (font 0xae2498, `*`); then, each after an empty
/// row (`#\`), `VictoryEmpty` when nothing was won, else `VictoryMana` (0xae24a8, `|`). The
/// original also prints `VictoryGold` and `VictoryItems` (0xae24a0) there; Razdor drops them
/// (a player's report, the owner's decision of 2026-11-03): the resource row and the loot's
/// caption already say it.
pub fn victory_markup(over: &razdor::rules::game::Beat, gold: i32, items: usize, mana: i32, ini: &dyn Fn(&str, &'static str) -> String) -> String {
    use razdor::i18n::n_;
    use razdor::rules::game::Beat;
    let plain = |s: String| s.chars().filter(|c| !matches!(c, '*' | '|' | '@' | '^')).collect::<String>();
    let head = match over {
        Beat::Place { ruins: true, owner } if !owner.trim().is_empty() => ini("VictoryRuines", n_("You have plundered the ruins where #NAME2 ruled.")).replace("#NAME2", owner),
        Beat::Place { ruins: true, .. } => ini("VictoryNoNameRuines", n_("You have plundered abandoned ruins. Now people can pass these grim walls without fear!")),
        Beat::Place { owner, .. } if !owner.trim().is_empty() => ini("VictoryBuilding", n_("You have taken the fortress that belonged to #NAME2.")).replace("#NAME2", owner),
        Beat::Place { .. } => ini("VictoryNoNameBuilding", n_("You have taken a fortress that had no owner. Now you will put it in order!")),
        Beat::Army(name) => {
            let name = if name.trim().is_empty() { ini("NoNameArmy", n_("Unknown army")) } else { name.clone() };
            ini("Victory", n_("The battle is over, and your enemy, #NAME1, is beaten!")).replace("#NAME1", &name)
        }
        Beat::Nobody => ini("Victory", n_("The battle is over, and your enemy, #NAME1, is beaten!")).replace("#NAME1", &ini("NoNameArmy", n_("Unknown army"))),
    };
    let mut text = format!("^*{}", plain(head));
    let mut add = |mark: &str, line: String| text.push_str(&format!("\r\n\r\n^{mark}{}", plain(line)));
    if gold <= 0 && items == 0 && mana <= 0 {
        add("", ini("VictoryEmpty", n_("This battle brought you nothing but new battle experience.")));
    }
    // The original also prints VictoryGold and VictoryItems here (0x4a9d88, 0xae24a0), after
    // the empty row. Razdor leaves them out (a player's report, the owner's decision of
    // 2026-11-03): the resource row («Деньги + N») and the loot's caption already say it.
    if mana > 0 {
        add("|", ini("VictoryMana", n_("Grateful for your mercy, the surrendered troops pray for you.")));
    }
    text
}

/// Small drawn icons for the resources (our own shapes).
pub fn resource_icon(r: Resource, cx: f32, cy: f32, s: f32) {
    // The original's pictures: coins, the magic book, the house, the paid knight.
    let art = match r {
        Resource::Gold => Some(0),
        Resource::Mana => Some(1),
        Resource::Income => Some(2),
        Resource::Wages => Some(3),
        Resource::Experience => None,
    };
    if let Some(n) = art {
        let name = if s <= 48.0 { format!("res{n}-44") } else { format!("res{n}") };
        if let Some(t) = super::chrome::win(&name) {
            super::chrome::tex(&t, Rect::new(cx - s / 2.0, cy - s / 2.0, s, s), WHITE);
            return;
        }
    }
    match r {
        Resource::Gold => {
            for k in 0..3 {
                let y = cy + s * 0.25 - k as f32 * s * 0.18;
                draw_ellipse(cx, y, s * 0.36, s * 0.14, 0.0, Color::new(0.85, 0.66, 0.2, 1.0));
                draw_ellipse_lines(cx, y, s * 0.36, s * 0.14, 0.0, 1.5, Color::new(0.5, 0.35, 0.1, 1.0));
            }
        }
        Resource::Mana => {
            let (t, b) = (vec2(cx, cy - s * 0.45), vec2(cx, cy + s * 0.45));
            let (l, r) = (vec2(cx - s * 0.28, cy), vec2(cx + s * 0.28, cy));
            draw_triangle(t, l, r, MANA);
            draw_triangle(b, l, r, Color::new(0.3, 0.5, 0.9, 1.0));
        }
        Resource::Income => {
            draw_rectangle(cx - s * 0.3, cy - s * 0.05, s * 0.6, s * 0.4, Color::new(0.8, 0.7, 0.55, 1.0));
            draw_triangle(vec2(cx, cy - s * 0.42), vec2(cx - s * 0.4, cy - s * 0.05), vec2(cx + s * 0.4, cy - s * 0.05), Color::new(0.75, 0.3, 0.2, 1.0));
        }
        Resource::Wages => {
            draw_circle(cx, cy - s * 0.2, s * 0.16, Color::new(0.75, 0.75, 0.8, 1.0));
            draw_rectangle(cx - s * 0.22, cy - s * 0.04, s * 0.44, s * 0.46, Color::new(0.6, 0.62, 0.7, 1.0));
        }
        Resource::Experience => {
            let star = Color::new(0.95, 0.85, 0.35, 1.0);
            let (r, k) = (s * 0.42, s * 0.18);
            for i in 0..5 {
                let a = std::f32::consts::TAU * i as f32 / 5.0 - std::f32::consts::FRAC_PI_2;
                let (b, c) = (a - 0.63, a + 0.63);
                draw_triangle(
                    vec2(cx + r * a.cos(), cy + r * a.sin()),
                    vec2(cx + k * b.cos(), cy + k * b.sin()),
                    vec2(cx + k * c.cos(), cy + k * c.sin()),
                    star,
                );
            }
            draw_circle(cx, cy, k, star);
        }
    }
}

/// The units rows (characters joined, characters departed: 0x4a93bc, 0x4a9711): the
/// original's picture cells of 47 × 47 (set up at 0x4c612c's event window), each showing the
/// unit type's 46 × 46 icon (type record +0x18, the 92 × 92 bust box-averaged to half by
/// 0x48efd0 / 0x48d830), with no ring or frame. A row grows the window by its icons, 8, the
/// 16 of its caption and 8 more (0x4a9650: 0x2f + 8 + 0x10 + 8).
const UNIT_ICON: f32 = 46.0;
/// The side picture of a unit: its bust (type record +0x14, 92 × 92: 0x48efd0).
const UNIT_BUST: f32 = 92.0;

/// The left edges, from the window's left in the original's pixels, of a units row's `n`
/// cells: centred at W·(i+1)/(n+1) in whole pixels, less 23 (0x4a95a9 and 0x4a9a84: `IMUL`,
/// `IDIV`, `SUB 0x17`). Each event names at most four units to add or take (+0x61, +0x69).
/// `win_w` is the window's width in its own design pixels: the original's window is always
/// 634 wide (`EVENT_W`), and Razdor's phone and large windows are not, so the row follows
/// the window it is in.
fn unit_cells(n: usize, win_w: i32, rs: f32) -> Vec<f32> {
    let n = n.min(4) as i32;
    let half = (23.0 * rs).round() as i32;
    (0..n).map(|i| ((win_w * (i + 1)) / (n + 1) - half) as f32).collect()
}

/// Razdor's scrollbar beside a scrolled event text (not in the original): 12 of the window's
/// pixels wide, 4 in from the box's right edge and 6 from its top and bottom, at the window's
/// scale `o`, so it grows with the window (on a phone it was 12 screen px: a player's report).
fn text_scrollbar_rect(tb: Rect, o: f32) -> Rect {
    let o = o.max(1.0);
    Rect::new(tb.x + tb.w - 16.0 * o, tb.y + 6.0 * o, 12.0 * o, tb.h - 12.0 * o)
}

/// The first line shown of a text of `total` lines with `shown` in sight in box `tb` of a
/// window at the scale `o`: the wheel over the box, Up/Down, Page Up/Page Down, Home/End move
/// it; the scrollbar on the right too.
fn scrolled(d: &Dialog, total: usize, shown: usize, tb: Rect, o: f32) -> usize {
    let last = total.saturating_sub(shown);
    let mut first = d.scroll.get().min(last);
    if last > 0 {
        swipe_rows(tb, tb.h / shown.max(1) as f32);
    }
    if last > 0 && !input_blocked() {
        let wh = if tb.contains(pointer().into()) { wheel() } else { 0.0 };
        let page = shown.saturating_sub(1).max(1);
        if wh < 0.0 || key(KeyCode::Down) {
            first = (first + 1).min(last);
        } else if wh > 0.0 || key(KeyCode::Up) {
            first = first.saturating_sub(1);
        } else if key(KeyCode::PageDown) {
            first = (first + page).min(last);
        } else if key(KeyCode::PageUp) {
            first = first.saturating_sub(page);
        } else if key(KeyCode::Home) {
            first = 0;
        } else if key(KeyCode::End) {
            first = last;
        }
    }
    // Razdor's scrollbar (a touch screen has neither wheel nor keys).
    scrollbar(text_scrollbar_rect(tb, o), &mut first, shown, total);
    d.scroll.set(first);
    first
}

/// The event window's frame in the original's pixels (0x4a8ae8), before the interface scale:
/// 634 wide; the text box at (19 + side, 46), `side` being a side picture's width and 14, as
/// wide as the rest of 634 − 38; the side picture at (20, 47); the box at least 92 tall or
/// as tall as the picture, the text centred in it with 16 above and below; 119 more than
/// the box (and Razdor's rows under it) in all, the buttons 45 from the bottom.
#[derive(Clone, Copy, Debug, PartialEq)]
struct EventFrame {
    w: f32,
    h: f32,
    box_x: f32,
    box_w: f32,
    box_h: f32,
    /// The picture stacked above the text box (held upright, [`stacked_top`]); 0 when it is beside it.
    top: f32,
}

const EVENT_W: f32 = 634.0;
/// On a phone the window's width range (Razdor's): narrower than the original's so that a
/// portrait phone shows its text larger (8 item icons of 55 still fit), and no wider than
/// this on tablets and landscape phones, where the lines would run on too long.
const EVENT_MIN_W: f32 = 480.0;
const EVENT_MAX_W: f32 = 860.0;
/// The width of a scene beside its text (a phone held sideways), in original px.
const SCENE_SIDE_W: f32 = 1100.0;
const EVENT_BOX_TOP: f32 = 46.0;
const EVENT_PAD: f32 = 16.0;
const EVENT_MIN_BOX: f32 = 92.0;
/// The box's tallest before the text scrolls (0x4aa88a: 499).
const EVENT_MAX_BOX: f32 = 499.0;
/// The window's height besides the box and the rows under it (0x4aa929: + 0x77).
const EVENT_REST: f32 = 119.0;

/// A phone held upright (Razdor's, the owner's notes of 2026-11-02, for the victory, event and
/// story windows): their OK is a normal centred button of 120 × 44 dp with a 15.2 dp label; a
/// reward window's text is 1.1 times its size, its picture 1.25 times, its reward icons 1.3 times
/// (`REWARD_ICON`). The learnt-spell window keeps its OK and its size and only gets
/// [`LEARNT_PAD_DP`] of padding on every side.
const OK_W_DP: f32 = 120.0;
const OK_H_DP: f32 = 44.0;
const OK_LABEL_DP: f32 = 13.8;
const BIG_TEXT: f32 = 1.05;
const BIG_PICTURE: f32 = 1.25;
const REWARD_ICON: f32 = 1.3;
const LEARNT_PAD_DP: f32 = 14.0;

/// The learnt-spell window: spells and no text (the game's «Выучены новые заклинания»).
fn learnt_look(d: &Dialog) -> bool {
    !d.spells.is_empty() && d.marked.is_none() && d.text.is_empty()
}

/// The reward look (see [`OK_W_DP`]): a phone held upright, an event or victory window with a
/// picture or rewards. Not the defeat, the questions, the noon report or the learnt-spell one.
fn big_look(d: &Dialog, up: bool) -> bool {
    up && !d.defeat && !d.question && !d.resource_report && !learnt_look(d)
        && (d.picture.is_some() || !d.resources.is_empty() || !d.items.is_empty() || !d.joined.is_empty() || !d.left.is_empty() || !d.lost.is_empty() || !d.spells.is_empty())
}

/// Whether the OK is the phone's large one: a phone held upright, not the defeat, a question, the
/// noon report or the learnt-spell window.
fn ok_look(d: &Dialog, up: bool) -> bool {
    up && !d.defeat && !d.question && !d.resource_report && !learnt_look(d)
}

/// A resource row's pitch in the original's pixels: the report's [`REPORT_ROW`], and for the reward
/// look (`rs` = 1 is the original's: 34 + 70 = 104) the icon's size as `rs` grows it.
fn res_pitch(rs: f32, o: f32, report: bool) -> f32 {
    if report { REPORT_ROW * o } else { (34.0 + 70.0 * rs) * o }
}

/// A units row's height in the original's pixels (`rs` = 1: 33 + 46 = 79, [`UNIT_ROW`]).
fn unit_row(rs: f32) -> f32 {
    33.0 + UNIT_ICON * rs
}

/// The message the phone's text base is read for (`display::text_base`): the smallest large
/// window, its box at its minimum and no picture. Tooltips and titles read it too, so that a
/// phone's text is one scale everywhere.
pub const TEXT_REF: (f32, f32) = (EVENT_MIN_W, EVENT_MIN_BOX + EVENT_REST);
/// Rows of the original's event text (Benguiat), and the defeat report's gap row (0x47e46c
/// with font ae24bc).
const EVENT_LINE: f32 = 19.0;
const EVENT_GAP: f32 = 12.0;
/// From a row's top to its baseline.
const EVENT_BASELINE: f32 = 13.0;

/// The event text's shortest box on a phone, in lines (Razdor's, a player's report 1453: the
/// rewards left the text two lines): a text shorter than this keeps its full height.
const TEXT_FLOOR_LINES: f32 = 5.0;

/// A phone's event window that does not fit the screen (Razdor's; the original's window grows
/// instead, and its rewards are never cut). All in the original's pixels: `text_box` is the
/// box its whole text needs (at most the box's cap), `floor` the box at [`TEXT_FLOOR_LINES`],
/// `below` the rewards under it, `avail` the room left for the box and the rewards together.
/// The box keeps its full text while the rest fits; else it gives up its text down to `floor`
/// before the rewards are cut. Returns the box's height and the rewards' visible height, which
/// the rewards scroll within when `below` is more.
fn phone_fit(text_box: f32, floor: f32, below: f32, avail: f32) -> (f32, f32) {
    if text_box + below <= avail {
        return (text_box, below);
    }
    let box_h = (avail - below).max(floor).min(text_box);
    (box_h, (avail - box_h).clamp(0.0, below))
}

/// The gap between a picture stacked above the text box and the box (original px, the desktop's gap
/// under a text box).
const STACK_GAP: f32 = 10.0;

/// The leader's caption under a picture (Razdor's, [`Dialog::caption`]): at most this many lines,
/// each as wide as the picture, the first [`CAPTION_GAP`] (original px) under the picture. The
/// caption is the event text's cream, in its face.
const CAPTION_MAX_LINES: usize = 3;
const CAPTION_GAP: f32 = 7.0;
/// An upright phone's picture floats in the marked text box, as an author's picture in Word: the
/// lines beside it are narrowed by its column (the picture and [`FLOAT_W_GAP`]); a line whose top
/// is less than [`FLOAT_GAP`] under the picture's block (caption included) is still beside it.
const FLOAT_W_GAP: f32 = 14.0;
const FLOAT_GAP: f32 = 8.0;

/// The height (screen px) of the text scrolled off its box's top: its first `first` lines (`line`
/// each) and first `first` markup rows (`row_heights`, in order). A floating picture moves up by it.
fn scrolled_height(first: usize, lines: usize, line: f32, row_heights: impl Iterator<Item = f32>) -> f32 {
    lines.min(first) as f32 * line + row_heights.take(first).sum::<f32>()
}

/// Whether row `i` (its top `i * line` under the text's top, screen px) is beside a floating
/// picture whose block is `float_h` original px tall.
fn float_beside(i: usize, line: f32, float_h: f32, o: f32) -> bool {
    i as f32 * line < (float_h + FLOAT_GAP) * o
}
const CAPTION_INK: Color = Color::new(1.0, 0.9, 0.66, 1.0);

/// A scene's picture of `tw` × `th` original px in `max_w` × `max_h`: at most twice its size, kept in
/// proportion, shrunk to fit. Pure.
fn scene_picture(tw: f32, th: f32, max_w: f32, max_h: f32) -> (f32, f32) {
    let k = 2.0_f32.min(max_w / tw).min(max_h / th).max(0.0);
    (tw * k, th * k)
}

/// The tallest a scene's picture may be (original px) so the whole window fits the screen `sh` px
/// tall: the bar and its 4 px, the title's and footer's growth (`grow`, device px), the rest of the
/// window, and the text's five-line floor under the picture. Pure.
fn scene_max_height(sh: f32, bar: f32, grow: f32, o: f32, line: f32) -> f32 {
    (sh - bar - 4.0 - grow) / o - EVENT_REST - TEXT_FLOOR_LINES * line / o - 2.0 * EVENT_PAD - 1.0 - STACK_GAP
}

/// A phone held sideways (a scene's picture then stands beside its text).
fn phone_sideways() -> bool {
    super::display::dp_px().is_some() && !super::window_layout::portrait()
}

/// The tallest a scene's picture may be beside its text (a phone held sideways: the screen is short and wide), in
/// original px: what the screen leaves under the bar less the title's and footer's growth and the rest of the window. Pure.
fn scene_beside_height(sh: f32, bar: f32, grow: f32, o: f32) -> f32 {
    (sh - bar - 4.0 - grow) / o - EVENT_REST
}

/// The height a stacked picture takes above the text box, in original px: the picture's own height
/// from one px under the content's top, then [`STACK_GAP`]. 0 when the picture is not stacked (it
/// sits beside the box, or there is none). Pure.
fn stacked_top(stacked: bool, side: Option<(f32, f32)>) -> f32 {
    match (stacked, side) {
        (true, Some((_, ph))) => 1.0 + ph + STACK_GAP,
        _ => 0.0,
    }
}

/// Where the picture's left edge sits across the window's content `w` wide (original px). Beside the
/// text it is the desktop's (20 px: the box's 19 and 1); stacked it is centred across the window.
/// Pure.
fn picture_x(stacked: bool, w: f32, pw: f32) -> f32 {
    if stacked { ((w - pw) / 2.0).max(0.0) } else { 20.0 }
}

/// The event window's frame (original px). Stacked (`stacked`: held upright with a picture, a phone
/// choice, not in the original), the picture stands on top at full size and the text box takes the
/// frame's full inner width under it; else the picture is beside the box as the original has it.
#[cfg(test)]
fn event_frame(side: Option<(f32, f32)>, stacked: bool, text_h: f32, below: f32, max_box: f32, w: f32) -> EventFrame {
    event_frame_cap(side, stacked, text_h, below, max_box, w, 0.0)
}

/// [`event_frame`] with a caption of `cap` original px under the picture (0 for none): stacked, it
/// takes the room above the box; beside the box, the box is at least as tall as the picture and
/// the caption under it.
fn event_frame_cap(side: Option<(f32, f32)>, stacked: bool, text_h: f32, below: f32, max_box: f32, w: f32, cap: f32) -> EventFrame {
    let top = stacked_top(stacked, side) + if stacked { cap } else { 0.0 };
    let side_w = if stacked { 0.0 } else { side.map_or(0.0, |(pw, _)| pw + 14.0) };
    let min_box = if stacked {
        EVENT_MIN_BOX
    } else {
        // The picture starts 1 px under the box's top; the caption ends under it.
        side.map_or(EVENT_MIN_BOX, |(_, ph)| if cap > 0.0 { (1.0 + ph + cap).max(EVENT_MIN_BOX) } else { ph.max(EVENT_MIN_BOX) })
    };
    let box_h = (text_h + 2.0 * EVENT_PAD).max(min_box).min(max_box.max(min_box));
    EventFrame { w, h: top + box_h + below + EVENT_REST, box_x: 19.0 + side_w, box_w: w - 38.0 - side_w, box_h, top }
}

/// The caption's lines under a picture `width` screen px wide, in the window's cream face: the
/// words wrapped as the text runs (at most [`CAPTION_MAX_LINES`]; the rest joins the last line),
/// and each line wider than `width` is cut with «…» (Razdor's, the owner's request: no shrinking,
/// the caption never draws past its picture's column).
fn caption_fit(text: &str, width: f32, size: f32) -> Vec<String> {
    super::dt_font::with_original_face(super::dt_font::Face::Subtitle, || caption_lines(text, width, |s| measure(s, size).width))
}

/// [`caption_fit`] with the widths of `measure_w` (screen px per string). Pure.
fn caption_lines(text: &str, width: f32, measure_w: impl Fn(&str) -> f32) -> Vec<String> {
    let mut lines: Vec<String> = Vec::new();
    let mut line = String::new();
    for word in text.split_whitespace() {
        let cand = if line.is_empty() { word.to_string() } else { format!("{line} {word}") };
        if !line.is_empty() && measure_w(&cand) > width {
            lines.push(std::mem::replace(&mut line, word.to_string()));
        } else {
            line = cand;
        }
    }
    if !line.is_empty() {
        lines.push(line);
    }
    if lines.len() > CAPTION_MAX_LINES {
        let rest = lines.split_off(CAPTION_MAX_LINES - 1).join(" ");
        lines.push(rest);
    }
    lines.iter().map(|l| ellipsize_to(l, width, &measure_w)).collect()
}

/// `line` cut to `width` screen px, its end set with «…» when it is cut. Pure but for `measure_w`.
fn ellipsize_to(line: &str, width: f32, measure_w: &impl Fn(&str) -> f32) -> String {
    if measure_w(line) <= width {
        return line.to_string();
    }
    let mut kept: Vec<char> = line.chars().collect();
    while !kept.is_empty() {
        kept.pop();
        let cand = format!("{}…", kept.iter().collect::<String>().trim_end());
        if measure_w(&cand) <= width {
            return cand;
        }
    }
    "…".to_string()
}

/// The frame of a window whose picture floats in the box (`EventLayout::float`): the box is as tall as
/// the text or the picture's block, whichever is taller, and takes the frame's full inner width; the
/// picture stands inside it, so nothing stacks above the box.
fn float_frame(text_h: f32, float_h: f32, below: f32, max_box: f32, w: f32) -> EventFrame {
    let min = float_h + 2.0 * EVENT_PAD;
    let box_h = (text_h + 2.0 * EVENT_PAD).max(min).min(max_box.max(min));
    EventFrame { w, h: box_h + below + EVENT_REST, box_x: 19.0, box_w: w - 38.0, box_h, top: 0.0 }
}

/// Where the window stands: centred over the map view above the bottom bar (the original's
/// 1024×682: 0x4aa9ff), in screen pixels for a window `w` × `h` of them.
fn event_origin(sw: f32, sh: f32, bar: f32, w: f32, h: f32) -> (f32, f32) {
    (((sw - w) / 2.0).floor(), ((sh - bar - h) / 2.0).floor().max(2.0))
}

/// The event window measured at the scale `o` (screen px per original px): its text at the
/// text scale `t` ([`super::display::text_o`], Razdor's), everything else in `o`.
struct EventLayout {
    o: f32,
    t: f32,
    size: f32,
    line: f32,
    side: Option<(f32, f32)>,
    /// The picture stands above the text box (held upright, see [`event_frame`]).
    stacked: bool,
    /// The width the picture takes beside the text box (0 when stacked), with its 14 px gap.
    side_w: f32,
    room: f32,
    lines: Vec<String>,
    rows: Vec<MarkupRow>,
    total: usize,
    pic_h: f32,
    res_h: f32,
    items_h: f32,
    lost_h: f32,
    spells_h: f32,
    below: f32,
    f: EventFrame,
    shown: usize,
    /// The reward icons' size factor (`REWARD_ICON` in the reward look, else 1).
    rs: f32,
    /// The leader's caption under the picture (empty for none), and its height in original px
    /// with its gap ([`CAPTION_GAP`]).
    caption: Vec<String>,
    caption_size: f32,
    cap_h: f32,
    /// The picture floats in the marked text box (an upright phone): (its column's width with its
    /// gap, its block's height, both original px). The rows beside it take the room less the column.
    float: Option<(f32, f32)>,
}

/// A text row's height: the defeat report's empty row is the gap font's (0x47e46c), shorter
/// than a line.
fn event_row_h(defeat: bool, line: f32, t: f32, r: &MarkupRow) -> f32 {
    if defeat && r.text.is_empty() { EVENT_GAP * t } else { line }
}

/// The footer's extra height at the scale `o` (screen px): the buttons' footer of 58 (Razdor's
/// own, the owner's decision of 2026-10-31) grows with the text size (`button_grow`), and the
/// window with it, so its buttons grow with their labels. Zero at Normal.
fn footer_grow(d: &Dialog, up: bool, o: f32) -> f32 {
    footer_h(d, up, o) - 58.0 * o
}

/// The footer's height at the scale `o`: [`footer_grow`]'s growth on top of the 58 at Normal.
fn footer_h(d: &Dialog, up: bool, o: f32) -> f32 {
    58.0 * o * super::display::button_grow() + footer_extra(d, up, o)
}

/// On a phone (`dp_px`), a plain dialog button (any but the large portrait OK, `ok_look`) is at
/// least [`OK_H_DP`] tall, the owner's request of 2026-11-16 (the buttons were about 18 dp). The
/// footer grows by the same amount, so the button keeps its margin. Zero on the desktop.
fn footer_extra(d: &Dialog, up: bool, o: f32) -> f32 {
    match super::display::dp_px() {
        Some(dp) if !ok_look(d, up) => (OK_H_DP * dp - 36.0 * o * super::display::button_grow()).max(0.0),
        _ => 0.0,
    }
}

/// A plain dialog button: [`button`] on the desktop; on a phone its label is [`OK_LABEL_DP`] dp
/// (about 14 sp), as the large OK's.
fn dialog_button(x: f32, y: f32, w: f32, h: f32, label: &str, enabled: bool) -> bool {
    match super::display::dp_px() {
        Some(dp) => button_sized(x, y, w, h, label, enabled, OK_LABEL_DP * dp),
        None => button(x, y, w, h, label, enabled),
    }
}

/// The event window's widest width in the original's pixels at the scale `o` on a `sw`-wide
/// screen: 634 on the desktop; on a phone (Razdor's, the owner's request: a portrait phone's
/// window was 60% of the width) the screen's width less 12 px, up to [`EVENT_MAX_W`]. A large
/// window is no wider than this; the text may need less ([`text_fit_width`]).
fn event_width(o: f32, sw: f32, phone: bool) -> f32 {
    let cap = if phone { EVENT_MAX_W } else { EVENT_W };
    cap.min((sw - 12.0) / o)
}

/// The frame's sides beside the text, in the original's pixels: the box's 19 + 19 and the
/// text's 40 (`room` in [`event_layout`]).
const EVENT_SIDES: f32 = 78.0;

/// The narrowest a large window gets for its text, in the original's pixels (a short line).
const EVENT_TEXT_MIN_W: f32 = 260.0;

/// The width of a large window that takes what its text needs (Razdor's, the owner's request
/// after a player's report: a one-line message filled the screen's width). `widest` is the
/// widest text row in screen px at the scale `o`; the window is that plus the frame and the
/// picture beside it, at least [`EVENT_TEXT_MIN_W`] of text, at most `max_w`.
fn text_fit_width(widest: f32, o: f32, side_w: f32, max_w: f32) -> f32 {
    // One original px over the greedy wrap's exact fit, so the lines break as they did.
    let want = widest / o + EVENT_SIDES + side_w + 1.0;
    want.max(EVENT_TEXT_MIN_W + EVENT_SIDES + side_w).min(max_w)
}

/// The width a window needs for its widest caption, in original px at the scale `o`: the caption
/// is centred over the window, so it takes the frame's side margins ([`EVENT_SIDES`]) as the
/// text does. A player's report: «Присоединившиеся персонажи:» ran past the frame of a phone's
/// narrow large window.
fn caption_fit_width(widest_caption: f32, o: f32) -> f32 {
    widest_caption / o + EVENT_SIDES
}

/// The widest of the captions shown in `d` (the icon rows' and the notice line), in screen px,
/// in their face and at the text size `size`.
fn widest_caption(d: &Dialog, size: f32) -> f32 {
    let mut captions: Vec<String> = Vec::new();
    if !d.spells.is_empty() {
        captions.push(caption_text("NewSpell", "New spells learnt:"));
    }
    if !d.left.is_empty() {
        captions.push(caption_text("DelUnit", "Characters departed:"));
    }
    if !d.joined.is_empty() {
        captions.push(caption_text("AddUnit", "Characters joined:"));
    }
    if !d.lost.is_empty() {
        captions.push(caption_text("DelItem", "Items lost:"));
    }
    if !d.items.is_empty() {
        captions.push(caption_text("AddItem", "Items received:"));
    }
    captions.extend(d.notice.clone());
    super::dt_font::with_original_face(super::dt_font::Face::Subtitle, || {
        captions.iter().map(|c| measure(c, size).width).fold(0.0, f32::max)
    })
}

/// A caption's text: the Russian catalog's `[Event]` line in Russian, else the English `ours`.
fn caption_text(key: &str, ours: &'static str) -> String {
    chrome::ui_text("Event", key).filter(|_| razdor::i18n::lang() == razdor::i18n::Lang::Ru).unwrap_or_else(|| tr(ours).to_string())
}

/// The widest of a laid-out text's rows, in screen px.
fn widest_text(lay: &EventLayout) -> f32 {
    let lines = lay.lines.iter().map(|l| measure(l, lay.size).width);
    let rows = lay.rows.iter().map(|r| r.text.chars().map(|c| glyph_width(c, lay.size)).sum::<f32>());
    lines.chain(rows).fold(0.0, f32::max)
}

/// Measures the event window `d` at the scale `o` and the text scale `t` (`display::text_o_at`,
/// its size on its own): the text wrapped at the text scale, the rows and the frame around
/// them, in the window `w` original px wide.
fn event_layout(d: &Dialog, o: f32, t: f32, w: f32, fit: bool) -> EventLayout {
    let sh = screen_height();
    let size = super::dt_font::sheet_size(super::dt_font::Face::Subtitle, t);
    let line = EVENT_LINE * t;
    // The reward look (`big_look`): its picture and reward icons grow (`pk`, `rs`).
    let up = fit && super::window_layout::portrait();
    let big = big_look(d, up);
    let (pk, rs) = if big { (BIG_PICTURE, REWARD_ICON) } else { (1.0, 1.0) };
    // A picture at the side takes its width and 14 more from the text box.
    let scene = d.scene && matches!(d.picture, Some(Picture::Image(_)));
    // A scene's picture takes what the window leaves over the text's five-line floor (the title,
    // the footer, the bar and the rest of the window), its width less the frame's 20 px a side.
    let scene_grow = chrome::title_grow() + footer_grow(d, up, o);
    // On a phone held sideways the picture stands beside the text, at most half the window wide. The window is
    // centred, and a phone's title strip grows upward from it (`chrome::phone_title_grow`): room for it on both sides.
    let beside = scene && phone_sideways();
    let strip = chrome::phone_title_grow(chrome::k(), chrome::growing_title(), super::display::dp_px());
    let (scene_max_w, scene_max_h) = if beside {
        (w / 2.0 - 20.0, scene_beside_height(sh, chrome::bar_height(), scene_grow + 2.0 * strip, o))
    } else {
        (w - 40.0, scene_max_height(sh, chrome::bar_height(), scene_grow, o, line))
    };
    let side = match &d.picture {
        Some(Picture::Image(t)) if scene => Some(scene_picture(t.width(), t.height(), scene_max_w, scene_max_h)),
        // A unit's 92 × 92 bust (type record +0x14, 0x4a8ae8; Icons.ugs, 0x48efd0).
        Some(Picture::Unit(_)) => Some((UNIT_BUST * pk, UNIT_BUST * pk)),
        Some(Picture::Image(t)) => {
            let scale = (128.0 / t.height()).min(220.0 / t.width()) * pk;
            Some((t.width() * scale, t.height() * scale))
        }
        Some(Picture::Side(t)) => Some((t.width() * pk, t.height() * pk)),
        Some(Picture::Still(t)) => Some((t.width() * pk, t.height() * pk)),
        _ => None,
    };
    // Held upright with a picture, the picture stands above the text, which takes the full width.
    let stacked = (fit && super::window_layout::portrait() && side.is_some()) || (scene && !beside);
    let side_w = if stacked { 0.0 } else { side.map_or(0.0, |(pw, _)| pw + 14.0) };
    let room = (w - 38.0 - side_w - 40.0) * o;
    // The leader's caption under the picture (`Dialog::caption`): as wide as the picture, centred on
    // it; a line wider than that is cut with «…» (`caption_fit`).
    let (caption, caption_size) = match (&d.caption, side) {
        (Some(c), Some((pw, _))) if d.picture.is_some() => (caption_fit(c, pw * o, size), size),
        _ => (Vec::new(), size),
    };
    let cap_h = if caption.is_empty() { 0.0 } else { (CAPTION_GAP * o + caption.len() as f32 * line) / o };
    // An upright phone's picture floats in the marked text (`float`), and the lines beside it take the
    // room less its column (`float_beside`); the others take the full room.
    let float = if stacked && d.marked.is_some() && !scene { side.map(|(pw, ph)| (pw + FLOAT_W_GAP, 1.0 + ph + cap_h)) } else { None };
    let (lines, rows): (Vec<String>, Vec<MarkupRow>) = match &d.marked {
        Some(t) => match float {
            Some((fw, fh)) => (Vec::new(), markup_rows_by(t, &|i| if float_beside(i, line, fh, o) { room - fw * o } else { room }, size)),
            None => (Vec::new(), markup_rows(t, room, size)),
        },
        // Laid out three times a frame with a large window (`draw_content`): the wraps are kept.
        None => (d.text.iter().flat_map(|t| wrap_cached(t, room, size)).collect(), Vec::new()),
    };
    let total = lines.len() + rows.len();
    let full_h = lines.len() as f32 * line + rows.iter().map(|r| event_row_h(d.defeat, line, t, r)).sum::<f32>();
    // One row of labels per [`report_label_rows`]: the box grows by a row's height for each.
    let res_h = report_label_rows(d.resource_report, super::window_layout::portrait(), d.resources.len()) as f32 * res_pitch(rs, o, d.resource_report);
    // An icon row grows the window by its caption and icons (0x4a8e66: 87 for items, 82
    // for spells); the reward look's icons grow with `rs` and the rows with them.
    let items_h = if d.items.is_empty() { 0.0 } else { (32.0 + 55.0 * rs) * o };
    // The lost row is laid out as the gained one (0x4a8fe5: the same 0x37 / 0x18 / 8 steps).
    let lost_h = if d.lost.is_empty() { 0.0 } else { (32.0 + 55.0 * rs) * o };
    let spells_h = if d.spells.is_empty() { 0.0 } else { (32.0 + 50.0 * rs) * o };
    // The quest line's row (0x4a8dbf: 16 above the line, 8 under it), measured against the
    // original's opening event as 30 of Razdor's layout.
    let notice_h = if d.notice.is_some() { 30.0 * o } else { 0.0 };
    let pic_h = if d.picture.is_some() && side.is_none() { 140.0 * o } else { 0.0 };
    let units_h = [&d.joined, &d.left].iter().filter(|u| !u.is_empty()).count() as f32 * unit_row(rs) * o;
    let below = pic_h + res_h + items_h + lost_h + spells_h + units_h + notice_h;
    // The box stops at 499 (and short of the screen): the text scrolls in it, the buttons
    // stay in sight.
    // The title strip's growth (`chrome::title_grow`) is part of the window's height too.
    // A floating picture is inside the box: nothing stacks above it.
    let top_o = if float.is_some() { 0.0 } else { stacked_top(stacked, side) + if stacked { cap_h } else { 0.0 } };
    let screen_box = (sh - chrome::bar_height() - 4.0) / o - below / o - EVENT_REST - top_o - (chrome::title_grow() + footer_grow(d, up, o)) / o;
    let (max_box, below_vis) = if fit {
        // A phone: the text keeps five lines and the rewards scroll (`phone_fit`).
        let avail = screen_box + below / o;
        let text_box = (full_h / o + 2.0 * EVENT_PAD).min(EVENT_MAX_BOX);
        let floor = (full_h / o).min(TEXT_FLOOR_LINES * line / o) + 2.0 * EVENT_PAD;
        phone_fit(text_box, floor, below / o, avail)
    } else {
        (EVENT_MAX_BOX.min(screen_box), below / o)
    };
    let f = match float {
        Some((_, fh)) => float_frame(full_h / o, fh, below_vis, max_box, w),
        None => event_frame_cap(side, stacked, full_h / o, below_vis, max_box, w, cap_h),
    };
    let shown = if full_h / o + 2.0 * EVENT_PAD <= f.box_h { total } else { (((f.box_h - 2.0 * EVENT_PAD) * o / line).floor().max(1.0) as usize).min(total) };
    EventLayout { o, t, size, line, side, stacked, side_w, room, lines, rows, total, pic_h, res_h, items_h, lost_h, spells_h, below, f, shown, rs, caption, caption_size, cap_h, float }
}

/// Draws `d` over the map; returns how it was closed: OK (or Enter, Escape), or for a
/// question Yes or No (Esc or N No, any other key Yes: `answer_key`). Laid out in the
/// original's pixels ([`event_frame`]) times the interface scale, its text in the original's
/// Benguiat at its own size ([`super::dt_font::sheet_size`]). Razdor's two settings: the text
/// size (`display::text_o`) scales the text only. The large windows (`display::popup_o`) scale
/// the whole window while it fits the screen: on the desktop up to twice the interface scale,
/// 634 px wide; on a phone one original px per dp, and the width follows the screen between 480
/// and 860 px (`event_width`). Off, the window is the original's, at the interface scale.
pub fn draw(d: &Dialog, assets: &Assets, game: Option<&Game>) -> Option<Close> {
    super::dt_font::with_legacy_metrics(|| {
        super::dt_font::with_original_face(super::typography::Role::Name.face(), || draw_content(d, assets, game))
    })
}

/// The icons' description shows on hover only in a phone's touch modes (Razdor's, the owner's
/// decision of 2026-10-31); the desktop keeps the original's: only while a button is held
/// (0x4c1fec / 0x4c2048).
fn icon_hover() -> bool {
    (super::gestures::enabled() || super::touchpad::enabled()) && super::input::item_hint_hover()
}

/// The icon preview shown this frame: the held one (a press on an icon, kept while a button is
/// down), else, while `resting` (`icon_hover`: in a phone's touch modes, at once; a finger on the
/// icon in gesture mode, the cursor over it in the touchpad mode; the desktop keeps the original's,
/// shown only while a button is held), the icon under the cursor at the cursor (Razdor's: a finger
/// or a trackpad has no hold under one finger, so the icon under the pointer shows it; the original
/// shows it only while a button is held).
fn shown_preview(held: Option<(bool, u32, Vec2)>, resting: bool, hovered: Option<(bool, u32)>, at: Vec2) -> Option<(bool, u32, Vec2)> {
    if held.is_some() {
        return held;
    }
    if !resting {
        return None;
    }
    hovered.map(|(spell, id)| (spell, id, at))
}

fn draw_content(d: &Dialog, assets: &Assets, game: Option<&Game>) -> Option<Close> {
    if d.village_event {
        return draw_village_event(d, assets, game);
    }
    let (sw, sh) = (screen_width(), screen_height());
    // The original's pixel on screen, snapped as the font sheets snap (×1.875 → ×2), so the
    // text and its box grow together and the lines break where the original's do. Razdor's
    // two settings (the owner's request): the text takes the text size alone, at the scale of
    // the window with the large windows off, so it is the same with them on. The large windows
    // only grow the window: on, its scale is the largest that fits its smallest size on the
    // screen (on a phone one px per dp), and its width is what its text needs.
    let defeat = d.defeat;
    let base = chrome::k() * 0.9375;
    let plain = super::dt_font::whole_scale(base).min((sw - 12.0) / EVENT_W);
    let t = super::display::text_for(plain, TEXT_REF);
    let large = super::display::large_windows();
    // The phone layout needs the large windows on: off, a phone takes the original's path.
    let phone = large && super::display::dp_px().is_some();
    let up = phone && super::window_layout::portrait();
    let big = big_look(d, up);
    // The reward look's text is larger (`BIG_TEXT`); the learnt-spell window's padding (`LEARNT_PAD_DP`).
    let t = if big { t * BIG_TEXT } else { t };
    let pad = if up && learnt_look(d) { LEARNT_PAD_DP * super::display::dp_px().unwrap_or(0.0) } else { 0.0 };
    let mut o = plain;
    if large {
        let min_w = if phone { EVENT_MIN_W } else { EVENT_W };
        // The smallest window: the box at its minimum, the rows under it as they are. On a
        // phone the rewards scroll, so the smallest window holds the text's five lines only.
        // A scene's picture takes only what the window leaves, so it is no part of the smallest one.
        let first = event_layout(d, plain, t, EVENT_W, phone);
        let first_side = first.side.filter(|_| !(phone && d.scene));
        let frame_h = if phone {
            event_frame_cap(first_side, first.stacked, TEXT_FLOOR_LINES * first.line / plain, 0.0, EVENT_MAX_BOX, min_w, first.cap_h).h
        } else {
            event_frame_cap(first.side, false, 0.0, first.below / plain, EVENT_MAX_BOX, min_w, first.cap_h).h
        };
        let min_h = frame_h + (chrome::title_grow() + footer_grow(d, up, plain)) / plain;
        o = super::dt_font::whole_scale(super::display::popup_o(base, min_w, min_h)).min((sw - 12.0) / min_w).max(plain);
    }
    let lay = if large {
        let max_w = event_width(o, sw, phone);
        let probe = event_layout(d, o, t, max_w, phone);
        let width = text_fit_width(widest_text(&probe), o, probe.side_w + probe.float.map_or(0.0, |(fw, _)| fw), max_w);
        // The captions centred over the window must fit its frame too (never past the cap).
        let size = super::dt_font::sheet_size(super::dt_font::Face::Subtitle, t);
        let width = width.max(caption_fit_width(widest_caption(d, size), o)).min(max_w);
        event_layout(d, o, t, width, phone)
    } else {
        // A scene beside its text needs the width of a phone held sideways, whatever the large windows are.
        let w = if d.scene && phone_sideways() { SCENE_SIDE_W.min((sw - 12.0) / o) } else { EVENT_W };
        event_layout(d, o, t, w, false)
    };
    chrome::under_message();
    let EventLayout { o, t, size, line, side, stacked, room, lines, rows, total, pic_h, res_h, items_h, lost_h, spells_h, below, f, shown, rs, caption, caption_size, float, .. } = lay;
    let row_h = |r: &MarkupRow| event_row_h(defeat, line, t, r);
    // The title strip's growth: the window is taller by it, and its frame and content move down.
    let grow = chrome::title_grow();
    let (w, h) = (f.w * o, f.h * o + grow + footer_grow(d, up, o));
    // The learnt-spell window held upright keeps a slot above its content for the spell card (the
    // owner's note of 2026-11-02, the mockup's card under the title): `pad` clear of the title strip,
    // the window's sides and the content below it. The card shown there is the tapped spell's, else
    // the first one learnt.
    let spell_text = super::display::spell_tip_text_for(chrome::k(), o, TEXT_REF);
    let card_size = |id: u32| -> Option<(f32, f32)> {
        let g = game?;
        let s = g.content.spells.iter().find(|s| s.id == id)?;
        let (cw, ch) = super::spellbook::spell_tip_size(g, s, o, spell_text);
        // The card's picture is larger here (`learnt_icon_side`): the card is at least as tall.
        let ch = ch.max(super::spellbook::learnt_icon_side(o));
        Some((cw + 2.0 * card_pad(pad), ch + 2.0 * card_pad(pad)))
    };
    // The window has no text, so the card takes its empty text box's place: the slot adds only what the
    // card needs beyond the box (and the box's gap under it).
    let box_room = (f.box_h + 10.0) * o;
    let card_h = d.spells.iter().filter_map(|&id| card_size(id)).map(|c| c.1).fold(0.0, f32::max);
    let slot_h = if pad > 0.0 { (card_h + pad - box_room).max(0.0) } else { 0.0 };
    let card_slot = pad > 0.0;
    // The window is the content plus `pad` on every side (the learnt-spell window, phone upright),
    // and the card's slot above the content.
    let (x, y) = event_origin(sw, sh, chrome::bar_height(), w + 2.0 * pad, h + 2.0 * pad + slot_h);
    let (x, y) = (x + pad, y + pad + slot_h);
    let outer = Rect::new(x - pad, y - pad - slot_h, w + 2.0 * pad, h + 2.0 * pad + slot_h);
    // The defeat look is the red marble (the original's window after a lost battle).
    let skin = if d.defeat { chrome::Skin::Red } else { chrome::Skin::Marble };
    if d.defeat || d.resource_report {
        chrome::window_with_title_color_grown(outer, &d.title, skin, false, Color::from_rgba(255, 255, 255, 255));
    } else {
        chrome::window_grown(outer, &d.title, skin, false);
    }
    let edge = o.max(1.0);
    // The event window's inner frames (0x4aaa4b, 0x4aaa79), as 0x48d710's.
    chrome::window_inner_frames_footed(outer, o, grow, footer_grow(d, up, o));
    let top = y + EVENT_BOX_TOP * o + grow;
    let mut cy = top;
    // The picture's left edge: beside the text (20 px in) or, stacked, centred across the window.
    // A floating picture is drawn over its box, so the box goes first (its frame is the same as below).
    if float.is_some() && !card_slot {
        chrome::text_box(Rect::new(x + f.box_x * o, top, f.box_w * o, f.box_h * o));
    }
    // A floating picture sits at the text's left, under the box's top (`float`); else as before.
    let pic_x = |pw: f32| if float.is_some() { x + (f.box_x + 20.0) * o } else { x + picture_x(stacked, f.w, pw) * o };
    let pic_y0 = if float.is_some() { top + EVENT_PAD * o } else { top + o };
    // The picture and its caption, `dy` below their place. A floating picture scrolls with its text
    // (Razdor's phone layout, not in the original): it is drawn after the text's first line is known.
    let draw_picture = |dy: f32| {
        let pic_y = pic_y0 + dy;
        match &d.picture {
            Some(Picture::Unit(u)) => {
                // Left of the text box, as the original's portrait (the box starts at 19 +
                // picture + 14); stacked, centred above it.
                let (pw, _) = side.unwrap_or((UNIT_BUST, UNIT_BUST));
                let r = Rect::new(pic_x(pw), pic_y, pw * o, pw * o);
                assets.draw_portrait(*u, Team::Player, r);
                chrome::silver_frame(r, 1.5 * o);
            }
            Some(Picture::Image(tex)) => {
                let (tw, th) = side.expect("picture dimensions");
                let r = Rect::new(pic_x(tw), pic_y, tw * o, th * o);
                if d.scene {
                    // Linear when the scene's picture is scaled, nearest at 1:1.
                    let at_1 = (r.w - tex.width()).abs() < 0.5 && (r.h - tex.height()).abs() < 0.5;
                    tex.set_filter(if at_1 { FilterMode::Nearest } else { FilterMode::Linear });
                }
                draw_texture_ex(tex, r.x, r.y, WHITE, DrawTextureParams { dest_size: Some(vec2(r.w, r.h)), ..Default::default() });
                draw_rectangle_lines(r.x, r.y, r.w, r.h, 2.0 * o, MARBLE_EDGE);
            }
            Some(Picture::Still(tex)) => {
                let (pw, ph) = side.unwrap_or((tex.width(), tex.height()));
                chrome::tex(tex, Rect::new(pic_x(pw), pic_y, pw * o, ph * o), WHITE)
            }
            Some(Picture::Side(tex)) => {
                let (pw, ph) = side.unwrap_or((tex.width(), tex.height()));
                let r = Rect::new(pic_x(pw), pic_y, pw * o, ph * o);
                chrome::tex(tex, r, WHITE);
                draw_rectangle_lines(r.x - 1.0, r.y - 1.0, r.w + 2.0, r.h + 2.0, 1.0, WHITE);
            }
            None => {}
        }
        // The leader's caption under the picture, centred on it, in the window's cream (`Dialog::caption`).
        if let (Some((pw, ph)), false) = (side, caption.is_empty()) {
            let cx = pic_x(pw) + pw * o / 2.0;
            let mut by = pic_y + ph * o + CAPTION_GAP * o + EVENT_BASELINE * t;
            for l in &caption {
                super::dt_font::with_original_face(super::dt_font::Face::Subtitle, || chrome::shadow_centered(l, cx, by, caption_size, CAPTION_INK));
                by += line;
            }
        }
    };
    if float.is_none() {
        draw_picture(0.0);
    }
    // The text box: under the picture when stacked (`f.top`), else where the picture's rows put it.
    cy += pic_h + f.top * o;
    let tb = Rect::new(x + f.box_x * o, cy, f.box_w * o, f.box_h * o);
    // The learnt-spell window held upright draws its spell card there instead of the empty box.
    if !card_slot && float.is_none() {
        chrome::text_box(tb);
    }
    let first = scrolled(d, total, shown, tb, o);
    if float.is_some() {
        // A floating picture moves up with the text's rows scrolled off (Razdor's phone layout, not in
        // the original), and is clipped to the box: a picture scrolled out above it is not drawn. The
        // clip ends before the text.
        let moved = scrolled_height(first, lines.len(), line, rows.iter().map(&row_h));
        let _clip = super::widgets::Clip::new(tb);
        draw_picture(-moved);
    }
    let shown_h = lines.iter().skip(first).take(shown).map(|_| line).sum::<f32>() + rows.iter().skip(first).take(shown).map(row_h).sum::<f32>();
    // A floating picture's text starts at the box's top; else the text is centred in the box.
    let mut ty = match float {
        Some(_) => tb.y + EVENT_PAD * o + EVENT_BASELINE * t,
        None => tb.y + ((tb.h - shown_h) / 2.0).max(EVENT_PAD * o).floor() + EVENT_BASELINE * t,
    };
    let text_x = tb.x + 20.0 * o;
    for l in lines.iter().skip(first).take(shown) {
        super::dt_font::with_original_face(super::dt_font::Face::Subtitle, || chrome::shadow_centered(l, tb.x + tb.w / 2.0, ty, size, Color::new(1.0, 0.9, 0.66, 1.0)));
        ty += line;
    }
    for (i, row) in rows.iter().enumerate().skip(first).take(shown) {
        // A row beside the floating picture starts past its column and is narrowed by it.
        match float {
            Some((fw, fh)) if float_beside(i, line, fh, o) => draw_markup_row(row, text_x + fw * o, ty, room - fw * o, size),
            _ => draw_markup_row(row, text_x, ty, room, size),
        }
        ty += row_h(row);
    }
    cy += tb.h + 10.0 * o;
    // The rewards (Razdor's, a phone): when they are taller than the room under the text
    // (`phone_fit`), they scroll in a clipped area of that room, by the wheel, a swipe or the bar.
    // The original's window grows instead, so its rewards never scroll (the room is their height
    // plus 5 px there).
    let rewards_top = cy;
    let rewards_room = (y + h - footer_h(d, up, o)) - rewards_top;
    let rewards_px = below - pic_h;
    let rew_clip = Rect::new(x, rewards_top, w, rewards_room.max(0.0));
    let scroll = rewards_px > rewards_room + 0.5;
    let mut clip = None;
    if scroll {
        let most = rewards_px - rewards_room;
        let mut s = d.rewards_scroll.get().clamp(0.0, most);
        swipe_rows(rew_clip, 40.0 * o);
        if !input_blocked() && rew_clip.contains(pointer().into()) {
            let wh = wheel();
            if wh != 0.0 {
                s = (s - wh.signum() * 40.0 * o).clamp(0.0, most);
            }
        }
        let bar = Rect::new(x + w - 16.0 * o, rewards_top + 6.0 * o, 12.0 * o, (rewards_room - 12.0 * o).max(0.0));
        scrollbar_px(bar, &mut s, most, rewards_room, 40.0 * o);
        d.rewards_scroll.set(s);
        clip = Some(super::widgets::Clip::new(rew_clip));
        cy = rewards_top - s;
    }
    if !d.resources.is_empty() {
        let cols = report_label_cols(d.resource_report, super::window_layout::portrait(), d.resources.len());
        let places = report_label_grid(d.resources.len(), cols, x, w, o, cy);
        let pitch = res_pitch(rs, o, d.resource_report);
        for (i, ((r, label), &(cx, baseline))) in d.resources.iter().zip(&places).enumerate() {
            // The original's caption face, every label in its green font ae249c (0x4d6114 sets
            // it on all four places), the mana's too.
            let c = if d.resource_report { report_label_ink(*r) } else { CAPTION };
            super::dt_font::with_original_face(super::dt_font::Face::Subtitle, || chrome::shadow_centered(label, cx, baseline, size, c));
            let row = (i / cols) as f32;
            resource_icon(*r, cx, cy + (27.0 + 35.0 * rs) * o + row * pitch, 70.0 * rs * o);
        }
        cy += res_h;
    }
    // The original stacks its rows from the bottom up (0x4a8ae8): the items gained lowest,
    // the units above them, the spells above those; each row its green caption centred over
    // the window and its icons spread by their count, centre i at W·(i+1)/(n+1).
    let spread = |n: usize, i: usize| x + w * (i + 1) as f32 / (n + 1) as f32;
    let caption = |key: &str, ours: &'static str, cy: f32| {
        let t = caption_text(key, ours);
        super::dt_font::with_original_face(super::dt_font::Face::Subtitle, || chrome::shadow_centered(&t, x + w / 2.0, cy + 18.0 * o, size, CAPTION));
    };
    let mut icons: Vec<(bool, u32, Rect)> = Vec::new();
    if !d.spells.is_empty() {
        caption("NewSpell", razdor::i18n::n_("New spells learnt:"), cy);
        let n = d.spells.len().min(4);
        for (i, &s) in d.spells.iter().enumerate().take(4) {
            let r = Rect::new(spread(n, i) - 25.0 * rs * o, cy + 26.0 * o, 50.0 * rs * o, 50.0 * rs * o);
            if let Some(def) = game.and_then(|g| g.content.spells.iter().find(|x| x.id == s)) {
                chrome::spell_icon(def, r);
                chrome::silver_frame(r, edge);
            }
            icons.push((true, s, r));
        }
        cy += spells_h;
    }
    // The units rows: the departed above the joined (0x4a8ae8 stacks them from the bottom
    // up), each its green caption centred (`[Event] DelUnit` / `AddUnit`) over its icons.
    for (units, key, ours) in [(&d.left, "DelUnit", razdor::i18n::n_("Characters departed:")), (&d.joined, "AddUnit", razdor::i18n::n_("Characters joined:"))] {
        if units.is_empty() {
            continue;
        }
        caption(key, ours, cy);
        for (&u, left) in units.iter().zip(unit_cells(units.len(), (w / o).round() as i32, rs)) {
            assets.draw_portrait(u, Team::Player, Rect::new(x + left * o, cy + 26.0 * o, UNIT_ICON * rs * o, UNIT_ICON * rs * o));
        }
        cy += unit_row(rs) * o;
    }
    // The lost row sits above the gained one (the original stacks its rows from the bottom
    // up: 0x4a8fe5 builds the gained row first, then the lost one, the units above them).
    if !d.lost.is_empty() {
        caption("DelItem", razdor::i18n::n_("Items lost:"), cy);
        // Up to four slots name an artifact (117–120), each 55 × 55 at W·(i+1)/(n+1) − 27
        // (0x4a8fe5, 0x4d5884's 0x37 picture cells).
        let n = d.lost.len().min(4);
        for (i, &item) in d.lost.iter().enumerate().take(4) {
            let r = Rect::new(spread(n, i) - 27.0 * rs * o, cy + 26.0 * o, 55.0 * rs * o, 55.0 * rs * o);
            assets.draw_item(item, r.x, r.y, r.w);
            icons.push((false, item.0, r));
        }
        cy += lost_h;
    }
    if !d.items.is_empty() {
        caption("AddItem", razdor::i18n::n_("Items received:"), cy);
        let n = d.items.len().min(8);
        for (i, &item) in d.items.iter().enumerate().take(8) {
            let r = Rect::new(spread(n, i) - 27.0 * rs * o, cy + 26.0 * o, 55.0 * rs * o, 55.0 * rs * o);
            assets.draw_item(item, r.x, r.y, r.w);
            icons.push((false, item.0, r));
        }
        cy += items_h;
    }
    if let Some(n) = &d.notice {
        // In the event text's own face and size, the original's cyan (90, 231, 255).
        super::dt_font::with_original_face(super::dt_font::Face::Subtitle, || chrome::shadow_centered(n, x + w / 2.0, cy + 18.0 * o, size, Color::new(0.35, 0.9, 1.0, 1.0)));
    }
    // A scrolled reward out of its area is not pressed or hovered; the clip ends before the buttons.
    if scroll {
        icons.retain(|(_, _, r)| rew_clip.contains(vec2(r.x + r.w / 2.0, r.y + r.h / 2.0)));
    }
    drop(clip);
    // The buttons, 95 × 36, 45 from the window's bottom; Razdor's own: they grow with the text
    // size (`button_grow`), centred in the footer, which grows with them (`footer_grow`).
    let g = super::display::button_grow();
    let dp = super::display::dp_px().unwrap_or(1.0);
    let up_ok = ok_look(d, up);
    let (bw, bh) = if up_ok { (OK_W_DP * dp, OK_H_DP * dp) } else { (95.0 * o * g, 36.0 * o * g + footer_extra(d, up, o)) };
    let foot = footer_h(d, up, o);
    // Centred in the window's own footer (`outer`: with the learnt-spell window's padding the footer is
    // `pad` lower than the content's foot).
    let by = outer.y + outer.h - foot + (foot - bh) / 2.0;
    // A left or right press on an icon shows its item or spell centred on the press, kept
    // inside the window, until the button is let go (0x4c1fec / 0x4c2048, the frame handler
    // 0x4cd558); the window's buttons wait meanwhile.
    let held = is_mouse_button_down(MouseButton::Left) || is_mouse_button_down(MouseButton::Right);
    if d.preview.get().is_some() && !held {
        d.preview.set(None);
    } else if d.preview.get().is_none() && (is_mouse_button_pressed(MouseButton::Left) || is_mouse_button_pressed(MouseButton::Right)) {
        let p: Vec2 = pointer().into();
        if let Some(&(spell, id, _)) = icons.iter().find(|(_, _, r)| r.contains(p)) {
            d.preview.set(Some((spell, id, p)));
        }
    }
    let p: Vec2 = pointer().into();
    let hovered = icons.iter().find(|(_, _, r)| r.contains(p)).map(|&(spell, id, _)| (spell, id));
    // The card of the item or spell under the pointer (or held) is drawn last, over the buttons
    // (`draw_tip`): it no longer ends the frame, so the buttons stay drawn; a button the card
    // covers is not pressable while the pointer is on the card (`tip_covers`).
    let tip = match (shown_preview(d.preview.get(), icon_hover(), hovered, p), game) {
        (Some((spell, id, at)), Some(game)) => {
            // The item tooltip is 272 wide and as tall as its text plus 32 (0x4cbab0). The spell card is
            // the book's cell size (286 × 112) at the window's scale: the original's full card at the
            // pointer, with its cost and duration lines (the player's frames 625-626: 402 × 157 px at 1920).
            // Its text and box grow as the item pop-up's do (Razdor's, a phone's text was tiny).
            let spell_def = if spell { game.content.spells.iter().find(|s| s.id == id) } else { None };
            let spell_text = super::display::spell_tip_text_for(chrome::k(), o, TEXT_REF);
            let (pw, ph) = if spell {
                spell_def.map_or((286.0 * o, 112.0 * o), |s| super::spellbook::spell_tip_size(game, s, o, spell_text))
            } else {
                super::item_text::tooltip_size(game, ItemId(id), o)
            };
            // The learnt-spell window held upright: the card's paper gets `card_pad` around its content.
            let (pw, ph) = if pad > 0.0 && spell { (pw + 2.0 * card_pad(pad), ph + 2.0 * card_pad(pad)) } else { (pw, ph) };
            let px = (at.x - pw / 2.0).clamp(x + 10.0, (x + w - 10.0 - pw).max(x + 10.0));
            let py = (at.y - ph / 2.0).clamp(y + 10.0, (y + h - 10.0 - ph).max(y + 10.0));
            // On a phone the card goes above the finger, clear of it (`popup::placed`).
            let card = super::popup::placed(Rect::new(px, py, pw, ph), (at.x, at.y), (pw, ph));
            let card = if pad > 0.0 && spell { learnt_slot(outer, o, grow, pad, (card.w, card.h)) } else { card };
            Some((spell, id, card))
        }
        // The learnt-spell window held upright: the first spell's card fills the slot until one is tapped.
        _ if card_slot => d.spells.first().and_then(|&id| card_size(id).map(|c| (true, id, learnt_slot(outer, o, grow, pad, c)))),
        _ => None,
    };
    if d.question {
        let answer = answer_key();
        // Yes at a quarter of the window, No at three quarters (the original's question,
        // measured on its «Просьба торговца»: centres at 0.24 W and 0.76 W).
        let (yes_x, no_x) = question_buttons_x(x, w, bw);
        let yes = dialog_button(yes_x, by, bw, bh, tr("Yes"), !tip_covers(tip.map(|t| t.2), p, Rect::new(yes_x, by, bw, bh))) || answer == Some(true);
        let no = dialog_button(no_x, by, bw, bh, tr("No"), !tip_covers(tip.map(|t| t.2), p, Rect::new(no_x, by, bw, bh))) || answer == Some(false);
        draw_tip_padded(tip, game, assets, o, card_pad(pad));
        return if yes {
            Some(Close::Yes)
        } else if no {
            Some(Close::No)
        } else {
            None
        };
    }
    // The plain defeat report (the lost army, no event behind it): two red buttons, «Загрузить
    // последнее сохранение» (Razdor's, the owner's request; disabled with no save) and the OK,
    // now «Выйти в главное меню» (0x4c206c → 0x4bfb34). Its keyboard close is the exit too.
    // Any other window keeps the OK, the language file's `[Buttons] Ok` («Ок»); in the defeat
    // look the button is the red one (0x4aa263).
    let (ok, load) = if d.defeat && d.event.is_none() {
        let load_label = tr("Load the last save");
        let exit_label = tr("Exit to main menu");
        let [load_r, exit_r] = defeat_button_rects(x, w, by, bh, o, [chrome::button_label_width(bh, load_label), chrome::button_label_width(bh, exit_label)]);
        let tip_rect = tip.map(|t| t.2);
        let load_on = d.load_last && !tip_covers(tip_rect, p, load_r);
        let exit_on = !tip_covers(tip_rect, p, exit_r);
        let (_, load_down, load_pressed) = button_state(load_r, load_on);
        chrome::defeat_button(load_r, load_label, load_on, load_down);
        let (_, exit_down, exit_pressed) = button_state(exit_r, exit_on);
        chrome::defeat_button(exit_r, exit_label, exit_on, exit_down);
        if load_pressed || exit_pressed {
            super::audio::cue(super::audio::Cue::Button);
        }
        (exit_pressed, load_pressed)
    } else {
        let ok_label = chrome::ui_text("Buttons", "Ok").filter(|_| razdor::i18n::lang() == razdor::i18n::Lang::Ru).unwrap_or_else(|| "OK".to_string());
        let ok_r = Rect::new(x + (w - bw) / 2.0, by, bw, bh);
        let ok_on = !tip_covers(tip.map(|t| t.2), p, ok_r);
        let ok = if d.defeat {
            let (_, down, pressed) = button_state(ok_r, ok_on);
            chrome::defeat_button(ok_r, &ok_label, ok_on, down);
            if pressed {
                super::audio::cue(super::audio::Cue::Button);
            }
            pressed
        } else if up_ok {
            ok_button_large(ok_r, &ok_label, ok_on, dp)
        } else {
            dialog_button(ok_r.x, ok_r.y, bw, bh, &ok_label, ok_on)
        };
        (ok, false)
    };
    // Any key but Tab, Alt and the Up and Down arrows, on its release (0x4cd558): Space,
    // Enter and Esc alike. Closed on the release, the key is no longer held when the map
    // takes over, so the hero walks on.
    if super::widgets::ok_key_pressed() {
        d.key_down.set(true);
    }
    draw_tip_padded(tip, game, assets, o, card_pad(pad));
    if load {
        return Some(Close::LoadLast);
    }
    (ok || (d.key_down.get() && super::widgets::ok_key_released())).then_some(Close::Ok)
}

/// The phone's large OK (`ok_look`): a marble button whose label is [`OK_LABEL_DP`] dp, drawn at
/// the window's own position; pressed as [`button`] is.
fn ok_button_large(r: Rect, label: &str, enabled: bool, dp: f32) -> bool {
    let (_, down, pressed) = button_state(r, enabled);
    chrome::marble_button_sized(r, label, enabled, down, OK_LABEL_DP * dp);
    if pressed {
        super::audio::cue(super::audio::Cue::Button);
    }
    pressed
}

/// The item or spell card shown over a window (`draw_content`, `draw_village_event`): a spell's
/// card or an item's tooltip, its rectangle `card` (already placed), drawn with its shadow.
/// The spell card's place in the learnt-spell window held upright: centred under the title strip,
/// `pad` below it, no wider than the window less `pad` on each side.
fn learnt_slot(outer: Rect, o: f32, grow: f32, pad: f32, (w, h): (f32, f32)) -> Rect {
    let w = w.min(outer.w - 2.0 * (pad + 4.0 * o));
    Rect::new(outer.x + (outer.w - w) / 2.0, outer.y + 31.0 * o + grow + pad, w, h)
}

/// The inner padding of the spell card in the learnt-spell window held upright (0 elsewhere).
fn card_pad(window_pad: f32) -> f32 {
    window_pad * 0.8
}

fn draw_tip(tip: Option<(bool, u32, Rect)>, game: Option<&Game>, assets: &Assets, o: f32) {
    draw_tip_padded(tip, game, assets, o, 0.0)
}

/// [`draw_tip`] with the spell card's inner padding `pad` (the learnt-spell window held upright).
fn draw_tip_padded(tip: Option<(bool, u32, Rect)>, game: Option<&Game>, assets: &Assets, o: f32, pad: f32) {
    let (Some((spell, id, card)), Some(game)) = (tip, game) else {
        return;
    };
    draw_rectangle(card.x + 8.0, card.y + 8.0, card.w, card.h, Color::new(0.0, 0.0, 0.0, 0.45));
    if spell {
        if let Some(s) = game.content.spells.iter().find(|s| s.id == id) {
            super::spellbook::spell_tip_card_padded(game, s, card, o, super::display::spell_tip_text_for(chrome::k(), o, TEXT_REF), pad);
        }
    } else {
        super::item_text::draw(game, assets, ItemId(id), card, super::item_text::ItemBox::Tooltip, o);
    }
}

/// Whether the card `tip` (drawn over a window) covers the button `r` while the pointer `p` is on
/// the card: then the button is not pressable (it is drawn, under the card). Pure.
pub fn tip_covers(tip: Option<Rect>, p: Vec2, r: Rect) -> bool {
    tip.is_some_and(|t| t.contains(p) && t.overlaps(&r))
}

/// Village offers and results share the original's 634 px wide event window.
/// The illustration stays beside the text, with rewards below and a framed footer.
fn draw_village_event(d: &Dialog, assets: &Assets, game: Option<&Game>) -> Option<Close> {
    chrome::under_message();
    let picture = match &d.picture { Some(Picture::Side(t)) => Some(t), _ => None };
    // The window's height in the original's pixels, for Razdor's large windows (the owner's
    // request: phones' text too small): the footer and the frame (114), the rewards (110), the
    // illustration's height (210 without one).
    let rewards = !d.items.is_empty() || !d.resources.is_empty();
    let need = 114.0 + if rewards { 110.0 } else { 0.0 } + picture.map_or(210.0, |t| t.height());
    let base = chrome::k() * 0.9375;
    let o = super::display::popup_o(base, 634.0, need).min((screen_width() - 12.0) / 634.0);
    let w = 634.0 * o;
    // The text takes Razdor's text size (`display::text_o`) at the window's scale with the large
    // windows off, so it is the same with them on; the large windows grow the window only.
    let t = super::display::text_for(base.min((screen_width() - 12.0) / 634.0), TEXT_REF);
    let size = 17.0 * t;
    let line_h = 18.0 * t;
    let pw = picture.map_or(106.0, |t| t.width()) * o;
    let ph = picture.map_or(210.0, |t| t.height()) * o;
    let text_w = w - pw - 50.0 * o;
    let rows = markup_rows(d.marked.as_deref().unwrap_or(""), text_w - 40.0 * o, size);
    let reward_h = if rewards { 110.0 * o } else { 0.0 };
    // Razdor's own: the OK, Yes and No buttons grow with the text size (`button_grow`), and the
    // footer with them: the window is taller by the buttons' growth, its footer keeps its top.
    let g = super::display::button_grow();
    let (bw, bh) = (96.0 * o * g, 35.0 * o * g);
    let foot_grow = bh - 35.0 * o;
    let fixed = 114.0 * o + reward_h + foot_grow;
    // The title strip's growth is part of the window's height (`chrome::title_grow`).
    let grow = chrome::title_grow();
    let available = (screen_height() - chrome::bar_height() - fixed - grow - 8.0).max(60.0 * o);
    let panel_h = ph.max(rows.len() as f32 * line_h + 36.0 * o).min(available);
    let shown = ((panel_h - 36.0 * o) / line_h).floor().max(1.0) as usize;
    let h = fixed + panel_h + grow;
    let x = ((screen_width() - w) / 2.0).round();
    let y = ((screen_height() - chrome::bar_height() - h) / 2.0).max(2.0).round();
    chrome::window_grown(Rect::new(x, y, w, h), &d.title, chrome::Skin::Marble, false);
    let footer = Rect::new(x + 2.0 * o, y + h - 55.0 * o - foot_grow, w - 4.0 * o, 53.0 * o + foot_grow);
    // The village window is ae2520's kind, with 0x48d710's inner frames (moved down with the
    // taller title strip).
    chrome::window_inner_frames_grown(Rect::new(x, y, w, h), o, grow);
    let top = y + 45.0 * o + grow;
    if let Some(t) = picture {
        let r = Rect::new(x + 18.0 * o, top, pw, ph.min(panel_h));
        chrome::tex(t, r, WHITE);
        chrome::silver_frame(r, o.max(1.0));
    }
    let tb = Rect::new(x + 32.0 * o + pw, top, text_w, panel_h);
    chrome::text_box(tb);
    let first = scrolled(d, rows.len(), shown, tb, o);
    let count = rows.len().saturating_sub(first).min(shown);
    let text_top = tb.y + (tb.h - count as f32 * line_h) / 2.0;
    let room = tb.w - 40.0 * o - if rows.len() > shown { 16.0 * o } else { 0.0 };
    for (i, row) in rows.iter().skip(first).take(shown).enumerate() {
        draw_markup_row(row, tb.x + 20.0 * o, text_top + i as f32 * line_h + size, room, size);
    }
    let reward_y = top + panel_h + 14.0 * o;
    // The reward's card under the pointer, drawn last over the buttons (`draw_tip`), as the
    // window's own (`draw_content`): the buttons stay drawn.
    let mut tip: Option<(bool, u32, Rect)> = None;
    let p: Vec2 = pointer().into();
    if !d.items.is_empty() {
        let caption = chrome::ui_text("Event", "AddItem").filter(|_| razdor::i18n::lang() == razdor::i18n::Lang::Ru)
            .unwrap_or_else(|| tr("Items received:").to_string());
        chrome::shadow_centered(&caption, x + w / 2.0, reward_y + 15.0 * o, size, CAPTION);
        for (i, &item) in d.items.iter().enumerate() {
            let cx = x + w * (i + 1) as f32 / (d.items.len() + 1) as f32;
            let r = Rect::new(cx - 25.0 * o, reward_y + 28.0 * o, 50.0 * o, 50.0 * o);
            assets.draw_item(item, r.x, r.y, r.w);
            // The item under the pointer shows its description while a button is held (the original's,
            // on the desktop too), and in a phone's touch modes at once on hover (`icon_hover`).
            let pressed = is_mouse_button_down(MouseButton::Left) || is_mouse_button_down(MouseButton::Right);
            if r.contains(pointer().into()) && (pressed || icon_hover()) {
                if let Some(game) = game {
                    let (tw, th) = super::item_text::tooltip_size(game, item, o);
                    if tip.is_none() {
                        tip = Some((false, item.0, Rect::new(x + (w - tw) / 2.0, y, tw, th)));
                    }
                }
            }
        }
    }
    for (i, (resource, label)) in d.resources.iter().enumerate() {
        let cx = x + w * (i + 1) as f32 / (d.resources.len() + 1) as f32;
        chrome::shadow_centered(label, cx, reward_y + 15.0 * o, size, MANA);
        resource_icon(*resource, cx, reward_y + 56.0 * o, 65.0 * o);
    }
    let by = footer.y + (footer.h - bh) / 2.0;
    if d.question {
        // The launch's «Продолжить игру?» loads a game: only its button says yes (a key does not).
        let answer = answer_key().filter(|&yes| !(yes && d.resume));
        let tip_rect = tip.map(|t| t.2);
        let yes_r = Rect::new(x + w * 0.24 - bw / 2.0, by, bw, bh);
        let no_r = Rect::new(x + w * 0.76 - bw / 2.0, by, bw, bh);
        let yes = button(yes_r.x, by, bw, bh, tr("Yes"), !tip_covers(tip_rect, p, yes_r));
        let no = button(no_r.x, by, bw, bh, tr("No"), !tip_covers(tip_rect, p, no_r));
        draw_tip(tip, game, assets, o);
        return if yes || answer == Some(true) { Some(Close::Yes) } else if no || answer == Some(false) { Some(Close::No) } else { None };
    }
    let ok_r = Rect::new(x + (w - bw) / 2.0, by, bw, bh);
    let ok = button(ok_r.x, by, bw, bh, tr("OK"), !tip_covers(tip.map(|t| t.2), p, ok_r));
    if super::widgets::ok_key_pressed() { d.key_down.set(true); }
    draw_tip(tip, game, assets, o);
    (ok || (d.key_down.get() && super::widgets::ok_key_released())).then_some(Close::Ok)
}

#[cfg(test)]
mod tests {
    /// A package map's own victory words replace the stock ones; without them the window is as before.
    #[test]
    fn a_package_victory_shows_the_maps_own_words() {
        let own = super::Dialog::package_victory(Some(("The yard".into(), "All are home.".into())));
        assert_eq!((own.title.as_str(), own.text.as_slice(), own.package_end), ("The yard", ["All are home.".to_string()].as_slice(), true));
        let stock = super::Dialog::package_victory(None);
        assert!(!stock.title.is_empty() && stock.text.is_empty() && stock.package_end);
    }

    #[test]
    fn scene_picture_keeps_proportions_and_stops_at_twice_its_size() {
        assert_eq!(scene_picture(64.0, 48.0, 1000.0, 1000.0), (128.0, 96.0));
        assert_eq!(scene_picture(640.0, 480.0, 600.0, 2000.0), (600.0, 450.0));
        let (w, h) = scene_picture(640.0, 480.0, 2000.0, 240.0);
        assert!((h - 240.0).abs() < 1e-3 && (w - 320.0).abs() < 1e-3);
    }

    /// Beside its text a scene's picture is as tall as the box, and the window still ends above the bar.
    #[test]
    fn a_scene_beside_its_text_fits_a_phone_held_sideways() {
        let (sh, bar, grow, o) = (1080.0, 230.0, 90.0, 1.875);
        let (pw, ph) = scene_picture(640.0, 480.0, 410.0, scene_beside_height(sh, bar, grow, o));
        let f = event_frame_cap(Some((pw, ph)), false, 40.0, 0.0, EVENT_MAX_BOX, 860.0, 0.0);
        assert!(f.h * o + grow + bar <= sh, "{}", f.h * o + grow + bar);
        assert!(ph > 200.0 && f.box_w > pw / 2.0, "{ph} {}", f.box_w);
    }

    /// A scene window of a 640x480 picture and five lines of text fits the screens: the picture takes
    /// what the window leaves over the text's floor, and the window's height adds up to the screen.
    #[test]
    fn scene_window_fits_the_screens() {
        for (sw, sh) in [(800.0, 600.0), (1280.0, 800.0), (3840.0, 2160.0), (2400.0, 1080.0), (1080.0, 2400.0)] {
            for o in [1.0_f32, 1.5, 2.0] {
                let (bar, grow) = (40.0, 0.0);
                let w = if sw < sh { 480.0 } else { EVENT_W };
                let max_h = scene_max_height(sh, bar, grow, o, EVENT_LINE);
                let (pw, ph) = scene_picture(640.0, 480.0, w - 40.0, max_h);
                assert!(ph <= max_h + 1e-3 && pw <= w - 40.0 + 1e-3);
                let window = (bar + 4.0 + grow) + (1.0 + ph + STACK_GAP) * o + TEXT_FLOOR_LINES * EVENT_LINE + (2.0 * EVENT_PAD + EVENT_REST) * o;
                assert!(window <= sh + 1e-3, "{sw}x{sh} at {o}: {window}");
            }
        }
    }

    use super::*;

    /// The original's question at 1024×768 (window 634 wide at x 195): Да centred near 345,
    /// Нет near 677; the captions «Деньги»… come from `[Event] Resource0..3`.
    #[test]
    fn the_touchpad_shows_the_icon_under_the_cursor() {
        let at = Vec2::new(100.0, 50.0);
        let other = Vec2::new(7.0, 9.0);
        // A held preview wins over a hover.
        assert_eq!(shown_preview(Some((true, 3, other)), true, Some((false, 5)), at), Some((true, 3, other)));
        // Not resting (the caller passes touchpad && rested: off, or not rested yet), a hover shows nothing.
        assert_eq!(shown_preview(None, false, Some((false, 5)), at), None);
        // On and rested, a hover shows the icon at the cursor.
        assert_eq!(shown_preview(None, true, Some((false, 5)), at), Some((false, 5, at)));
        // On and rested, with no icon under the cursor, nothing.
        assert_eq!(shown_preview(None, true, None, at), None);
    }

    /// Razdor's (a player's report, 2026-11-01): an item's card over the window never takes the
    /// OK button away. Only a button the card covers, with the pointer on the card, is not
    /// pressable; with no card, or the pointer off it, every button is.
    #[test]
    fn a_card_under_the_pointer_covers_only_the_buttons_it_overlaps() {
        let card = Some(Rect::new(100.0, 100.0, 272.0, 200.0));
        let ok = Rect::new(300.0, 400.0, 95.0, 36.0);
        let low = Rect::new(200.0, 260.0, 95.0, 36.0);
        assert!(tip_covers(card, vec2(150.0, 150.0), low), "the pointer on the card, the button under it");
        assert!(!tip_covers(card, vec2(10.0, 10.0), low), "the pointer off the card: pressable");
        assert!(!tip_covers(card, vec2(150.0, 150.0), ok), "the card does not reach the button");
        assert!(!tip_covers(None, vec2(150.0, 150.0), low), "no card: pressable");
    }

    #[test]
    fn a_question_s_buttons_stand_at_a_quarter_and_three_quarters() {
        let (yes, no) = question_buttons_x(195.0, 634.0, 95.0);
        assert!(((yes + 47.5) - 347.0).abs() < 4.0, "{yes}");
        assert!(((no + 47.5) - 677.0).abs() < 4.0, "{no}");
        assert_eq!(resource_word(Resource::Experience), tr("Experience"));
    }

    #[test]
    fn the_text_scrollbar_grows_with_the_window() {
        let tb = Rect::new(100.0, 50.0, 600.0, 300.0);
        assert_eq!(text_scrollbar_rect(tb, 1.0), Rect::new(684.0, 56.0, 12.0, 288.0), "the original's scale: as before");
        let r = text_scrollbar_rect(tb, 3.0);
        assert_eq!((r.x, r.y, r.w, r.h), (652.0, 68.0, 36.0, 264.0), "a phone's window three times larger: the bar too");
    }

    /// 0x4a9deb: a victory shows only the resources it brought, none when it brought none.
    #[test]
    fn a_victory_shows_only_the_resources_it_brought() {
        assert!(victory_resources(0, 0).is_empty(), "no «Деньги + 0»");
        let kinds = |v: Vec<(Resource, String)>| v.into_iter().map(|(r, _)| r).collect::<Vec<_>>();
        assert_eq!(kinds(victory_resources(160, 0)), vec![Resource::Gold]);
        assert_eq!(kinds(victory_resources(0, 25)), vec![Resource::Mana]);
        assert_eq!(kinds(victory_resources(160, 25)), vec![Resource::Gold, Resource::Mana]);
    }

    /// 0x4a9d29..0x4a9d74, 0x4a9deb: the noon report's places, signs, and no zero place.
    #[test]
    fn the_noon_report_shows_its_signs_and_leaves_out_what_is_zero() {
        let report = report_resources(19260, 2000, 500, 595);
        let labels: Vec<&str> = report.iter().map(|(_, l)| l.as_str()).collect();
        assert_eq!(labels.len(), 4);
        assert!(labels[0].ends_with(" = 19260") && labels[1].ends_with(" = 2000"), "{labels:?}");
        assert!(labels[2].ends_with(" + 500") && labels[3].ends_with(" - 595"), "{labels:?}");
        let kinds: Vec<Resource> = report_resources(100, 0, 0, 40).into_iter().map(|(r, _)| r).collect();
        assert_eq!(kinds, vec![Resource::Gold, Resource::Wages]);
        assert!(report_resources(0, 0, 0, 0).is_empty());
    }

    /// Razdor's, the owner's request: the defeat report's two buttons fit a 634 and a 480 px
    /// wide window (× `o`), never overlap, sit centred at a quarter and three quarters, and
    /// both are at least 95 × 36 px; a label too wide for its share shrinks the pair by one
    /// factor.
    #[test]
    fn the_defeat_buttons_fit_the_window_side_by_side() {
        for o in [1.0_f32, 1.5, 2.0] {
            for w_ref in [634.0_f32, 480.0] {
                let (x, w) = (3.0, w_ref * o);
                let (bh, by) = (36.0 * o, 500.0);
                for labels in [[120.0 * o, 90.0 * o], [230.0 * o, 150.0 * o], [400.0 * o, 400.0 * o]] {
                    let [a, b] = defeat_button_rects(x, w, by, bh, o, labels);
                    let tag = format!("o {o} w {w} labels {labels:?}: {a:?} {b:?}");
                    assert!(a.x >= x && b.x + b.w <= x + w, "inside the window: {tag}");
                    assert!(a.x + a.w <= b.x, "no overlap: {tag}");
                    assert!(a.w >= 95.0 * o && b.w >= 95.0 * o, "at least 95: {tag}");
                    assert!(a.y == by && b.y == by && a.h == bh && b.h == bh, "one row: {tag}");
                    let centre = |r: Rect| r.x + r.w / 2.0;
                    assert!((centre(a) - (x + w * 0.25)).abs() < 0.01 && (centre(b) - (x + w * 0.75)).abs() < 0.01, "centred at 1/4 and 3/4: {tag}");
                }
                // Short labels: each keeps its own width, the label plus its padding (at least 95).
                let [a, b] = defeat_button_rects(x, w, by, bh, o, [120.0 * o, 90.0 * o]);
                assert!((a.w - 144.0 * o).abs() < 0.01 && (b.w - 114.0 * o).abs() < 0.01, "unshrunk: {a:?} {b:?}");
            }
        }
    }

    /// The won battle's report (0x4a9d88): the beaten one's line in white, then each prize's
    /// line after an empty row, mana in the blue tint; "nothing" only when nothing was won.
    #[test]
    fn the_victory_report_is_built_as_the_original_s() {
        use razdor::rules::game::Beat;
        let ini = |key: &str, _: &'static str| format!("<{key}{}>", if key == "Victory" { " #NAME1" } else if key.ends_with("Building") || key.ends_with("Ruines") { " #NAME2" } else { "" });
        let army = victory_markup(&Beat::Army("Мостовые братья".into()), 160, 2, 0, &ini);
        assert_eq!(army, "^*<Victory Мостовые братья>");
        let nameless = victory_markup(&Beat::Army(String::new()), 0, 0, 0, &ini);
        assert_eq!(nameless, "^*<Victory <NoNameArmy>>\r\n\r\n^<VictoryEmpty>");
        let ruins = victory_markup(&Beat::Place { ruins: true, owner: "Колдун".into() }, 0, 0, 5, &ini);
        assert_eq!(ruins, "^*<VictoryRuines Колдун>\r\n\r\n^|<VictoryMana>");
        let fort = victory_markup(&Beat::Place { ruins: false, owner: " ".into() }, 50, 0, 0, &ini);
        assert!(fort.starts_with("^*<VictoryNoNameBuilding #NAME2>"), "{fort}");
    }

    /// Deviation (a player's report, the owner's decision of 2026-11-03): the victory text has
    /// no gold or loot line; the resource row and the loot's caption say it. The mana line and
    /// the nothing-won line stay.
    #[test]
    fn the_victory_text_has_no_gold_or_loot_line() {
        use razdor::rules::game::Beat;
        let ini = |key: &str, _: &'static str| format!("<{key}>");
        let rich = victory_markup(&Beat::Army("A".into()), 160, 4, 25, &ini);
        assert_eq!(rich, "^*<Victory>\r\n\r\n^|<VictoryMana>");
        assert!(!rich.contains("VictoryGold") && !rich.contains("VictoryItems"), "{rich}");
        let gold_only = victory_markup(&Beat::Army("A".into()), 160, 0, 0, &ini);
        assert_eq!(gold_only, "^*<Victory>");
    }

    /// The lost battle's report (0x4aa76c): the defeat look, no event behind it (so its OK
    /// ends the game), the defeat text centred in the plain tint, an empty row, the info
    /// centred in the orange one.
    #[test]
    fn the_defeat_report_is_the_event_window_in_its_defeat_look() {
        use razdor::dt::markup::{parse, Align, Ink};
        let d = Dialog::defeat(true);
        assert!(d.defeat && d.event.is_none() && !d.question && d.chord);
        let lines = parse(d.marked.as_deref().unwrap());
        assert_eq!(lines.len(), 3);
        assert_eq!((lines[0].ink, lines[0].align), (Ink::Plain, Align::Centre));
        assert!(lines[1].text.trim_matches('_').is_empty());
        assert_eq!((lines[2].ink, lines[2].align), (Ink::At, Align::Centre));
    }

    /// The won battle's report waits its 250 ms after the screen closes (0x4af658), then shows.
    /// The defeat report as the original lays it out at 1024×768 (captured under Wine): 634 ×
    /// 247 at (195, 217), centred over the 1024×682 map view; Stnd-1 (128²) at the side, the
    /// text box 454 wide from x + 161 and as tall as the picture, two lines, a gap row, two
    /// lines (4 × 19 + 12 = 88, centred in it).
    #[test]
    fn the_event_window_stands_as_the_original_s() {
        let f = event_frame(Some((128.0, 128.0)), false, 88.0, 0.0, EVENT_MAX_BOX, EVENT_W);
        assert_eq!(f, EventFrame { w: 634.0, h: 247.0, box_x: 161.0, box_w: 454.0, box_h: 128.0, top: 0.0 });
        assert_eq!(event_origin(1024.0, 768.0, 86.0, f.w, f.h), (195.0, 217.0));
        // No picture: the box at least 92, else the text and 16 above and below.
        assert_eq!(event_frame(None, false, 19.0, 0.0, EVENT_MAX_BOX, EVENT_W).box_h, 92.0);
        assert_eq!(event_frame(None, false, 190.0, 0.0, EVENT_MAX_BOX, EVENT_W), EventFrame { w: 634.0, h: 341.0, box_x: 19.0, box_w: 596.0, box_h: 222.0, top: 0.0 });
        // A text taller than 499 scrolls in a box of 499 (0x4aa88a), or less on a short screen.
        assert_eq!(event_frame(None, false, 900.0, 0.0, EVENT_MAX_BOX, EVENT_W).box_h, 499.0);
        assert_eq!(event_frame(None, false, 900.0, 0.0, 300.0, EVENT_W).box_h, 300.0);
    }

    /// A leader's caption under a picture takes room under it in the side box (the box grows to
    /// hold it) and above the box when stacked; without one the frame is the picture's.
    #[test]
    fn a_leader_caption_under_the_picture_fits_its_box() {
        let side = Some((UNIT_BUST, UNIT_BUST));
        let with = event_frame_cap(side, false, 19.0, 0.0, EVENT_MAX_BOX, EVENT_W, 40.0);
        assert_eq!(with.box_h, 1.0 + UNIT_BUST + 40.0, "the picture, its 1 px and the caption");
        assert_eq!(with.top, 0.0, "beside the box, nothing stacks above it");
        assert_eq!(event_frame_cap(side, false, 19.0, 0.0, EVENT_MAX_BOX, EVENT_W, 0.0), event_frame(side, false, 19.0, 0.0, EVENT_MAX_BOX, EVENT_W));
        let stacked = event_frame_cap(side, true, 19.0, 0.0, EVENT_MAX_BOX, EVENT_W, 40.0);
        assert_eq!(stacked.top, 1.0 + UNIT_BUST + STACK_GAP + 40.0, "the caption sits above the box, under the picture");
    }

    /// The leader's caption never draws past its picture's column (a player's report: «Проповедник
    /// Алластер» was cut at the window's edge). Two words wrap onto lines inside the column; a single
    /// word wider than the column is cut with «…»; a short name is left as it is. Widths: 8 px a char.
    #[test]
    fn a_leader_caption_stays_inside_its_picture_column() {
        let measured = |s: &str| s.chars().count() as f32 * 8.0;
        let two = caption_lines("Проповедник Алластер", 120.0, measured);
        assert_eq!(two, vec!["Проповедник".to_string(), "Алластер".to_string()], "two words wrap onto two lines");
        assert!(two.iter().all(|l| measured(l) <= 120.0), "every line inside the column: {two:?}");
        assert_eq!(caption_lines("Проповедник Алластер", 200.0, measured), vec!["Проповедник Алластер".to_string()], "a name that fits keeps its words");
        let long = "Преподобнейшийархиепископпроповедническийнеобыкновенныйвеликий";
        let one = caption_lines(long, 120.0, measured);
        assert_eq!(one.len(), 1, "one word stays one line: {one:?}");
        assert!(one[0].ends_with('…'), "a word too wide for the column is cut: {one:?}");
        assert!(measured(&one[0]) <= 120.0, "the cut word is inside the column: {one:?}");
        let many = caption_lines("а б в г д е ж з и к л м н о п р с т у ф х ц ч ш щ", 16.0, measured);
        assert!(many.len() <= CAPTION_MAX_LINES && many.iter().all(|l| measured(l) <= 16.0), "never more than three lines: {many:?}");
        assert_eq!(caption_lines("Алластер", 400.0, measured), vec!["Алластер".to_string()], "a short name is left whole");
    }

    /// A floating picture: the box is as tall as the text or the picture's block, whichever is taller,
    /// and the rows from under the block (its gap included) are the full width again.
    #[test]
    fn a_floating_picture_moves_up_by_the_text_scrolled_off_the_box() {
        assert_eq!(scrolled_height(0, 3, 19.0, std::iter::empty()), 0.0, "nothing scrolled");
        assert_eq!(scrolled_height(2, 3, 19.0, std::iter::empty()), 38.0, "two lines");
        assert_eq!(scrolled_height(3, 0, 19.0, [19.0, 8.0, 19.0].into_iter()), 46.0, "three rows of 19, 8 and 19");
        assert_eq!(scrolled_height(1, 0, 19.0, [19.0, 8.0].into_iter()), 19.0, "one row");
        assert_eq!(scrolled_height(5, 0, 19.0, [19.0, 8.0].into_iter()), 27.0, "clamped to the rows there are");
    }

    #[test]
    fn a_floating_picture_sits_in_the_box_and_narrows_only_the_rows_beside_it() {
        let short = float_frame(19.0, 133.0, 0.0, EVENT_MAX_BOX, EVENT_W);
        assert_eq!(short.box_h, 133.0 + 2.0 * EVENT_PAD, "the picture's block is taller than the text");
        assert_eq!(short.top, 0.0, "the picture is inside the box");
        assert_eq!(short.box_w, EVENT_W - 38.0, "the box takes the full inner width");
        let long = float_frame(300.0, 133.0, 0.0, EVENT_MAX_BOX, EVENT_W);
        assert_eq!(long.box_h, 300.0 + 2.0 * EVENT_PAD, "the text is taller than the picture");
        assert!(float_beside(0, 19.0, 133.0, 1.0), "the first row is beside the picture");
        assert!(float_beside(7, 19.0, 133.0, 1.0), "a row whose top is under the block but within the gap is still beside it");
        assert!(!float_beside(8, 19.0, 133.0, 1.0), "the row under the block and its gap is the full width");
    }

    /// Held upright, a unit's portrait (or any picture) stands centred on top of the event text, and
    /// the text box takes the window's full inner width under it (a player's request: the portrait
    /// squeezed the text into a narrow box). Nothing overlaps: the box ends above the rewards, which end
    /// above the OK's footer. Beside the text (the desktop, sideways) the picture keeps its place.
    #[test]
    fn a_picture_held_upright_stands_above_a_full_width_text_box() {
        let w = EVENT_W;
        let rewards = 79.0;
        for side in [(UNIT_BUST * BIG_PICTURE, UNIT_BUST * BIG_PICTURE), (220.0, 128.0)] {
            let f = event_frame(Some(side), true, 190.0, rewards, EVENT_MAX_BOX, w);
            let pic = Rect::new(picture_x(true, w, side.0), 1.0, side.0, side.1);
            assert!((pic.x + pic.w / 2.0 - w / 2.0).abs() < 0.01, "the picture is centred across the window: {pic:?}");
            assert_eq!(f.top, pic.bottom() + STACK_GAP, "the box starts STACK_GAP under the picture");
            assert_eq!((f.box_x, f.box_w), (19.0, w - 38.0), "the text box takes the full inner width");
            assert_eq!(f.h, f.top + f.box_h + rewards + EVENT_REST, "the window is the picture, the box, the rewards and the footer");
            assert!(f.box_h >= EVENT_MIN_BOX, "the box keeps its minimum height");
            // A short window: the box shrinks to the room the caller gives it, never over the picture.
            let g = event_frame(Some(side), true, 900.0, rewards, 300.0, w);
            assert_eq!(g.box_h, 300.0, "the box gives up its height, not the picture's place");
            assert_eq!(g.top, f.top, "the picture keeps its place");
            // Beside the text (the desktop, sideways): no stacked top, the box starts past the picture.
            let beside = event_frame(Some(side), false, 190.0, rewards, EVENT_MAX_BOX, w);
            assert_eq!(beside.top, 0.0);
            assert_eq!(beside.box_x, 19.0 + side.0 + 14.0);
        }
        assert_eq!(picture_x(false, w, 92.0), 20.0, "beside the text: the desktop's 20 px in");
    }

    /// Razdor's phone table (the owner's request): how large the event text is on phones, in dp
    /// (one original px is one dp there), against the original's own size. Each device in both
    /// orientations; the window fits the screen, and its line is no smaller than before.
    /// A phone's rewards that do not fit beside the text: the box keeps five lines and the
    /// rewards scroll in the rest; a short text keeps its whole height; short rewards cost the
    /// text nothing (a player's report 1453: the rewards left the text two lines).
    #[test]
    fn a_phone_s_text_keeps_five_lines_and_the_rewards_scroll() {
        let (box_h, vis) = phone_fit(300.0, 127.0, 500.0, 400.0);
        assert_eq!((box_h, vis), (127.0, 273.0), "the text gives up its box to five lines; the rewards get the rest");
        assert_eq!(phone_fit(300.0, 127.0, 60.0, 400.0), (300.0, 60.0), "rewards that fit leave the text whole");
        assert_eq!(phone_fit(51.0, 51.0, 500.0, 400.0), (51.0, 349.0), "a one-line text keeps its full height");
        assert_eq!(phone_fit(300.0, 127.0, 200.0, 400.0), (200.0, 200.0), "the text gives up what the rewards need");
    }

    #[test]
    fn a_phone_s_event_text_is_as_large_as_its_dp_allows() {
        use crate::ui::dt_font::whole_scale;
        // (device, screen width and height in landscape, px per dp)
        let devices: [(&str, f32, f32, f32); 10] = [
            ("iPhone 15", 852.0, 393.0, 1.0),
            ("iPhone SE", 667.0, 375.0, 1.0),
            ("iPhone 15 Pro Max", 932.0, 430.0, 1.0),
            ("6.5in 720p", 1600.0, 720.0, 1.75),
            ("6.5in 720p, 2.0", 1600.0, 720.0, 2.0),
            ("5.5in 720p", 1280.0, 720.0, 2.0),
            ("small budget", 854.0, 480.0, 1.5),
            ("6.4in 1080p", 2400.0, 1080.0, 2.625),
            ("2160x1080", 2160.0, 1080.0, 2.75),
            ("tablet 10in", 1920.0, 1200.0, 1.5),
        ];
        let text = 1.25;
        let min_h = EVENT_REST + EVENT_MIN_BOX;
        for (name, long, short, dp) in devices {
            for (orientation, (sw, sh)) in [("landscape", (long, short)), ("portrait", (short, long))] {
                let fit_k = (sw / 960.0).min(sh / 720.0).max(0.5);
                let base = fit_k * 0.9375;
                let bar = (80.0 * fit_k).round();
                let old_o = whole_scale(base).min((sw - 12.0) / EVENT_W);
                let raw = crate::ui::display::popup_scale(base, true, Some(dp), (EVENT_MIN_W, min_h), (sw, sh), bar);
                let o = whole_scale(raw).min((sw - 12.0) / EVENT_MIN_W);
                let width = event_width(o, sw, true);
                // The text is the window's scale with the large windows off, whatever the window's.
                let t = crate::ui::display::text_o_at(text, old_o);
                let line_dp = EVENT_LINE * t / dp;
                eprintln!("{name:<18} {orientation:<9} {sw:>5}x{sh:<5} dp {dp:<5} scale {o:.2} width {width:>5.0} line {line_dp:>5.1} dp");
                assert!(o >= base - 1e-4, "{name} {orientation}: the scale is below the base");
                assert!(width * o <= sw - 12.0 + 0.01, "{name} {orientation}: the window is wider than the screen");
                assert!(min_h * o <= sh - bar - 4.0 + 0.01, "{name} {orientation}: the window is taller than the screen");
                assert!(o >= old_o - 1e-4, "{name} {orientation}: the large window is smaller than the normal one");
            }
        }
    }

    /// A large window takes what its text needs (a player's report: a one-line message filled
    /// the phone's width): narrower than the screen for a short text, the cap for a long one.
    #[test]
    fn a_large_window_is_as_wide_as_its_text_needs() {
        let o = 2.0;
        // A one-line text 300 px wide at 2 px per original px: the frame's 78 and one px more.
        let one_line = text_fit_width(300.0, o, 0.0, 860.0);
        assert_eq!(one_line, EVENT_TEXT_MIN_W + EVENT_SIDES, "a short text takes the least width");
        assert!(one_line * o < 1080.0 - 12.0, "a one-line window is narrower than the screen");
        // A text as wide as the screen takes the cap; the picture's side is added.
        assert_eq!(text_fit_width(5000.0, o, 0.0, 860.0), 860.0);
        assert_eq!(text_fit_width(300.0, o, 142.0, 860.0), EVENT_TEXT_MIN_W + EVENT_SIDES + 142.0);
        // Wide enough for the widest line: that line wraps as it did, with no room lost.
        let widest = 600.0;
        let w = text_fit_width(widest, o, 0.0, 860.0);
        assert!((w - EVENT_SIDES - widest / o).abs() <= 1.0 + 1e-4, "{w}");
    }

    /// The minimum width for the captions: the widest caption plus the frame's side margins, in
    /// original px (a player's report: «Присоединившиеся персонажи:» ran past the window's frame).
    #[test]
    fn a_window_is_as_wide_as_its_widest_caption_needs() {
        // A 300 px caption at 2 px per original px: 150 original px of text and the frame's 78.
        assert_eq!(caption_fit_width(300.0, 2.0), 150.0 + EVENT_SIDES);
        // A caption on the desktop's 1 px scale is taken as it is, in original px.
        assert_eq!(caption_fit_width(400.0, 1.0), 400.0 + EVENT_SIDES);
        // The width it gives is what the text-width rule takes at most: the cap holds.
        let w = text_fit_width(0.0, 2.0, 0.0, 860.0).max(caption_fit_width(5000.0, 2.0)).min(860.0);
        assert_eq!(w, 860.0, "a caption as wide as the screen takes the cap");
    }

    /// The desktop's event window stays the original's 634 px wide: its width cap is `EVENT_W`
    /// on any screen the desktop can have, so the caption minimum never widens it past that.
    #[test]
    fn the_desktop_event_window_is_634_wide() {
        for o in [1.0_f32, 1.5, 2.0] {
            assert_eq!(event_width(o, 1920.0, false), EVENT_W, "scale {o}");
            assert_eq!(event_width(o, 1280.0, false), EVENT_W.min((1280.0 - 12.0) / o), "scale {o}");
        }
        assert_eq!(EVENT_W, 634.0);
        // The phone's cap is no wider than the desktop's rule allows (the caption rule is capped).
        assert!(event_width(2.0, 2400.0, true) <= EVENT_MAX_W);
    }

    /// The title strip grows with the phone's text, and the event window's inner frame and
    /// content move down with it (a player's report: the strip crossed the frame with the large
    /// windows off): the inner frame's top stays below the strip's bottom, large windows on or off.
    #[test]
    fn a_phone_s_event_content_is_below_its_title_strip() {
        let (sw, sh, bar) = (2400.0, 1080.0, 120.0);
        for k in [1.5_f32, 1.125] {
            let factor = crate::ui::display::text_o_at(1.25, crate::ui::display::phone_text_base(Some(2.625), k, TEXT_REF, (sw, sh), bar)) / k;
            let strip = chrome::strip_height(k, factor);
            let grow = strip - (26.0 * k).round();
            assert!(grow > 0.0, "k {k}: the strip grows at a phone's text size");
            for o in [k * 0.9375, 2.625] {
                let inner_top = 31.0 * o + grow;
                assert!(inner_top >= strip, "k {k}, o {o}: the inner frame at {inner_top} is under the strip's {strip}");
            }
        }
    }

    /// The units rows (0x4a93bc, 0x4a9711): 46 × 46 icons in 47 × 47 cells centred at
    /// W·(i+1)/(n+1) less 23, in whole pixels; a row is 79 tall. A unit at the side is its
    /// 92 × 92 bust, the text box after it and 14 more.
    #[test]
    fn the_units_rows_stand_as_the_original_s() {
        assert_eq!(unit_cells(1, 634, 1.0), vec![294.0]);
        assert_eq!(unit_cells(2, 634, 1.0), vec![188.0, 399.0]);
        assert_eq!(unit_cells(3, 634, 1.0), vec![135.0, 294.0, 452.0]);
        assert_eq!(unit_cells(4, 634, 1.0), vec![103.0, 230.0, 357.0, 484.0]);
        assert_eq!(unit_cells(6, 634, 1.0).len(), 4);
        assert_eq!((UNIT_ICON, unit_row(1.0)), (46.0, 79.0));
        let f = event_frame(Some((UNIT_BUST, UNIT_BUST)), false, 19.0, unit_row(1.0), EVENT_MAX_BOX, EVENT_W);
        assert_eq!(f, EventFrame { w: 634.0, h: 92.0 + 79.0 + 119.0, box_x: 125.0, box_w: 490.0, box_h: 92.0, top: 0.0 });
    }

    /// The units row follows its window's width, not the original's 634: the middle of the
    /// first and last cell (left + 23) sits within 1 px of the window's middle at any width.
    #[test]
    fn the_units_row_is_centred_in_a_window_of_any_width() {
        for win_w in [480, 634, 860, 900] {
            for n in 1..=4 {
                let cells = unit_cells(n, win_w, 1.0);
                assert_eq!(cells.len(), n);
                let first = cells[0] + 23.0;
                let last = cells[n - 1] + 23.0;
                let mid = (first + last) / 2.0;
                assert!((mid - win_w as f32 / 2.0).abs() <= 1.0, "width {win_w}, n {n}: the row's middle at {mid}");
            }
        }
        assert_eq!(unit_cells(2, 900, 1.0), vec![277.0, 577.0]);
        assert_eq!(unit_cells(2, 480, 1.0), vec![137.0, 297.0]);
    }

    #[test]
    fn a_dialog_with_a_time_waits_for_it() {
        let gap = razdor::av::BATTLE_REPORT_GAP_MS as f64 / 1000.0;
        assert_eq!(gap, 0.25);
        let d = Dialog { not_before: Some(10.0 + gap), ..Dialog::new("report") };
        assert!(d.waiting(10.0));
        assert!(d.waiting(10.2));
        assert!(!d.waiting(10.25));
        assert!(!Dialog::new("now").waiting(0.0));
    }

    /// The noon report's four labels share one baseline and sit in order across the box (they
    /// drifted a pixel lower each, one after another).
    #[test]
    fn the_report_s_resource_labels_share_one_baseline() {
        for (o, cy) in [(1.0, 300.0), (1.5, 412.3), (0.75, 97.6)] {
            let places = report_label_grid(4, 4, 40.0, 500.0, o, cy);
            assert_eq!(places.len(), 4);
            assert!(places.iter().all(|p| p.1 == (cy + 18.0 * o).round()), "{places:?}");
            assert!(places.windows(2).all(|p| p[0].0 < p[1].0), "{places:?}");
        }
    }

    /// Razdor's phone choice (the owner's request): held upright, the noon report's four labels
    /// stand in two rows of two, each row on its own baseline one row height lower; the centres
    /// of a column match. Landscape and the desktop keep one row (the test above).
    #[test]
    fn the_report_s_four_labels_stack_two_by_two_upright() {
        assert_eq!(report_label_cols(true, true, 4), 2);
        assert_eq!(report_label_rows(true, true, 4), 2);
        for (o, cy) in [(1.0, 300.0), (1.5, 412.3), (2.625, 97.6)] {
            let places = report_label_grid(4, 2, 40.0, 500.0, o, cy);
            let (top, bottom) = (places[0].1, places[2].1);
            assert_eq!(places[1].1, top);
            assert_eq!(places[3].1, bottom);
            assert_eq!(top, (cy + 18.0 * o).round());
            assert_eq!(bottom - top, (REPORT_ROW * o).round());
            assert_eq!(places[0].0, places[2].0, "column 1 centre");
            assert_eq!(places[1].0, places[3].0, "column 2 centre");
            assert!(places[0].0 < places[1].0);
        }
    }

    /// Three labels upright: the first row holds two, the last one is centred in the box.
    #[test]
    fn the_report_s_three_labels_stack_two_then_one_centred() {
        assert_eq!(report_label_cols(true, true, 3), 2);
        assert_eq!(report_label_rows(true, true, 3), 2);
        let (x, w, o, cy) = (40.0, 500.0, 1.5, 300.0);
        let places = report_label_grid(3, 2, x, w, o, cy);
        assert_eq!(places[0].1, places[1].1);
        assert_eq!(places[2].1, places[0].1 + (REPORT_ROW * o).round());
        assert_eq!(places[2].0, x + w / 2.0, "the lone label is centred");
        assert!(places[0].0 < places[1].0);
    }

    /// Up to two labels, and every label outside the upright phone, stay one row as before.
    #[test]
    fn the_report_s_labels_stay_one_row_elsewhere() {
        assert_eq!(report_label_cols(true, true, 2), 2);
        assert_eq!(report_label_rows(true, true, 2), 1);
        assert_eq!(report_label_rows(true, true, 1), 1);
        assert_eq!(report_label_rows(true, true, 0), 0);
        for n in 1..=4 {
            assert_eq!(report_label_cols(true, false, n), n, "landscape and desktop");
            assert_eq!(report_label_rows(true, false, n), 1, "landscape and desktop");
        }
        // The victory's labels are not the noon report's: they keep their one row as well.
        assert_eq!(report_label_rows(false, true, 3), 1);
        let places = report_label_grid(4, 4, 40.0, 500.0, 1.0, 300.0);
        assert!(places.iter().all(|p| p.1 == 318.0));
    }

    /// Deviation (the owner's decision): the four report labels are of about one brightness,
    /// and the magic is blue, the wages still red, the gold yellow.
    #[test]
    fn the_report_s_label_inks_are_of_one_brightness() {
        let luma = |c: Color| 0.299 * c.r * 255.0 + 0.587 * c.g * 255.0 + 0.114 * c.b * 255.0;
        let inks = [Resource::Gold, Resource::Mana, Resource::Income, Resource::Wages].map(report_label_ink);
        let (lo, hi) = inks.iter().fold((f32::MAX, f32::MIN), |(lo, hi), &c| (lo.min(luma(c)), hi.max(luma(c))));
        assert!(hi - lo <= 24.0, "{lo} .. {hi}");
        let blue = report_label_ink(Resource::Mana);
        assert!(blue.b > blue.r && blue.b > blue.g, "{blue:?}");
        let red = report_label_ink(Resource::Wages);
        assert!(red.r > red.g && red.r > red.b, "{red:?}");
    }
}
