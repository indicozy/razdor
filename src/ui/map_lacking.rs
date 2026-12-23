//! A map that needs a hub mod (1744): the import's notice and a start's refusal name the mod the
//! map was made with, and the window offers its button (switch to the installed mod, or download
//! it, then switch). Once that mod is played, the map is picked in the list (`new_game::pick_map`);
//! the game is not started by itself.
//!
//! The decision is `hub::map_mod` (pure); this module runs it on a worker and draws the window
//! with the import's frame (`map_import`). The refused maps' words are composed here, so they
//! follow the answer.

use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::sync::mpsc::{channel, Receiver};

use macroquad::prelude::*;
use razdor::dt::map_import::Map;
use razdor::hub::map_mod::{map_need, map_offer};
use razdor::hub::save_mod::{self, Need, Offer};
use razdor::hub::{self, Hub, Source};
use razdor::i18n::{lang, tr, Lang};
use razdor::local;
use razdor::rules::content::Content;
use razdor::rules::map_refs::{self, Unknown};
use razdor::trf;

use super::audio::{cue, Cue};
use super::lacking::{lang_code, start_download};
use super::map_import::{buttons, frame};
use super::widgets::*;
use super::{finished, new_game, App, ScenarioEntry};

/// Where a refused map's bytes are: in memory (an import's file) or on disk (an installed map).
#[derive(Clone)]
pub enum Bytes {
    Mem(Vec<u8>),
    File(PathBuf),
}

/// One refused map: the stem a pick names, the file name the hub knows it by, the name the window
/// shows (its title, else the stem), the bytes its SHA-256 is taken from, and the units and items it lacks.
#[derive(Clone)]
pub struct Refused {
    stem: String,
    file_name: String,
    title: String,
    bytes: Bytes,
    unknown: Unknown,
}

impl Refused {
    /// Whether the map's file is one of `names` written (the names compare ignoring case).
    pub fn is_written(&self, names: &[String]) -> bool {
        names.iter().any(|w| w.eq_ignore_ascii_case(&self.file_name))
    }
}

/// The map's title when it has one, else its file stem.
fn title_or(title: &str, stem: &str) -> String {
    if title.trim().is_empty() {
        stem.to_string()
    } else {
        title.to_string()
    }
}

/// What a button of the window does. `Close` is the OK; the others are the App's to do.
#[derive(Clone, Debug, PartialEq)]
enum Act {
    Close,
    Switch(String),
    Download(String),
}

/// The check's answer, made on the worker: the mod the refused maps agree on (if they do), the
/// offer for it, and its title.
type Checked = (Option<Need>, Offer, String);

/// The window of a refused map (one at a time).
struct Window {
    id: u64,
    title: String,
    /// The lines before the maps' words (an import's «Maps added»).
    lines: Vec<String>,
    /// A start's refusal (true) words each map as the start does; an import's words it per file.
    start: bool,
    maps: Vec<Refused>,
    /// The check starts at the next frame.
    wanted: bool,
    checking: Option<Receiver<Checked>>,
    /// The check has been answered: `played`, `offer` and `mod_title` are set.
    checked: bool,
    /// The needed mod is the one played: its files are the ones damaged or missing.
    played: bool,
    offer: Offer,
    mod_title: String,
    /// The download's window id and its answer.
    download: Option<(u64, Receiver<Result<(), String>>)>,
    /// The mod switch was asked for: the map is picked when it lands.
    switching: bool,
    note: Option<String>,
}

local! {
    static WINDOW: RefCell<Option<Window>> = const { RefCell::new(None) };
    static NEXT: Cell<u64> = const { Cell::new(1) };
}

/// The stem of a map file name: `Name.DTm` is `Name`; a name without the extension is kept.
fn stem_of(name: &str) -> String {
    if name.to_ascii_lowercase().ends_with(".dtm") {
        name[..name.len() - 4].to_string()
    } else {
        name.to_string()
    }
}

