//! The new year's map offer: once a season, the main menu asks whether to play the hub map «Ночь без раздора»
//! (`MAP_ID`), a short story for the last evening of the year. Yes turns the holiday look on (`map_holiday`, the
//! look's switch does the rest) and downloads the map on a thread; when the map is in and the look's switch is
//! done, the new-game list opens the map. The window's state lives here; the App's tick (`holiday_map_tick`)
//! acts on its buttons, so the season logic stays in `holiday` and the downloads in `hub`.

use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::sync::mpsc::{channel, Receiver};

use macroquad::prelude::*;
use razdor::hub::{Hub, Source};
use razdor::i18n::{lang, tr};
use razdor::local;

use super::audio::{cue, Cue};
use super::chrome::{self, Skin};
use super::widgets::{button_sounding, key, wrap};
use super::{clock, finished, game_import, holiday, holiday_windows, launch, App, Screen};

/// The hub map the offer plays (a package of the catalog).
pub const MAP_ID: &str = "noch-bez-razdora";

/// What the window shows: the question, the download (or the switch that follows it), the failure.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stage {
    Ask,
    Busy,
    Failed,
}

/// A button pressed in the window, acted on by the App's tick.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Act {
    Yes,
    No,
    Cancel,
    Ok,
}

struct Window {
    /// The season year the offer answers.
    year: i64,
    stage: Stage,
    /// The download while it runs; `None` in `Busy` is the wait for the look's switch.
    job: Option<Receiver<Result<(), String>>>,
    act: Option<Act>,
}

local! {
    static WINDOW: RefCell<Option<Window>> = const { RefCell::new(None) };
    /// The season whose map the install already has (read once per launch, not each frame).
    static INSTALLED_SEEN: Cell<Option<i64>> = const { Cell::new(None) };
}

/// What the offer waits for, as the App reads it: the install loaded, no game download or import, no mod
/// switch, holiday worker or holiday start pending, no welcome window up, and the launch's catalog has the map.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Ready {
    pub loaded: bool,
    pub busy: bool,
    pub welcome_up: bool,
    pub in_catalog: bool,
}

/// Whether the offer is due: there is a season (`season`, its year) the setting `holiday_map_asked` does not
/// name yet, the state `ready` is right, and the map is not installed (`installed`, read only when the rest holds).
pub fn offer_due(season: Option<i64>, asked: Option<i64>, ready: Ready, installed: impl FnOnce() -> bool) -> bool {
    let Some(year) = season else { return false };
    asked != Some(year) && ready.loaded && !ready.busy && !ready.welcome_up && ready.in_catalog && !installed()
}

/// Whether the look's switch is still owed, so the offer and the map's start wait for it: the switch is pending and its worker has not
/// run this turn-on (`tried`; a failed try does not hold the offer back), or the setting (`wanted`) is not yet seen
/// by the switch (`seen`), so the next `holiday_switch_tick` will mark it pending.
pub fn switch_owed(pending: bool, tried: bool, seen: bool, wanted: bool) -> bool {
    (pending && !tried) || seen != wanted
}

/// Whether the window is up (the main menu's buttons wait for it).
pub fn up() -> bool {
    WINDOW.with_borrow(|w| w.is_some())
}

/// Opens the offer for the season `year`.
fn open(year: i64) {
    WINDOW.with_borrow_mut(|w| *w = Some(Window { year, stage: Stage::Ask, job: None, act: None }));
}

/// Closes the window. A download still running ends with nothing shown; the look stays as it is.
fn close() {
    WINDOW.with_borrow_mut(|w| *w = None);
}

/// The season the window answers.
fn year() -> Option<i64> {
    WINDOW.with_borrow(|w| w.as_ref().map(|w| w.year))
}

fn set_stage(stage: Stage, job: Option<Receiver<Result<(), String>>>) {
    WINDOW.with_borrow_mut(|w| {
        if let Some(w) = w.as_mut() {
            w.stage = stage;
            w.job = job;
        }
    });
}

