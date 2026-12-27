//! The game's analytics (`docs/superpowers/specs/2026-11-22-analytics-design.md`): the daily ping
//! (always), and with the player's yes the play events, the crash reports, the performance and the
//! battle records. Everything is queued on disk and sent by a background thread (`worker`); nothing
//! here waits for the network, and the game is fully playable with no server.
//!
//! Gating, twice: an item of the `Consent` class is refused at queueing unless the consent is yes, and
//! `worker::step` sends it only while the consent is yes. Turning the consent off purges the queued
//! consent items. The ping, the delete request and the anonymous link-out count (a click on a promo
//! link: the link's id and where it was clicked, no install id) are the `Always` class.

pub mod battles;
pub mod decisions;
#[cfg(target_os = "android")]
pub mod android_exit;
pub mod crash;
pub mod events;
pub mod jitter;
pub mod native;
pub mod perf;
pub mod queue;
pub mod sanitize;
pub mod state;
pub mod transport;
pub mod verify;
pub mod worker;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};

use queue::{Class, Meta, PushError, Queue};
use razdor_wire::analytics::{InstallDelete, LinkOut, Ping};
use razdor_wire::{paths, Validate};
use state::{Consent, State};

/// The queue's folder under the telemetry folder.
const QUEUE_DIR: &str = "queue";

/// Why an item is not queued.
#[derive(Debug, PartialEq, Eq)]
pub enum Refused {
    /// A consent item while the player has not said yes.
    NoConsent,
    /// The body does not pass its own checks (`razdor_wire::Validate`); nothing is sent.
    Invalid(String),
    Queue(PushError),
    /// The hour's battle records are full (`razdor_wire::limits::BATTLES_PER_HOUR`): the record is dropped
    /// and counted (`Hub::battles_dropped`), never queued.
    BattleCap,
}

/// The analytics' state and queue. One per process (`start`); tests make their own in a folder.
pub struct Hub {
    dir: PathBuf,
    queue: Mutex<Queue>,
    /// Serializes the state's read-modify-write within this process. The file is the truth: every
    /// access reloads it, so several game windows on one folder see each other's pings and ids.
    state: Mutex<()>,
    /// Set when an item is queued: the sender wakes up at once (`wait_kick`).
    kick: Mutex<bool>,
    kicked: std::sync::Condvar,
    /// Battle records refused for the hour's cap, since the start (`enqueue_frame_at`'s callers count them).
    battles_dropped: AtomicU64,
    /// Set once the consent is known (not Unknown): `question_due` then stops reading the file.
    answered: AtomicBool,
    /// The consent as this process last read or set it, and when (see `consent_now`).
    consent_seen: Mutex<Option<(std::time::Instant, Consent)>>,
}

/// How long `consent_now` keeps the consent it read: another game window may change the file.
const CONSENT_TTL: std::time::Duration = std::time::Duration::from_secs(60);

impl Hub {
    /// Opens the state and the queue in `dir`. Consent items left while the consent is not yes are purged.
    pub fn open(dir: &Path, cap: u64) -> std::io::Result<Hub> {
        let mut queue = Queue::open(&dir.join(QUEUE_DIR), cap)?;
        if state::load(dir).consent != Consent::Yes {
            queue.purge_consent();
        }
        Ok(Hub {
            dir: dir.to_path_buf(),
            queue: Mutex::new(queue),
            state: Mutex::new(()),
            kick: Mutex::new(false),
            kicked: std::sync::Condvar::new(),
            battles_dropped: AtomicU64::new(0),
            answered: AtomicBool::new(false),
            consent_seen: Mutex::new(None),
        })
    }

    /// How many battle records the hour's cap refused since the start.
    pub fn battles_dropped(&self) -> u64 {
        self.battles_dropped.load(Ordering::SeqCst)
    }

    /// Counts a battle record the cap refused.
    pub fn count_battle_dropped(&self) {
        self.battles_dropped.fetch_add(1, Ordering::SeqCst);
    }