/// The one mod the refused maps need, when they all name the same one (the first's need); else
/// None, and the window offers nothing.
pub fn agreed(needs: &[Need]) -> Option<Need> {
    let first = needs.first()?;
    let id = need_id(first)?;
    needs.iter().all(|n| need_id(n) == Some(id)).then(|| first.clone())
}

fn need_id(need: &Need) -> Option<&str> {
    match need {
        Need::Recorded(m) => Some(&m.id),
        Need::Inferred(id) => Some(id),
        Need::Unknown => None,
    }
}

/// Whether the mod a map needs is the one played (`active`).
pub fn is_played(need: &Need, active: Option<&str>) -> bool {
    need_id(need).is_some_and(|id| Some(id) == active)
}

/// Whether a download that landed for window `landed` still switches the mod: only while that
/// window is the open one. A window closed by OK drops its download's answer.
pub fn lands_for(open: Option<u64>, landed: u64) -> bool {
    open == Some(landed)
}

/// Whether a window of this module is open (it takes the input, as a dialog does).
pub fn open() -> bool {
    WINDOW.with_borrow(|w| w.is_some())
}

/// The refused maps of an import: the ones whose units or items the content lacks.
pub fn refused_maps(maps: &[Map], content: &Content) -> Vec<Refused> {
    maps.iter()
        .filter_map(|m| {
            let unknown = map_refs::unknown(&m.scenario, content);
            let stem = stem_of(&m.file_name);
            (!unknown.is_empty()).then(|| Refused {
                title: title_or(&m.scenario.title, &stem),
                stem,
                file_name: m.file_name.clone(),
                bytes: Bytes::Mem(m.bytes.clone()),
                unknown,
            })
        })
        .collect()
}

/// Shows the window of an import: `lines` (what was added) and the refused `maps` under them.
pub fn show_import(lines: Vec<String>, maps: Vec<Refused>) {
    let title = tr("Add a map…").to_string();
    show(title, lines, false, maps);
}

/// Shows the window of a start refused for `entry`'s units and items (`unknown`).
pub fn show_start(entry: &ScenarioEntry, unknown: &Unknown) {
    let title = title_or(&entry.scenario.title, &entry.file);
    let refused = Refused {
        stem: entry.file.clone(),
        file_name: entry.path.file_name().and_then(|n| n.to_str()).map_or_else(|| format!("{}.DTm", entry.file), str::to_string),
        title: title.clone(),
        bytes: Bytes::File(entry.path.clone()),
        unknown: unknown.clone(),
    };
    show(title, Vec::new(), true, vec![refused]);
}

fn show(title: String, lines: Vec<String>, start: bool, maps: Vec<Refused>) {
    let id = NEXT.with(|n| {
        let v = n.get();
        n.set(v + 1);
        v
    });
    let window = Window {
        id,
        title,
        lines,
        start,
        maps,
        wanted: true,
        checking: None,
        checked: false,
        played: false,
        offer: Offer::Unknown,
        mod_title: String::new(),
        download: None,
        switching: false,
        note: None,
    };
    WINDOW.with_borrow_mut(|w| *w = Some(window));
}

/// The check, on a worker: the refused maps' need (agreed or none), the offer for it and the mod's
/// title. The catalog is the cached one, listed today (as `lacking_refresh` reads it); with no
/// cache there is no catalog answer.
fn check(maps: &[Refused], local: Option<PathBuf>, base: Option<PathBuf>) -> Checked {
    let installed = local.as_deref().map(hub::read_installed).unwrap_or_default();
    let catalog = local
        .as_ref()
        .and_then(|l| Hub { source: Source::from_env(), local: l.clone() }.cached_catalog())
        .map(|c| c.listed_on(super::holiday::today()))
        .unwrap_or_default();
    let needs: Vec<Need> = maps
        .iter()
        .map(|m| {
            let sha256 = match &m.bytes {
                Bytes::Mem(b) => razdor::update::sha256_hex(b),
                Bytes::File(p) => razdor::update::sha256_file(p).unwrap_or_default(),
            };
            let hits = || match (local.as_deref(), base.as_deref()) {
                (Some(l), Some(b)) => save_mod::installed_matching(l, b, &m.unknown),
                _ => Vec::new(),
            };
            map_need(&catalog, &installed, &sha256, &m.file_name, hits)
        })
        .collect();
    let need = agreed(&needs);
    let offer = match &need {
        Some(n) => map_offer(&catalog, &installed, n, lang_code()),
        None => Offer::Unknown,
    };
    let title = match offer_id(&offer) {
        Some(id) => installed
            .entries
            .get(id)
            .map(|e| e.title.get(lang()).to_string())
            .or_else(|| catalog.entries.iter().find(|e| e.id == id).map(|e| e.title.get(lang()).to_string()))
            .unwrap_or_else(|| id.to_string()),
        None => String::new(),
    };
    (need, offer, title)
}