/// The download is running (`job`): the window says so, with Cancel only.
fn set_busy(job: Receiver<Result<(), String>>) {
    set_stage(Stage::Busy, Some(job));
}

/// The map is downloaded and the look's switch is awaited: the window still says downloading.
fn set_switching() {
    set_stage(Stage::Busy, None);
}

fn set_failed() {
    set_stage(Stage::Failed, None);
}

/// Whether the map is downloaded and the window waits for the look's switch.
fn switching() -> bool {
    WINDOW.with_borrow(|w| w.as_ref().is_some_and(|w| w.stage == Stage::Busy && w.job.is_none()))
}

/// The download's result once it has landed (`Ok(Err(()))` when its thread ended without one).
fn take_download() -> Option<Result<Result<(), String>, ()>> {
    WINDOW.with_borrow_mut(|w| {
        let w = w.as_mut()?;
        let result = finished(w.job.as_ref()?)?;
        w.job = None;
        Some(result)
    })
}

/// The button pressed in the window this frame, once.
fn take_act() -> Option<Act> {
    WINDOW.with_borrow_mut(|w| w.as_mut().and_then(|w| w.act.take()))
}

/// Starts the download of the map on a thread: the launch's fresh catalog, else the cached one. `None` when
/// the thread cannot start.
fn start_download(local: PathBuf) -> Option<Receiver<Result<(), String>>> {
    let (tx, rx) = channel();
    let spawned = std::thread::Builder::new().name("holiday-map".into()).spawn(move || {
        let hub = Hub { source: Source::from_env(), local };
        let result = match launch::fresh() {
            Some((catalog, _)) => hub.install(catalog, MAP_ID, lang()),
            None => match hub.cached_catalog() {
                Some(catalog) => hub.install(&catalog, MAP_ID, lang()),
                None => Err(tr("The mod catalog is not loaded.").into()),
            },
        };
        let _ = tx.send(result.map(|_| ()));
    });
    spawned.ok().map(|_| rx)
}

/// Draws the window when it is up and records the button pressed (`take_act`). Returns nothing: the menu under
/// it takes no press while it is up.
pub fn frame() {
    // On a phone the windows keep the legacy text metrics the main menu's question had (`dt_font`).
    let phone = super::display::dp_px().is_some();
    super::dt_font::legacy_metrics_if(phone, || {
        if let Some(stage) = WINDOW.with_borrow(|w| w.as_ref().map(|w| w.stage)) {
            window(stage);
        }
    });
}

fn window(stage: Stage) {
    let (w, sw, sh, unit) = holiday_windows::sizes();
    let body = match stage {
        Stage::Ask => tr("A short story about the last evening of the year: snow, a tavern and one dinner for everyone. The map is in Russian. Play \"Night Without Discord\"?"),
        Stage::Busy => tr("Downloading the map…"),
        Stage::Failed => tr("The map could not be downloaded. It is in Maps and mods."),
    };
    // `chrome::window` gives back the area under the title strip (26 px of the desktop's scale, on a phone too).
    let (strip, top, pad, size) = (26.0 * chrome::k(), 16.0 * unit, 22.0 * unit, 16.0 * unit);
    let inner = w - 2.0 * pad;
    let lines = wrap(body, inner, size);
    let btn_h = 44.0 * unit;
    let gap = 12.0 * unit;
    let h = strip + top + lines.len() as f32 * size * 1.35 + 24.0 * unit + btn_h + pad;
    let r = Rect::new((sw - w) / 2.0, ((sh - h) / 2.0).max(0.0), w, h);
    let (r, closed) = chrome::window(r, tr("New Year's map"), Skin::Marble, true);
    let mut y = r.y + top;
    for line in &lines {
        y += size * 1.35;
        chrome::shadow_text(line, r.x + pad, y, size, chrome::CREAM);
    }
    let by = r.bottom() - pad - btn_h;
    let act = match stage {
        Stage::Ask => {
            let bw = (inner - gap) / 2.0;
            // Both buttons are drawn every frame: neither press may hide the other.
            let yes = button_sounding(r.x + pad, by, bw, btn_h, tr("Yes"), true, Cue::MenuPress);
            let no = button_sounding(r.x + pad + bw + gap, by, bw, btn_h, tr("No"), true, Cue::MenuPress);
            if yes || key(KeyCode::Enter) {
                Some(Act::Yes)
            } else if no || key(KeyCode::Escape) || closed {
                Some(Act::No)
            } else {
                None
            }
        }
        Stage::Busy => {
            let cancel = button_sounding(r.x + pad, by, inner, btn_h, tr("Cancel"), true, Cue::MenuPress);
            (cancel || key(KeyCode::Escape) || closed).then_some(Act::Cancel)
        }
        Stage::Failed => {
            let ok = button_sounding(r.x + pad, by, inner, btn_h, tr("OK"), true, Cue::MenuPress);
            (ok || key(KeyCode::Enter) || key(KeyCode::Escape) || closed).then_some(Act::Ok)
        }
    };
    if let Some(act) = act {
        cue(Cue::MenuPress);
        WINDOW.with_borrow_mut(|w| {
            if let Some(w) = w.as_mut() {
                w.act = Some(act);
            }
        });
    }
}