    /// The queue, for the sender and the tests. A poisoned lock is used anyway (the queue's files are the truth).
    pub fn queue(&self) -> MutexGuard<'_, Queue> {
        self.queue.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Reads the state file, applies `f` and writes it back only when `f` changed it, under the process
    /// lock. A read therefore never writes the file.
    fn with_state<R>(&self, f: impl FnOnce(&mut State) -> R) -> R {
        let _guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let before = state::load(&self.dir);
        let mut st = before.clone();
        let out = f(&mut st);
        if st != before {
            if let Err(e) = state::save(&self.dir, &st) {
                crate::diag!("telemetry: the state is not saved: {e}");
            }
        }
        // Keeps `consent_now` in step with any change made here.
        *self.consent_seen.lock().unwrap_or_else(|e| e.into_inner()) = Some((std::time::Instant::now(), st.consent));
        out
    }

    pub fn consent(&self) -> Consent {
        self.with_state(|s| s.consent)
    }

    /// The consent, read without writing the state (the play events check it once a second). The answer
    /// is kept for a minute; `set_consent` and the other changes here update it at once.
    pub fn consent_now(&self) -> Consent {
        self.consent_now_at(std::time::Instant::now())
    }

    /// `consent_now` as of `now`: the file is read again when the kept answer is a minute old.
    fn consent_now_at(&self, now: std::time::Instant) -> Consent {
        let mut seen = self.consent_seen.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((at, consent)) = *seen {
            if now.saturating_duration_since(at) < CONSENT_TTL {
                return consent;
            }
        }
        let consent = state::load(&self.dir).consent;
        *seen = Some((now, consent));
        consent
    }

    /// Sets the player's answer. `version` is the Razdor version the question was answered in. A
    /// answer other than yes purges the queued consent items.
    pub fn set_consent(&self, consent: Consent, version: &str) {
        self.with_state(|s| {
            s.consent = consent;
            s.asked_version = Some(version.to_string());
        });
        if consent != Consent::Yes {
            self.queue().purge_consent();
        }
    }

    /// Whether the question «Помочь Раздору?» is due: only while never answered; an answer is kept across
    /// updates (the owner, 2026-11-25).
    /// Called every frame by `ui::telemetry_view::modal`: once answered, it returns at once without reading
    /// the file. An answer never goes back to Unknown, so the flag stays set.
    pub fn question_due(&self, _version: &str) -> bool {
        if self.answered.load(Ordering::Relaxed) {
            return false;
        }
        let known = self.consent_now() != Consent::Unknown;
        if known {
            self.answered.store(true, Ordering::Relaxed);
        }
        !known
    }

    /// The install id, made at the first call (a random id, `state::new_install_id`).
    pub fn install_id(&self) -> String {
        self.with_state(|s| {
            if s.install_id.is_none() {
                s.install_id = Some(state::new_install_id());
            }
            s.install_id.clone().unwrap_or_default()
        })
    }

    /// The server ids of the crash reports sent, by their local token.
    pub fn crash_ids(&self) -> BTreeMap<String, String> {
        self.with_state(|s| s.crash_ids.clone())
    }

    pub fn remember_crash_id(&self, token: &str, id: String) {
        self.with_state(|s| {
            s.crash_ids.insert(token.to_string(), id);
        });
        self.kick();
    }

    /// Queues the daily ping for `today` (days since 1970), once a day. Always sent (not a consent item).
    pub fn ping_if_due(&self, today: u64, game: &str, lang: &str) -> Result<bool, Refused> {
        // The day is checked and marked in one locked step, so two windows starting together ping once.
        let install = self.with_state(|s| {
            if s.last_ping_day == Some(today) {
                return None;
            }
            if s.install_id.is_none() {
                s.install_id = Some(state::new_install_id());
            }
            s.last_ping_day = Some(today);
            s.install_id.clone()
        });
        let Some(install) = install else { return Ok(false) };
        let ping = Ping {
            schema: razdor_wire::SCHEMA,
            install_id: razdor_wire::InstallId::parse(&install).map_err(|e| Refused::Invalid(e.to_string()))?,
            razdor: env!("CARGO_PKG_VERSION").to_string(),
            platform: platform(),
            game: game.to_string(),
            lang: lang.to_string(),
            // The day this ping is for: a backlog sent late is counted by it, not by arrival.
            day: i64::try_from(today).ok(),
        };
        self.enqueue_checked(paths::PING, Class::Always, &ping)?;
        Ok(true)
    }

