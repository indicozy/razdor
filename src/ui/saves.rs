//! Saving and loading (video notes §6): the save window with a name, the load window with
//! the original's two tabs (manual saves and autosaves, newest first, with the scenario, the
//! hero and the in-game date), the Esc menu, and the autosaves before every battle and at the
//! 12:00 report. Files live in the player's data folder ([`save::games_dir`]).

use razdor::local;
use std::path::PathBuf;
use std::sync::Arc;

use macroquad::prelude::*;

use razdor::i18n::{n_, tr};
use razdor::rules::content::Content;
use razdor::rules::game::{Foe, Game};
use razdor::rules::save::{self, ListedSave, MetaState, SaveKind};

use super::assets::Assets;
use super::battle_view::BattleView;
use super::widgets::*;
use super::watch::WatchView;
use super::world_view;
use super::Screen;


/// Where a save or load window returns to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Back {
    Map,
    Title,
}

impl Back {
    fn screen(self) -> Screen {
        match self {
            Back::Map => Screen::WorldMap,
            Back::Title => Screen::MainMenu,
        }
    }

    /// Where Esc goes: the map in a game (Esc closes every window), else the title.
    fn escape(self) -> Screen {
        match self {
            Back::Title => Screen::MainMenu,
            Back::Map => Screen::WorldMap,
        }
    }
}

pub struct SaveView {
    pub name: String,
    /// The name's caret and selection.
    pub edit: super::text_edit::TextEdit,
    pub entries: Vec<ListedSave>,
    /// The first row shown when the missing metas were last asked for.
    asked: Option<usize>,
    /// Every meta came and the rows were put in their final order.
    settled: bool,
    /// The first row shown (the wheel scrolls the list).
    pub scroll: usize,
    /// Why the last save was refused (shown in the window).
    pub error: Option<String>,
    pub back: Back,
    /// The name field has the on-screen keyboard (a phone: after a tap in it, `widgets::name_keyboard`).
    typing: bool,
}

impl SaveView {
    /// The name starts empty (0x4c0dd0: a new save has no suggested name); the game is not
    /// needed for that any more, the row shows the scenario's title while the window is open.
    pub fn new(_game: &Game, back: Back) -> SaveView {
        SaveView { name: String::new(), edit: Default::default(), entries: listed(SaveKind::Manual), asked: None, settled: false, scroll: 0, error: None, back, typing: false }
    }
}

pub struct LoadView {
    /// "Clear all" asked about (Razdor's): every save of the tab but the pinned ones.
    pub confirm_clear: bool,
    /// File and display name captured when its delete sign was released.
    confirm_delete: Option<(PathBuf, String)>,
    pub tab: SaveKind,
    pub entries: Vec<ListedSave>,
    /// The first row shown when the missing metas were last asked for.
    asked: Option<usize>,
    /// Every meta came and the rows were put in their final order.
    settled: bool,
    pub selected: usize,
    pub scroll: usize,
    pub back: Back,
    /// The message box of a folder that could not be opened (Razdor's own: «Папка»), with
    /// the folder's path in it.
    folder_error: Option<String>,
    /// The message box of an Android transfer (Razdor's own: «Перенос…», `ui::transfer`).
    transfer_message: Option<String>,
    /// The «Облако» tab is open (its lines are the account's saves of other devices, `cloud_view`).
    pub cloud: bool,
    /// The worker's list count when the «Облако» tab was opened (`cloud_view::cloud_tab`).
    listed_seen: u64,
    /// The remote id of the save asked for («Скачивается…»), until it lands or fails.
    waiting: Option<String>,
    /// A message box of a failed cloud download (Razdor's own).
    cloud_message: Option<String>,
}

local! {
    /// The tab the load window was last left on: it opens there again, the autosaves the
    /// first time (players mostly load an autosave; the original always opens on its own
    /// saves — a choice of the user's, 2026-10-09).
    static LAST_TAB: std::cell::Cell<SaveKind> = const { std::cell::Cell::new(SaveKind::Auto) };
}

/// Final per-tab placement and artwork choices from the development tuner.
const MANUAL_TAB_POSITION: (f32, f32) = (11.117_645, 408.0);
const MANUAL_TAB_TEXTURES: (u8, u8) = (0, 0);
const AUTO_TAB_POSITION: (f32, f32) = (166.852_94, 408.0);
const AUTO_TAB_TEXTURES: (u8, u8) = (1, 1);
/// Razdor's own «Облако» tab, after the autosaves' at the same pitch (the original has two tabs' artwork).
const CLOUD_TAB_POSITION: (f32, f32) = (322.58, 408.0);
const CLOUD_TAB_TEXTURES: (u8, u8) = (1, 1);

impl LoadView {
    pub fn new(back: Back) -> LoadView {
        let first = LAST_TAB.with(|t| t.get());
        let other = if first == SaveKind::Auto { SaveKind::Manual } else { SaveKind::Auto };
        let mut v = LoadView { confirm_clear: false, confirm_delete: None, tab: first, entries: Vec::new(), asked: None, settled: false, selected: 0, scroll: 0, back, folder_error: None, transfer_message: None, cloud: false, listed_seen: 0, waiting: None, cloud_message: None };
        v.refresh();
        if v.entries.is_empty() {
            v.tab = other;
            v.refresh();
            if v.entries.is_empty() {
                v.tab = first;
                v.refresh();
            }
        }
        v
    }

    pub fn refresh(&mut self) {
        self.entries = listed(self.tab);
        self.asked = None;
        self.settled = false;
        self.selected = 0;
        self.scroll = 0;
    }
}

/// The save files of a kind, listed without being read (their metas come in later:
/// [`fill_metas`]), so the window opens at once however many there are *(Razdor's)*.
fn listed(kind: SaveKind) -> Vec<ListedSave> {
    save::games_dir().map_or_else(Vec::new, |d| save::list_files(&d, kind))
}

/// Takes in the metas read since the last frame and drops the files that are no saves
/// (`selected` follows its row); when the rows shown changed, asks for theirs first, then
/// the rest. `first`: the list's first row shown. Once every meta is in, the rows take the
/// order of the times saved ([`save::sort_listed`]), once (`settled`); with the metas read
/// ahead at the start, that is before the window is first drawn.
fn fill_metas(entries: &mut Vec<ListedSave>, asked: &mut Option<usize>, settled: &mut bool, first: usize, mut selected: Option<&mut usize>) {
    if *settled {
        return;
    }
    let mut gone = Vec::new();
    let mut waiting = false;
    for (i, e) in entries.iter_mut().enumerate() {
        match e.fill() {
            MetaState::Ready => {}
            MetaState::Waiting => waiting = true,
            MetaState::Unreadable => gone.push(i),
        }
    }
    if !gone.is_empty() {
        for &i in gone.iter().rev() {
            entries.remove(i);
        }
        if let Some(sel) = selected.as_deref_mut() {
            let before = gone.iter().filter(|&&i| i < *sel).count();
            *sel = sel.saturating_sub(before).min(entries.len().saturating_sub(1));
        }
    }
    if !waiting {
        *settled = true;
        // A row picked stays picked; the first row (nothing picked yet) stays the first.
        let chosen = selected.as_deref().filter(|&&s| s > 0).and_then(|&s| entries.get(s)).map(|e| e.path.clone());
        save::sort_listed(entries);
        if let (Some(sel), Some(path)) = (selected, chosen) {
            *sel = entries.iter().position(|e| e.path == path).unwrap_or(0);
        }
        return;
    }
    if *asked != Some(first) {
        *asked = Some(first);
        let shown = first.min(entries.len())..(first + Book::ROWS).min(entries.len());
        save::want_metas(entries[shown.clone()].iter().chain(entries[shown.end..].iter()).chain(entries[..shown.start].iter()));
    }
}

/// The autosave name before a battle: "Battle - <foe>" (the footage: "Битва - Замок …").
fn battle_name(game: &Game) -> String {
    // The army's or the building's name only, cut at its first `#` (0x4973a0).
    let who = match game.foe {
        Some(Foe::Army(i)) => game.world.armies.get(i).map(|a| a.name.as_str()),
        Some(Foe::Garrison(l)) => game.world.locations.get(l).map(|l| l.name.as_str()),
        None => None,
    };
    match who.map(save::autosave_foe).filter(|w| !w.trim().is_empty()) {
        Some(w) => razdor::trf!("Battle - {foe}", foe = w.trim_start()),
        None => tr("Battle").to_string(),
    }
}

/// Writes an autosave named `name` (`battle`: the foe's identity for the one before a battle,
/// see [`save::write_autosave`]); a failure is reported on stderr (the game goes on).
pub fn autosave(game: &Game, name: &str, battle: Option<&str>) {
    let Some(dir) = save::games_dir() else { return };
    if !autosaves_on(super::chrome::has_texts().then(|| super::chrome::options_value("OptValue8")).flatten().as_deref()) {
        map_slot_only(&dir, game, name);
        return;
    }
    if let Err(e) = save::write_autosave(&dir, name, game, battle) {
        razdor::diag!("autosave: {e}");
    }
}

/// With the install's autosaves off, the map's slot still takes the game (Razdor's, so «Продолжить»
/// has the map's last game); the demo has none.
fn map_slot_only(dir: &std::path::Path, game: &Game, name: &str) {
    if save::map_slot_key(game).is_none() {
        return;
    }
    if let Err(e) = save::write_map_slot(dir, name, game) {
        razdor::diag!("autosave: {e}");
    }
}

/// The noon report's autosave (Razdor's): the frame takes the game's JSON, and a writer thread
/// packs and writes it ([`save::write_autosave_in_background`]). The same file and name as
/// [`autosave`], with the same rotation.
pub fn autosave_at_noon(game: &Game, name: &str) {
    save::finish_pending_writes();
    let Some(dir) = save::games_dir() else { return };
    if !autosaves_on(super::chrome::has_texts().then(|| super::chrome::options_value("OptValue8")).flatten().as_deref()) {
        map_slot_only(&dir, game, name);
        return;
    }
    if let Err(e) = save::write_autosave_in_background(dir, name, game) {
        razdor::diag!("autosave: {e}");
    }
}

/// Whether autosaves are written, by the install's `[Options] OptValue8` (`None`: no install
/// texts, or no such key): an install that sets it follows it as the original does (on when it
/// reads 1, 0x4b7410); without it Razdor autosaves, as it always did before the parity pass.
pub fn autosaves_on(opt_value8: Option<&str>) -> bool {
    opt_value8.is_none_or(|v| razdor::dt::ini::loose_int(v) == 1)
}

/// The install's content for the rest of the session after `game` was loaded: a save's row
/// width holds for the session (0x4b771c sets the option in memory, not in the ini), so the
/// next new game, restart or campaign map on the install's maps is played in it too, until
/// Razdor is started again.
pub fn session_content(install: Option<Arc<Content>>, game: &Game) -> Option<Arc<Content>> {
    match install {
        Some(c) if matches!(game.origin, Some(save::ScenarioRef::Map { .. })) && c.formation != game.content.formation => Some(Arc::new(c.with_formation(game.content.formation))),
        other => other,
    }
}

/// The battle against the pending foe, after the autosave the original makes before every
/// battle. The autosave is the moment just before it: without the pending foe, so loading
/// it puts the hero on the map next to the enemy (potions, spells and the army can still be
/// seen to) instead of straight into the fight, which starts again when he moves or waits.
pub fn battle(game: &mut Game, session: Option<&mut super::session::Keeper>) -> Screen {
    super::perf_analytics::battle_requested();
    let name = battle_name(game);
    let foe = game.foe.take();
    let foe_id = save::foe_id(&game.world, foe.as_ref());
    autosave(game, &name, Some(&foe_id));
    // The session slot holds the same moment, the foe taken off too (`None`: a test play has none).
    if let Some(session) = session {
        session.save_now(game);
    }
    game.foe = foe;
    // The moment just before it, its foe pending, kept for «Рестарт» (this battle again).
    let state = save::meta_of(game, SaveKind::Auto, &name).ok().and_then(|m| save::encode(&m, game).ok().map(|b| (m, b)));
    // The leave window's «Отступить» where the game allows it (backlog 1607). Read before the start, which
    // may move the armies onto their cells.
    let retreat = game.can_retreat();
    let mut view = BattleView::new(game.start_battle()).with_retreat(retreat);
    view.restart_state = state;
    Screen::Battle(Box::new(view))
}

/// "2026-09-25 13:08" (UTC) from seconds since 1970.
fn real_time(secs: u64) -> String {
    let days = (secs / 86_400) as i64;
    let (h, m) = (secs % 86_400 / 3600, secs % 3600 / 60);
    // Civil date from days since 1970-01-01 (Howard Hinnant's algorithm).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let mo = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(mo <= 2);
    format!("{y}-{mo:02}-{d:02} {h:02}:{m:02}")
}

/// `real_time` of `secs` moved by `offset` seconds (the local zone's, see `local_offset`), never
/// before 1970.
fn local_real_time(secs: u64, offset: i64) -> String {
    real_time(u64::try_from(secs as i64 + offset).unwrap_or(0))
}

/// The computer's clock minus UTC, in seconds, at the moment `secs` (daylight saving as it was
/// then). The original shows the computer's local time (0x49c94c), not Greenwich time; 0 when
/// the zone cannot be read.
#[cfg(unix)]
pub(crate) fn local_offset(secs: u64) -> i64 {
    let t = secs as libc::time_t;
    // SAFETY: `tm` is plain old data, zeroed before `localtime_r` fills it in.
    let mut tm: libc::tm = unsafe { std::mem::zeroed() };
    if unsafe { libc::localtime_r(&t, &mut tm) }.is_null() {
        return 0;
    }
    // A `c_long`: i64 on 64-bit targets (where the conversion is a no-op), i32 on 32-bit ones.
    #[allow(clippy::useless_conversion)]
    let off = i64::from(tm.tm_gmtoff);
    off
}

/// The same as `local_offset` on Windows, through kernel32 (no extra crate): the UTC time as a
/// FILETIME, its local SYSTEMTIME, and both back as FILETIMEs; the difference is the offset.
#[cfg(windows)]
pub(crate) fn local_offset(secs: u64) -> i64 {
    use std::ffi::c_void;

    #[repr(C)]
    #[derive(Default)]
    struct SystemTime {
        year: u16,
        month: u16,
        day_of_week: u16,
        day: u16,
        hour: u16,
        minute: u16,
        second: u16,
        milliseconds: u16,
    }

    extern "system" {
        fn FileTimeToSystemTime(file_time: *const u64, system_time: *mut SystemTime) -> i32;
        fn SystemTimeToTzSpecificLocalTime(zone: *const c_void, utc: *const SystemTime, local: *mut SystemTime) -> i32;
        fn SystemTimeToFileTime(system_time: *const SystemTime, file_time: *mut u64) -> i32;
    }

    // FILETIME: 100-ns ticks since 1601-01-01; the Unix epoch is 11 644 473 600 s after it.
    let utc_ft = (secs + 11_644_473_600) * 10_000_000;
    let (mut utc, mut local, mut local_ft) = (SystemTime::default(), SystemTime::default(), 0u64);
    // SAFETY: every pointer is to a live local of the right type; a null zone means this computer's.
    unsafe {
        if FileTimeToSystemTime(&utc_ft, &mut utc) == 0
            || SystemTimeToTzSpecificLocalTime(std::ptr::null(), &utc, &mut local) == 0
            || SystemTimeToFileTime(&local, &mut local_ft) == 0
        {
            return 0;
        }
    }
    (local_ft as i64 - utc_ft as i64) / 10_000_000
}

/// Any other target: UTC.
#[cfg(not(any(unix, windows)))]
pub(crate) fn local_offset(_secs: u64) -> i64 {
    0
}

/// One row of the book: the save's name, its scenario and when it was saved.
struct Row {
    name: String,
    scenario: String,
    time: String,
    pinned: bool,
    /// The save's meta is still being read: the file's time only, dimmed.
    waiting: bool,
    /// The name's selected bytes, lit (the name being typed).
    mark: Option<std::ops::Range<usize>>,
    /// The new save's grey placeholder (nothing typed yet), not a name.
    placeholder: bool,
    /// The save's cloud state (drawn as an icon), for a saved row.
    cloud: Option<razdor::cloud::SaveState>,
    /// The caret's character in `name` while a name is typed: a name too long for its
    /// column keeps the caret's side in sight.
    caret: Option<usize>,
    /// A save of a newer Razdor: listed with its cloud mark, never loaded or deleted here.
    locked: bool,
}

/// The time text of a row (saved rows and the new save's row alike): the computer's date and
/// time of `secs`, in the original's words (0x49c94c).
fn time_line(secs: u64) -> String {
    razdor::trf!("Time: {date}", date = saved_label(secs))
}

/// The «Облако» tab's rows, one per line (`cloud_view::cloud_lines`): a device's header, then its
/// saves. A save of a newer Razdor is locked («Нужна новая версия»); one being downloaded is dimmed.
fn cloud_rows(tab: &super::cloud_view::CloudTab, waiting: Option<&str>) -> Vec<Row> {
    use super::cloud_view::CloudLine;
    tab.lines
        .iter()
        .map(|line| match line {
            CloudLine::Device(name) => Row { name: name.clone(), scenario: String::new(), time: String::new(), pinned: false, waiting: false, mark: None, placeholder: false, caret: None, cloud: None, locked: true },
            CloudLine::Save { id, name, place, saved_at, locked } => {
                let downloading = !locked && (waiting == Some(id.as_str()) || tab.downloading.as_deref() == Some(id.as_str()));
                let time = if *locked {
                    tr("Needs a newer version").to_string()
                } else if downloading {
                    tr("Downloading the save…").to_string()
                } else {
                    time_line(*saved_at)
                };
                Row { name: name.clone(), scenario: place.clone(), time, pinned: false, waiting: downloading, mark: None, placeholder: false, caret: None, cloud: Some(razdor::cloud::SaveState::InCloud), locked: *locked }
            }
        })
        .collect()
}

/// Asks the worker for a save of another device; its row shows «Скачивается…» until it lands or fails.
fn start_download(view: &mut LoadView, id: String) {
    super::cloud_store::request(razdor::cloud::Job::Download(id.clone()));
    view.waiting = Some(id);
}