/// Takes the check's answer into the window: whether the agreed mod is the one played (then no
/// offer), else the offer and its title.
fn resolve(w: &mut Window, (need, offer, title): Checked, active: Option<&str>) {
    w.played = need.as_ref().is_some_and(|n| is_played(n, active));
    w.offer = if w.played { Offer::Unknown } else { offer };
    w.mod_title = title;
    w.checked = true;
}

/// The offer once its mod has downloaded: the mod is installed now, so a switch that then fails
/// offers the switch again, not a second download.
fn installed_after_download(offer: &Offer) -> Offer {
    match offer {
        Offer::Download { id, .. } => Offer::Installed { id: id.clone() },
        other => other.clone(),
    }
}

/// A snapshot scene's window (no hub is read, no worker starts): `start` for a start's window,
/// else an import's; `offer` is the one it shows, `checked` whether the check has answered, `busy`
/// whether a download runs.
fn scene(start: bool, offer: Offer, checked: bool, busy: bool) -> Window {
    let title = if start { "Дальняя провинция".to_string() } else { tr("Add a map…").to_string() };
    let map = Refused {
        stem: "Дальняя провинция".into(),
        file_name: "Дальняя провинция.DTm".into(),
        title: "Дальняя провинция".into(),
        bytes: Bytes::Mem(Vec::new()),
        unknown: Unknown { units: vec![104, 105, 106], items: vec![35] },
    };
    // A download that never ends: its sender is kept, so the window shows it running.
    let download = busy.then(|| {
        let (tx, rx) = channel::<Result<(), String>>();
        std::mem::forget(tx);
        (1, rx)
    });
    Window {
        id: 1,
        title,
        lines: Vec::new(),
        start,
        maps: vec![map],
        wanted: false,
        checking: None,
        checked,
        played: false,
        offer,
        mod_title: "Evolution".into(),
        download,
        switching: false,
        note: None,
    }
}

/// Shows the snapshot scene of `scene` (see there).
pub fn show_scene(start: bool, offer: Offer, checked: bool, busy: bool) {
    let window = scene(start, offer, checked, busy);
    WINDOW.with_borrow_mut(|w| *w = Some(window));
}

fn offer_id(offer: &Offer) -> Option<&str> {
    match offer {
        Offer::Installed { id } | Offer::Download { id, .. } | Offer::NotInCatalog { id } => Some(id),
        Offer::Unknown => None,
    }
}

/// The download size in MB, with the Russian decimal comma.
fn mb_text(size: u64) -> String {
    let mb = format!("{:.1}", size as f64 / 1_000_000.0);
    if matches!(lang(), Lang::Ru) {
        mb.replace('.', ",")
    } else {
        mb
    }
}