    /// Counts a click on a promo link (`link`, its ad's id) from `from` (`game-desktop`, …) for `today`
    /// (days since 1970). Anonymous and always sent: no install id, only whether this is the first click
    /// on that link from this install (`first`), kept in the state.
    pub fn link_out(&self, link: &str, from: &str, today: u64) -> Result<(), Refused> {
        let first = self.with_state(|s| s.links_out.insert(link.to_string()));
        let out = LinkOut { link: link.to_string(), from: from.to_string(), first, day: i64::try_from(today).ok() };
        self.enqueue_checked(paths::OUT, Class::Always, &out)?;
        Ok(())
    }

    /// «Удалить мои данные»: the server is asked to delete the old id's data; the queue is emptied
    /// first (nothing of the old id is sent after it), and a new id is made.
    pub fn delete_my_data(&self) -> Result<String, Refused> {
        let old = self.install_id();
        self.queue().purge_all();
        let delete = InstallDelete {
            schema: razdor_wire::SCHEMA,
            install_id: razdor_wire::InstallId::parse(&old).map_err(|e| Refused::Invalid(e.to_string()))?,
        };
        self.enqueue_checked(paths::INSTALL_DELETE, Class::Always, &delete)?;
        self.with_state(|s| {
            s.install_id = Some(state::new_install_id());
            s.last_ping_day = None;
            s.crash_ids.clear();
        });
        Ok(old)
    }

    /// «Новый идентификатор»: a new id; the old one's queued items are not sent under the new one.
    pub fn new_install_id(&self) -> String {
        self.queue().purge_consent();
        self.with_state(|s| {
            s.install_id = Some(state::new_install_id());
            s.last_ping_day = None;
        });
        self.install_id()
    }

    /// The folder of the state and the queue (`state::telemetry_dir` in the app).
    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// Checks a body (`Validate`), serializes it and queues it for `path`.
    pub fn enqueue_checked<T: serde::Serialize + Validate>(&self, path: &str, class: Class, body: &T) -> Result<u64, Refused> {
        self.enqueue_token(path, class, body, None)
    }

    /// As [`Hub::enqueue_checked`], with a token: the item's server id is kept under it (a crash report).
    pub fn enqueue_token<T: serde::Serialize + Validate>(&self, path: &str, class: Class, body: &T, token: Option<String>) -> Result<u64, Refused> {
        body.validate().map_err(|e| Refused::Invalid(e.to_string()))?;
        let json = serde_json::to_vec(body).map_err(|e| Refused::Invalid(e.to_string()))?;
        self.enqueue_bytes(path, class, json, None, token, None, 0)
    }

    /// Queues a framed body: `header` (JSON) and the raw `body`. `token` names this item (a crash
    /// report's id is kept under it); `after` makes the item wait for that token's server id.
    pub fn enqueue_frame(
        &self,
        path: &str,
        class: Class,
        header: serde_json::Value,
        body: Vec<u8>,
        token: Option<String>,
        after: Option<String>,
    ) -> Result<u64, Refused> {
        self.enqueue_frame_at(path, class, header, body, token, after, 0)
    }

    /// As [`Hub::enqueue_frame`], and the item is not tried before the unix second `not_before` (0:
    /// at once). The battle records wait for their hour's boundary this way.
    #[allow(clippy::too_many_arguments)]
    pub fn enqueue_frame_at(
        &self,
        path: &str,
        class: Class,
        header: serde_json::Value,
        body: Vec<u8>,
        token: Option<String>,
        after: Option<String>,
        not_before: u64,
    ) -> Result<u64, Refused> {
        self.enqueue_bytes(path, class, body, Some(header), token, after, not_before)
    }

    /// Queues a JSON body that was checked by the caller (the tests, and the events' batches).
    pub fn enqueue_json(&self, path: &str, class: Class, json: Vec<u8>) -> Result<u64, Refused> {
        self.enqueue_bytes(path, class, json, None, None, None, 0)
    }

    #[allow(clippy::too_many_arguments)]
    fn enqueue_bytes(
        &self,
        path: &str,
        class: Class,
        body: Vec<u8>,
        header: Option<serde_json::Value>,
        token: Option<String>,
        after: Option<String>,
        not_before: u64,
    ) -> Result<u64, Refused> {
        if class == Class::Consent && self.consent() != Consent::Yes {
            return Err(Refused::NoConsent);
        }
        let meta = Meta { seq: 0, path: path.to_string(), class, header, token, after, tries: 0, not_before };
        let seq = self.queue().push(meta, &body).map_err(Refused::Queue)?;
        self.kick();
        Ok(seq)
    }