/// What the «Облако» tab says while it has no saves to list: reading, no link, or none to list.
fn cloud_empty_text(tab: &super::cloud_view::CloudTab) -> String {
    if tab.loading {
        tr("Reading the list…").to_string()
    } else if tab.offline {
        tr("No link to the cloud").to_string()
    } else {
        tr("No saves on other devices that are not here").to_string()
    }
}

/// The remote id of the cloud row at `k`, when it is a save this device may download (not a header,
/// not a save of a newer Razdor).
fn downloadable_at(tab: &super::cloud_view::CloudTab, k: usize) -> Option<String> {
    match tab.lines.get(k)? {
        super::cloud_view::CloudLine::Save { id, locked: false, .. } => Some(id.clone()),
        _ => None,
    }
}

fn row_of(e: &ListedSave) -> Row {
    let Some(m) = &e.meta else {
        return Row { name: "…".to_string(), scenario: String::new(), time: time_line(e.written), pinned: e.pinned, waiting: true, mark: None, placeholder: false, caret: None, cloud: None, locked: false };
    };
    let name = if m.name == save::QUICK_SAVE || m.name == save::SESSION { tr(&m.name).to_string() } else { m.name.clone() };
    // A game in which the cheat console worked says so after its scenario.
    let mut scenario = if m.cheats { razdor::trf!("{title} (cheats)", title = m.title) } else { m.title.clone() };
    // A save pulled from the cloud from another device says which («… — телефон, 22:10»); the
    // scenario line has the room the name's line lacks.
    let cloud_shown = super::cloud_view::rows_visible(razdor::remote_config::cloud_allowed());
    if let Some(device) = super::cloud_store::origin_of(&e.path).filter(|_| cloud_shown) {
        scenario = format!("{scenario} — {device}, {}", super::cloud_view::hhmm(m.saved_at));
    }
    // The cloud mark, the hourglass or the «не в облаке» note (`cloud_view::save_mark`); nothing while the cloud is off.
    let (state, phase) = super::cloud_store::mark_of(&e.path.to_string_lossy());
    let (cloud, past_cap) = if cloud_shown { super::cloud_view::save_mark(state, phase) } else { (None, false) };
    let mut time = time_line(m.saved_at);
    if past_cap {
        time = format!("{time} · {}", tr("not in the cloud"));
    }
    Row { name, scenario, time, pinned: e.pinned, waiting: false, mark: None, placeholder: false, caret: None, cloud, locked: false }
}

/// The save lists' fonts (0x4b61bc, 0x4b6338): the save's name in ae24a0 (Benguiat less
/// 0, 0, 100), the scenario's name in ae24f0 (less 25, 25, 125, loaded at 0x4dc01a), the
/// time in ae24c4 (SanSerif less 20, 90, 180). No highlight font is given (0x47e46c's last
/// argument 0), so the picked row keeps them, and the lists' highlight mode 4 (0x4d67ac)
/// adds (0, 30, 90) over its lines, text included (0x47d71c): the yellows come out almost
/// white, the orange pale.
const NAME_INK: [u8; 3] = [255, 255, 155];
const SCENARIO_INK: [u8; 3] = [230, 230, 130];
const TIME_INK: [u8; 3] = [235, 165, 75];
const PICKED_ADDED: [u8; 3] = [0, 30, 90];

/// A save row's text colour `c`, with the picked row's (0, 30, 90) added when `picked`.
fn row_ink(c: [u8; 3], picked: bool) -> Color {
    let add = if picked { PICKED_ADDED } else { [0; 3] };
    Color::from_rgba(c[0].saturating_add(add[0]), c[1].saturating_add(add[1]), c[2].saturating_add(add[2]), 255)
}

/// The cloud mark of a save, drawn with shapes (the font has no ☁ ⏳): a cloud when it is in the
/// cloud, an hourglass while it waits to upload during a push. No mark otherwise (`cloud_view::save_mark`).
fn draw_cloud_mark(r: Rect, state: razdor::cloud::SaveState) {
    use razdor::cloud::SaveState;
    let (x, y, w, h) = (r.x, r.y, r.w, r.h);
    match state {
        SaveState::InCloud => {
            let c = Color::new(0.55, 0.8, 1.0, 1.0);
            draw_circle(x + w * 0.35, y + h * 0.6, w * 0.22, c);
            draw_circle(x + w * 0.62, y + h * 0.48, w * 0.3, c);
            draw_circle(x + w * 0.85, y + h * 0.65, w * 0.18, c);
            draw_rectangle(x + w * 0.2, y + h * 0.6, w * 0.65, h * 0.22, c);
        }
        SaveState::WaitingUpload => {
            let c = Color::new(0.95, 0.78, 0.3, 1.0);
            draw_rectangle(x + w * 0.2, y + h * 0.1, w * 0.6, h * 0.08, c);
            draw_rectangle(x + w * 0.2, y + h * 0.82, w * 0.6, h * 0.08, c);
            draw_triangle(vec2(x + w * 0.25, y + h * 0.18), vec2(x + w * 0.75, y + h * 0.18), vec2(x + w * 0.5, y + h * 0.5), c);
            draw_triangle(vec2(x + w * 0.5, y + h * 0.5), vec2(x + w * 0.25, y + h * 0.82), vec2(x + w * 0.75, y + h * 0.82), c);
        }
        SaveState::LocalOnly => {}
    }
}

/// Razdor's pin of a save: a small painted sprite (`data/ui/pin-22.png`, gold when pinned;
/// `pin-22-off.png`, grey, brighter on hover). Scaled with nearest filtering so the pixels stay crisp.
fn draw_pin(r: Rect, on: bool, hover: bool) {
    thread_local! {
        static PIN_ON: std::cell::OnceCell<Texture2D> = const { std::cell::OnceCell::new() };
        static PIN_OFF: std::cell::OnceCell<Texture2D> = const { std::cell::OnceCell::new() };
    }
    let (cell, bytes, alpha) = if on {
        (&PIN_ON, &include_bytes!("../../data/ui/pin-22.png")[..], 1.0)
    } else {
        (&PIN_OFF, &include_bytes!("../../data/ui/pin-22-off.png")[..], if hover { 1.0 } else { 0.7 })
    };
    let tex = cell.with(|c| {
        c.get_or_init(|| {
            let t = Texture2D::from_file_with_format(bytes, None);
            t.set_filter(FilterMode::Nearest);
            t
        })
        .clone()
    });
    draw_texture_ex(
        &tex,
        r.x,
        r.y,
        Color::new(1.0, 1.0, 1.0, alpha),
        DrawTextureParams { dest_size: Some(vec2(r.w, r.h)), ..Default::default() },
    );
}

/// "2023 год, 1 месяц, 31 день, 13:01": when a file was saved, in the original's words, on the
/// computer's local clock (0x49c94c).
fn saved_label(secs: u64) -> String {
    // A snapshot shows its fixed UTC date whatever the machine's zone, so its pictures stay the same.
    let offset = if crate::ui::clock::is_snapshot() { 0 } else { local_offset(secs) };
    let t = local_real_time(secs, offset);
    let (date, clock) = t.split_once(' ').unwrap_or((&t, ""));
    let mut p = date.split('-');
    let (y, m, d) = (p.next().unwrap_or(""), p.next().unwrap_or(""), p.next().unwrap_or(""));
    let n = |s: &str| s.trim_start_matches('0').to_string();
    razdor::trf!("{year} y, {month} m, {day} d, {clock}", year = y, month = n(m), day = n(d), clock)
}

/// A text of the install (`[<section>] <key>`) in Russian, else ours.
fn own(section: &str, key: &str, ours: &'static str) -> String {
    let t = (razdor::i18n::lang() == razdor::i18n::Lang::Ru).then(|| super::chrome::ui_text(section, key)).flatten();
    t.unwrap_or_else(|| tr(ours).to_string())
}

/// The top of the load or save window of height `h` on a screen `sh` tall with a bottom bar
/// `bar` tall: over the map centred over the view above the bar, else at the video's y 190.
fn book_top(sh: f32, bar: f32, h: f32, k: f32, over_map: bool) -> f32 {
    if over_map {
        ((sh - bar - h) / 2.0).max(0.0)
    } else {
        (190.0 * k).min(sh - h)
    }
}

/// The book window on a phone held upright, in dp (the owner's notes, 2026-11-02: the window fills
/// the width, the list is taller and its text reads at 14-15 sp, the buttons are finger-sized). A
/// phone choice, not in the original; the desktop and a phone held sideways keep the book as it is.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Upright {
    /// Physical px per dp.
    dp: f32,
    /// The window's px per video unit (its scale).
    k: f32,
    /// The load window's tabs hang from the line: the bottom row keeps `TAB_GAP_DP` under their
    /// full size (`Book::layout`).
    tabs: bool,
}

/// The phone book's page height, a list row's pitch and the bottom row's button height, in dp.
const PAGE_DP: f32 = 360.0;
const ROW_DP: f32 = 36.0;
const BUTTON_DP: f32 = 46.0;
/// The top of the book's page in video units (the same on the desktop).
const PAGE_TOP: f32 = 60.0;
/// The load window's tabs (`MANUAL_TAB_POSITION`, `AUTO_TAB_POSITION`): their top on the desktop
/// (`TABS_Y`) under the steel line of the desktop (`DESKTOP_LINE`), their art's size in video units
/// (`TAB_W`, `TAB_H`: 165 × 45 at 0.9375, as drawn).
const TABS_Y: f32 = 408.0;
const DESKTOP_LINE: f32 = 426.0;
const TAB_W: f32 = 165.0 * 0.9375;
const TAB_H: f32 = 45.0 * 0.9375;
/// How far the tabs' full-size area reaches under the line (their tops are `DESKTOP_LINE - TABS_Y`
/// above it). The tab is hit at full size even when it is drawn smaller, so the bottom row must start
/// under this, not under the tabs' drawn bottom: a player's report (2026-11-15) of the lower half of
/// «Личные» pressing «Очистить всё».
const TABS_BELOW_LINE: f32 = TAB_H - (DESKTOP_LINE - TABS_Y);
/// The steel line's distance under the page on the desktop (426 under 410): `LINE_UNDER_PAGE`.
const LINE_UNDER_PAGE: f32 = DESKTOP_LINE - PAGE_TOP - 350.0;
/// The visible space between the tabs' full-size area and the bottom row: the upright phone's 14 dp
/// (the owner's margin, 2026-11-15, used on every device). Half of it is the tabs' finger room below
/// them. Upright it is 14 dp; sideways it is 14 dp at that phone's scale (`tab_margin`); the desktop
/// has `TAB_MARGIN_DESKTOP`.
const TAB_GAP_DP: f32 = 14.0;
/// The desktop's margin: the upright 14 dp at the upright window's scale (2.75 px per dp, 1.78 px per
/// video unit: 14 × 2.75 / 1.78 ≈ 21.6 units), so the same proportion of the window.
const TAB_MARGIN_DESKTOP: f32 = 21.6;

/// The margin between the tabs and the bottom row in video units: `TAB_GAP_DP` at the phone's px per dp
/// `dp` and the window's px per unit `k`, `TAB_MARGIN_DESKTOP` on the desktop (`dp` None).
fn tab_margin(dp: Option<f32>, k: f32) -> f32 {
    match dp {
        Some(dp) => TAB_GAP_DP * dp / k,
        None => TAB_MARGIN_DESKTOP,
    }
}
/// The bottom row's top on the desktop, under the line (`DESKTOP_LINE` + 17).
const DESKTOP_ROW_Y: f32 = 443.0;

impl Upright {
    /// `dp_len` dp in video units.
    fn units(self, dp_len: f32) -> f32 {
        dp_len * self.dp / self.k
    }
    /// The page's height in video units (350 on the desktop). With the tabs, the page gives up what
    /// the gap under the tabs adds below the line, so the window keeps its height.
    fn page(self) -> f32 {
        self.line() - PAGE_TOP - self.units(8.0)
    }
    /// A list row's pitch in video units.
    fn pitch(self) -> f32 {
        self.units(ROW_DP)
    }
    /// The steel line over the buttons: a gap under the page.
    fn line(self) -> f32 {
        self.button_y() - if self.tabs { TABS_BELOW_LINE + self.units(TAB_GAP_DP) } else { self.units(10.0) }
    }
    /// The bottom row's top: the same on every book (its place and size never change, the owner's
    /// rule of 2026-11-15). With the tabs the page and the line move up above their gap.
    fn button_y(self) -> f32 {
        PAGE_TOP + self.units(PAGE_DP) + self.units(8.0) + self.units(10.0)
    }
    fn button_h(self) -> f32 {
        self.units(BUTTON_DP)
    }
    /// The whole window's height in video units.
    fn video_h(self) -> f32 {
        self.button_y() + self.button_h() + self.units(12.0)
    }
    /// A text of `sp` size in px (1 sp is 1 dp of the phone's text).
    fn sp(self, sp: f32) -> f32 {
        sp * self.dp
    }
}

/// The phone's book metrics when it is held upright, `None` elsewhere.
fn upright() -> Option<Upright> {
    let dp = super::display::dp_px()?;
    if screen_height() <= screen_width() {
        return None;
    }
    let k = super::window_layout::upright_game_k((Book::W, Book::H))?;
    Some(Upright { dp, k, tabs: false })
}

/// Layout of the book window: the video's load window (18:12), 594×482 pixels of the
/// 960×720 frame, scaled by `chrome::k`. On a phone held upright (`upright`) the page, the
/// bottom row and the window are taller, in dp (see [`Upright`]).
struct Book {
    win: Rect,
    k: f32,
    /// The text size's growth (`button_grow`): the rows, their text and the buttons grow with it.
    grow: f32,
    /// The footer's extra height in screen px (the window's growth, see [`book_video_h`]).
    foot: f32,
    /// The phone's metrics when held upright.
    upright: Option<Upright>,
    /// The page's height (350 on the desktop).
    page: f32,
    /// The steel line over the bottom row (426 on the desktop).
    line: f32,
    /// The bottom row's top and height (443 and 28 grown on the desktop).
    btn_y: f32,
    btn_h: f32,
    /// The load window's tabs moved the page and the line above their margin (`Book::layout`).
    sideways_tabs: bool,
}

/// The book window's height in its video pixels at the text size `g` (Razdor's own, the owner's
/// decision of 2026-10-31): 482 at Normal. The buttons' row grows with the text, and the window
/// with it; the save window's «Быстрое сохранение» takes a row of its own under the others at Large
/// and Largest (`quick_row`), since its wide label needs the room.
fn book_video_h(g: f32, quick_row: bool, tabs: bool) -> f32 {
    if let Some(u) = upright() {
        return Upright { tabs, ..u }.video_h();
    }
    let b = 28.0 * g;
    if quick_row && g > 1.0 { 443.0 + b + 6.0 + b + 11.0 } else { 443.0 + b + 11.0 }
}

impl Book {
    const W: f32 = 594.0;
    const H: f32 = 482.0;
    const ROWS: usize = 12;

    /// The book's metrics. `tabs`: the load window's tabs hang from the line, so the bottom row keeps
    /// their margin (`tab_margin`, `dp` the phone's px per dp or None on the desktop). The bottom row never
    /// changes its place or size (the owner, 2026-11-15): the page, the line and the tabs move up.
    fn layout(win: Rect, k: f32, grow: f32, foot: f32, upright: Option<Upright>, tabs: bool, dp: Option<f32>) -> Book {
        let upright = upright.map(|u| Upright { tabs, ..u });
        let moved = upright.is_none() && tabs;
        let (page, line, btn_y, btn_h) = match upright {
            Some(u) => (u.page(), u.line(), u.button_y(), u.button_h()),
            None if moved => {
                let line = DESKTOP_ROW_Y - TABS_BELOW_LINE - tab_margin(dp, k);
                (line - PAGE_TOP - LINE_UNDER_PAGE, line, DESKTOP_ROW_Y, 28.0 * grow)
            }
            None => (350.0, DESKTOP_LINE, DESKTOP_ROW_Y, 28.0 * grow),
        };
        Book { win, k, grow, foot, upright, page, line, btn_y, btn_h, sideways_tabs: moved }
    }

    /// The book window; `tabs` as in [`Book::layout`] (the load window's, not the save's).
    fn at(title: &str, over_map: bool, quick_row: bool, tabs: bool) -> (Book, bool) {
        let k = super::chrome::k();
        let grow = super::display::button_grow();
        let video_h = book_video_h(grow, quick_row, tabs);
        let foot = (video_h - Book::H) * k;
        let (w, h) = (Book::W * k, video_h * k);
        // Over the menu the video's window stands low (y 190 of 720), clear of the logo; over
        // the map the original centres it over the view above the bottom bar, as its other
        // map windows (its in-game load and save at y 104 of 768).
        let y = book_top(screen_height(), super::chrome::bar_height(), h, k, over_map);
        // On a phone the title's load window spans the width between the top inset and the footer
        // (`window_layout::title_rect`), and the window over the map the width between the inset and
        // the bar (`window_layout::over_map_rect`; sideways, the title's fit above the bar); the old placements (the
        // video's y 190 on the title, the view's centre over the map) are the fallback.
        let win = super::window_layout::window_rect(over_map, (Book::W, video_h)).unwrap_or_else(|| Rect::new((screen_width() - w) / 2.0, y, w, h));
        // Above the on-screen keyboard while its name field is typed in (`window_layout::keyboard_lifted`).
        let phone = upright();
        let dp = super::display::dp_px();
        let win = super::window_layout::keyboard_lifted(win, Book::layout(win, k, grow, foot, phone, tabs, dp).row_rect(0));
        let (_, closed) = super::chrome::window(win, title, super::chrome::Skin::Marble, true);
        let book = Book::layout(win, k, grow, foot, phone, tabs, dp);
        if book.line_based() {
            // A phone's frames: over the page's bottom and the bottom row (the desktop's are the original's).
            let px = super::chrome::opx();
            let line = book.p(0.0, book.line).y;
            super::chrome::steel_frame(Rect::new(win.x + 2.0 * px, line, win.w - 4.0 * px, 2.0 * px), px, 2);
            super::chrome::steel_frame(Rect::new(win.x + 4.0 * px, win.y + 31.0 * px, win.w - 8.0 * px, line - win.y - 31.0 * px - 4.0 * px), px, 1);
        } else {
            // The 634×516 window with its inner frames (ae2520, 0x48d710 from 4dc10e); the footer's growth
            // is the window's, and the frames keep their place above the buttons.
            super::chrome::window_inner_frames_footed(win, super::chrome::opx(), 0.0, foot);
        }
        (book, closed)
    }