impl Window {
    /// The window's words, its buttons (each with what it does; OK last).
    fn view(&self) -> (String, Vec<String>, Vec<(String, Act)>) {
        let mut lines = self.lines.clone();
        if self.played {
            lines.push(tr("This map needs units or items the install does not have: a mod's files may be damaged or missing.").to_string());
        } else if self.checked {
            // The mod known: one sentence, no ids. The mod unknown: each map's own words.
            match self.mod_line() {
                Some(line) => lines.push(line),
                None => {
                    for m in &self.maps {
                        lines.push(if self.start { start_line(m) } else { import_line(m) });
                    }
                }
            }
        }
        if !self.checked {
            lines.push(tr("Checking the installed mods…").to_string());
        } else if self.download.is_some() {
            lines.push(tr("Downloading the mod…").to_string());
        } else if self.switching {
            lines.push(tr("Preparing the mod…").to_string());
        } else if let Some(note) = &self.note {
            lines.push(note.clone());
        }
        let mut list = Vec::new();
        let idle = self.checked && self.download.is_none() && !self.switching;
        if idle && !self.played {
            match &self.offer {
                Offer::Installed { id } => list.push((tr("Enable the mod").to_string(), Act::Switch(id.clone()))),
                Offer::Download { id, size } => list.push((trf!("Download ({mb} MB)", mb = mb_text(*size)), Act::Download(id.clone()))),
                Offer::NotInCatalog { .. } | Offer::Unknown => {}
            }
        }
        list.push((tr("OK").to_string(), Act::Close));
        (self.title.clone(), lines, list)
    }
}

impl Window {
    /// The one sentence about a known mod (no ids): the map's title for one map, «these maps» for
    /// several. None while the mod is not known.
    fn mod_line(&self) -> Option<String> {
        let many = self.maps.len() > 1;
        let title = self.maps.first().map(|m| m.title.clone()).unwrap_or_default();
        let mod_name = self.mod_title.clone();
        Some(match (&self.offer, many) {
            (Offer::Unknown, _) => return None,
            (Offer::Installed { .. }, false) => trf!("The map «{title}» was made with the mod «{mod}».", title = title.clone(), mod = mod_name),
            (Offer::Installed { .. }, true) => trf!("These maps were made with the mod «{mod}».", mod = mod_name),
            (Offer::Download { .. }, false) => trf!("The map «{title}» was made with the mod «{mod}», which you do not have.", title = title.clone(), mod = mod_name),
            (Offer::Download { .. }, true) => trf!("These maps were made with the mod «{mod}», which you do not have.", mod = mod_name),
            (Offer::NotInCatalog { .. }, false) => trf!("The map «{title}» was made with the mod «{mod}», which is not in the catalog.", title = title.clone(), mod = mod_name),
            (Offer::NotInCatalog { .. }, true) => trf!("These maps were made with the mod «{mod}», which is not in the catalog.", mod = mod_name),
        })
    }
}

/// A start's words for a map: the units and items it lacks, and that it cannot be started.
fn start_line(m: &Refused) -> String {
    trf!("The map «{title}» uses units or items that are not in your game ({ids}). It needs a mod, so it cannot be started.", title = m.title.clone(), ids = m.unknown.text())
}

/// An import's words for a refused file, when its mod is not known: it needs a mod and cannot be
/// started.
fn import_line(m: &Refused) -> String {
    trf!("«{file}» uses units or items that are not in your game ({ids}): it needs a mod. It cannot be started.", file = m.title.clone(), ids = m.unknown.text())
}

/// The window, drawn over the screen: its button's act, or None while it waits for an answer.
fn modal_act() -> Option<Act> {
    let (title, lines, list) = WINDOW.with_borrow(|w| w.as_ref().map(Window::view))?;
    let (inner, closed) = frame(&title, &lines, true);
    let labels: Vec<&str> = list.iter().map(|(label, _)| label.as_str()).collect();
    let act = match buttons(inner, &labels) {
        Some(i) => list[i].1.clone(),
        None if closed || key(KeyCode::Enter) || key(KeyCode::Escape) => {
            cue(Cue::Button);
            Act::Close
        }
        None => return None,
    };
    if act == Act::Close {
        WINDOW.with_borrow_mut(|w| *w = None);
    }
    Some(act)
}