    fn kick(&self) {
        *self.kick.lock().unwrap_or_else(|e| e.into_inner()) = true;
        self.kicked.notify_all();
    }

    /// Waits up to `timeout` for a kick (a queued item): true when one came (it is taken), false
    /// when the time ran out. A kick that came before the wait is taken at once.
    pub fn wait_kick(&self, timeout: std::time::Duration) -> bool {
        let deadline = std::time::Instant::now() + timeout;
        let mut kicked = self.kick.lock().unwrap_or_else(|e| e.into_inner());
        loop {
            if std::mem::take(&mut *kicked) {
                return true;
            }
            let left = deadline.saturating_duration_since(std::time::Instant::now());
            if left.is_zero() {
                return false;
            }
            kicked = self.kicked.wait_timeout(kicked, left).unwrap_or_else(|e| e.into_inner()).0;
        }
    }
}

/// The game id the analytics name (`dt`, or the active mod's id), as the last `set_context` gave it.
static GAME_ID: Mutex<Option<String>> = Mutex::new(None);

/// The game id of this run (`dt` until a context is set).
pub fn game_id() -> String {
    GAME_ID.lock().ok().and_then(|g| g.clone()).unwrap_or_else(|| "dt".to_string())
}

/// The platform as the replay header writes it: `os arch bits`.
pub fn platform() -> String {
    format!("{} {} {}", std::env::consts::OS, std::env::consts::ARCH, usize::BITS)
}

/// The wiki's «what we send» page (ru; the English one is the same page under `/en/`). The one
/// place in the game that holds the link, so a move of the wiki changes one line.
pub const WHAT_WE_SEND_URL: &str = "https://indicozy.github.io/razdor/wiki/faq/what-we-send/";

static HUB: OnceLock<Arc<Hub>> = OnceLock::new();

/// The process's analytics, once [`start`] has run.
pub fn hub() -> Option<&'static Hub> {
    HUB.get().map(|h| &**h)
}

/// Whether the analytics run in this process at all: not under `cargo test`, not in the off-screen
/// scenes or snapshots (their screens must not carry a question), and not with `RAZDOR_TELEMETRY=off`.
pub fn active() -> bool {
    !cfg!(test)
        && std::env::var_os("RAZDOR_TELEMETRY").is_none_or(|v| v != "off")
        && std::env::var_os("RAZDOR_SNAPSHOT").is_none()
        && std::env::var_os("RAZDOR_SCENE").is_none()
}

/// The install folder named at start (`RAZDOR_DT_DIR`); the crash report's clean-up names it.
static DT_DIR: OnceLock<Option<PathBuf>> = OnceLock::new();

/// Set by the first [`set_context`]: the last run's crash report is looked for once per run.
static CRASH_CHECKED: AtomicBool = AtomicBool::new(false);

/// The crashed run's log: `diag::init` moved it aside when this run started.
fn previous_log() -> Option<PathBuf> {
    crate::diag::log_path().map(|p| p.with_file_name("razdor.previous.log"))
}

/// Start-up: opens the analytics in the app's data folder and starts the sender thread. Nothing is
/// queued here: the game id and the language are known only once the install is loaded, so the
/// day's ping and the last run's crash report are queued by [`set_context`]. `dt` is the install
/// folder (cleaned out of the report). Does nothing when [`active`] is false.
pub fn start(dt: Option<&Path>) {
    if !active() {
        return;
    }
    let Some(dir) = state::telemetry_dir() else { return };
    let opened = match Hub::open(&dir, razdor_wire::limits::CLIENT_QUEUE_BYTES) {
        Ok(h) => Arc::new(h),
        Err(e) => {
            crate::diag!("telemetry: the queue is not opened: {e}");
            return;
        }
    };
    let _ = DT_DIR.set(dt.map(Path::to_path_buf));
    if HUB.set(opened).is_err() {
        return;
    }
    // Before the install loads: a pending report keeps the log of the run that crashed (see `keep_log`).
    let previous = previous_log();
    if cfg!(windows) {
        crash::note_memory_exit(&dir, previous.as_deref());
    }
    crash::keep_log(&dir, previous.as_deref());
    native::arm(&dir.join(crash::PENDING));
    let spawned = std::thread::Builder::new().name("telemetry".into()).spawn(|| {
        let Some(hub) = hub() else { return };
        worker::run(hub, &transport::Live, &crate::remote_config::api, &now_secs);
    });
    if let Err(e) = spawned {
        crate::diag!("telemetry: the sender does not start: {e}");
    }
}