    /// Whether the page's frames and the tab line are drawn at the book's line: on a phone held upright,
    /// and wherever the load window's tabs moved the line (`sideways_tabs`: every device but upright).
    fn line_based(&self) -> bool {
        self.upright.is_some() || self.sideways_tabs
    }

    /// The rows the list shows: 12 at Normal; at Large and Largest the rows are taller, so the page
    /// shows as many as its 350 units take (Razdor's own, see [`book_video_h`]).
    fn shown(&self) -> usize {
        if let Some(u) = self.upright {
            // A phone's page: the rows that fit between its top and its bottom, two units kept free.
            return ((self.page - u.units(6.0)) / u.pitch()).floor().max(0.0) as usize;
        }
        let fit = ((PAGE_TOP + self.page - 64.0 - 27.0 * self.grow) / (29.0 * self.grow)).floor().max(0.0) as usize + 1;
        fit.min(Book::ROWS)
    }

    /// A point of the window in video pixels.
    fn p(&self, x: f32, y: f32) -> Vec2 {
        vec2(self.win.x + x * self.k, self.win.y + y * self.k)
    }

    fn rect(&self, x: f32, y: f32, w: f32, h: f32) -> Rect {
        let p = self.p(x, y);
        Rect::new(p.x, p.y, w * self.k, h * self.k)
    }

    /// The column titles and the open book behind the rows.
    fn page(&self, left: &str, right: &str) {
        let k = self.k;
        super::dt_font::with_face(super::dt_font::Face::Title, || {
            let y = self.p(0.0, 53.0).y;
            let heading = Color::new(155.0 / 255.0, 1.0, 155.0 / 255.0, 1.0);
            // A phone's headings read at 14 sp (Razdor's own; the desktop's are the original's 16 px).
            let size = self.upright.map_or(16.0 * k, |u| u.sp(14.0));
            super::dt_font::legacy_metrics_if(self.upright.is_some(), || {
                super::chrome::shadow_centered(left, self.p(157.0, 0.0).x, y, size, heading);
                super::chrome::shadow_centered(right, self.p(437.0, 0.0).x, y, size, heading);
            });
        });
        let r = self.rect(17.0, 60.0, 560.0, self.page);
        match super::chrome::win("S_Save") {
            Some(t) => super::chrome::tex(&t, r, WHITE),
            None => super::chrome::text_box(r),
        }
        super::chrome::silver_frame(r, k);
    }

    fn row_rect(&self, i: usize) -> Rect {
        if let Some(u) = self.upright {
            return self.rect(17.0, PAGE_TOP + u.units(4.0) + i as f32 * u.pitch(), 560.0, u.pitch() - u.units(2.0));
        }
        // Razdor's own: the rows grow with the text size (`button_grow`), their pitch too.
        self.rect(17.0, 64.0 + i as f32 * 29.0 * self.grow, 560.0, 27.0 * self.grow)
    }

    /// The rows from `scroll` on; returns the row clicked, the delete icon clicked and the pin
    /// icon clicked (`deletable`: the selected row has both icons).
    fn rows(&self, rows: &[Row], selected: Option<usize>, scroll: &mut usize, deletable: bool) -> (Option<usize>, Option<usize>, Option<usize>) {
        let k = self.k;
        let shown = self.shown();
        let grow = self.grow;
        // The rows and the scrollbar right of them.
        let list = self.rect(17.0, 60.0, 574.0, self.page);
        swipe_rows(list, self.row_pitch());
        if list.contains(crate::ui::widgets::pointer().into()) && !input_blocked() {
            let wh = wheel();
            if wh < 0.0 && *scroll + shown < rows.len() {
                *scroll += 1;
            } else if wh > 0.0 && *scroll > 0 {
                *scroll -= 1;
            }
        }
        // Razdor's scrollbar right of the page, when the rows do not all fit.
        scrollbar(self.rect(579.0, 60.0, 12.0, self.page), scroll, shown, rows.len());
        let (mut picked, mut delete, mut pin) = (None, None, None);
        for (i, row) in rows.iter().enumerate().skip(*scroll).take(shown) {
            let r = self.row_rect(i - *scroll);
            let hover = !input_blocked() && r.contains(crate::ui::widgets::pointer().into());
            // The signs grow with the row (`button_grow`).
            let sign = 22.0 * k * self.grow;
            let deletable = deletable && !row.locked;
            let row_hit = if deletable && selected == Some(i) {
                Rect::new(r.x, r.y, r.w - 2.0 * sign - 10.0 * k, r.h)
            } else {
                r
            };
            let (_, row_down, row_pressed) = super::widgets::button_state(row_hit, true);
            if selected == Some(i) {
                // The video's blue bar, the load sign on its left, the delete sign on its right.
                let steps = 8;
                for s in 0..steps {
                    let t = s as f32 / (steps - 1) as f32;
                    let a = 0.85 - 0.5 * (t - 0.5).abs();
                    draw_rectangle(r.x, r.y + r.h * s as f32 / steps as f32, r.w, r.h / steps as f32 + 0.5, Color::new(0.12, 0.2, 0.62, a));
                }
                if deletable {
                    // Razdor's pin, left of the delete sign.
                    let p = Rect::new(r.x + r.w - 2.0 * sign - 10.0 * k, r.y + (r.h - sign) / 2.0, sign, sign);
                    let (over, down, pressed) = super::widgets::button_state(p, true);
                    draw_pin(p, row.pinned, down);
                    if over {
                        tooltip(&[(if row.pinned { tr("Unpin the save (P)") } else { tr("Pin the save (P): it is never overwritten, stays on top and is not counted in the save limit") }.to_string(), INK)]);
                    }
                    if pressed {
                        pin = Some(i);
                    }
                    let d = Rect::new(r.x + r.w - sign - 4.0 * k, r.y + (r.h - sign) / 2.0, sign, sign);
                    let (over, down, pressed) = super::widgets::button_state(d, true);
                    if let Some(t) = super::chrome::win(if down { "LSign-Delete-Down" } else { "LSign-Delete" }) {
                        super::chrome::tex(&t, d, WHITE);
                    }
                    if over {
                        tooltip(&[(own("LoadGame", "DeleteHint", n_("Delete the saved game")), INK)]);
                    }
                    if pressed {
                        delete = Some(i);
                    }
                }
            } else if row_down {
                draw_rectangle(r.x, r.y, r.w, r.h, Color::new(0.16, 0.24, 0.54, 0.55));
            } else if hover {
                draw_rectangle(r.x, r.y, r.w, r.h, Color::new(0.1, 0.15, 0.45, 0.35));
            }
            if row.pinned && !(deletable && selected == Some(i)) {
                let sign = 18.0 * k * self.grow;
                draw_pin(Rect::new(r.x + 6.0 * k, r.y + (r.h - sign) / 2.0, sign, sign), true, false);
            }
            // The cloud mark at the row's left edge, after the pin of a pinned row.
            if let Some(state) = row.cloud {
                let sign = 18.0 * k * self.grow;
                // The selected row's arrow is at the left: its mark sits left of the pin instead.
                let x = if selected == Some(i) {
                    r.x + r.w - 2.0 * 22.0 * k * self.grow - 10.0 * k - sign - 4.0 * k
                } else {
                    r.x + 6.0 * k + if row.pinned { sign + 4.0 * k } else { 0.0 }
                };
                draw_cloud_mark(Rect::new(x, r.y + (r.h - sign) / 2.0, sign, sign), state);
            }
            let lh = r.h;
            let dim = |c: Color| if row.waiting { Color { a: c.a * 0.55, ..c } } else { c };
            // The name is centred on its column, never wider than the room right of the load
            // sign (its right edge at 43): 2 × (157 − 47).
            let lit = |c: [u8; 3]| dim(row_ink(c, selected == Some(i)));
            let name_color = lit(if row.placeholder { PLACEHOLDER_INK } else { NAME_INK });
            // Razdor's own: the row's text grows with the row (`button_grow`), each kept at its
            // Normal size where the grown one does not fit.
            super::dt_font::with_face(super::dt_font::Face::Subtitle, || {
                let (size, name_is_grown) = match self.upright {
                    Some(u) => (u.sp(15.0), true),
                    None => {
                        let name_normal = fit_size(&row.name, NAME_ROOM * k, 16.0 * k);
                        let name_grown = super::new_game::row_text_size(&row.name, name_normal, grow, NAME_ROOM * k);
                        let grown = name_grown > name_normal;
                        (if grown { name_grown } else { name_normal }, grown)
                    }
                };
                super::dt_font::legacy_metrics_if(name_is_grown, || {
                let shown = match row.caret {
                    Some(at) => caret_window(&row.name, at, NAME_ROOM * k, |t| measure(t, size).width),
                    None => ellipsize(&row.name, NAME_ROOM * k, size),
                };
                let (cx, y) = (self.p(157.0, 0.0).x, r.y + lh * 0.5 + size * 0.36);
                // The selection of the name being typed, lit (when it is shown whole).
                if let Some(m) = row.mark.clone().filter(|m| shown == row.name && m.end <= shown.len()) {
                    let x0 = cx - measure(&shown, size).width / 2.0;
                    let (a, b) = (measure(&shown[..m.start], size).width, measure(&shown[..m.end], size).width);
                    draw_rectangle(x0 + a, y - size * 0.82, b - a, size * 1.05, SELECTION);
                }
                super::chrome::shadow_centered(&shown, cx, y, size, name_color);
                });
            });
            let cx = self.p(437.0, 0.0).x;
            // The time and the scenario are centred, but cut (with an ellipsis) before the marks at either
            // edge: the pin and the cloud mark on the left, the arrows and the delete sign of the selected row on the right.
            let mark = 18.0 * k * self.grow;
            let left_edge = 6.0 * k + if row.pinned { mark + 4.0 * k } else { 0.0 } + if row.cloud.is_some() { mark + 4.0 * k } else { 0.0 };
            let right_edge = 6.0 * k + if selected == Some(i) { 2.0 * 22.0 * k * self.grow + 10.0 * k + mark + 4.0 * k } else { 0.0 };
            let room_at = |centre: f32| (2.0 * (centre - r.x - left_edge)).min(2.0 * (r.x + r.w - right_edge - centre)).min(250.0 * k).max(0.0);
            let text_room = room_at(cx);
            // The scenario's and the time's lines grow with the row too (their own Normal of 11 px).
            super::dt_font::with_face(super::dt_font::Face::Bold, || {
                let normal = 11.0 * k;
                let (size, grown) = match self.upright {
                    Some(u) => (u.sp(13.0), true),
                    None => {
                        let size = super::new_game::row_text_size(&row.scenario, normal, grow, text_room);
                        (size, size > normal)
                    }
                };
                super::dt_font::legacy_metrics_if(grown, || super::chrome::shadow_centered(&ellipsize(&row.scenario, text_room, size), cx, r.y + lh * 0.42, size, lit(SCENARIO_INK)));
            });
            super::dt_font::with_face(super::dt_font::Face::Body, || {
                let normal = 11.0 * k;
                let (size, grown) = match self.upright {
                    Some(u) => (u.sp(13.0), true),
                    None => {
                        let size = super::new_game::row_text_size(&row.time, normal, grow, text_room);
                        (size, size > normal)
                    }
                };
                super::dt_font::legacy_metrics_if(grown, || super::chrome::shadow_centered(&ellipsize(&row.time, text_room, size), cx, r.y + lh * 0.9, size, lit(TIME_INK)));
            });
            // Keep the play mark above long save names and the selected row highlight.
            if selected == Some(i) && !row.locked {
                if let Some(t) = super::chrome::win("LSign-Load") {
                    super::chrome::tex(&t, Rect::new(r.x + 4.0 * k, r.y + (r.h - sign) / 2.0, sign, sign), WHITE);
                }
            }
            // A held click on the selected row shows its load sign as pressed.
            if row_hit.contains(crate::ui::widgets::pointer().into()) && row_down && selected == Some(i) {
                draw_rectangle(r.x + 4.0 * k, r.y + (r.h - sign) / 2.0, sign, sign, Color::new(0.0, 0.0, 0.0, 0.28));
            }
            if row_pressed && delete.is_none() && pin.is_none() {
                picked = Some(i);
            }
        }
        (picked, delete, pin)
    }

    /// A list row's pitch in px (the swipe's step).
    fn row_pitch(&self) -> f32 {
        match self.upright {
            Some(u) => u.pitch() * self.k,
            None => 29.0 * self.k,
        }
    }

    /// A torn-parchment tab hanging under the book (`load-button-1/2.lit`: grey, and orange
    /// for the open one), on a steel line running along the window.
    /// The tab's click area: its full size (drawn smaller when not selected), stopped above the bottom
    /// row. On the desktop the full size reaches under the row (the row at 443, the tab to 450), and a
    /// tap there pressed both the tab and «Clear all» (2026-11-15). Pure, see the tests.
    fn tab_hit(&self, x: f32, y: f32) -> Rect {
        self.rect(x, y, TAB_W, (self.btn_y - y).min(TAB_H))
    }

    fn tab(&self, x: f32, y: f32, label: &str, open: bool, textures: (u8, u8)) -> bool {
        let k = self.k;
        // Convert the original 165x45 artwork to our 960x720 design coordinates.
        let native = vec2(TAB_W, TAB_H);
        let (_, down, pressed) = super::widgets::button_state(self.tab_hit(x, y), !open);
        // The original switches frames immediately: a held press is halfway between the
        // idle and selected size; releasing over the tab selects its full-size state.
        let scale = if open { 1.0 } else if down { 0.9 } else { 0.8 };
        // Anchor the upper left to the book's lower edge, so the selected spine covers
        // both its silver outline and the steel line and joins the parchment above.
        let r = self.rect(x, y, native.x * scale, native.y * scale);
        let selected = open;
        let texture = if selected { textures.1 } else { textures.0 };
        let name = if texture == 0 { "load-button-1" } else { "load-button-2" };
        let fx = if selected { super::chrome::Fx::Plain } else { super::chrome::Fx::Grey };
        if let Some(t) = super::chrome::win_fx(name, fx) {
            super::chrome::tex(&t, r, WHITE);
        } else {
            super::chrome::surface(r, super::chrome::Skin::Paper);
        }
        super::dt_font::with_face(super::dt_font::Face::Subtitle, || {
            // Razdor's own: the caption grows with the text size (`button_grow`), the tab's art does not.
            let g = super::display::button_grow();
            let size = super::display::grown_text(15.0 * k, g);
            // The right end is a torn tail; centre the caption over the solid spine.
            super::dt_font::legacy_metrics_if(g > 1.0, || super::chrome::shadow_centered(label, r.x + r.w * 0.4, r.y + r.h * 0.55, size, WHITE));
        });
        pressed
    }

    /// The steel line the tabs hang from, running along the window (the original draws it
    /// right of the tabs, under the book).
    fn tab_line(&self) {
        // The window's line over the buttons (0x48d710: (2, h − 56) to (w − 2, h − 54)),
        // drawn again over the hanging tabs; the footer's growth is below it. A phone's line is at its own place.
        let px = super::chrome::opx();
        let w = self.win;
        if self.line_based() {
            super::chrome::steel_frame(Rect::new(w.x + 2.0 * px, self.p(0.0, self.line).y, w.w - 4.0 * px, 2.0 * px), px, 2);
            return;
        }
        super::chrome::steel_frame(Rect::new(w.x + 2.0 * px, w.bottom() - 56.0 * px - self.foot, w.w - 4.0 * px, 2.0 * px), px, 2);
    }

    /// A button of the bottom row (28 high at Normal, grown with the text size; 46 dp on a phone).
    fn button(&self, x: f32, w: f32, label: &str, enabled: bool) -> bool {
        let r = self.rect(x, self.btn_y, w, self.btn_h);
        let (_, down, pressed) = super::widgets::button_state(r, enabled);
        super::chrome::marble_button(r, label, enabled, down);
        pressed
    }

    /// A button of the save window's bottom row at its own `y`: drawn as [`Book::button`]. Its click
    /// area is the shared finger area of [`super::widgets::button_state`] (a phone's grows only into the
    /// room the neighbours leave, so it never reaches over a tab or a row).
    fn finger_button(&self, x: f32, y: f32, w: f32, label: &str, enabled: bool) -> bool {
        let r = self.rect(x, y, w, self.btn_h);
        let (_, down, pressed) = super::widgets::button_state(r, enabled);
        super::chrome::marble_button(r, label, enabled, down);
        pressed
    }
}

/// The name being typed as its row shows it, and the bytes of it to light: the selection,
/// or else the caret put in at its place (`|`, a space while it blinks off).
fn typed_name(name: &str, edit: super::text_edit::TextEdit, caret_on: bool) -> (String, Option<std::ops::Range<usize>>) {
    let mut edit = edit;
    edit.fit(name);
    if edit.has_selection() {
        return (name.to_string(), Some(edit.selected_bytes(name)));
    }
    let at = name.char_indices().nth(edit.caret).map_or(name.len(), |(b, _)| b);
    (format!("{}{}{}", &name[..at], if caret_on { '|' } else { ' ' }, &name[at..]), None)
}

/// The new save's row (the first row of the window): the name being typed, or the grey
/// placeholder while nothing is typed (0x4c0dd0: an empty slot shows "new save" in grey, a
/// new save starts with a blank name). Its time is the computer's date `now`, the same text
/// as the saved rows (0x49c94c), not the game's clock.
fn new_save_row(name: &str, edit: super::text_edit::TextEdit, caret_on: bool, title: &str, now: u64) -> Row {
    let time = time_line(now);
    if name.is_empty() {
        return Row { name: own("Buttons", "NewSave", n_("(save anew)")), scenario: title.to_string(), time, pinned: false, waiting: false, mark: None, placeholder: true, caret: None, cloud: None, locked: false };
    }
    let (typed, mark) = typed_name(name, edit, caret_on);
    let mut edit = edit;
    edit.fit(name);
    Row { name: typed, scenario: title.to_string(), time, pinned: false, waiting: false, mark, placeholder: false, caret: Some(edit.caret), cloud: None, locked: false }
}