impl App {
    /// Each frame, before the window: the check starts and takes its answer, and a download takes
    /// its answer (a download that lands after its window closed does not switch the mod).
    pub(super) fn poll_map_lacking(&mut self) {
        let wanted = WINDOW.with_borrow_mut(|w| match w.as_mut() {
            Some(w) if w.wanted => {
                w.wanted = false;
                Some(w.maps.clone())
            }
            _ => None,
        });
        if let Some(maps) = wanted {
            let (local, base) = (razdor::hub::local_dir(), razdor::dt::install::base_dir());
            let (tx, rx) = channel();
            // A thread that cannot start drops its sender: the answer is then "no mod known".
            let _ = std::thread::Builder::new().name("map-lacking-check".into()).spawn(move || {
                let _ = tx.send(check(&maps, local, base));
            });
            WINDOW.with_borrow_mut(|w| {
                if let Some(w) = w.as_mut() {
                    w.checking = Some(rx);
                }
            });
        }
        let answer = WINDOW.with_borrow(|w| w.as_ref().and_then(|w| w.checking.as_ref()).and_then(finished));
        if let Some(result) = answer {
            let answer = result.unwrap_or((None, Offer::Unknown, String::new()));
            let active = self.active_mod.clone();
            WINDOW.with_borrow_mut(|w| {
                if let Some(w) = w.as_mut() {
                    w.checking = None;
                    resolve(w, answer, active.as_deref());
                }
            });
        }
        let done = WINDOW.with_borrow(|w| w.as_ref().and_then(|w| w.download.as_ref()).and_then(|(wid, rx)| Some((*wid, finished(rx)?))));
        if let Some((wid, result)) = done {
            let id = WINDOW.with_borrow_mut(|w| {
                let w = w.as_mut()?;
                if !lands_for(Some(w.id), wid) {
                    return None;
                }
                w.download = None;
                offer_id(&w.offer).map(str::to_string)
            });
            match (result.unwrap_or_else(|()| Err(tr("The download stopped unexpectedly.").into())), id) {
                (Ok(()), Some(id)) => {
                    WINDOW.with_borrow_mut(|w| {
                        if let Some(w) = w.as_mut() {
                            w.offer = installed_after_download(&w.offer);
                        }
                    });
                    self.map_switch(id)
                }
                (Err(e), _) => WINDOW.with_borrow_mut(|w| {
                    if let Some(w) = w.as_mut() {
                        w.note = Some(trf!("The mod could not be downloaded: {e}.", e = e));
                    }
                }),
                (Ok(()), None) => {}
            }
        }
    }

    /// The window's frame: its words and buttons, and the act of the button pressed.
    pub(super) fn map_lacking_frame(&mut self) {
        match modal_act() {
            None | Some(Act::Close) => {}
            Some(Act::Switch(id)) => self.map_switch(id),
            Some(Act::Download(id)) => {
                let local = razdor::hub::local_dir();
                WINDOW.with_borrow_mut(|w| {
                    if let (Some(w), Some(local)) = (w.as_mut(), local) {
                        w.note = None;
                        w.download = Some((w.id, start_download(local, id)));
                    }
                });
            }
        }
    }

    /// The mod button: the switch is asked for; when it does not start, the window says why.
    fn map_switch(&mut self, id: String) {
        // Another switch is running: it is not queued (its landing would be taken as this one's).
        if self.mod_switch.is_some() {
            WINDOW.with_borrow_mut(|w| {
                if let Some(w) = w.as_mut() {
                    w.note = Some(tr("The mod could not be switched to now.").to_string());
                }
            });
            return;
        }
        WINDOW.with_borrow_mut(|w| {
            if let Some(w) = w.as_mut() {
                w.switching = true;
                w.note = None;
            }
        });
        self.choose_mod(Some(id));
        if self.mod_switch.is_none() {
            WINDOW.with_borrow_mut(|w| {
                if let Some(w) = w.as_mut().filter(|w| w.switching) {
                    w.switching = false;
                    w.note = Some(tr("The mod could not be switched to now.").to_string());
                }
            });
        }
    }