/// Called once the install is loaded (or known to be missing) and the interface language is set:
/// `game` is the install's game id (`dt`, or the active mod's id) and `lang` the language code
/// (`ru` or `en`). Queues the day's ping (once a UTC day: a second call that day queues nothing,
/// so a phone that finds its install later keeps the first call's id for that day) and, on the
/// first call of the run, the last run's crash report with the newest save. Nothing happens before
/// [`start`].
pub fn set_context(game: &str, lang: &str) {
    if let Ok(mut g) = GAME_ID.lock() {
        *g = Some(game.to_string());
    }
    let Some(hub) = hub() else { return };
    if let Err(e) = hub.ping_if_due(now_secs() / 86_400, game, lang) {
        crate::diag!("telemetry: no ping: {e:?}");
    }
    if CRASH_CHECKED.swap(true, Ordering::SeqCst) {
        return;
    }
    let previous = previous_log();
    let saves = crate::rules::save::games_dir();
    let dt = DT_DIR.get().and_then(|d| d.as_deref());
    let names = sanitize::Paths::for_this_machine(dt, saves.as_deref(), &[]);
    let newest = saves.as_deref().and_then(crash::newest_save);
    #[cfg(target_os = "android")]
    android_exit::check(hub.dir());
    let _ = crash::collect(hub, previous.as_deref(), &names, game, newest);
}

/// The install is loaded (`installed`: a game install was found) and the language is set: the game
/// id is the active mod's id when a mod is the one played, else `dt`. Calls [`set_context`].
pub fn install_loaded(installed: bool) {
    let mod_id = if installed { crate::hub::local_dir().and_then(|l| crate::hub::active_mod(&l)) } else { None };
    let game = mod_id.unwrap_or_else(|| "dt".to_string());
    set_context(&game, crate::i18n::lang().code());
}