/// The part of `name` (`caret`: the caret's character, drawn as its own glyph) that fits
/// `room` wide, `width` measuring a text: the start moves on until the caret's glyph is in
/// sight (`text_edit::first_shown`), the characters past what fits are left out.
fn caret_window(name: &str, caret: usize, room: f32, width: impl Fn(&str) -> f32) -> String {
    let chars: Vec<char> = name.chars().collect();
    let xs = super::text_edit::caret_xs(name, |c| width(&c.to_string()));
    let first = super::text_edit::first_shown(&xs, caret + 1, room);
    let mut last = first;
    while last < chars.len() && xs[last + 1] - xs[first] <= room {
        last += 1;
    }
    chars[first..last].iter().collect()
}

/// A save may be written under a name with some text in it, into a folder that exists.
fn can_save(name: &str, folder: bool) -> bool {
    !name.trim().is_empty() && folder
}

/// The computer's clock in seconds since 1970 (the save window's new-save date).
fn now_secs() -> u64 {
    // A snapshot shows a fixed date, so its pictures do not change from day to day.
    if crate::ui::clock::is_snapshot() {
        return SNAPSHOT_SECS;
    }
    web_time::SystemTime::now().duration_since(web_time::UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

/// The date a snapshot shows for the computer's time (2025-06-15 12:00 UTC).
const SNAPSHOT_SECS: u64 = 1_749_988_800;

/// The name is typed in whenever the window is open and not blocked (its row draws the caret
/// at all times); it asks for the on-screen keyboard only while `keyboard` says so (a phone
/// shows it after a tap in the name, `widgets::name_keyboard`). The row is drawn by
/// `new_save_row`, not by `edit_line`.
fn ask_keyboard(name: &str, edit: super::text_edit::TextEdit, blocked: bool, keyboard: bool) {
    if !blocked && keyboard {
        want_keyboard(name, edit.caret);
    }
}

/// The widest a save's name is drawn in its column, in the book's pixels: centred at 157,
/// it stays right of the selected row's load sign (21..43) with 4 px to spare.
const NAME_ROOM: f32 = 220.0;

/// The grey of the new save's placeholder name (0x4c0dd0).
const PLACEHOLDER_INK: [u8; 3] = [150, 150, 150];

/// The bottom row of the save window in its own pixels (the window is `Book::W` wide), as (x, y, width)
/// of «Быстрое сохранение», «Сохранить» and «Отмена». The original's two keep their places (369 and
/// 492); the owner's quick save (not in the original) sits 8 px left of «Сохранить», as the buttons
/// sit 7-8 px apart. The same row on a phone: the window is scaled as a whole. Razdor's own, at Large
/// and Largest (`button_grow` = `g`): the buttons are `g` times as wide, from their right ends, and the
/// quick save takes a row of its own under them at the left (`book_video_h`).
fn save_button_row(g: f32) -> [(f32, f32, f32); 3] {
    let (cancel_w, save_w) = (95.0 * g, 116.0 * g);
    let cancel_x = 587.0 - cancel_w;
    let save_x = cancel_x - 7.0 - save_w;
    let quick_w = 220.0 * g;
    if g > 1.0 {
        [(17.0, 443.0 + 28.0 * g + 6.0, quick_w), (save_x, 443.0, save_w), (cancel_x, 443.0, cancel_w)]
    } else {
        [(save_x - 8.0 - quick_w, 443.0, quick_w), (save_x, 443.0, save_w), (cancel_x, 443.0, cancel_w)]
    }
}

/// The phone's bottom row: `weights.len()` buttons in one row across the page's width (17 to 577
/// units), `gap` units apart, their widths in the weights' proportion; as (x, width) in order.
fn phone_row(weights: &[f32], gap: f32) -> Vec<(f32, f32)> {
    let total: f32 = weights.iter().sum();
    let room = 560.0 - gap * (weights.len() as f32 - 1.0);
    let mut x = 17.0;
    weights
        .iter()
        .map(|w| {
            let cell = (x, room * w / total);
            x += cell.1 + gap;
            cell
        })
        .collect()
}

/// Razdor's own «Папка» (a player's request, not the original's): its place on the desktop's
/// bottom row as (x, width), between «Очистить всё» (`clear`) and «Загрузить» (at `load_x`), 7 units
/// from each. 95 units grown with the text (as «Отмена», the same font), shrunk to the room left and centred in it.
fn folder_slot(clear: (f32, f32), load_x: f32, grow: f32) -> (f32, f32) {
    let left = clear.0 + clear.1 + 7.0;
    let right = load_x - 7.0;
    let w = (95.0 * grow).min(right - left).max(0.0);
    (left + (right - left - w) / 2.0, w)
}

/// The replay file of a listed save that has one, when the file is there (its name checked as the
/// game makes it: `replay_name_ok`).
fn replay_file(e: &ListedSave) -> Option<PathBuf> {
    let r = e.meta.as_ref()?.replay.as_ref()?;
    if !razdor::rules::recording::file::replay_name_ok(&r.file) {
        return None;
    }
    let games = e.path.parent()?.parent()?;
    let file = razdor::rules::recording::session::replays_dir(games).join(&r.file);
    file.is_file().then_some(file)
}

/// What «Папка» shows when the folder cannot be opened: the box's message, with the folder's
/// path so the player can find it by hand. None when the system took the folder (or it was made
/// ready). The folder is made first, so it exists.
#[cfg(not(target_os = "android"))]
fn open_folder_notice() -> Option<String> {
    let Some(dir) = razdor::platform::app_dir() else {
        return Some(tr("Could not open the folder.").to_string());
    };
    if let Err(e) = std::fs::create_dir_all(&dir) {
        razdor::diag!("{}: {e}", dir.display());
    }
    if super::main_menu::open_folder(&dir) {
        None
    } else {
        let path = folder_where(&dir);
        Some(razdor::trf!("Could not open the folder. It is here: {path}", path = path))
    }
}

/// The folder's place as the player finds it: the Files app's way on iOS («On iPhone > Razdor», as
/// the catalog writes it), the path on the desktop.
#[cfg(not(target_os = "android"))]
fn folder_where(dir: &std::path::Path) -> String {
    #[cfg(target_os = "ios")]
    {
        let _ = dir;
        tr("On iPhone > Razdor").to_string()
    }
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    {
        dir.display().to_string()
    }
}

/// The save window's bottom row as (x, y, width) of «Быстрое сохранение», «Сохранить» and «Отмена»:
/// on a phone held upright all three in one row (`phone_row`), else [`save_button_row`].
fn save_row(book: &Book) -> [(f32, f32, f32); 3] {
    match book.upright {
        Some(u) => {
            let row = phone_row(&[0.42, 0.29, 0.29], u.units(6.0));
            [(row[0].0, book.btn_y, row[0].1), (row[1].0, book.btn_y, row[1].1), (row[2].0, book.btn_y, row[2].1)]
        }
        None => save_button_row(book.grow),
    }
}

/// The message the quick save (F5, and the save window's «Быстрое сохранение») leaves on the map.
pub fn quick_save_message(game: &Game) -> String {
    match save::games_dir() {
        None => tr("No data folder for saves: set RAZDOR_SAVE_DIR.").to_string(),
        Some(dir) => match save::quick_save(&dir, game) {
            Ok(_) => tr("Quick save written (F9 loads it).").to_string(),
            Err(e) => razdor::trf!("Not saved: {e}.", e),
        },
    }
}

/// The save window ("Сохранение активной игры"): the book of manual saves under "(save
/// anew)"; a click on a save takes its name to replace it, typing edits the name. `quick` says
/// whether a quick save is allowed now (`hotkeys::allowed` for F5); the window's «Быстрое
/// сохранение» (the owner's request, not in the original) does it and closes the window.
pub fn save_screen(game: &Game, assets: &Assets, view: &mut SaveView, quick: bool, message: &mut Option<String>) -> Option<Screen> {
    world_view::backdrop(game, assets);
    // The save window at its own scale on a phone (`window_layout::over_map_scale`: upright between the
    // inset and the bar, sideways as the main menu's load window).
    let _scale = super::window_layout::over_map_scale((Book::W, book_video_h(super::display::button_grow(), true, false)));
    let (book, closed) = Book::at(&own("SaveGame", "Title", n_("Save the game")), true, true, false);
    book.page(&own("SaveGame", "GameName", n_("Name of the saved game")), &own("SaveGame", "ScenarioName", n_("Name of the scenario")));
    // Held Backspace repeats, as in the original's edit box (0x47a624, 0x475748); the caret,
    // the selection and the clipboard are Razdor's own (`widgets::edit_keys`).
    if !input_blocked() {
        edit_keys(&mut view.name, &mut view.edit, &typed_chars(), EditRules::line(60));
    }
    fill_metas(&mut view.entries, &mut view.asked, &mut view.settled, view.scroll.saturating_sub(1), None);
    let same = view.entries.iter().position(|e| e.meta.as_ref().is_some_and(|m| m.name == view.name));
    // The first row is the name being typed (a new save, or the one it replaces).
    let typed = new_save_row(&view.name, view.edit, (crate::ui::clock::now() * 2.0) as i64 % 2 == 0, &game.world.title, now_secs());
    let mut rows = vec![typed];
    rows.extend(view.entries.iter().map(row_of));
    // The name's tap target is the typed row's, grown up into the header while the list is at
    // its top (a phone: 48 dp tall; the row itself is unchanged).
    let field = super::widgets::tap_rect(book.row_rect(0), true);
    let (picked, _, _) = book.rows(&rows, Some(same.map_or(0, |i| i + 1)), &mut view.scroll, false);
    let touch = match picked {
        Some(0) => super::widgets::NameTouch::FieldTapped,
        Some(_) => super::widgets::NameTouch::RowPicked,
        None => super::widgets::name_touch(view.scroll == 0 && super::widgets::tapped_in(field)),
    };
    let phone = super::display::dp_px().is_some();
    view.typing = super::widgets::name_keyboard(phone, view.typing, touch);
    // On a phone with the keyboard up, Enter is the keyboard's key: it hides the keyboard, not OK.
    let enter = super::widgets::name_enter(phone, &mut view.typing, key(KeyCode::Enter));
    ask_keyboard(&view.name, view.edit, input_blocked(), view.typing);
    if let Some(k) = picked {
        // A save whose meta is not read yet gives no name to take.
        match k.checked_sub(1).map(|i| view.entries[i].meta.as_ref()) {
            None => view.name = String::new(),
            Some(Some(m)) => view.name = m.name.clone(),
            Some(None) => {}
        }
        view.edit = Default::default();
    }
    let dir = save::games_dir();
    let warning = if dir.is_none() { Some(tr("No data folder for saves: set RAZDOR_SAVE_DIR.")) } else { view.error.as_deref() };
    if let Some(w) = warning {
        let p = book.p(22.0, book.line + 9.0);
        text(&ellipsize(w, 330.0 * book.k, 13.0 * book.k), p.x, p.y, 13.0 * book.k, RED);
    }
    let [(quick_x, quick_y, quick_w), (save_x, save_y, save_w), (cancel_x, cancel_y, cancel_w)] = save_row(&book);
    if book.finger_button(quick_x, quick_y, quick_w, tr(n_("Quick save")), quick) {
        *message = Some(quick_save_message(game));
        return Some(Screen::WorldMap);
    }
    let ok = can_save(&view.name, dir.is_some());
    if book.finger_button(save_x, save_y, save_w, &own("SaveGame", "Save", n_("Save")), ok) || (ok && enter) {
        let dir = dir.expect("checked");
        match save::write(&dir, SaveKind::Manual, view.name.trim(), game) {
            Ok(_) => {
                *message = Some(razdor::trf!("Saved: {name}", name = view.name.trim()));
                return Some(Screen::WorldMap);
            }
            // The window stays: a save to replace can be picked.
            Err(e) => view.error = Some(razdor::trf!("Not saved: {e}.", e)),
        }
    }
    if book.finger_button(cancel_x, cancel_y, cancel_w, &own("Buttons", "Cancel", n_("Cancel")), true) || closed {
        return Some(view.back.screen());
    }
    if key(KeyCode::Escape) {
        return Some(view.back.escape());
    }
    None
}

/// The load window ("Загрузка сохраненной игры"): the book of saves with the "Личные" and
/// "Авто-сохр." tabs; a row's delete sign opens a confirmation. "Clear all" deletes the tab's
/// saves but the pinned ones after a question. Loading itself is
/// the app's (`pending` receives the file).
/// The mod row of a refused save's box (1552): set by the App each frame, read back by the box.
#[derive(Default)]
pub struct LackingBox {
    /// A refused save is being told (the mod row is shown).
    pub active: bool,
    /// The mod button: its label and whether it takes a click.
    pub button: Option<(String, bool)>,
    /// The message of the box when it differs from the save's refusal (the mod the window offers
    /// ends the text: what the button does, 1552).
    pub message: Option<String>,
    /// The line under the buttons: why the button is off, or what is being done.
    pub reason: Option<String>,
    /// Something is being done (checking, preparing the mod, downloading): OK and the button wait.
    pub busy: bool,
    /// The mod button was pressed this frame (taken by the App).
    pub pressed: bool,
    /// The download's question is up (its text): the box asks Yes or No instead of telling.
    pub asking: Option<String>,
    /// The Yes or No of the question, taken by the App.
    pub answer: Option<bool>,
}

/// The Load window's «Папка» button: the folder in the file manager on desktop and iOS (Razdor's own).
#[cfg(not(target_os = "android"))]
fn folder_label() -> &'static str {
    tr("Folder")
}

/// Android: the same button is «Перенос…», which opens the transfer menu (`ui::transfer`): the app's
/// folder is out of the Files app's reach there.
#[cfg(target_os = "android")]
fn folder_label() -> &'static str {
    tr("Transfer…")
}

#[cfg(not(target_os = "android"))]
fn folder_pressed(view: &mut LoadView) {
    view.folder_error = open_folder_notice();
}

#[cfg(target_os = "android")]
fn folder_pressed(_view: &mut LoadView) {
    super::transfer::open_menu();
}

/// Android: whether the transfer menu or one of its pickers is up (the window takes no clicks then).
#[cfg(target_os = "android")]
fn transfer_asking() -> bool {
    super::transfer::asking()
}

#[cfg(not(target_os = "android"))]
fn transfer_asking() -> bool {
    false
}

/// Android: the transfer menu (`menu`, drawn each frame it is open) or the picker's answers (`poll`);
/// what they report goes into the window's message box, a finished import reads the list again.
#[cfg(target_os = "android")]
fn transfer_frame(view: &mut LoadView, menu: bool) {
    let done = if menu { super::transfer::menu() } else { super::transfer::poll() };
    if let Some(done) = done {
        view.transfer_message = Some(done.message);
        if done.saves_changed {
            view.refresh();
        }
    }
}

#[cfg(not(target_os = "android"))]
fn transfer_frame(_view: &mut LoadView, _menu: bool) {}