/// The snapshot scene of the window (`snapshot.rs`): `ask`, `busy` (the download runs for ever) or `failed`.
pub fn show_scene(stage: &str) {
    let today = holiday::today();
    let year = holiday::season_now(today).unwrap_or(today.0);
    let (stage, job) = match stage {
        "busy" => {
            // A download that never ends: its sender is kept, so the window shows it running.
            let (tx, rx) = channel();
            std::mem::forget(tx);
            (Stage::Busy, Some(rx))
        }
        "failed" => (Stage::Failed, None),
        _ => (Stage::Ask, None),
    };
    WINDOW.with_borrow_mut(|w| *w = Some(Window { year, stage, job, act: None }));
}

impl App {
    /// Each frame from the main menu (after `holiday_switch_tick`): acts on the window's button, takes the
    /// download's result, and opens the offer when it is due. Not in snapshots (`clock::is_snapshot`).
    pub(super) fn holiday_map_tick(&mut self) {
        if let Some(act) = take_act() {
            self.holiday_map_act(act);
        }
        self.holiday_map_poll();
        if !up() && !clock::is_snapshot() {
            self.holiday_map_open_if_due();
        }
    }

    /// The look's switch, the mod switch and the holiday worker are all done (the install is safe to read).
    fn holiday_idle(&self) -> bool {
        self.holiday_job.is_none() && self.holiday_awaiting.is_none() && self.mod_switch.is_none() && self.mod_queued.is_none()
    }

    /// The look's switch still has its work to start ([`switch_owed`]): the offer does not open and, after Yes,
    /// the map does not start, so the game is not switched to the Christmas mod under a map already open.
    fn holiday_switch_owed(&self) -> bool {
        let s = &self.audio.settings;
        switch_owed(s.holiday_pending, self.holiday_tried, self.holiday_seen, holiday::wanted(s.map_holiday))
    }

    fn holiday_map_act(&mut self, act: Act) {
        let Some(year) = year() else { return };
        match act {
            Act::No => {
                self.audio.settings.holiday_map_asked = Some(year);
                self.audio.settings.save();
                close();
            }
            Act::Yes => {
                // The look is turned on the way the settings switch does it: `holiday_switch_tick` sees the edge.
                self.audio.settings.holiday_map_asked = Some(year);
                self.audio.settings.map_holiday = true;
                self.audio.settings.save();
                let job = razdor::hub::local_dir().and_then(start_download);
                match job {
                    Some(job) => set_busy(job),
                    None => {
                        razdor::diag!("holiday map: the download of {MAP_ID} cannot start");
                        set_failed();
                    }
                }
            }
            Act::Cancel | Act::Ok => close(),
        }
    }