    /// The mod switch landed (`poll_mod_switch`): when it is the offered mod, the window's map is
    /// picked and the window closes (the game is not started). Otherwise the switch's message is
    /// the window's line.
    pub(super) fn map_offer_switched(&mut self) {
        if self.mod_switch.is_some() {
            return;
        }
        let asked = WINDOW.with_borrow_mut(|w| {
            let w = w.as_mut().filter(|w| w.switching)?;
            w.switching = false;
            Some((offer_id(&w.offer)?.to_string(), w.maps.first()?.stem.clone()))
        });
        let Some((id, stem)) = asked else { return };
        if self.active_mod.as_deref() == Some(id.as_str()) {
            WINDOW.with_borrow_mut(|w| *w = None);
            new_game::pick_map(&stem);
        } else {
            let message = self.message.take();
            WINDOW.with_borrow_mut(|w| {
                if let Some(w) = w.as_mut() {
                    w.note = message;
                }
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use razdor::rules::save::SaveMod;

    fn recorded(id: &str) -> Need {
        Need::Recorded(SaveMod { id: id.into(), version: Default::default() })
    }

    #[test]
    fn several_refused_maps_agree_on_one_mod_or_give_no_offer() {
        assert_eq!(agreed(&[recorded("a"), recorded("a")]), Some(recorded("a")));
        assert_eq!(agreed(&[recorded("a"), Need::Inferred("a".into())]), Some(recorded("a")), "the same mod, however it was found");
        assert_eq!(agreed(&[recorded("a"), recorded("b")]), None, "two mods: no offer");
        assert_eq!(agreed(&[recorded("a"), Need::Unknown]), None, "one map with no known mod: no offer");
        assert_eq!(agreed(&[]), None);
    }

    #[test]
    fn a_needed_mod_that_is_played_is_not_offered() {
        assert!(is_played(&Need::Inferred("a".into()), Some("a")));
        assert!(is_played(&recorded("a"), Some("a")));
        assert!(!is_played(&recorded("a"), Some("b")), "another mod is played");
        assert!(!is_played(&recorded("a"), None), "the base game is played");
        assert!(!is_played(&Need::Unknown, None), "no mod is known");
    }

    #[test]
    fn a_dropped_offer_ignores_a_late_download() {
        assert!(lands_for(Some(3), 3), "the window that asked for it is open");
        assert!(!lands_for(Some(4), 3), "a newer window is open");
        assert!(!lands_for(None, 3), "the window was closed by OK");
    }

    #[test]
    fn a_map_file_name_loses_only_its_extension() {
        assert_eq!(stem_of("Name.DTm"), "Name");
        assert_eq!(stem_of("v1.2 map.dtm"), "v1.2 map");
        assert_eq!(stem_of("v1.2 map"), "v1.2 map");
    }

    fn refused(title: &str) -> Refused {
        let unknown = Unknown { units: vec![7], items: Vec::new() };
        Refused { stem: title.into(), file_name: format!("{title}.DTm"), title: title.into(), bytes: Bytes::Mem(Vec::new()), unknown }
    }

    fn window(maps: Vec<Refused>, offer: Offer, mod_title: &str) -> Window {
        let checked = true;
        Window {
            id: 1,
            title: "Add a map…".into(),
            lines: Vec::new(),
            start: false,
            maps,
            wanted: false,
            checking: None,
            checked,
            played: false,
            offer,
            mod_title: mod_title.into(),
            download: None,
            switching: false,
            note: None,
        }
    }

    #[test]
    fn a_known_mod_is_one_sentence_without_ids() {
        let w = window(vec![refused("Ark")], Offer::Download { id: "m1".into(), size: 12_900_000 }, "Evolution");
        let (_, lines, buttons) = w.view();
        assert_eq!(lines.len(), 1, "{lines:?}");
        assert!(lines[0].contains("Ark") && lines[0].contains("Evolution"), "{lines:?}");
        assert!(!lines.iter().any(|l| l.contains("m1") || l.contains('7')), "no ids: {lines:?}");
        assert_eq!(buttons.len(), 2);
        assert_eq!(buttons[0].1, Act::Download("m1".into()));
        assert_eq!(buttons[1].1, Act::Close);
    }

    #[test]
    fn several_maps_of_one_installed_mod_share_one_sentence_and_the_switch() {
        let w = window(vec![refused("Ark"), refused("Dune")], Offer::Installed { id: "m1".into() }, "Evolution");
        let (_, lines, buttons) = w.view();
        assert_eq!(lines.len(), 1, "{lines:?}");
        assert!(lines[0].contains("Evolution") && !lines[0].contains("Ark"), "{lines:?}");
        assert_eq!(buttons.iter().map(|b| b.1.clone()).collect::<Vec<_>>(), vec![Act::Switch("m1".into()), Act::Close]);
    }

    #[test]
    fn a_mod_not_in_the_catalog_offers_only_ok() {
        let w = window(vec![refused("Ark")], Offer::NotInCatalog { id: "m1".into() }, "Evolution");
        let (_, lines, buttons) = w.view();
        assert_eq!(lines.len(), 1, "{lines:?}");
        assert_eq!(buttons.iter().map(|b| b.1.clone()).collect::<Vec<_>>(), vec![Act::Close]);
    }

    #[test]
    fn an_unknown_mod_gives_each_map_its_own_words_and_only_ok() {
        let w = window(vec![refused("Ark"), refused("Dune")], Offer::Unknown, "");
        let (_, lines, buttons) = w.view();
        assert_eq!(lines.len(), 2, "{lines:?}");
        assert_eq!(buttons.iter().map(|b| b.1.clone()).collect::<Vec<_>>(), vec![Act::Close]);
    }

    #[test]
    fn while_the_check_runs_only_the_check_and_ok_show() {
        let mut w = window(vec![refused("Ark")], Offer::Download { id: "m1".into(), size: 1 }, "Evolution");
        w.checked = false;
        let (_, lines, buttons) = w.view();
        assert!(lines.iter().all(|l| !l.contains("Ark")), "the map's words wait for the check: {lines:?}");
        assert_eq!(buttons.len(), 1);
    }

    #[test]
    fn a_downloaded_mod_is_offered_as_installed() {
        assert_eq!(installed_after_download(&Offer::Download { id: "m1".into(), size: 1 }), Offer::Installed { id: "m1".into() });
        assert_eq!(installed_after_download(&Offer::Unknown), Offer::Unknown, "nothing downloaded: nothing changes");
    }

    #[test]
    fn a_scene_shows_its_offer_and_reads_no_hub() {
        let download = Offer::Download { id: "evolution".into(), size: 12_862_927 };
        let w = scene(false, download.clone(), true, false);
        let (_, lines, buttons) = w.view();
        assert!(lines[0].contains("Дальняя провинция") && lines[0].contains("Evolution"), "{lines:?}");
        assert_eq!(buttons[0].0, trf!("Download ({mb} MB)", mb = mb_text(12_862_927)));
        let w = scene(false, download.clone(), false, false);
        let (_, lines, buttons) = w.view();
        assert!(lines.iter().all(|l| !l.contains("Дальняя")), "the check is running: {lines:?}");
        assert_eq!(buttons.len(), 1);
        let w = scene(true, download, true, true);
        let (title, _, buttons) = w.view();
        assert_eq!(title, "Дальняя провинция");
        assert_eq!(buttons.len(), 1, "a download runs: only OK");
    }

    #[test]
    fn while_a_download_runs_only_ok_shows() {
        let mut w = window(vec![refused("Ark")], Offer::Download { id: "m1".into(), size: 1 }, "Evolution");
        let (_tx, rx) = channel::<Result<(), String>>();
        w.download = Some((1, rx));
        let (_, _, buttons) = w.view();
        assert_eq!(buttons.iter().map(|b| b.1.clone()).collect::<Vec<_>>(), vec![Act::Close]);
    }
}