pub fn load_screen(game: Option<&Game>, assets: &Assets, view: &mut LoadView, pending: &mut Option<PathBuf>, error: &mut Option<String>, lacking: &mut LackingBox) -> Option<Screen> {
    match game {
        Some(g) if view.back != Back::Title => world_view::backdrop(g, assets),
        _ => super::main_menu::backdrop(),
    }
    // Android's transfer: the picker's answers come in first (a finished import reads the list again).
    transfer_frame(view, false);
    let asking_delete = view.confirm_delete.is_some();
    // A failed load is told in its own message box, which takes the window until its OK.
    let failed = error.is_some();
    let asking = view.confirm_clear || asking_delete || failed || view.folder_error.is_some() || view.transfer_message.is_some() || transfer_asking();
    let previously_blocked = input_blocked();
    if asking { set_input_blocked(true); }
    let over_map = game.is_some() && view.back != Back::Title;
    // The load window at its own scale on a phone: the title's (`window_layout::title_scale`) or the one
    // over the map (`window_layout::over_map_scale`, the same size as the title's when held sideways).
    let grow = super::display::button_grow();
    let _scale = super::window_layout::window_scale(over_map, (Book::W, book_video_h(grow, false, true)));
    let (book, closed) = Book::at(&own("LoadGame", "Title", n_("Load a saved game")), over_map, false, true);
    book.page(&own("LoadGame", "GameName", n_("Name of the saved game")), &own("LoadGame", "ScenarioName", n_("Name of the scenario")));
    fill_metas(&mut view.entries, &mut view.asked, &mut view.settled, view.scroll, Some(&mut view.selected));
    // The «Облако» tab exists only while the cloud is on and an account exists (`cloud_view::cloud_tab_shown`).
    let tab_now = super::cloud_view::cloud_tab_shown().then(|| super::cloud_view::cloud_tab(view.listed_seen));
    if tab_now.is_none() {
        view.cloud = false;
    }
    // A download that landed is this device's save now: «Личные» opens with it selected. A failed one says so.
    if let Some(tab) = &tab_now {
        if let (Some(id), Some((remote, local))) = (view.waiting.clone(), tab.landed.clone()) {
            if id == remote {
                view.waiting = None;
                view.cloud = false;
                view.tab = SaveKind::Manual;
                view.refresh();
                if let Some(k) = view.entries.iter().position(|e| e.path == std::path::Path::new(&local)) {
                    view.selected = k;
                    view.scroll = k.saturating_sub(book.shown() - 1);
                }
            }
        }
        if view.waiting.is_some() && tab.failed == view.waiting {
            view.waiting = None;
            view.cloud_message = Some(tr("The save did not download. Try again later.").to_string());
        }
    }
    let cloud = if view.cloud { tab_now.clone() } else { None };
    let rows: Vec<Row> = match &cloud {
        Some(tab) => cloud_rows(tab, view.waiting.as_deref()),
        None => view.entries.iter().map(row_of).collect(),
    };
    if rows.is_empty() {
        let p = book.p(297.0, 230.0 + (book.page - 350.0) / 2.0);
        let size = book.upright.map_or(16.0 * book.k, |u| u.sp(14.0));
        let text = match &cloud {
            None => tr("No saves here yet.").to_string(),
            Some(tab) => cloud_empty_text(tab),
        };
        super::dt_font::legacy_metrics_if(book.upright.is_some(), || super::chrome::shadow_centered(&text, p.x, p.y, size, super::chrome::CREAM));
    }
    let (picked, delete, pin) = book.rows(&rows, Some(view.selected), &mut view.scroll, true);
    // Razdor's pin: the icon, or P for the selected save.
    let pin = if cloud.is_some() { None } else { pin.or_else(|| key(KeyCode::P).then_some(view.selected)) };
    if let Some(e) = pin.filter(|_| !asking).and_then(|k| view.entries.get(k)) {
        let (path, on) = (e.path.clone(), !e.pinned);
        if let Err(err) = save::set_pinned(&path, on) {
            razdor::diag!("{}: {err}", path.display());
        }
        view.refresh();
        fill_metas(&mut view.entries, &mut view.asked, &mut view.settled, 0, None);
        // The save stays selected where the list now puts it.
        if let Some(k) = view.entries.iter().position(|e| e.path == path) {
            view.selected = k;
            view.scroll = k.saturating_sub(book.shown() - 1);
        }
    }
    if let Some(k) = picked.filter(|_| !asking) {
        if k == view.selected {
            match &cloud {
                None => *pending = view.entries.get(k).map(|e| e.path.clone()),
                Some(tab) => {
                    if let Some(id) = downloadable_at(tab, k).filter(|_| view.waiting.is_none()) {
                        start_download(view, id);
                    }
                }
            }
        }
        view.selected = k;
    }
    if let Some(e) = delete.filter(|_| !asking && cloud.is_none()).and_then(|k| view.entries.get(k)) {
        let name = e.meta.as_ref().map(|_| row_of(e).name)
            .unwrap_or_else(|| e.path.file_stem().unwrap_or_default().to_string_lossy().into_owned());
        view.confirm_delete = Some((e.path.clone(), name));
    }
    book.tab_line();
    // The tabs hang from the line: a phone's line is lower with its taller page (the desktop's is 426).
    let tab_drop = book.line - DESKTOP_LINE;
    // The tab's kind: `Some` for «Личные» and «Авто-сохр.», `None` for «Облако» (shown with the cloud).
    let mut tabs = vec![
        (MANUAL_TAB_POSITION.0, MANUAL_TAB_POSITION.1 + tab_drop, Some(SaveKind::Manual), own("LoadGame", "PrivateSave", n_("Private")), MANUAL_TAB_TEXTURES),
        (AUTO_TAB_POSITION.0, AUTO_TAB_POSITION.1 + tab_drop, Some(SaveKind::Auto), own("LoadGame", "AutoSave", n_("Autosaves")), AUTO_TAB_TEXTURES),
    ];
    if tab_now.is_some() {
        tabs.push((CLOUD_TAB_POSITION.0, CLOUD_TAB_POSITION.1 + tab_drop, None, tr("Cloud").to_string(), CLOUD_TAB_TEXTURES));
    }
    let is_open = |which: Option<SaveKind>| match which {
        Some(tab) => cloud.is_none() && view.tab == tab,
        None => cloud.is_some(),
    };
    // Paint the inactive spine first and the selected spine last, above the window edge.
    let mut switched: Option<Option<SaveKind>> = None;
    for open in [false, true] {
        for (x, y, which, label, textures) in &tabs {
            if is_open(*which) != open { continue; }
            if book.tab(*x, *y, label, open, *textures) && !asking { switched = Some(*which); }
        }
    }
    if let Some(which) = switched {
        super::audio::cue(super::audio::Cue::CastSpell);
        match which {
            Some(tab) => {
                view.cloud = false;
                view.tab = tab;
                LAST_TAB.with(|t| t.set(tab));
            }
            None => {
                // The list is read again on opening (`Job::Refresh`); its count tells when it has come.
                view.cloud = true;
                view.listed_seen = super::cloud_store::listed();
                view.selected = 0;
                view.scroll = 0;
                super::cloud_store::request(razdor::cloud::Job::Refresh);
            }
        }
        view.refresh();
    }
    let clearable = cloud.is_none() && view.entries.iter().any(|e| !e.pinned);
    // «Запись» (Razdor's own): the chosen save's replay, when its file is there (`replay_file`).
    let record_file = if cloud.is_some() { None } else { view.entries.get(view.selected).and_then(replay_file) };
    // Razdor's own: the buttons grow with the text (`button_grow`): «Очистить всё» keeps its left end,
    // «Загрузить» and «Отмена» their right ends (587 and 7 units apart, as at Normal). A phone's row
    // is one row across the page (`phone_row`). «Папка» (Razdor's own, a player's request)
    // takes the room between «Очистить всё» and «Загрузить».
    let (clear, folder, record, load, cancel) = match book.upright {
        Some(u) if record_file.is_some() => {
            let row = phone_row(&[0.25, 0.15, 0.19, 0.24, 0.17], u.units(6.0));
            (row[0], row[1], Some(row[2]), row[3], row[4])
        }
        Some(u) => {
            let row = phone_row(&[0.34, 0.2, 0.26, 0.2], u.units(6.0));
            (row[0], row[1], None, row[2], row[3])
        }
        None => {
            let (cancel_w, load_w) = (95.0 * grow, 116.0 * grow);
            let cancel_x = 587.0 - cancel_w;
            let load_x = cancel_x - 7.0 - load_w;
            let clear = (17.0, 140.0 * grow);
            match record_file {
                Some(_) => {
                    let rec_w = 95.0 * grow;
                    let rec_x = load_x - 7.0 - rec_w;
                    (clear, folder_slot(clear, rec_x, grow), Some((rec_x, rec_w)), (load_x, load_w), (cancel_x, cancel_w))
                }
                None => (clear, folder_slot(clear, load_x, grow), None, (load_x, load_w), (cancel_x, cancel_w)),
            }
        }
    };
    let (load_x, load_w) = load;
    let (cancel_x, cancel_w) = cancel;
    if book.button(clear.0, clear.1, tr("Clear all"), clearable) && !asking {
        view.confirm_clear = true;
        return None;
    }
    if book.button(folder.0, folder.1, folder_label(), true) && !asking {
        folder_pressed(view);
    }
    if let (Some((rx, rw)), Some(file)) = (record, record_file.as_ref()) {
        if book.button(rx, rw, tr("Record"), true) && !asking {
            // Back to this window (its own list and selection as they were).
            let back = Screen::Load(std::mem::replace(view, LoadView::new(view.back)));
            match WatchView::open(file, assets.content().clone(), razdor::rules::save::install_dir().as_deref(), None, Some(back)) {
                Ok(watch) => return Some(Screen::Watch(Box::new(watch))),
                Err(e) => *error = Some(e),
            }
        }
    }
    if let Some(tab) = &cloud {
        // «Загрузить» on a cloud row downloads it; the save then opens in «Личные», selected.
        let can = downloadable_at(tab, view.selected).is_some_and(|_| view.waiting.is_none());
        if (book.button(load_x, load_w, &own("LoadGame", "Load", n_("Load")), can) || key(KeyCode::Enter)) && !asking && can {
            if let Some(id) = downloadable_at(tab, view.selected) {
                start_download(view, id);
            }
        }
    } else {
        let chosen = view.entries.get(view.selected);
        if (book.button(load_x, load_w, &own("LoadGame", "Load", n_("Load")), chosen.is_some()) || key(KeyCode::Enter)) && !asking && chosen.is_some() {
            *pending = chosen.map(|e| e.path.clone());
        }
    }
    if (book.button(cancel_x, cancel_w, &own("Buttons", "Cancel", n_("Cancel")), true) || closed) && !asking {
        return Some(view.back.screen());
    }
    set_input_blocked(previously_blocked);
    if asking { super::chrome::grey_out(book.win); }
    // Android's transfer menu, drawn over the window while it is open.
    transfer_frame(view, true);
    if let Some(message) = error.as_deref() {
        if let Some(question) = lacking.asking.clone() {
            lacking_question_box(tr("Download the mod"), &question, lacking);
        } else if load_failed_box(&own("LoadGame", "Title", n_("Load a saved game")), &lacking.message.clone().unwrap_or_else(|| message.to_string()), lacking) {
            *error = None;
        }
        return None;
    }
    if let Some(message) = view.cloud_message.clone() {
        if load_failed_box(tr("Cloud"), &message, &mut LackingBox::default()) { view.cloud_message = None; }
        return None;
    }
    if let Some(message) = view.folder_error.clone() {
        if load_failed_box(tr("Folder"), &message, &mut LackingBox::default()) { view.folder_error = None; }
        return None;
    }
    if let Some(message) = view.transfer_message.clone() {
        if load_failed_box(tr("Transfer"), &message, &mut LackingBox::default()) { view.transfer_message = None; }
        return None;
    }
    if asking_delete {
        let (path, name) = view.confirm_delete.as_ref().expect("delete confirmation");
        match delete_save_question(&book, name) {
            Some(true) => {
                if let Err(err) = save::delete(path) {
                    razdor::diag!("{}: {err}", path.display());
                }
                let selected = view.selected;
                view.confirm_delete = None;
                view.refresh();
                view.selected = selected.min(view.entries.len().saturating_sub(1));
            }
            Some(false) => view.confirm_delete = None,
            None => {}
        }
        return None;
    }
    // "Clear all"'s question. It opens on the next frame, so the click that asked it cannot
    // also answer it.
    if view.confirm_clear {
        let tab = if view.tab == SaveKind::Manual { own("LoadGame", "PrivateSave", n_("Private")) } else { own("LoadGame", "AutoSave", n_("Autosaves")) };
        let q = format!("^{}", razdor::trf!("Delete every save of the \"{tab}\" tab? The pinned ones stay.", tab));
        match marked_question(&own("MessageBox", "DeleteSave_Title", n_("Delete the save")), &q) {
            Some(true) => {
                for e in view.entries.iter().filter(|e| !e.pinned) {
                    if let Err(err) = save::delete(&e.path) {
                        razdor::diag!("{}: {err}", e.path.display());
                    }
                }
                view.confirm_clear = false;
                view.refresh();
            }
            Some(false) => view.confirm_clear = false,
            None => {}
        }
        return None;
    }
    if key(KeyCode::Escape) {
        return Some(view.back.escape());
    }
    None
}

/// The exit window's version line: the original's blue (ae24a8, Benguiat with red − 200,
/// green − 75).
const VERSION_INK: Color = Color::new(0.22, 0.7, 1.0, 1.0);
/// Its warning: the ae24a0 tint.
const WARNING_INK: Color = Color::new(1.0, 1.0, 0.61, 1.0);
/// Razdor's message box for a failed load: the message wrapped over as many lines as it takes,
/// and one OK (or Enter, Escape). True once it is answered. A refused save (`lacking.active`,
/// 1552) has a mod button beside OK, and a line under it when it is off.
fn load_failed_box(title: &str, message: &str, lacking: &mut LackingBox) -> bool {
    let k = super::chrome::k();
    // Razdor's own (1552): on a phone the message is 13 sp in either orientation, drawn with Razdor's
    // own metrics (`legacy_metrics_if`, as the save window's phone rows are), and the box's margins
    // and line steps are in dp too (`u`), so the OK stays below the text. The interface scale
    // gave the text about 9 sp there. The desktop keeps 13 px and its own margins (`u` is `k`).
    let phone = super::display::dp_px();
    let u = phone.unwrap_or(k);
    let (size, step) = (13.0 * u, 17.0 * u);
    let lines = super::dt_font::legacy_metrics_if(phone.is_some(), || wrap(message, 330.0 * k, size));
    let reason = match (lacking.active, lacking.reason.as_deref()) {
        (true, Some(text)) => super::dt_font::legacy_metrics_if(phone.is_some(), || wrap(text, 330.0 * k, size)),
        _ => Vec::new(),
    };
    // Razdor's own: the OK grows with the text size (`button_grow`), the box with it.
    let g = super::display::button_grow();
    // The box's width: a phone's box grows to the screen (420 dp at most), so the mod button's words fit.
    let w = if !lacking.active {
        380.0 * k
    } else if phone.is_some() {
        (420.0 * u).min(screen_width() - 24.0 * k)
    } else {
        440.0 * k
    };
    // The mod row (1552): the mod button takes the box's width less a margin and OK's; its words are
    // 14 sp (their size is not cut), on one line or, when they do not fit, on two in a taller row.
    let (bw, gap, margin) = (90.0 * k * g, 10.0 * k, 30.0 * k);
    let mw = (w - 2.0 * margin - bw - gap).max(0.0);
    let label_size = 14.0 * u;
    let mod_lines: Vec<String> = match lacking.button.as_ref() {
        Some((label, _)) if lacking.active => {
            // As many lines as the words take: the row grows with them (row_h), nothing is cut.
            super::chrome::wrap_label(label, mw - 12.0 * k, label_size)
        }
        _ => Vec::new(),
    };
    let base_row_h = if phone.is_some() { 44.0 * u } else { 28.0 * k * g };
    let row_h = if mod_lines.len() > 1 { base_row_h.max(mod_lines.len() as f32 * label_size * 1.25 + 10.0 * u) } else { base_row_h };
    // The reason's lines sit between the message and the row, with a line's room above the row.
    // A refused save's box is laid out from its parts, so the row (one or more lines tall) always
    // clears the message and the reason: the title strip, the message, the reason, then the row.
    let h = if lacking.active {
        let strip = 26.0 * k + super::chrome::title_grow();
        let reason_block = if reason.is_empty() { 0.0 } else { 4.0 * u + reason.len() as f32 * step + 8.0 * u };
        strip + 24.0 * u + lines.len() as f32 * step + reason_block + 10.0 * u + row_h + 8.0 * u
    } else {
        (60.0 * u + lines.len() as f32 * step + if phone.is_some() { 20.0 * u } else { 0.0 }).max(150.0 * u) + super::chrome::title_grow()
    };
    let h = h + 28.0 * k * (g - 1.0);
    let r = Rect::new((screen_width() - w) / 2.0, (screen_height() - h) / 2.0, w, h);
    let inner = message_window(r, title, phone.is_some(), u);
    super::dt_font::legacy_metrics_if(phone.is_some(), || {
        for (i, line) in lines.iter().enumerate() {
            super::chrome::shadow_centered(line, inner.center().x, inner.y + 24.0 * u + i as f32 * step, size, super::chrome::CREAM);
        }
    });
    let bh = if lacking.active { row_h } else { 28.0 * k * g };
    let ok_y = inner.y + inner.h - 38.0 * u + (28.0 * u - bh);
    let mut mod_pressed = false;
    if lacking.active {
        let reason_top = inner.y + 24.0 * u + lines.len() as f32 * step;
        super::dt_font::legacy_metrics_if(phone.is_some(), || {
            for (i, line) in reason.iter().enumerate() {
                super::chrome::shadow_centered(line, inner.center().x, reason_top + 4.0 * u + i as f32 * step, size, super::chrome::CREAM);
            }
        });
        // The mod button and OK side by side, centred; the mod button takes the box's width left.
        let total = mw + gap + bw;
        let start = inner.center().x - total / 2.0;
        if let Some((_, enabled)) = lacking.button.clone() {
            let mr = Rect::new(start, ok_y, mw, bh);
            let on = enabled && !lacking.busy;
            let (_, down, pressed) = super::widgets::button_state(mr, on);
            super::chrome::marble_button_lines(mr, &mod_lines, on, down, label_size);
            mod_pressed = pressed;
        }
        let ok = Rect::new(start + mw + gap, ok_y, bw, bh);
        let ok_label = own("Buttons", "Ok", n_("OK"));
        let (_, down, pressed) = super::widgets::button_state(ok, !lacking.busy);
        if phone.is_some() {
            super::chrome::marble_button_sized(ok, &ok_label, !lacking.busy, down, label_size);
        } else {
            super::chrome::marble_button(ok, &ok_label, !lacking.busy, down);
        }
        lacking.pressed = mod_pressed;
        return !lacking.busy && (pressed || answer_key().is_some());
    }
    let ok = Rect::new(inner.center().x - bw / 2.0, ok_y, bw, bh);
    let ok_label = own("Buttons", "Ok", n_("OK"));
    let (_, down, pressed) = super::widgets::button_state(ok, true);
    super::chrome::marble_button(ok, &ok_label, true, down);
    pressed || answer_key().is_some()
}

/// A message window of a refused save (1552). On a phone its title is drawn at 14 sp in the title strip
/// (the shared window title is 11 sp there); on the desktop it is the window's own title. Returns the
/// window's body.
fn message_window(r: Rect, title: &str, own_title: bool, u: f32) -> Rect {
    if !own_title {
        return super::chrome::window_grown(r, title, super::chrome::Skin::Marble, false).0;
    }
    let (inner, _) = super::chrome::window_grown(r, "", super::chrome::Skin::Marble, false);
    let mid = r.y + (inner.y - r.y) / 2.0;
    super::dt_font::legacy_metrics_if(true, || super::chrome::shadow_centered(title, r.center().x, mid + 0.35 * 14.0 * u, 14.0 * u, super::chrome::CREAM));
    inner
}