    fn holiday_map_poll(&mut self) {
        match take_download() {
            Some(Ok(Ok(()))) => set_switching(),
            Some(Ok(Err(why))) => {
                razdor::diag!("holiday map: {MAP_ID} could not be downloaded: {why}");
                set_failed();
            }
            Some(Err(())) => {
                razdor::diag!("holiday map: the download of {MAP_ID} ended without a result");
                set_failed();
            }
            None => {}
        }
        if switching() && self.holiday_idle() && !self.holiday_switch_owed() && !game_import::busy() {
            // The new-game list is read again, then the map's entry is found by its package id (not by title or
            // by an index kept from before the refresh).
            self.reload_hub_maps();
            let index = self.scenarios.iter().position(|e| e.package.as_ref().is_some_and(|p| p.id == MAP_ID));
            match index {
                Some(i) => {
                    self.screen = Screen::ClassSelect { scenario: Some(i) };
                    close();
                }
                None => {
                    razdor::diag!("holiday map: {MAP_ID} is installed but not in the list of maps");
                    set_failed();
                }
            }
        }
    }

    fn holiday_map_open_if_due(&mut self) {
        let Some(season) = holiday::season_now(holiday::today()) else { return };
        let Some(local) = razdor::hub::local_dir() else { return };
        if INSTALLED_SEEN.get() == Some(season) {
            return;
        }
        let s = &self.audio.settings;
        let ready = Ready {
            loaded: self.assets.dt.is_some(),
            busy: super::telemetry_view::up() || !self.holiday_idle() || game_import::busy() || self.holiday_switch_owed(),
            welcome_up: holiday_windows::up(),
            in_catalog: launch::fresh().is_some_and(|(c, _)| c.entries.iter().any(|e| e.id == MAP_ID)),
        };
        let asked = s.holiday_map_asked;
        let due = offer_due(Some(season), asked, ready, || {
            let installed = Hub { source: Source::from_env(), local }.installed().has(MAP_ID);
            if installed {
                INSTALLED_SEEN.set(Some(season));
            }
            installed
        });
        if due {
            razdor::diag!("holiday map: the offer of {MAP_ID} is due for season {season}");
            open(season);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ready() -> Ready {
        Ready { loaded: true, busy: false, welcome_up: false, in_catalog: true }
    }

    #[test]
    fn a_new_season_with_the_map_missing_is_offered() {
        assert!(offer_due(Some(2026), None, ready(), || false));
        assert!(offer_due(Some(2026), Some(2025), ready(), || false), "last season's answer does not count");
    }

    #[test]
    fn an_answered_season_or_no_season_is_not_offered() {
        assert!(!offer_due(Some(2026), Some(2026), ready(), || false), "answered this season");
        assert!(!offer_due(None, None, ready(), || false), "no season");
    }

    #[test]
    fn the_install_must_be_loaded_and_idle() {
        assert!(!offer_due(Some(2026), None, Ready { loaded: false, ..ready() }, || false));
        assert!(!offer_due(Some(2026), None, Ready { busy: true, ..ready() }, || false));
        assert!(!offer_due(Some(2026), None, Ready { welcome_up: true, ..ready() }, || false));
    }

    #[test]
    fn the_map_must_be_in_the_catalog_and_not_installed() {
        assert!(!offer_due(Some(2026), None, Ready { in_catalog: false, ..ready() }, || false));
        assert!(!offer_due(Some(2026), None, ready(), || true), "already installed");
    }

    #[test]
    fn the_look_switch_owed_holds_the_offer_back() {
        assert!(switch_owed(true, false, true, true), "pending and not tried yet");
        assert!(!switch_owed(true, true, true, true), "tried and failed: the offer opens anyway");
        assert!(!switch_owed(false, false, true, true), "nothing pending and the setting seen");
        assert!(switch_owed(false, false, false, true), "the setting turned on, the edge not seen yet");
        assert!(switch_owed(false, false, true, false), "the setting turned off, the edge not seen yet");
        assert!(!switch_owed(false, false, false, false), "off and seen off");
    }

    #[test]
    fn the_install_is_not_read_when_another_check_holds_back() {
        let mut read = false;
        let due = offer_due(Some(2026), Some(2026), ready(), || {
            read = true;
            false
        });
        assert!(!due);
        assert!(!read, "an answered season reads no install");
    }
}