/// Unix seconds now.
pub fn now_secs() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hub(name: &str) -> (Hub, PathBuf) {
        let dir = std::env::temp_dir().join(format!("razdor-hub-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        (Hub::open(&dir, razdor_wire::limits::CLIENT_QUEUE_BYTES).unwrap(), dir)
    }

    #[test]
    fn before_consent_only_the_ping_is_queued() {
        let (hub, dir) = hub("before");
        assert_eq!(hub.consent(), Consent::Unknown);
        assert_eq!(hub.enqueue_json("/v1/events", Class::Consent, b"{}".to_vec()), Err(Refused::NoConsent));
        assert_eq!(hub.ping_if_due(20_000, "dt", "ru"), Ok(true));
        let paths: Vec<String> = hub.queue().metas().map(|m| m.path.clone()).collect();
        assert_eq!(paths, [paths::PING.to_string()], "nothing but the ping");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_ping_is_queued_once_a_day() {
        let (hub, dir) = hub("daily");
        assert_eq!(hub.ping_if_due(20_000, "dt", "ru"), Ok(true));
        assert_eq!(hub.ping_if_due(20_000, "dt", "ru"), Ok(false));
        assert_eq!(hub.ping_if_due(20_001, "dt", "ru"), Ok(true));
        assert_eq!(hub.queue().len(), 2);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn one_ping_per_utc_day_across_restarts_and_several_windows() {
        let (first, dir) = hub("one-ping");
        let cap = razdor_wire::limits::CLIENT_QUEUE_BYTES;
        assert_eq!(first.ping_if_due(20_000, "dt", "ru"), Ok(true));
        // A second game window on the same folder, opened while the first runs: no second ping today.
        let second = Hub::open(&dir, cap).unwrap();
        assert_eq!(second.ping_if_due(20_000, "dt", "ru"), Ok(false));
        // A restart the same day: still none.
        drop((first, second));
        let restarted = Hub::open(&dir, cap).unwrap();
        assert_eq!(restarted.ping_if_due(20_000, "dt", "ru"), Ok(false));
        assert_eq!(restarted.queue().len(), 1, "a failed send stays the same day's one ping");
        // The next UTC day: one more.
        assert_eq!(restarted.ping_if_due(20_001, "dt", "ru"), Ok(true));
        assert_eq!(restarted.queue().len(), 2);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_ping_carries_the_game_id_and_language_it_was_queued_with() {
        let (hub, dir) = hub("game");
        assert_eq!(hub.ping_if_due(20_000, "evolution", "ru"), Ok(true));
        // A later call the same day (the install found later, another language) queues nothing.
        assert_eq!(hub.ping_if_due(20_000, "dt", "en"), Ok(false));
        let seq = hub.queue().metas().next().map(|m| m.seq).expect("the ping");
        let body = hub.queue().body(seq).unwrap();
        let ping: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(ping["game"], "evolution");
        assert_eq!(ping["lang"], "ru");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn saying_no_purges_the_consent_items_and_keeps_the_ping() {
        let (hub, dir) = hub("no");
        hub.set_consent(Consent::Yes, "1.5.4");
        hub.enqueue_json("/v1/events", Class::Consent, b"{}".to_vec()).unwrap();
        hub.ping_if_due(20_000, "dt", "ru").unwrap();
        hub.set_consent(Consent::No, "1.5.4");
        let paths: Vec<String> = hub.queue().metas().map(|m| m.path.clone()).collect();
        assert_eq!(paths, [paths::PING.to_string()]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_question_is_due_until_answered_and_kept_across_updates() {
        let (hub_yes, dir_yes) = hub("question-yes");
        let (hub, dir) = hub("question");
        assert!(hub.question_due("1.5.4"));
        hub.set_consent(Consent::No, "1.5.4");
        assert!(!hub.question_due("1.5.4"));
        assert!(!hub.question_due("1.5.5"), "a No stays No after an update");
        hub_yes.set_consent(Consent::Yes, "1.5.4");
        assert!(!hub_yes.question_due("1.5.5"), "a Yes stays Yes after an update");
        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::remove_dir_all(&dir_yes);
    }

    #[test]
    fn reading_the_state_never_writes_it() {
        let (hub, dir) = hub("read-no-write");
        let file = dir.join("state.json");
        let _ = hub.consent();
        let _ = hub.question_due("1.7.3");
        let _ = hub.crash_ids();
        assert!(!file.exists(), "reads must not create the state file");
        hub.set_consent(Consent::No, "1.7.3");
        assert!(file.exists(), "an answer is written");
        assert_eq!(state::load(&dir).consent, Consent::No);
        std::fs::remove_file(&file).unwrap();
        let _ = hub.crash_ids();
        let _ = hub.question_due("1.7.3");
        assert!(!file.exists(), "reads must not bring the state file back");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn an_answered_question_is_not_read_from_the_disk_again() {
        let (hub, dir) = hub("answered-no-reread");
        hub.set_consent(Consent::No, "1.7.3");
        assert!(!hub.question_due("1.7.3"));
        std::fs::remove_file(dir.join("state.json")).unwrap();
        assert!(!hub.question_due("1.7.3"), "an answered question is not read from the disk again");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn consent_now_does_not_reread_the_file_within_a_minute() {
        let (hub, dir) = hub("consent-cache");
        let other = Hub::open(&dir, razdor_wire::limits::CLIENT_QUEUE_BYTES).unwrap();
        hub.set_consent(Consent::No, "1.7.3");
        let t0 = std::time::Instant::now();
        assert_eq!(hub.consent_now_at(t0), Consent::No);
        // A second game window on the same folder answers yes.
        other.set_consent(Consent::Yes, "1.7.3");
        let minute = std::time::Duration::from_secs(60);
        assert_eq!(hub.consent_now_at(t0 + minute - std::time::Duration::from_secs(1)), Consent::No, "kept for a minute");
        assert_eq!(hub.consent_now_at(t0 + minute + std::time::Duration::from_secs(1)), Consent::Yes, "read again after a minute");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn consent_now_follows_set_consent_at_once() {
        let (hub, dir) = hub("consent-set");
        assert_eq!(hub.consent_now(), Consent::Unknown);
        hub.set_consent(Consent::Yes, "1.7.3");
        assert_eq!(hub.consent_now(), Consent::Yes);
        hub.set_consent(Consent::No, "1.7.3");
        assert_eq!(hub.consent_now(), Consent::No);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn deleting_the_data_sends_the_delete_then_gives_a_new_id() {
        let (hub, dir) = hub("delete");
        let before = hub.install_id();
        hub.set_consent(Consent::Yes, "1.5.4");
        hub.enqueue_json("/v1/events", Class::Consent, b"{}".to_vec()).unwrap();
        let old = hub.delete_my_data().unwrap();
        assert_eq!(old, before);
        assert_ne!(hub.install_id(), before);
        let paths: Vec<String> = hub.queue().metas().map(|m| m.path.clone()).collect();
        assert_eq!(paths, [paths::INSTALL_DELETE.to_string()], "the old id's events are not sent");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The queued link-out bodies (`/v1/out`), in order, as JSON.
    fn link_outs(hub: &Hub) -> Vec<serde_json::Value> {
        let seqs: Vec<u64> = hub.queue().metas().filter(|m| m.path == paths::OUT).map(|m| m.seq).collect();
        seqs.into_iter().map(|seq| serde_json::from_slice(&hub.queue().body(seq).unwrap()).unwrap()).collect()
    }

    #[test]
    fn a_link_out_is_queued_anonymously_and_survives_saying_no() {
        let (hub, dir) = hub("link-out");
        hub.set_consent(Consent::No, "1.6.2");
        assert_eq!(hub.link_out("thorny-times", "game-desktop", 20_000), Ok(()));
        hub.set_consent(Consent::No, "1.6.2");
        let outs = link_outs(&hub);
        assert_eq!(outs.len(), 1, "queued with consent No, kept by the purge");
        assert_eq!(outs[0]["link"], "thorny-times");
        assert_eq!(outs[0]["from"], "game-desktop");
        assert_eq!(outs[0]["first"], true);
        assert_eq!(outs[0]["day"], 20_000);
        assert!(outs[0].get("install_id").is_none(), "no install id in a link-out");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn only_the_first_click_on_a_link_is_first() {
        let (hub, dir) = hub("link-out-first");
        hub.link_out("thorny-times", "game-desktop", 20_000).unwrap();
        hub.link_out("thorny-times", "game-phone-upright", 20_000).unwrap();
        hub.link_out("other-ad", "game-desktop", 20_000).unwrap();
        let firsts: Vec<bool> = link_outs(&hub).iter().map(|o| o["first"].as_bool().unwrap()).collect();
        assert_eq!(firsts, [true, false, true]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_install_id_is_kept_across_a_reopen() {
        let (hub, dir) = hub("keep");
        let id = hub.install_id();
        drop(hub);
        let again = Hub::open(&dir, razdor_wire::limits::CLIENT_QUEUE_BYTES).unwrap();
        assert_eq!(again.install_id(), id);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_kick_wakes_the_wait_early() {
        let (hub, dir) = hub("kick-wakes");
        let hub = Arc::new(hub);
        let sender = hub.clone();
        let started = std::time::Instant::now();
        let kicker = std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(50));
            sender.kick();
        });
        assert!(hub.wait_kick(std::time::Duration::from_secs(20)), "the kick ends the wait");
        assert!(started.elapsed() < std::time::Duration::from_secs(10), "well before the timeout");
        kicker.join().expect("the kicker ends");
        assert!(!hub.wait_kick(std::time::Duration::from_millis(10)), "the kick was taken: the next wait times out");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn with_no_kick_the_wait_times_out_after_its_time() {
        let (hub, dir) = hub("kick-times-out");
        let started = std::time::Instant::now();
        assert!(!hub.wait_kick(std::time::Duration::from_millis(120)));
        assert!(started.elapsed() >= std::time::Duration::from_millis(120), "no early wake-up without a kick");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_kick_before_the_wait_is_taken_at_once() {
        let (hub, dir) = hub("kick-before");
        hub.kick();
        let started = std::time::Instant::now();
        assert!(hub.wait_kick(std::time::Duration::from_secs(20)));
        assert!(started.elapsed() < std::time::Duration::from_secs(5));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