/// The download's question of a refused save (1552): the question with Yes and No, in Razdor's own
/// window and sizes (the shared question box is the original's size, too small on a phone). The
/// answer goes to `lacking.answer`.
fn lacking_question_box(title: &str, question: &str, lacking: &mut LackingBox) {
    let k = super::chrome::k();
    let phone = super::display::dp_px();
    let u = phone.unwrap_or(k);
    let (size, step) = (13.0 * u, 17.0 * u);
    let lines = super::dt_font::legacy_metrics_if(phone.is_some(), || wrap(question, 330.0 * k, size));
    let g = super::display::button_grow();
    let row_h = if phone.is_some() { 44.0 * u } else { 28.0 * k * g };
    let h = (60.0 * u + lines.len() as f32 * step + row_h - 28.0 * u).max(150.0 * u) + 28.0 * k * (g - 1.0) + super::chrome::title_grow();
    let w = if phone.is_some() { (420.0 * u).min(screen_width() - 24.0 * k) } else { 440.0 * k };
    let r = Rect::new((screen_width() - w) / 2.0, (screen_height() - h) / 2.0, w, h);
    let inner = message_window(r, title, phone.is_some(), u);
    super::dt_font::legacy_metrics_if(phone.is_some(), || {
        for (i, line) in lines.iter().enumerate() {
            super::chrome::shadow_centered(line, inner.center().x, inner.y + 24.0 * u + i as f32 * step, size, super::chrome::CREAM);
        }
    });
    let (bw, bh) = (120.0 * k * g, row_h);
    let gap = 16.0 * k;
    let y = inner.y + inner.h - 38.0 * u + (28.0 * u - bh);
    let start = inner.center().x - (2.0 * bw + gap) / 2.0;
    let (yes, no) = (Rect::new(start, y, bw, bh), Rect::new(start + bw + gap, y, bw, bh));
    let (yes_label, no_label) = (own("Buttons", "Yes", n_("Yes")), own("Buttons", "No", n_("No")));
    let (_, yes_down, yes_pressed) = super::widgets::button_state(yes, true);
    let (_, no_down, no_pressed) = super::widgets::button_state(no, true);
    if phone.is_some() {
        super::chrome::marble_button_sized(yes, &yes_label, true, yes_down, 14.0 * u);
        super::chrome::marble_button_sized(no, &no_label, true, no_down, 14.0 * u);
    } else {
        super::chrome::marble_button(yes, &yes_label, true, yes_down);
        super::chrome::marble_button(no, &no_label, true, no_down);
    }
    if yes_pressed || answer_key() == Some(true) {
        lacking.answer = Some(true);
    } else if no_pressed || answer_key() == Some(false) {
        lacking.answer = Some(false);
    }
}

/// The original's delete confirmation: a parchment panel and two green buttons.
fn delete_save_question(book: &Book, name: &str) -> Option<bool> {
    let k = book.k;
    // Razdor's own: the buttons grow with the text size (`button_grow`), the box with them.
    let g = book.grow;
    let r = Rect::new(book.win.center().x - 190.0 * k, book.win.center().y - (110.0 + 16.0 * (g - 1.0)) * k, 380.0 * k, (220.0 + 32.0 * (g - 1.0)) * k);
    let title = own("MessageBox", "DeleteSave_Title", n_("Delete the save"));
    super::chrome::window(r, &title, super::chrome::Skin::Marble, false);
    let panel = Rect::new(r.x + 17.0 * k, r.y + 43.0 * k, r.w - 34.0 * k, 110.0 * k);
    super::chrome::text_box(panel);
    let size = 15.0 * k;
    super::dt_font::with_face(super::dt_font::Face::Subtitle, || {
        let lines = wrap(tr("Do you really want to delete the saved game"), panel.w - 36.0 * k, size);
        let name_lines = wrap(&format!("\"{name}\"?"), panel.w - 36.0 * k, size);
        let step = 17.0 * k;
        let total = (lines.len() + name_lines.len()) as f32 * step;
        let mut y = panel.center().y - total * 0.5 + size;
        for line in &lines {
            super::chrome::shadow_centered(line, panel.center().x, y, size, ACCENT);
            y += step;
        }
        for line in &name_lines {
            super::chrome::shadow_centered(line, panel.center().x, y, size, Color::from_rgba(55, 180, 255, 255));
            y += step;
        }
    });
    super::chrome::silver_frame(Rect::new(r.x + 3.0 * k, r.y + 29.0 * k, r.w - 6.0 * k, 140.0 * k), k);
    let yes = Rect::new(r.x + 55.0 * k, r.y + 179.0 * k, 90.0 * k * g, 32.0 * k * g);
    let no = Rect::new(r.x + 235.0 * k, yes.y, yes.w, yes.h);
    let (yes_label, no_label) = (own("Buttons", "Yes", n_("Yes")), own("Buttons", "No", n_("No")));
    let (_, down, yes_pressed) = button_state(yes, true);
    super::chrome::marble_button(yes, &yes_label, true, down);
    let (_, down, no_pressed) = button_state(no, true);
    super::chrome::marble_button(no, &no_label, true, down);
    let answer = answer_key();
    if yes_pressed || answer == Some(true) { Some(true) }
    else if no_pressed || answer == Some(false) { Some(false) }
    else { None }
}

/// What the "Выход из игры" window chose.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ExitChoice {
    Quit,
    MainMenu,
    Restart,
    /// Razdor's «Клавиши» (the game menu only): the key list over the map.
    Keys,
    /// Razdor's «Фото» (the game menu only): photo mode over the map (`ui::photo`).
    Photo,
    /// Razdor's «Отступить» (the battle's leave window, at any moment the game allows it, backlog 1607): the
    /// battle is undone and the chronicle counts it lost. The battle view acts on it (`BattleView::frame`).
    Retreat,
    /// Razdor's «Код боя» (the battle's leave window, backlog 1677): the battle's code as it began goes to the
    /// clipboard, and the window stays open with the copy's message in it (`BattleView::frame`).
    BattleCode,
}

/// The bar's X button (and Esc on the map): "Выход из игры", the original's warning that the
/// game will end, and "Выйти из игры", "Выйти в меню", "Рестарт" (after a question) or
/// "Отмена". `asking` is true while the restart question is open.
pub fn exit_window(game: &Game, assets: &Assets, asking: &mut bool) -> (Option<ExitChoice>, Option<Screen>) {
    world_view::backdrop_lit(game, assets, Some(super::game_bar::BarButton::Menu));
    // The game menu's window at its own scale on a phone (`exit_dialog`): upright between the
    // top inset and the bar, sideways the large-window scale (`window_layout::exit_scale`).
    let _scale = super::window_layout::exit_scale();
    let title = own("ExitGame", "Title", n_("Leave the game"));
    let warning = own("ExitGame", "Warning", n_("Attention!\n\nThe game under way will end.\nTo go on with it another time, save it from the map's bar first."));
    match exit_dialog(&title, &warning, asking, false, true, false) {
        (_, true) => (None, Some(Screen::WorldMap)),
        (choice, false) => (choice, None),
    }
}

/// Esc in a battle: "Варианты выхода из битвы", the original's warning that a battle cannot
/// be left for the map, and its choices: «Выйти в меню», «Рестарт» (this battle again), «Отступить»
/// (when `retreat`, backlog 1607), «Отмена».
/// Returns the choice and whether it was cancelled.
/// `note` is the battle code's copy message while it shows: it takes the warning's place in the window.
pub fn battle_exit_dialog(asking: &mut bool, retreat: bool, note: Option<&str>) -> (Option<ExitChoice>, bool) {
    // The window's scale for this screen, both its variants (`exit_scale`).
    let _scale = super::window_layout::exit_scale();
    let title = own("ExitBattle", "Title", n_("Ways out of the battle"));
    // Razdor's «Рестарт» here plays this battle again (the user's choice; the original's
    // restarts the scenario, and says so): its own text.
    let warning = tr(n_("Attention!\n\nYou cannot go back to the map without finishing the battle!\nTo stop the game under way, leave to the main menu (the game is not saved), or start this battle again (restart)."));
    // The plain window is the fallback without the install's picture; the snapshot's
    // `RAZDOR_SCENE_BATTLE_EXIT=plain` shows it with the picture there.
    let plain = super::chrome::win("S_Battle").is_none() || std::env::var("RAZDOR_SCENE_BATTLE_EXIT").is_ok_and(|v| v == "plain");
    if plain {
        return exit_dialog(&title, warning, asking, true, false, retreat);
    }
    super::dt_font::with_legacy_metrics(|| battle_exit_window(&title, warning, asking, retreat, note))
}

/// The leave-battle window's height in its own pixels (634 wide, as the original's).
const BATTLE_EXIT_H: f32 = 516.0;

fn battle_exit_window(title: &str, warning: &str, asking: &mut bool, retreat: bool, note: Option<&str>) -> (Option<ExitChoice>, bool) {
    use super::chrome;
    const W: f32 = 634.0;
    const H: f32 = BATTLE_EXIT_H;
    let art = |name: &str| chrome::win(&format!("{name}Up")).map(|t| (t.width(), t.height()));
    let (b3, b2, b1) = (art("Btn3").unwrap_or((160.0, 36.0)), art("Btn2").unwrap_or((128.0, 36.0)), art("Btn1").unwrap_or((96.0, 36.0)));
    let (sw, sh) = (screen_width(), screen_height());
    let o = (chrome::k() * 0.9375).min((sw - 12.0) / W).min((sh - chrome::bar_height() - 4.0) / H);
    // Centred between the safe area's sides and between its top and the bar (on the desktop, the
    // old centring: no insets).
    let e = super::window_layout::exit_rect((sw, sh), chrome::bar_height(), super::display::safe_area(), (W * o, H * o));
    let (wx, wy) = (e.x.floor(), e.y.floor().max(2.0));
    let r = Rect::new(wx, wy, W * o, H * o);
    let closed = chrome::battle_exit_frame(r, title, o);
    if let Some(t) = chrome::win("S_Battle") {
        let (pw, ph) = (t.width().min(W - 10.0), t.height().min(H - 32.0 - 5.0));
        chrome::tex(&t, Rect::new(wx + 5.0 * o, wy + 32.0 * o, pw * o, ph * o), WHITE);
    }
    // The window is made by 0x48d710 with its inner frames (4d3664): the 2 px frame and
    // title line (0x48d3f8), the line over the buttons and the 1 px frame round the picture.
    chrome::window_frames(r, o);
    chrome::window_inner_frames(r, o);
    let tb = Rect::new(wx + 18.0 * o, wy + 264.0 * o, 598.0 * o, 179.0 * o);
    let grey = 0x30 as f32 / 255.0;
    chrome::subtractive(|| draw_rectangle(tb.x, tb.y, tb.w, tb.h, Color::new(grey, grey, grey, 1.0)));
    chrome::silver_frame(tb, o);
    for (name, right, bottom) in [("Corner_Frame-LU", false, false), ("Corner_Frame-RU", true, false), ("Corner_Frame-LD", false, true), ("Corner_Frame-RD", true, true)] {
        if let Some(t) = chrome::win(name) {
            let (w, h) = (t.width() * o, t.height() * o);
            chrome::tex(&t, Rect::new(if right { tb.right()-w } else { tb.x }, if bottom { tb.bottom()-h } else { tb.y }, w, h), WHITE);
        }
    }
    let face = super::dt_font::Face::Subtitle;
    let size = super::dt_font::sheet_size(face, o);
    // The warning's first sentence occupies one line in the reference window.
    let size = super::dt_font::with_face(face, || fit_size(warning.split('\n').nth(2).unwrap_or_default(), tb.w - 40.0 * o, size));
    let line = 18.0 * o;
    // Wrapped in the face it is drawn in (the original's Benguiat sheet).
    let shown = note.unwrap_or(warning);
    let lines: Vec<String> = super::dt_font::with_face(face, || {
        shown.split('\n').flat_map(|l| if l.is_empty() { vec![String::new()] } else { wrap(l, tb.w - 40.0 * o, size) }).collect()
    });
    let text_h = lines.len() as f32 * line;
    let mut y = tb.y + ((tb.h - text_h) / 2.0).max(4.0 * o) + size * 0.8;
    for l in &lines {
        super::dt_font::with_face(face, || chrome::shadow_centered(l, tb.center().x, y, size, Color::from_rgba(255, 255, 155, 255)));
        y += line;
    }
    // One row: «Выйти в меню», «Рестарт», «Отступить» (when the game allows it), on phones «Клавиши», «Отмена».
    // «Выйти из игры» is the map's game menu's only.
    let phone = super::display::dp_px().is_some();
    let by = 460.0 + (H - 460.0 - b1.1) / 2.0;
    // (art, height, label, choice) of each button, in the row's order. «Код боя» is as tall as «Рестарт»
    // (the same text size as its neighbours).
    let mut items: Vec<(&'static str, f32, String, Option<ExitChoice>)> = vec![
        ("Btn3", b3.1, own("ExitGame", "ExitToMenu", n_("To the menu")), Some(ExitChoice::MainMenu)),
        ("Btn2", b2.1, own("ExitGame", "Restart", n_("Restart")), Some(ExitChoice::Restart)),
    ];
    if retreat {
        items.push(("Btn2", b2.1, tr(n_("Retreat")).to_string(), Some(ExitChoice::Retreat)));
    }
    items.push(("Btn2", b2.1, tr(n_("Battle code")).to_string(), Some(ExitChoice::BattleCode)));
    if phone {
        items.push(("Btn2", b2.1, tr(n_("Keys")).to_string(), Some(ExitChoice::Keys)));
    }
    items.push(("Btn1", b1.1, own("Buttons", "Cancel", n_("Cancel")), None));
    // Each label's width on its button, as drawn (`defeat_button_art` at the window's scale), plus a margin.
    let needs: Vec<f32> = items.iter().map(|(_, h, label, _)| chrome::marble_label_width(h * o, label) / o + 12.0).collect();
    let row = battle_exit_row(phone, (b3.0, b2.0, b1.0), retreat, true, &needs);
    let mut choice = None;
    let mut cancel = closed;
    let was_asking = *asking;
    for ((art, bh, label, what), (x, bw)) in items.iter().zip(row.iter()) {
        let b = Rect::new(wx + x * o, wy + by * o, bw * o, bh * o);
        let over = !*asking && b.contains(crate::ui::widgets::pointer().into()) && !input_blocked();
        chrome::defeat_button_art(b, art, label, over && super::input::is_mouse_button_down(MouseButton::Left));
        if over && clicked() {
            match what {
                Some(ExitChoice::Restart) => *asking = true,
                Some(c) => choice = Some(*c),
                None => cancel = true,
            }
        }
    }
    if was_asking {
        let (t, q) = (tr(n_("Restart the battle")).to_string(), format!("^{}", tr(n_("Do you really want to start this battle again?"))));
        match marked_question(&t, &q) {
            Some(true) => {
                *asking = false;
                return (Some(ExitChoice::Restart), false);
            }
            Some(false) => *asking = false,
            None => {}
        }
        return (None, false);
    }
    if *asking {
        return (None, false);
    }
    (choice, cancel || key(KeyCode::Escape))
}

/// The leave-battle window's button row in its own pixels (the window is `W` = 634 wide), as
/// `(x, width)` in order: «Выйти в меню», «Рестарт», then «Отступить» when `retreat`, then «Код боя» when
/// `code` (the battle's own window), then on phones «Клавиши», and «Отмена» last. `art` is the widths of the
/// `Btn3`, `Btn2` and `Btn1` pictures.
///
/// The desktop row: 10 px from the left, 8 px between the buttons, «Отмена» 10 px from the right; the
/// slot of the original's «Выйти из игры» gives room to «Отступить». «Код боя» takes the `Btn1` width.
/// When the row would not fit (with «Отступить» and «Код боя»), all its buttons shrink together. A phone's
/// row takes the window less 10 px at each side, 4 px between the buttons; it shrinks the same way.
fn battle_exit_row(phone: bool, art: (f32, f32, f32), retreat: bool, code: bool, needs: &[f32]) -> Vec<(f32, f32)> {
    const W: f32 = 634.0;
    let (b3, b2, b1) = art;
    // (width, gap before it) of each button, the last one «Отмена» on the right when it is the desktop's.
    let (mut widths, gap, edge) = if phone {
        let mut w = vec![150.0f32, 110.0];
        if retreat {
            w.push(110.0);
        }
        if code {
            w.push(84.0);
        }
        w.extend([104.0, 84.0]);
        (w, 4.0, 10.0)
    } else {
        let mut w = vec![b3, b2];
        if retreat {
            w.push(b2);
        }
        if code {
            w.push(b1);
        }
        w.push(b1);
        (w, 8.0, 10.0)
    };
    // A label's width is the least its button takes, so no text shrinks to fit the row (`needs`, the
    // label's width plus its margin, in the window's pixels). When the row is too wide the gaps shrink
    // first, then the edges, then the buttons' spare width; a label is only cut when nothing else is left.
    let n = widths.len();
    let need = |i: usize| needs.get(i).copied().unwrap_or(0.0);
    for (i, w) in widths.iter_mut().enumerate() {
        *w = w.max(need(i));
    }
    let (gap_min, edge_min): (f32, f32) = if phone { (2.0, 4.0) } else { (4.0, 4.0) };
    let (mut gap, mut edge) = (gap, edge);
    let sum: f32 = widths.iter().sum();
    let total = |g: f32, e: f32| sum + g * (n as f32 - 1.0) + 2.0 * e;
    if total(gap, edge) > W {
        gap = gap_min.max((W - sum - 2.0 * edge) / (n as f32 - 1.0)).min(gap);
    }
    if total(gap, edge) > W {
        edge = edge_min.max((W - sum - gap * (n as f32 - 1.0)) / 2.0).min(edge);
    }
    let over = total(gap, edge) - W;
    if over > 0.0 {
        let spare: Vec<f32> = widths.iter().enumerate().map(|(i, &w)| (w - need(i)).max(0.0)).collect();
        let spare_sum: f32 = spare.iter().sum();
        if spare_sum >= over {
            for (w, s) in widths.iter_mut().zip(&spare) {
                *w -= s * over / spare_sum;
            }
        } else {
            let fit = (W - 2.0 * edge - gap * (n as f32 - 1.0)) / sum;
            for w in widths.iter_mut() {
                *w *= fit;
            }
        }
    }
    let mut x = edge;
    let mut row: Vec<(f32, f32)> = widths
        .iter()
        .map(|&w| {
            let r = (x, w);
            x += w + gap;
            r
        })
        .collect();
    // The desktop's «Отмена» sits at the right edge; a phone's follows the row (as before).
    if let (false, Some(last)) = (phone, row.last_mut()) {
        last.0 = W - edge - last.1;
    }
    row
}

/// The window of [`exit_window`] and [`battle_exit_dialog`]: the warning and "Выйти из
/// игры", "Выйти в меню", "Рестарт" (after a question), "Отмена".
///
/// The map's window (`art`) is the original's "Выход из игры" (0x4d5214): the standard
/// window centred over the 1024×682 view, the castle picture with the game's name
/// (`S_Exit_RUS`) and the version line (`[SpecialTexts] VerInfo`) over it, the warning in a
/// framed box under its middle (18 px in from the sides, `(H − 117) / 2 + 65` down,
/// `(H − 117) / 2 − 20` high, the text centred in it), three buttons from the left and
/// «Отмена» on the right, 10 px from the window's foot.
/// The game menu's art window in video px: 634×516 of the original's pixels, which are
/// `chrome::opx` (0.9375 of the interface scale) on the screen.
const EXIT_ART: (f32, f32) = (634.0 * 0.9375, 516.0 * 0.9375);

fn exit_dialog(title: &str, warning: &str, asking: &mut bool, battle: bool, art: bool, retreat: bool) -> (Option<ExitChoice>, bool) {
    let k = super::chrome::k();
    // The map's window is ae2520, 634×516 in the original's pixels (4d524b).
    let px = super::chrome::opx();
    let footer_h = 56.0 * px;
    let (w, h) = if art { (634.0 * px, 516.0 * px) } else { (560.0 * k, 250.0 * k) };
    // The art window on a phone held upright: between the top inset and the bar (`game_rect`).
    let r = art.then(|| super::window_layout::game_rect(EXIT_ART)).flatten().unwrap_or_else(|| {
        super::window_layout::exit_rect((screen_width(), screen_height()), super::chrome::bar_height(), super::display::safe_area(), (w, h))
    });
    let (inner, closed) = super::chrome::window(r, title, super::chrome::Skin::Marble, true);
    if art {
        if let Some(t) = super::chrome::win("S_Exit_RUS") {
            let pw = (inner.w - 4.0 * k).min(585.0 * k);
            let ph = pw * t.height() / t.width();
            let pic = Rect::new(inner.center().x - pw / 2.0, inner.y + 2.0 * k, pw, ph.min(inner.h - 4.0 * k));
            let src = Rect::new(0.0, 0.0, t.width(), t.height() * pic.h / ph);
            super::chrome::tex_src(&t, src, pic, WHITE);
        }
        let ver = super::chrome::ui_text("SpecialTexts", "VerInfo").unwrap_or_default();
        if !ver.is_empty() {
            super::dt_font::with_face(super::dt_font::Face::Subtitle, || {
                super::chrome::shadow_centered(&ver, inner.center().x, inner.y + 95.0 * k, 15.0 * k, VERSION_INK);
            });
        }
        // The warning's list (665470, 4d5214): 18 px in from the sides, (H − 117) / 2 + 65
        // down, (H − 117) / 2 − 20 high, its back RGB(0x30, 0x30, 0x30) taken off.
        let bh = ((516.0 - 117.0) / 2.0f32).floor();
        let tb = Rect::new(r.x + 18.0 * px, r.y + (bh + 65.0) * px, r.w - 36.0 * px, (bh - 20.0) * px);
        let shade = 0x30 as f32 / 255.0;
        super::chrome::subtractive(|| draw_rectangle(tb.x, tb.y, tb.w, tb.h, Color::new(shade, shade, shade, 1.0)));
        super::chrome::text_box_frame(tb);
        let size = 16.0 * k;
        let lines: Vec<String> = super::dt_font::with_face(super::dt_font::Face::Subtitle, || {
            warning.split('\n').flat_map(|l| if l.is_empty() { vec![String::new()] } else { wrap(l, tb.w - 30.0 * k, size) }).collect()
        });
        let line_h = 18.0 * k;
        let mut y = tb.y + ((tb.h - lines.len() as f32 * line_h) / 2.0).max(4.0 * k) + size * 0.8;
        super::dt_font::with_face(super::dt_font::Face::Subtitle, || {
            for line in &lines {
                super::chrome::shadow_centered(line, tb.center().x, y, size, WARNING_INK);
                y += line_h;
            }
        });
    } else {
        let size = 13.0 * k;
        let mut y = inner.y + 22.0 * k;
        for line in warning.split('\n').flat_map(|l| if l.is_empty() { vec![String::new()] } else { wrap(l, inner.w - 30.0 * k, size) }) {
            super::chrome::shadow_centered(&line, inner.center().x, y, size, super::chrome::CREAM);
            y += 16.0 * k;
        }
    }
    // «Выйти из игры» is the map's game menu's; the battle's leave window has «Выйти в меню», «Рестарт»
    // and «Отступить» where the game allows it (backlog 1607).
    let mut labels = Vec::new();
    let mut widths = Vec::new();
    if !battle {
        labels.push((own("ExitGame", "Exit", n_("Quit the game")), Some(ExitChoice::Quit)));
    }
    labels.push((own("ExitGame", "ExitToMenu", n_("To the menu")), Some(ExitChoice::MainMenu)));
    labels.push((own("ExitGame", "Restart", n_("Restart")), Some(ExitChoice::Restart)));
    // Razdor's «Клавиши» in the game menu and in the battle's leave window: on phones only (the
    // key list over the screen; phones have no F1). The desktop windows are the original's
    // four-button rows, as before.
    let phone_menu = (art || battle) && super::display::dp_px().is_some();
    // The desktop map menu's row (Razdor's «Фото» makes five, the owner's request 2026-11-10): «Выйти из
    // игры» and «В меню» keep the original's 150 so their labels stay whole; «Рестарт» and «Отмена» take
    // the rest of the row, 5 apart.
    let (restart_w, cancel_w, gap) = if phone_menu {
        (110.0, 84.0, 4.0)
    } else if art {
        (86.0, 84.0, 5.0)
    } else {
        (120.0, 90.0, 7.5)
    };
    if !battle {
        widths.push(150.0 * k);
    }
    widths.extend([150.0 * k, restart_w * k]);
    let gap = gap * k;
    if battle && retreat {
        labels.push((tr(n_("Retreat")).to_string(), Some(ExitChoice::Retreat)));
        widths.push(restart_w * k);
    }
    if phone_menu {
        labels.push((tr(n_("Keys")).to_string(), Some(ExitChoice::Keys)));
        widths.push(104.0 * k);
    }
    // The game menu's «Фото» (Razdor's, the owner's request 2026-11-10): before «Отмена».
    if art {
        labels.push((tr(n_("Photo")).to_string(), Some(ExitChoice::Photo)));
        widths.push(if phone_menu { 104.0 * k } else { 84.0 * k });
    }
    labels.push((own("Buttons", "Cancel", n_("Cancel")), None));
    widths.push(cancel_w * k);
    let n = labels.len();
    // The row fits the window: the buttons shrink together when they would not (the desktop's four
    // buttons fit as they are; with «Фото» the map's row may shrink a little).
    let fit = if phone_menu || art { ((r.w - 18.75 * k - gap * (n as f32 - 1.0)) / widths.iter().sum::<f32>()).min(1.0) } else { 1.0 };
    // The plain window's row: 10 px from the sides and between the buttons (four on the
    // desktop; a phone's five share the same row, 4 px apart).
    let plain_gap = if phone_menu { 4.0 * k } else { 10.0 * k };
    let bw = (inner.w - 20.0 * k - plain_gap * (n as f32 - 1.0)) / n as f32;
    // The buttons grow with the text size (Razdor's own, the owner's decision of 2026-10-31): their
    // bottom edge stays where it is at Normal, and they grow up (`button_grow`).
    let g = super::display::button_grow();
    let button_h0 = 36.0 * 0.9375 * k;
    let button_h = button_h0 * g;
    let by = if art { r.bottom() - (footer_h + button_h0) / 2.0 - (button_h - button_h0) } else { inner.y + inner.h - 12.0 * k - 30.0 * k * g };
    // The original's buttons: three from the left 8 apart, «Отмена» on the right.
    let mut choice = None;
    let mut cancel = closed;
    // The restart question opens on the next frame, so the click on «Рестарт» cannot also
    // answer it (its «Нет» lies over that button).
    let was_asking = *asking;
    for (i, (label, what)) in labels.iter().enumerate() {
        let b = if art {
            let x = if i == n - 1 { r.right() - 9.375 * k - widths[i] * fit }
                else { r.x + 9.375 * k + widths[..i].iter().map(|w| w * fit + gap).sum::<f32>() };
            Rect::new(x, by, widths[i] * fit, button_h)
        } else {
            Rect::new(inner.x + 10.0 * k + i as f32 * (bw + plain_gap), by, bw, 30.0 * k * g)
        };
        let (_, down, pressed) = super::widgets::button_state(b, !*asking);
        // The phone's row of six (with «Фото») wraps a label that would not fit its button, on two lines.
        if phone_menu && art {
            super::chrome::marble_button_wrapped(b, label, true, down);
        } else {
            super::chrome::marble_button(b, label, true, down);
        }
        if pressed {
            match what {
                Some(ExitChoice::Restart) => *asking = true,
                Some(c) => choice = Some(*c),
                None => cancel = true,
            }
        }
    }
    if art {
        super::chrome::window_inner_frames(r, px);
    }
    if was_asking {
        let (t, q) = if battle {
            (tr(n_("Restart the battle")).to_string(), format!("^{}", tr(n_("Do you really want to start this battle again?"))))
        } else {
            let t = own("MessageBox", "Restart_Title", n_("Restart the game"));
            // The restart box reads its text as markup (0x4bf748 → 0x48e438); Razdor's own
            // text is centred as the install's (`^`).
            let q = (razdor::i18n::lang() == razdor::i18n::Lang::Ru)
                .then(|| super::chrome::ui_text("MessageBox", "Restart_Text"))
                .flatten()
                .unwrap_or_else(|| format!("^{}", tr(n_("Do you really want to start the scenario under way again from the beginning?"))));
            (t, q)
        };
        match marked_question(&t, &q) {
            Some(true) => {
                *asking = false;
                return (Some(ExitChoice::Restart), false);
            }
            Some(false) => *asking = false,
            None => {}
        }
        return (None, false);
    }
    if *asking {
        return (None, false);
    }
    (choice, cancel || key(KeyCode::Escape))
}

/// A question with Yes / No, `None` until answered (Esc or N: no, any other key: yes, as
/// the original's box but for Razdor's N: `answer_key`).
pub(super) fn question(title: &str, text: &str) -> Option<bool> {
    question_box(title, text, false)
}

/// [`question`] for the original's boxes whose text is markup (the restart and delete-save
/// boxes, 0x48e438): each line in its font, centred or justified, no shadow.
fn marked_question(title: &str, text: &str) -> Option<bool> {
    question_box(title, text, true)
}

fn question_box(title: &str, text: &str, marked: bool) -> Option<bool> {
    let k = super::chrome::k();
    // Razdor's own: the Yes and No grow with the text size (`button_grow`), the box with them.
    let g = super::display::button_grow();
    let (w, h) = (380.0 * k, (150.0 + 28.0 * (g - 1.0)) * k);
    // Centred between the safe area's sides (no insets on the desktop: the screen's centre).
    let safe = super::display::safe_area();
    let r = Rect::new(safe.left + (screen_width() - safe.left - safe.right - w) / 2.0, (screen_height() - h) / 2.0, w, h);
    let (inner, _) = super::chrome::window(r, title, super::chrome::Skin::Marble, false);
    let size = 13.0 * k;
    let (room, step) = (inner.w - 20.0 * k, 17.0 * k);
    if marked {
        // `ui_text` gave the install's `#\` breaks as new lines: back to a break for 0x48e438.
        let rows = markup_rows(&text.replace('\n', "#\\"), room, size);
        for (i, row) in rows.iter().take(3).enumerate() {
            draw_markup_row(row, inner.x + 10.0 * k, inner.y + 24.0 * k + i as f32 * step, room, size);
        }
    } else {
        for (i, line) in wrap(text, room, size).iter().take(3).enumerate() {
            super::chrome::shadow_centered(line, inner.center().x, inner.y + 24.0 * k + i as f32 * step, size, super::chrome::CREAM);
        }
    }
    let (bw, bh) = (90.0 * k * g, 28.0 * k * g);
    let by = inner.y + inner.h - 38.0 * k + (28.0 * k - bh);
    let yes = Rect::new(inner.center().x - bw - 8.0 * k, by, bw, bh);
    let no = Rect::new(inner.center().x + 8.0 * k, by, bw, bh);
    let (yes_label, no_label) = (own("Buttons", "Yes", n_("Yes")), own("Buttons", "No", n_("No")));
    let (_, yes_down, yes_pressed) = super::widgets::button_state(yes, true);
    super::chrome::marble_button(yes, &yes_label, true, yes_down);
    let (_, no_down, no_pressed) = super::widgets::button_state(no, true);
    super::chrome::marble_button(no, &no_label, true, no_down);
    let answer = answer_key();
    if yes_pressed || answer == Some(true) {
        return Some(true);
    }
    if no_pressed || answer == Some(false) {
        return Some(false);
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A phone's bottom row is one row across the page: the buttons are 46 dp tall at 2.75 px per dp
    /// and their widths share the page's width, `gap` apart; the page's height is 360 dp.
    #[test]
    fn a_phone_book_has_one_bottom_row_of_finger_sized_buttons() {
        let u = Upright { dp: 2.75, k: 1.75, tabs: false };
        assert!((u.button_h() * u.k / 2.75 - 46.0).abs() < 1e-3);
        assert!((u.page() * u.k / 2.75 - 360.0).abs() < 1e-3);
        let row = phone_row(&[0.42, 0.29, 0.29], u.units(6.0));
        assert_eq!(row.len(), 3);
        assert!((row[0].0 - 17.0).abs() < 1e-3);
        let end = row[2].0 + row[2].1;
        assert!((end - 577.0).abs() < 1e-2, "the row ends at 577 units, got {end}");
        for pair in row.windows(2) {
            assert!(pair[0].0 + pair[0].1 < pair[1].0, "buttons overlap");
        }
    }

    /// 0x4b6338, 0x47d71c: the picked save's lines keep their fonts with (0, 30, 90) added.
    #[test]
    fn the_picked_save_s_lines_are_their_fonts_with_the_highlight_added() {
        let rgb = |c: Color| [(c.r * 255.0).round() as u8, (c.g * 255.0).round() as u8, (c.b * 255.0).round() as u8];
        assert_eq!(rgb(row_ink(NAME_INK, false)), [255, 255, 155]);
        assert_eq!(rgb(row_ink(NAME_INK, true)), [255, 255, 245], "the name almost white");
        assert_eq!(rgb(row_ink(SCENARIO_INK, true)), [230, 255, 220]);
        assert_eq!(rgb(row_ink(TIME_INK, true)), [235, 195, 165], "the time pale, not orange");
    }

    #[test]
    fn over_the_map_the_book_stands_centred_over_the_view() {
        // 1024×768 with the 86 px bar: the original's in-game load and save stand at y ~104.
        let top = book_top(768.0, 86.0, 482.0 * 1.0667, 1.0667, true);
        assert!((top - 84.0).abs() < 25.0, "{top}");
        // Over the menu: the video's y 190.
        assert_eq!(book_top(768.0, 86.0, 482.0, 1.0, false), 190.0);
    }

    #[test]
    fn a_loaded_map_games_row_width_holds_for_the_session() {
        use razdor::rules::content::HeroClass;
        use razdor::rules::formation::Formation;
        let wide = Arc::new(Content::builtin().with_formation(Formation::WIDE));
        let mut game = Game::new(Arc::new(wide.with_formation(Formation::VANILLA)), HeroClass::Knight);
        // The demo is not the install's: its width does not carry.
        assert!(Arc::ptr_eq(&session_content(Some(wide.clone()), &game).unwrap(), &wide));
        game.origin = Some(save::ScenarioRef::Map { file: "m".into(), hash: 0 });
        assert_eq!(session_content(Some(wide.clone()), &game).unwrap().formation, Formation::VANILLA);
        assert!(session_content(None, &game).is_none());
    }

    #[test]
    fn autosaves_are_on_unless_the_install_turns_them_off() {
        assert!(autosaves_on(None), "no install, or no OptValue8: Razdor autosaves");
        assert!(autosaves_on(Some("1")));
        assert!(!autosaves_on(Some("0")));
        assert!(!autosaves_on(Some("")));
    }

    /// 0x4c0dd0, 0x49c94c: the new save's row shows the computer's date, in the saved rows' text.
    #[test]
    fn the_new_save_row_shows_the_computer_s_date_like_the_saved_rows() {
        let now = 1_790_000_000;
        let row = new_save_row("", Default::default(), true, "Map", now);
        assert_eq!(row.time, time_line(now));
        assert_eq!(row.time, razdor::trf!("Time: {date}", date = saved_label(now)));
        assert_eq!(row.scenario, "Map");
        let typed = new_save_row("Mine", Default::default(), false, "Map", now);
        assert_eq!(typed.time, row.time, "the date does not change while typing");
    }

    /// 0x4c0dd0: a new save starts blank with the grey placeholder, which goes once typed.
    #[test]
    fn the_placeholder_shows_only_while_the_name_is_empty() {
        let blank = new_save_row("", Default::default(), true, "Map", 0);
        assert!(blank.placeholder && blank.caret.is_none() && blank.mark.is_none());
        assert!(!blank.name.is_empty());
        let typed = new_save_row("A", super::super::text_edit::TextEdit { caret: 1, anchor: 1 }, true, "Map", 0);
        assert!(!typed.placeholder);
        assert_eq!(typed.name, "A|", "the caret blinks on at the end");
        assert_eq!(typed.caret, Some(1));
    }

    /// 0x4c0b68: Save with an empty name (or only spaces) writes nothing.
    #[test]
    fn an_empty_name_refuses_to_save() {
        assert!(!can_save("", true));
        assert!(!can_save("   ", true));
        assert!(!can_save("Mine", false), "no save folder");
        assert!(can_save(" Mine ", true));
    }

    /// A long name keeps the caret's side in sight, the far end cut.
    #[test]
    fn a_long_typed_name_keeps_the_caret_side_in_sight() {
        // Ten pixels a character.
        let w = |t: &str| t.chars().count() as f32 * 10.0;
        let name = "Магическое подземелье Магическое подземелье|";
        let end = caret_window(name, name.chars().count() - 1, 120.0, w);
        assert_eq!(end, " подземелье|", "the caret's end in sight, twelve characters");
        let start = caret_window(name, 0, 120.0, w);
        assert_eq!(start, "Магическое п", "the start in sight, the far end left out");
    }

    #[test]
    fn real_time_labels() {
        assert_eq!(real_time(0), "1970-01-01 00:00");
        assert_eq!(real_time(1_790_000_000), "2026-09-21 14:13");
    }

    /// The local label is the UTC one moved by the offset, across midnight and back before 1970.
    #[test]
    fn local_real_time_moves_the_clock_by_the_offset() {
        assert_eq!(local_real_time(1_790_000_000, 5 * 3600), "2026-09-21 19:13");
        assert_eq!(local_real_time(1_790_000_000, 10 * 3600), "2026-09-22 00:13", "past midnight");
        assert_eq!(local_real_time(1_790_000_000, -15 * 3600), "2026-09-20 23:13", "before midnight");
        assert_eq!(local_real_time(0, -3600), "1970-01-01 00:00", "never before 1970");
        assert_eq!(local_real_time(1_790_000_000, 0), real_time(1_790_000_000));
    }

    /// This computer's offset from UTC is a real zone (within ±14 h, whole quarter hours).
    #[test]
    fn the_local_offset_of_this_computer_is_a_real_zone() {
        let off = local_offset(1_790_000_000);
        assert!((-14 * 3600..=14 * 3600).contains(&off), "offset {off}");
        assert_eq!(off % 900, 0, "zones are whole quarter hours: {off}");
    }

    #[test]
    fn the_save_name_asks_for_the_keyboard_unless_input_is_blocked() {
        use crate::ui::widgets::{keyboard_request, reset_keyboard_request};
        reset_keyboard_request();
        ask_keyboard("Сейв", Default::default(), true, true);
        assert_eq!(keyboard_request(), None, "a blocked window asks for nothing");
        // The caret of the typed name goes to the strip, as with the other fields.
        reset_keyboard_request();
        let edit = crate::ui::text_edit::TextEdit::all("Сейв");
        ask_keyboard("Сейв", edit, false, true);
        assert_eq!(keyboard_request(), Some(("Сейв".to_string(), edit.caret)));
    }

    /// A phone's save window asks for nothing until the name is tapped (`keyboard` false).
    #[test]
    fn a_phone_save_window_without_a_tap_in_the_name_asks_for_no_keyboard() {
        use crate::ui::widgets::{keyboard_request, reset_keyboard_request};
        reset_keyboard_request();
        ask_keyboard("", Default::default(), false, false);
        assert_eq!(keyboard_request(), None);
    }

    /// The save window's bottom row: «Быстрое сохранение», «Сохранить» and «Отмена» fit in the window
    /// with 8 px between the first two, in order and without overlap, all inside the window's rows.
    #[test]
    fn the_save_window_button_row_holds_three_buttons_without_overlap() {
        let [quick, save, cancel] = save_button_row(1.0).map(|(x, _, w)| (x, w));
        let (left, right) = (17.0, Book::W - 7.0);
        assert!(quick.0 >= left, "the quick save is inside the window's rows: {quick:?}");
        assert!(cancel.0 + cancel.1 <= right, "«Отмена» is inside the window's rows");
        assert!(quick.0 + quick.1 + 8.0 <= save.0 + 0.5, "«Быстрое сохранение» ends 8 px before «Сохранить»: {quick:?} {save:?}");
        assert!(save.0 + save.1 + 7.0 <= cancel.0 + 0.5, "«Отмена» keeps its place after «Сохранить»");
        assert_eq!((save.0, save.1, cancel.0, cancel.1), (369.0, 116.0, 492.0, 95.0), "the original's two buttons keep their places");
        // The quick save's label is 18 characters in the button face: at least 150 px wide at this height.
        assert!(quick.1 >= 170.0, "the label «Быстрое сохранение» fits its button");
    }

    /// «Папка» on the load window's bottom row (Razdor's own) keeps 7 units from «Очистить всё»
    /// and from «Загрузить» at every text size, and is never wider than its 95 units grown.
    #[test]
    fn the_folder_button_fits_between_clear_and_load_at_every_text_size() {
        for grow in [1.0, 1.25, 1.5] {
            let (cancel_w, load_w) = (95.0 * grow, 116.0 * grow);
            let cancel_x = 587.0 - cancel_w;
            let load_x = cancel_x - 7.0 - load_w;
            let clear = (17.0, 140.0 * grow);
            let (x, w) = folder_slot(clear, load_x, grow);
            assert!(w > 0.0 && w <= 95.0 * grow + 0.001, "the folder button's width at {grow}: {w}");
            assert!(x >= clear.0 + clear.1 + 7.0 - 0.001, "«Папка» keeps 7 units from «Очистить всё» at {grow}");
            assert!(x + w <= load_x - 7.0 + 0.001, "«Папка» keeps 7 units from «Загрузить» at {grow}");
        }
    }

    /// A phone's button of the save window is finger-sized (48 dp where the room allows) and its area
    /// never reaches over a neighbouring button: `widgets::finger_hit_at` with the others as obstacles.
    /// The desktop's is the button itself.
    #[test]
    fn the_save_window_buttons_are_finger_sized_on_a_phone() {
        let (sw, sh, top) = (1080.0, 2376.0, 66.0);
        let bar = (80.0f32 * 1.125).round();
        let (k, win) = crate::ui::window_layout::portrait_game((sw, sh), Some(2.75), top, bar, 1.125, (Book::W, Book::H)).expect("held upright");
        let book = Book::layout(win, k, 1.0, 0.0, None, false, None);
        let screen = Rect::new(0.0, 0.0, sw, sh);
        let [(quick_x, _, quick_w), (save_x, _, save_w), (cancel_x, _, cancel_w)] = save_button_row(1.0);
        let drawn: Vec<Rect> = [(quick_x, quick_w), (save_x, save_w), (cancel_x, cancel_w)].iter().map(|&(x, w)| book.rect(x, 443.0, w, 28.0)).collect();
        for (i, r) in drawn.iter().enumerate() {
            let others: Vec<Rect> = drawn.iter().enumerate().filter(|(j, _)| *j != i).map(|(_, o)| *o).collect();
            let hit = crate::ui::widgets::finger_hit_at(*r, Some(2.75), screen, sh - bar, &others);
            assert!(hit.h >= 44.0 * 2.75 - 0.5, "at least 44 dp: {hit:?}");
            assert!(hit.y >= book.p(0.0, 410.0).y, "the click area does not reach the list's rows above");
            for o in &others {
                assert!(!overlaps(hit, *o), "a neighbour's area: {hit:?} over {o:?}");
            }
        }
        assert_eq!(crate::ui::widgets::finger_hit_at(drawn[0], None, screen, sh - bar, &[]).h, 28.0 * k, "the desktop's click area is the button");
    }

    /// Whether two rectangles share a point.
    fn overlaps(a: Rect, b: Rect) -> bool {
        a.x < b.right() && b.x < a.right() && a.y < b.bottom() && b.y < a.bottom()
    }

    /// The load window's tabs and its bottom row keep the same margin on every device (`tab_margin`): a
    /// tab's full-size area and a button's finger area never overlap, the bottom row keeps its place and
    /// size, the window keeps its height, and a tab's finger area is at least 40 dp. The owner, 2026-11-15.
    #[test]
    fn the_load_tabs_keep_a_gap_from_the_bottom_row() {
        let (sw, sh, top) = (1080.0f32, 2400.0f32, 66.0f32);
        let bar = (80.0f32 * 1.125).round();
        let (k_up, _) = crate::ui::window_layout::portrait_game((sw, sh), Some(2.75), top, bar, 1.125, (Book::W, Book::H)).expect("held upright");
        // (name, the phone's metrics, screen w × h, dp, the window's px per unit, the phone's px per dp)
        let cases = [
            ("upright", Some(Upright { dp: 2.75, k: k_up, tabs: false }), (sw, sh), 2.75f32, k_up, Some(2.75f32)),
            ("sideways", None, (sh, sw), 2.625f32, 1.6f32, Some(2.625f32)),
        ];
        for (name, phone, (w, h), dp, k, phone_dp) in cases {
            let win = Rect::new(0.0, 0.0, Book::W * k, 500.0 * k);
            let book = Book::layout(win, k, 1.0, 0.0, phone, true, phone_dp);
            let plain = Book::layout(win, k, 1.0, 0.0, phone, false, phone_dp);
            assert!(plain.btn_y == book.btn_y && plain.btn_h == book.btn_h, "{name}: the bottom row moved: {} {} vs {} {}", plain.btn_y, plain.btn_h, book.btn_y, book.btn_h);
            let want = tab_margin(phone_dp, k) * k;
            let screen = Rect::new(0.0, 0.0, w, h);
            let clear = book.rect(17.0, book.btn_y, 140.0, book.btn_h);
            let row = [clear, book.rect(300.0, book.btn_y, 140.0, book.btn_h)];
            let drop = book.line - DESKTOP_LINE;
            if phone.is_none() {
                assert!((book.btn_y + book.btn_h + 11.0 - 482.0).abs() < 1e-3, "sideways: the window keeps its height");
            }
            for x in [MANUAL_TAB_POSITION.0, AUTO_TAB_POSITION.0] {
                let tab = book.rect(x, TABS_Y + drop, TAB_W, TAB_H);
                let gap = row[0].y - tab.bottom();
                assert!(gap >= want - 0.5, "{name}: the gap under the tab is {gap} px, want {want}");
                let tab_hit = crate::ui::widgets::finger_hit_at(tab, Some(dp), screen, h, &row);
                assert!(!overlaps(tab_hit, row[0]) && !overlaps(tab_hit, row[1]), "{name}: the tab's area {tab_hit:?} over the row");
                assert!(tab_hit.h >= 40.0 * dp - 0.5, "{name}: the tab's area {tab_hit:?} under 40 dp");
                let clear_hit = crate::ui::widgets::finger_hit_at(clear, Some(dp), screen, h, &[tab]);
                assert!(!overlaps(clear_hit, tab), "{name}: the row's area {clear_hit:?} over the tab {tab:?}");
            }
        }
        // The desktop: the same margin (`TAB_MARGIN_DESKTOP`), and the tab's area stops above the row.
        let desk = Book::layout(Rect::new(0.0, 0.0, Book::W, 500.0), 1.0, 1.0, 0.0, None, true, None);
        assert!((desk.btn_y - (desk.line + TABS_BELOW_LINE) - TAB_MARGIN_DESKTOP).abs() < 1e-3, "the desktop's margin");
        let hit = desk.tab_hit(MANUAL_TAB_POSITION.0, TABS_Y + (desk.line - DESKTOP_LINE));
        assert!(hit.bottom() <= desk.btn_y + 1e-3, "the desktop's tab area stops above the row: {hit:?}");
    }

    /// The list's rows per size with the load window's tabs at Large text: the margin takes the room
    /// (sideways and on the desktop one row fewer than before; upright keeps 9).
    #[test]
    fn the_load_list_rows_per_size_with_the_tabs() {
        let win = Rect::new(0.0, 0.0, Book::W, 500.0);
        let upright = Upright { dp: 2.75, k: 1.78, tabs: false };
        let rows = |phone: Option<Upright>, k: f32, dp: Option<f32>| Book::layout(win, k, 1.25, 0.0, phone, true, dp).shown();
        assert_eq!(rows(None, 1.0, Some(2.0)), 8, "sideways 1600x720 at 2.0");
        assert_eq!(rows(None, 1.5, Some(2.625)), 8, "sideways 2400x1080 at 2.625");
        assert_eq!(rows(None, 1.0, None), 8, "the desktop");
        assert_eq!(rows(Some(upright), 1.78, Some(2.75)), 9, "upright 1080x2400 at 2.75");
    }

    /// The save window over the map on a phone held upright (1080×2376 at 2.75 px per dp, the
    /// interface scale 1.125, the bar 90 px): its buttons take their clicks at the window's
    /// scale, inside it, and with the on-screen keyboard up the save button is still above it.
    #[test]
    fn the_in_game_save_window_on_a_phone_clicks_at_its_own_scale() {
        let (sw, sh, top) = (1080.0, 2376.0, 66.0);
        let bar = (80.0f32 * 1.125).round();
        let (k, win) = crate::ui::window_layout::portrait_game((sw, sh), Some(2.75), top, bar, 1.125, (Book::W, Book::H)).expect("held upright");
        let book = Book::layout(win, k, 1.0, 0.0, None, false, None);
        // «Сохранить» (369, 116) and «Отмена» (492, 95), 28 design px high, as `Book::button` draws them.
        let [(_, _, _), (save_x, _, save_w), (cancel_x, _, cancel_w)] = save_button_row(1.0);
        let save = book.rect(save_x, 443.0, save_w, 28.0);
        let cancel = book.rect(cancel_x, 443.0, cancel_w, 28.0);
        assert!((save.h - 28.0 * k).abs() < 1e-3, "the button is drawn at the window's scale");
        assert!(win.contains(save.center()) && win.contains(cancel.center()), "both buttons are in the window");
        assert!(save.contains(save.center()) && !cancel.contains(save.center()), "a click on «Сохранить» hits it alone");
        // With the keyboard up (900 px), the window moves so that its name field and the save button are above it.
        let keyboard = 900.0;
        let dy = crate::ui::window_layout::keyboard_lift(win, book.row_rect(0), sh, keyboard, top);
        let lifted = Rect::new(win.x, win.y + dy, win.w, win.h);
        assert!(lifted.y >= top - 0.5 && lifted.bottom() <= sh - keyboard + 0.5, "the window is above the keyboard: {lifted:?}");
        assert!(save.y + dy + save.h <= sh - keyboard + 0.5, "the save button is above the keyboard");
    }

    #[test]
    fn the_battle_code_button_sits_before_cancel_and_the_others_keep_their_size_when_there_is_room() {
        for phone in [false, true] {
            for retreat in [false, true] {
                let row = battle_exit_row(phone, (160.0, 128.0, 96.0), retreat, true, &[]);
                let (code, cancel) = (row[row.len() - 2], row[row.len() - 1]);
                assert!(code.0 + code.1 <= cancel.0 + 0.01, "«Код боя» before «Отмена»: {row:?}");
                for pair in row.windows(2) {
                    assert!(pair[0].0 + pair[0].1 <= pair[1].0 + 0.01, "buttons do not overlap: {row:?}");
                }
                assert!(cancel.0 + cancel.1 <= 634.0 - 4.0 + 0.01, "«Отмена» within the window: {row:?}");
                if !phone && !retreat {
                    // The desktop row has room without «Отступить»: its buttons keep their art's widths.
                    assert_eq!(row.iter().map(|r| r.1).collect::<Vec<_>>(), vec![160.0, 128.0, 96.0, 96.0]);
                }
            }
        }
    }

    #[test]
    fn the_row_keeps_every_label_its_width_and_takes_the_gaps_first() {
        for phone in [false, true] {
            for retreat in [false, true] {
                // Every label needs its own width (here 80 px, «Код боя» 90 px), the widest one «Код боя» among them.
                let count = battle_exit_row(phone, (160.0, 128.0, 96.0), retreat, true, &[]).len();
                let needs: Vec<f32> = (0..count).map(|i| if i == count - 2 { 90.0 } else { 80.0 }).collect();
                let row = battle_exit_row(phone, (160.0, 128.0, 96.0), retreat, true, &needs);
                for ((x, w), need) in row.iter().zip(&needs) {
                    assert!(w + 0.01 >= *need, "a label keeps its width: {row:?} {needs:?}");
                    assert!(*x >= 0.0);
                }
                let last = row.last().unwrap();
                assert!(last.0 + last.1 <= 634.0 - 4.0 + 0.01, "the row stays in the window: {row:?}");
                for pair in row.windows(2) {
                    assert!(pair[0].0 + pair[0].1 <= pair[1].0 + 0.01, "buttons do not overlap: {row:?}");
                }
            }
        }
    }

    #[test]
    fn the_leave_battle_window_is_one_row_without_the_map_s_quit_and_with_retreat_after_restart() {
        // Before the first action «Отступить» sits right after «Рестарт»; after it the row closes up.
        for phone in [false, true] {
            let without = battle_exit_row(phone, (160.0, 128.0, 96.0), false, false, &[]);
            let with = battle_exit_row(phone, (160.0, 128.0, 96.0), true, false, &[]);
            assert_eq!(with.len(), without.len() + 1, "one more button before the first action");
            let (restart, retreat) = (with[1], with[2]);
            assert!((retreat.0 - (restart.0 + restart.1 + 8.0)).abs() < 0.01 || phone, "«Отступить» right after «Рестарт» on the desktop: {with:?}");
            if phone {
                assert!(retreat.0 > restart.0 + restart.1 - 0.01, "a phone's row keeps its order: {with:?}");
            }
            // The row stays inside the window's 634 px, its buttons in order and apart.
            for row in [&with, &without] {
                for pair in row.windows(2) {
                    assert!(pair[0].0 + pair[0].1 <= pair[1].0 + 0.01, "buttons do not overlap: {row:?}");
                }
                let last = row.last().expect("«Отмена»");
                assert!(last.0 + last.1 <= 634.0 - 10.0 + 0.01, "«Отмена» within the window: {row:?}");
            }
        }
    }

    #[test]
    fn the_cloud_tab_rows_lock_a_newer_save_and_dim_the_one_downloading() {
        use super::super::cloud_view::{CloudLine, CloudTab};
        let tab = CloudTab {
            lines: vec![
                CloudLine::Device("Телефон".into()),
                CloudLine::Save { id: "a".into(), name: "Game".into(), place: "Map".into(), saved_at: 1_700_000_000, locked: false },
                CloudLine::Save { id: "b".into(), name: "New".into(), place: "Map".into(), saved_at: 1, locked: true },
            ],
            downloading: Some("a".into()),
            ..CloudTab::default()
        };
        let rows = cloud_rows(&tab, None);
        assert!(rows[0].locked && rows[0].time.is_empty(), "a device's header is not a row to load");
        assert!(rows[1].waiting && rows[1].time == tr("Downloading the save…"));
        assert!(rows[2].locked && rows[2].time == tr("Needs a newer version"));
        assert_eq!(downloadable_at(&tab, 1).as_deref(), Some("a"));
        assert_eq!(downloadable_at(&tab, 0), None);
        assert_eq!(downloadable_at(&tab, 2), None, "a newer Razdor's save is never downloaded");
    }
}
