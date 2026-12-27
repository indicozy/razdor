//! Crash reports (the design's What is sent, 2). A panic writes a pending file from the panic hook
//! (`diag`; plain file writes only). On the next start, with the consent yes, the pending report is
//! queued with the cleaned last lines of the crashed run's log (`razdor.previous.log`); the player is
//! then asked whether the newest save goes with it. The save is sent only on «Отправить», after the
//! server has given the report its id (the save item waits for it, `worker::step`).
//!
//! Native crashes (Unix signals, Windows exceptions) are written by `native` into the same pending
//! file and sent the same way. On Android, the system's exit reasons (a crash, an ANR, low memory
//! in the foreground) are written there by `android_exit` (its decision is `exit_action`, here).

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use razdor_wire::analytics::CrashReport;
use razdor_wire::{limits, paths, SCHEMA};
use serde::{Deserialize, Serialize};

use super::queue::Class;
use super::sanitize::Paths;
use super::state::{self, Consent};
use super::{platform, Hub, Refused};

pub(super) const PENDING: &str = "crash-pending.json";

/// The log lines a report carries (the design: about 200).
pub const LOG_LINES: usize = 200;

#[derive(Serialize, Deserialize)]
pub(super) struct Pending {
    pub(super) at: u64,
    pub(super) screen: String,
    pub(super) panic_text: String,
    /// The settings and device facts of the crashed run (`set_facts`); absent in older pending files.
    #[serde(default)]
    pub(super) settings: BTreeMap<String, String>,
}

/// The settings and device facts the next crash report carries (backlog 1728): set by the app
/// (`set_facts`), read by the panic hook. Limited to the wire's sizes.
static FACTS: Mutex<BTreeMap<String, String>> = Mutex::new(BTreeMap::new());

/// Adds facts to the ones a crash report carries (a key set again takes the new value): the settings (the
/// `settings:` log line's keys) and the device's (`device.*`, `gl.*`). The whole set is cut to the wire's limits.
pub fn set_facts(facts: BTreeMap<String, String>) {
    if let Ok(mut f) = FACTS.lock() {
        f.extend(facts);
        *f = limited(std::mem::take(&mut *f));
    }
}

/// The facts cut to the wire's limits (`limits::MAX_SETTINGS` entries, keys of `MAX_KEY` bytes, values of
/// `MAX_SETTING_VALUE` bytes), at character boundaries.
pub fn limited(facts: BTreeMap<String, String>) -> BTreeMap<String, String> {
    facts
        .into_iter()
        .take(limits::MAX_SETTINGS)
        .map(|(k, v)| (cut_bytes(k, limits::MAX_KEY), cut_bytes(v, limits::MAX_SETTING_VALUE)))
        .collect()
}

fn cut_bytes(mut s: String, max: usize) -> String {
    if s.len() > max {
        let mut end = max;
        while !s.is_char_boundary(end) {
            end -= 1;
        }
        s.truncate(end);
    }
    s
}

/// The `key=value` pairs of a log line (`settings:`, `device:`, `gl:`): a value in quotes may hold spaces;
/// a token without `=` is skipped.
pub fn pairs(line: &str) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    let mut rest = line.trim();
    while !rest.is_empty() {
        let Some(eq) = rest.find('=') else { break };
        let key = rest[..eq].rsplit(' ').next().unwrap_or_default().to_string();
        let after = &rest[eq + 1..];
        let (value, next) = if let Some(q) = after.strip_prefix('"') {
            match q.find('"') {
                Some(end) => (q[..end].to_string(), &q[end + 1..]),
                None => (q.to_string(), ""),
            }
        } else {
            match after.find(' ') {
                Some(end) => (after[..end].to_string(), &after[end..]),
                None => (after.to_string(), ""),
            }
        };
        if !key.is_empty() {
            out.insert(key, value);
        }
        rest = next.trim_start();
    }
    out
}

/// The panic text of a process's crash report: the first panic, then each later one after a line
/// `later panic:` (backlog 1728), cut to the wire's panic limit.
pub fn merge_panics(first: &str, later: &str) -> String {
    cut(format!("{first}\nlater panic:\n{later}"), limits::MAX_PANIC_CHARS)
}

/// Whether this process has written its first panic's report (`note_panic`).
static FIRST_PANIC: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// The screen the player has open, for a report (`set_screen`, from the app's frame loop).
static SCREEN: Mutex<String> = Mutex::new(String::new());

/// The question shown after a crash: whether the save goes with the report. `token` names the report.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Ask {
    pub token: String,
    /// The newest save, when there is one. It is read and sent only on «Отправить».
    pub save: Option<PathBuf>,
}

static ASK: Mutex<Option<Ask>> = Mutex::new(None);

/// The open question, if a crash report was queued at this start.
pub fn question() -> Option<Ask> {
    ASK.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

/// Records the screen the player is on (the app calls it when the screen changes).
pub fn set_screen(name: &str) {
    if let Ok(mut s) = SCREEN.lock() {
        if s.as_str() != name {
            *s = name.to_string();
            super::native::set_screen(name);
        }
    }
}

/// The screen as last recorded; empty when unknown or when the lock is busy (a panic may hold it).
fn screen() -> String {
    SCREEN.try_lock().map(|s| s.clone()).unwrap_or_default()
}

/// The first words of the sound device's failures: quad-snd's ALSA panics (`quad-snd/src/alsa_snd.rs`)
/// and Razdor's own «no sound device». A player with no sound device is not a crash, so these are
/// not reported. Matched on the panic's first line (its message), never on the backtrace.
const SOUND_FAILURES: [&str; 11] = [
    "PCM",
    "ALSA",
    "no sound device",
    "software parameters",
    "harware parameters",
    "Can't set rate.",
    "channels number",
    "Cant's set buffer size",
    "interleaved mode",
    "start mode",
    "audio interface",
];

/// Whether a panic text is a sound device's failure (see [`SOUND_FAILURES`]).
pub fn is_sound_failure(text: &str) -> bool {
    let message = text.lines().next().unwrap_or_default();
    SOUND_FAILURES.iter().any(|s| message.contains(s))
}

/// Called by the panic hook: writes the pending report. Does nothing when the analytics are off, and
/// for a sound device's failure ([`is_sound_failure`]).
pub fn note_panic(text: &str) {
    super::native::note_panicked();
    if !super::active() || is_sound_failure(text) {
        return;
    }
    let Some(dir) = state::telemetry_dir() else { return };
    let _ = std::fs::create_dir_all(&dir);
    // The first panic of the process is the cause: a later one (a secondary panic) is appended to it.
    let first = !FIRST_PANIC.swap(true, std::sync::atomic::Ordering::SeqCst);
    let file = dir.join(PENDING);
    let panic_text = if first {
        text.to_string()
    } else {
        let kept = std::fs::read(&file).ok().and_then(|b| serde_json::from_slice::<Pending>(&b).ok());
        match kept {
            Some(p) => merge_panics(&p.panic_text, text),
            None => text.to_string(),
        }
    };
    let settings = FACTS.try_lock().map(|f| f.clone()).unwrap_or_default();
    let pending = Pending { at: super::now_secs(), screen: screen(), panic_text, settings };
    if let Ok(json) = serde_json::to_vec(&pending) {
        let _ = std::fs::write(file, json);
    }
}

/// One Android exit (`ApplicationExitInfo`) as [`exit_action`] sees it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ExitInfo<'a> {
    /// Unix milliseconds (`getTimestamp`).
    pub timestamp: u64,
    /// `getReason()`.
    pub reason: i32,
    /// `getImportance()`: lower is more important (foreground 100, visible 200).
    pub importance: i32,
    /// `getDescription()`, None when Android gave none.
    pub description: Option<&'a str>,
    /// `getPss()` and `getRss()`, in kB.
    pub pss: i64,
    pub rss: i64,
    /// `Build.VERSION.SDK_INT`.
    pub sdk: i32,
}

/// What to do with the newest Android exit (see `android_exit::check`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ExitAction {
    /// The first run after the update: the timestamp is only kept.
    Record,
    /// Not newer than the stored timestamp: nothing to do.
    Unchanged,
    /// Newer, but not reported (or a pending report already exists): the timestamp is kept.
    Seen,
    /// Newer and reported: the timestamp is kept and this is the pending report's `panic_text`.
    Report(String),
}

/// The name of an exit reason that is reported, None for the others. Low memory counts only when
/// the app was in the foreground or visible (`importance` at most 200): the system killing it in
/// the background is not a fault.
pub fn exit_name(reason: i32, importance: i32) -> Option<&'static str> {
    match reason {
        3 if importance <= 200 => Some("low memory"),
        4 => Some("crash"),
        5 => Some("native crash"),
        6 => Some("ANR"),
        7 => Some("initialization failure"),
        9 => Some("excessive resource use"),
        _ => None,
    }
}

/// Decides what the newest Android exit means for this run. `stored` is the newest timestamp kept
/// from earlier runs (None before the first record). A reported exit's text has the spec's layout:
/// the first line names the kind.
pub fn exit_action(stored: Option<u64>, exit: &ExitInfo, pending_exists: bool) -> ExitAction {
    match stored {
        None => return ExitAction::Record,
        Some(seen) if exit.timestamp <= seen => return ExitAction::Unchanged,
        Some(_) => {}
    }
    if pending_exists {
        return ExitAction::Seen;
    }
    let Some(name) = exit_name(exit.reason, exit.importance) else {
        return ExitAction::Seen;
    };
    // A newline in the description would break the layout: it is written on one line.
    let description = exit.description.map(|d| d.replace(['\n', '\r'], " ")).unwrap_or_else(|| "(none)".into());
    ExitAction::Report(format!(
        "Android exit: {name}\ndescription: {description}\nimportance: {}\npss: {} kB, rss: {} kB\nandroid: {}",
        exit.importance, exit.pss, exit.rss, exit.sdk
    ))
}

/// How many folders down [`newest_save`] looks (the saves' kinds: manual, quick, auto, maps).
const SAVE_DEPTH: u32 = 3;

/// The newest save file in the folder `dir` (`.rzsave`, by modification time), looking at most
/// [`SAVE_DEPTH`] folders down. `None` when there is none, or the folder is missing.
pub fn newest_save(dir: &Path) -> Option<PathBuf> {
    let mut found = Vec::new();
    collect_saves(dir, SAVE_DEPTH, &mut found);
    found.into_iter().max_by_key(|(time, _)| *time).map(|(_, path)| path)
}

fn collect_saves(dir: &Path, depth: u32, out: &mut Vec<(std::time::SystemTime, PathBuf)>) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            if depth > 0 {
                collect_saves(&path, depth - 1, out);
            }
        } else if path.extension().and_then(|e| e.to_str()) == Some(crate::rules::save::EXTENSION) {
            if let Ok(time) = entry.metadata().and_then(|m| m.modified()) {
                out.push((time, path));
            }
        }
    }
}

/// The last `n` lines of `text`, in order.
pub fn tail_lines(text: &str, n: usize) -> Vec<&str> {
    let mut lines: Vec<&str> = text.lines().rev().take(n).collect();
    lines.reverse();
    lines
}

/// The mark of the map line the perf log writes when a map opens (`src/ui/perf_log.rs`).
const MAP_MARK: &str = "map: file=";

/// The log lines sent with a report: the last `n` lines, and the last map line first when it falls
/// outside them, so the map is kept even in a long session. `n` is at least 1.
pub fn log_tail(text: &str, n: usize) -> Vec<&str> {
    let tail = tail_lines(text, n);
    let lines: Vec<&str> = text.lines().collect();
    let start = lines.len() - tail.len();
    match lines.iter().rposition(|l| l.contains(MAP_MARK)) {
        Some(i) if i < start => {
            let mut out = vec![lines[i]];
            out.extend_from_slice(&lines[lines.len() - (n - 1)..]);
            out
        }
        _ => tail,
    }
}

/// `s` cut to `n` characters (the wire limits count characters).
fn cut(s: String, n: usize) -> String {
    if s.chars().count() <= n {
        s
    } else {
        s.chars().take(n).collect()
    }
}

/// The log a pending report keeps: `crash-pending-<at>.log` (see [`keep_log`]).
fn kept_log_name(at: u64) -> String {
    format!("crash-pending-{at}.log")
}

/// The pending report in `dir`, when the file exists and parses.
fn read_pending(dir: &Path) -> Option<Pending> {
    serde_json::from_slice(&std::fs::read(dir.join(PENDING)).ok()?).ok()
}

/// Removes the kept logs in `dir` except `keep`.
fn remove_kept_logs(dir: &Path, keep: Option<&str>) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        let kept_log = name.starts_with("crash-pending-") && name.ends_with(".log");
        if kept_log && Some(name.as_str()) != keep {
            let _ = std::fs::remove_file(entry.path());
        }
    }
}

/// Removes the pending file and every kept log: the report is sent or refused.
fn remove_pending(dir: &Path) {
    let _ = std::fs::remove_file(dir.join(PENDING));
    remove_kept_logs(dir, None);
}

/// At start, before the install is loaded: keeps the crashed run's log (`previous_log`, its last
/// [`LOG_LINES`] lines) with the pending report, so that a later run's log is not sent with it.
/// Nothing when there is no pending report or its log is kept already. Other kept logs are removed.
/// The log is cleaned of paths when [`collect`] sends it.
pub(super) fn keep_log(dir: &Path, previous_log: Option<&Path>) {
    let Some(pending) = read_pending(dir) else { return };
    let name = kept_log_name(pending.at);
    if dir.join(&name).exists() {
        return;
    }
    remove_kept_logs(dir, None);
    let text = previous_log.and_then(|p| std::fs::read_to_string(p).ok()).unwrap_or_default();
    let _ = std::fs::write(dir.join(name), log_tail(&text, LOG_LINES).join("\n"));
}

/// The out-of-memory line of a log: the newest of its last 10 lines that, trimmed, is exactly
/// `memory allocation of <digits> bytes failed` (Rust's `handle_alloc_error` message).
pub fn memory_exit(text: &str) -> Option<String> {
    tail_lines(text, 10).into_iter().rev().map(str::trim).find(|l| is_memory_line(l)).map(str::to_string)
}

fn is_memory_line(line: &str) -> bool {
    line.strip_prefix("memory allocation of ")
        .and_then(|rest| rest.strip_suffix(" bytes failed"))
        .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
}

/// At start, on Windows: an out-of-memory exit writes no exception report (the abort there calls no
/// exception filter), so the previous log's last line is the only trace. When no pending report
/// exists and the log has such a line, writes a pending report for it, dated by the log's
/// modification time.
pub(super) fn note_memory_exit(dir: &Path, previous_log: Option<&Path>) {
    if dir.join(PENDING).exists() {
        return;
    }
    let Some(path) = previous_log else { return };
    let Some(line) = std::fs::read_to_string(path).ok().and_then(|t| memory_exit(&t)) else { return };
    let at = std::fs::metadata(path)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_secs());
    let Some(at) = at else { return };
    let pending = Pending {
        at,
        screen: "unknown".into(),
        panic_text: format!("out of memory exit\n{line}"),
        settings: BTreeMap::new(),
    };
    if let Ok(json) = serde_json::to_vec(&pending) {
        let _ = std::fs::write(dir.join(PENDING), json);
    }
}

/// At start, after the hub is open. With the consent yes: queues the pending report (its log is the
/// kept log of its `at` when [`keep_log`] kept one, else `previous_log`, cleaned with `paths`) and
/// returns the question. With no: drops the pending report and its kept logs. With no answer yet:
/// keeps them for a later start. `save` is the newest save, if any.
pub fn collect(
    hub: &Hub,
    previous_log: Option<&Path>,
    paths: &Paths,
    game: &str,
    save: Option<PathBuf>,
) -> Option<Ask> {
    let dir = hub.dir();
    let bytes = std::fs::read(dir.join(PENDING)).ok()?;
    match hub.consent() {
        Consent::Unknown => return None,
        Consent::No => {
            remove_pending(dir);
            return None;
        }
        Consent::Yes => {}
    }
    let parsed: Option<Pending> = serde_json::from_slice(&bytes).ok();
    let kept = parsed.as_ref().and_then(|p| std::fs::read_to_string(dir.join(kept_log_name(p.at))).ok());
    remove_pending(dir);
    let pending = parsed?;
    let clean = |l: &str| cut(paths.clean(l), limits::MAX_LOG_LINE_CHARS);
    let log: Vec<String> = match kept {
        Some(text) => text.lines().map(clean).collect(),
        None => previous_log
            .and_then(|p| std::fs::read_to_string(p).ok())
            .map(|t| log_tail(&t, LOG_LINES).into_iter().map(clean).collect())
            .unwrap_or_default(),
    };
    let install_id = razdor_wire::InstallId::parse(&hub.install_id()).ok()?;
    let report = CrashReport {
        schema: SCHEMA,
        install_id,
        razdor: env!("CARGO_PKG_VERSION").to_string(),
        platform: platform(),
        game: game.to_string(),
        screen: if pending.screen.is_empty() { "unknown".to_string() } else { pending.screen.clone() },
        at: pending.at,
        settings: limited(pending.settings.clone()),
        panic_text: cut(paths.clean(&pending.panic_text), limits::MAX_PANIC_CHARS),
        log,
        has_save: save.is_some(),
    };
    let token = state::new_install_id();
    if let Err(e) = hub.enqueue_token(paths::CRASH, Class::Consent, &report, Some(token.clone())) {
        crate::diag!("telemetry: the crash report is not queued: {e:?}");
        return None;
    }
    let ask = Ask { token, save };
    *ASK.lock().unwrap_or_else(|e| e.into_inner()) = Some(ask.clone());
    Some(ask)
}

/// The player's answer to the question: «Отправить» queues the save (framed, after the report's id).
/// Any other answer forgets it. Returns the queued seq, or why not.
pub fn answer(hub: &Hub, send_save: bool) -> Option<Result<u64, Refused>> {
    let ask = ASK.lock().unwrap_or_else(|e| e.into_inner()).take()?;
    if !send_save {
        return None;
    }
    let path = ask.save?;
    Some(queue_save(hub, &ask.token, &path))
}

/// Queues the save file `path` for the crash report `token`: the body is the file, the header its
/// checksum and length (the worker adds the report's `crash_id` when it sends).
pub fn queue_save(hub: &Hub, token: &str, path: &Path) -> Result<u64, Refused> {
    let bytes = std::fs::read(path).map_err(|e| Refused::Invalid(format!("the save: {e}")))?;
    if bytes.len() > limits::MAX_SAVE_BODY {
        return Err(Refused::Invalid("the save is too big".into()));
    }
    let header = serde_json::json!({
        "schema": SCHEMA,
        "install_id": hub.install_id(),
        "crash_id": "",
        "sha256": crate::update::sha256_hex(&bytes),
        "len": bytes.len(),
    });
    hub.enqueue_frame(paths::CRASH_SAVE, Class::Consent, header, bytes, None, Some(token.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The question slot is one per process: the tests that use it run one at a time.
    static ASK_TESTS: Mutex<()> = Mutex::new(());

    fn hub(name: &str) -> (Hub, PathBuf) {
        let dir = std::env::temp_dir().join(format!("razdor-crash-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        (Hub::open(&dir, limits::CLIENT_QUEUE_BYTES).unwrap(), dir)
    }

    fn write_pending(dir: &Path, panic_text: &str) {
        let p = Pending { at: 1_700_000_000, screen: "map".into(), panic_text: panic_text.into(), settings: BTreeMap::new() };
        std::fs::write(dir.join(PENDING), serde_json::to_vec(&p).unwrap()).unwrap();
    }

    fn previous_log(dir: &Path, lines: usize) -> PathBuf {
        let mut text = String::new();
        text.push_str("[1.0] start from /home/alice/Games/DT\n");
        for i in 0..lines {
            text.push_str(&format!("[{i}.0] line {i} /home/alice/Games/DT/maps/a.DTm\n"));
        }
        let path = dir.join("razdor.previous.log");
        std::fs::write(&path, text).unwrap();
        path
    }

    #[test]
    fn the_log_tail_is_the_last_lines_cleaned_of_the_paths() {
        let dir = std::env::temp_dir().join(format!("razdor-crash-tail-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let log = previous_log(&dir, 300);
        let text = std::fs::read_to_string(&log).unwrap();
        let last = tail_lines(&text, LOG_LINES);
        assert_eq!(last.len(), LOG_LINES);
        assert!(last[0].starts_with("[100.0] line 100"), "{}", last[0]);
        let paths = Paths::new(Some(Path::new("/home/alice")), Some(Path::new("/home/alice/Games/DT")), None, &[]);
        assert_eq!(paths.clean(last[0]), "[100.0] line 100 <dt>/maps/a.DTm");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_map_line_outside_the_tail_is_sent_first_then_the_last_199_lines() {
        let mut text = String::from("[1.0] start\n[2.0] map: file=a.DTm title=x\n");
        for i in 0..300 {
            text.push_str(&format!("[{i}.0] tick {i}\n"));
        }
        let last = log_tail(&text, LOG_LINES);
        assert_eq!(last.len(), LOG_LINES);
        assert_eq!(last[0], "[2.0] map: file=a.DTm title=x");
        assert_eq!(last[1], "[101.0] tick 101");
        assert_eq!(last[LOG_LINES - 1], "[299.0] tick 299");
    }

    #[test]
    fn the_map_line_inside_the_tail_keeps_the_plain_tail() {
        let mut text = String::new();
        for i in 0..300 {
            text.push_str(&format!("[{i}.0] tick {i}\n"));
        }
        text.push_str("[300.0] map: file=b.DTm title=y\n");
        let last = log_tail(&text, LOG_LINES);
        assert_eq!(last, tail_lines(&text, LOG_LINES));
        assert_eq!(last[LOG_LINES - 1], "[300.0] map: file=b.DTm title=y");
    }

    #[test]
    fn no_map_line_keeps_the_plain_tail() {
        let mut text = String::new();
        for i in 0..300 {
            text.push_str(&format!("[{i}.0] tick {i}\n"));
        }
        assert_eq!(log_tail(&text, LOG_LINES), tail_lines(&text, LOG_LINES));
    }

    #[test]
    fn with_consent_the_report_is_queued_with_its_clean_log_and_the_question_follows() {
        let _one = ASK_TESTS.lock().unwrap_or_else(|e| e.into_inner());
        let (hub, dir) = hub("yes");
        std::fs::create_dir_all(&dir).unwrap();
        hub.set_consent(Consent::Yes, "1.5.4");
        write_pending(&dir, "boom at /home/alice/Games/DT/src/x.rs");
        let log = previous_log(&dir, 3);
        let paths = Paths::new(Some(Path::new("/home/alice")), Some(Path::new("/home/alice/Games/DT")), None, &[]);
        let ask = collect(&hub, Some(&log), &paths, "dt", None).expect("a question");
        assert_eq!(ask.save, None);
        let item = hub.queue().metas().find(|m| m.path == paths::CRASH).cloned().expect("queued");
        assert_eq!(item.token.as_deref(), Some(ask.token.as_str()));
        let body = hub.queue().body(item.seq).unwrap();
        let report: CrashReport = serde_json::from_slice(&body).unwrap();
        assert_eq!(report.panic_text, "boom at <dt>/src/x.rs");
        assert_eq!(report.screen, "map");
        assert!(report.log.last().unwrap().contains("<dt>/maps/a.DTm"));
        assert!(!report.log.iter().any(|l| l.contains("/home/alice")), "no home path in the log");
        assert!(!dir.join(PENDING).exists(), "the pending file is taken");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn without_consent_the_pending_report_is_dropped_and_with_no_answer_it_waits() {
        let (hub, dir) = hub("no");
        std::fs::create_dir_all(&dir).unwrap();
        write_pending(&dir, "boom");
        assert!(collect(&hub, None, &Paths::default(), "dt", None).is_none());
        assert!(dir.join(PENDING).exists(), "unknown consent keeps the file for the next start");
        hub.set_consent(Consent::No, "1.5.4");
        assert!(collect(&hub, None, &Paths::default(), "dt", None).is_none());
        assert!(!dir.join(PENDING).exists(), "a no drops it");
        assert!(hub.queue().is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_save_is_queued_only_on_a_yes_and_waits_for_the_report_id() {
        let _one = ASK_TESTS.lock().unwrap_or_else(|e| e.into_inner());
        let (hub, dir) = hub("save");
        std::fs::create_dir_all(&dir).unwrap();
        hub.set_consent(Consent::Yes, "1.5.4");
        write_pending(&dir, "boom");
        let save = dir.join("game.rzsave");
        std::fs::write(&save, b"SAVEBYTES").unwrap();
        let ask = collect(&hub, None, &Paths::default(), "dt", Some(save.clone())).unwrap();
        // The question is answered no: nothing more is queued.
        assert!(answer(&hub, false).is_none());
        assert!(question().is_none());
        // A second question, answered yes: the save is queued, waiting for the report's id.
        *ASK.lock().unwrap() = Some(ask.clone());
        let queued = answer(&hub, true).expect("answered").expect("queued");
        let item = hub.queue().metas().find(|m| m.seq == queued).cloned().unwrap();
        assert_eq!(item.path, paths::CRASH_SAVE);
        assert_eq!(item.after.as_deref(), Some(ask.token.as_str()));
        assert_eq!(hub.queue().body(queued).unwrap(), b"SAVEBYTES");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_sound_device_failure_is_not_a_crash_and_other_panics_are() {
        // quad-snd's ALSA panic, as the audio thread reports it (with its place and a backtrace).
        let alsa = "Can't open PCM device.\nat quad-snd-0.2.8/src/alsa_snd.rs:30:9\nbacktrace: snd_pcm_open";
        assert!(is_sound_failure(alsa));
        assert!(is_sound_failure("no sound device\nat src/ui/audio.rs:1"));
        assert!(!is_sound_failure("index out of bounds: the len is 3 but the index is 7\nat src/rules/battle.rs:10"));
        // A normal panic whose backtrace mentions the audio code is still recorded.
        let normal = "called `Option::unwrap()` on a `None` value\nat src/ui/audio.rs:90\nbacktrace: razdor::ui::audio::play";
        assert!(!is_sound_failure(normal));
    }

    fn exit(reason: i32, importance: i32) -> ExitInfo<'static> {
        ExitInfo { timestamp: 5_000, reason, importance, description: Some("boom"), pss: 812_345, rss: 901_234, sdk: 34 }
    }

    #[test]
    fn the_first_run_only_records_the_newest_exit() {
        assert_eq!(exit_action(None, &exit(4, 100), false), ExitAction::Record);
    }

    #[test]
    fn an_exit_not_newer_than_the_stored_one_is_unchanged() {
        assert_eq!(exit_action(Some(5_000), &exit(4, 100), false), ExitAction::Unchanged);
        assert_eq!(exit_action(Some(9_000), &exit(4, 100), false), ExitAction::Unchanged);
    }

    #[test]
    fn each_reported_reason_gets_its_name_and_the_text_has_the_spec_layout() {
        let cases = [(4, "crash"), (5, "native crash"), (6, "ANR"), (7, "initialization failure"), (9, "excessive resource use")];
        for (reason, name) in cases {
            let ExitAction::Report(text) = exit_action(Some(1), &exit(reason, 100), false) else {
                panic!("reason {reason} is reported");
            };
            assert_eq!(text.lines().next(), Some(format!("Android exit: {name}").as_str()));
        }
        let ExitAction::Report(text) = exit_action(Some(1), &exit(4, 100), false) else { panic!("reported") };
        assert_eq!(
            text,
            "Android exit: crash\ndescription: boom\nimportance: 100\npss: 812345 kB, rss: 901234 kB\nandroid: 34"
        );
    }

    #[test]
    fn low_memory_counts_only_in_the_foreground_or_visible() {
        assert!(matches!(exit_action(Some(1), &exit(3, 100), false), ExitAction::Report(t) if t.starts_with("Android exit: low memory")));
        assert!(matches!(exit_action(Some(1), &exit(3, 200), false), ExitAction::Report(_)));
        assert_eq!(exit_action(Some(1), &exit(3, 201), false), ExitAction::Seen, "a background kill is not reported");
    }

    #[test]
    fn other_reasons_and_a_pending_report_are_only_seen() {
        for reason in [1, 2, 8, 10, 11, 12, 13, 14, 15, 16, 99] {
            assert_eq!(exit_action(Some(1), &exit(reason, 100), false), ExitAction::Seen, "reason {reason}");
        }
        assert_eq!(exit_action(Some(1), &exit(4, 100), true), ExitAction::Seen, "a pending report exists");
    }

    #[test]
    fn the_first_panic_stays_and_later_ones_follow_it_within_the_limit() {
        let text = merge_panics("first boom", "second");
        assert_eq!(text, "first boom\nlater panic:\nsecond");
        let long = "x".repeat(limits::MAX_PANIC_CHARS);
        let cut = merge_panics(&long, "later");
        assert_eq!(cut.len(), limits::MAX_PANIC_CHARS, "the total stays at the limit");
        assert!(!cut.contains("later panic:"), "a later panic past the limit is cut away");
    }

    #[test]
    fn a_log_line_gives_its_pairs_with_quoted_values_whole() {
        let p = pairs("manufacturer=\"Google\" model=\"Pixel 8 Pro\" ram_mb=12288 soc=\"\"");
        assert_eq!(p.get("manufacturer").map(String::as_str), Some("Google"));
        assert_eq!(p.get("model").map(String::as_str), Some("Pixel 8 Pro"));
        assert_eq!(p.get("ram_mb").map(String::as_str), Some("12288"));
        assert_eq!(p.get("soc").map(String::as_str), Some(""));
        let s = pairs("quality=high frame_cap=60 display=Fullscreen");
        assert_eq!(s.len(), 3);
        assert_eq!(s.get("display").map(String::as_str), Some("Fullscreen"));
    }

    #[test]
    fn the_facts_are_cut_to_the_wire_limits() {
        let mut m = BTreeMap::new();
        m.insert("k".repeat(limits::MAX_KEY + 5), "v".repeat(limits::MAX_SETTING_VALUE + 9));
        for i in 0..limits::MAX_SETTINGS + 10 {
            m.insert(format!("n{i:04}"), "1".into());
        }
        let out = limited(m);
        assert_eq!(out.len(), limits::MAX_SETTINGS);
        assert!(out.keys().all(|k| k.len() <= limits::MAX_KEY));
        assert!(out.values().all(|v| v.len() <= limits::MAX_SETTING_VALUE));
    }

    #[test]
    fn a_missing_description_is_none_and_a_newline_in_it_stays_on_one_line() {
        let none = ExitInfo { description: None, ..exit(4, 100) };
        let ExitAction::Report(text) = exit_action(Some(1), &none, false) else { panic!("reported") };
        assert!(text.contains("\ndescription: (none)\n"));
        let two = ExitInfo { description: Some("a\nb"), ..exit(4, 100) };
        let ExitAction::Report(text) = exit_action(Some(1), &two, false) else { panic!("reported") };
        assert_eq!(text.lines().count(), 5);
        assert!(text.contains("description: a b"));
    }

    #[test]
    fn the_newest_save_is_the_one_modified_last_in_any_saves_folder() {
        let dir = std::env::temp_dir().join(format!("razdor-newest-save-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("manual")).unwrap();
        std::fs::create_dir_all(dir.join("auto")).unwrap();
        let at = |secs: u64| std::time::UNIX_EPOCH + std::time::Duration::from_secs(secs);
        let put = |path: PathBuf, secs: u64| {
            std::fs::write(&path, b"save").unwrap();
            std::fs::File::options().write(true).open(&path).unwrap().set_modified(at(secs)).unwrap();
        };
        put(dir.join("manual").join("old.rzsave"), 1_000);
        put(dir.join("auto").join("session.rzsave"), 3_000);
        put(dir.join("manual").join("middle.rzsave"), 2_000);
        put(dir.join("manual").join("newer.txt"), 9_000);
        assert_eq!(newest_save(&dir), Some(dir.join("auto").join("session.rzsave")));
        assert_eq!(newest_save(&dir.join("missing")), None, "no folder, no save");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A folder with a pending report of `at` and two logs of two runs.
    fn kept_setup(name: &str, at: u64) -> (Hub, PathBuf) {
        let (hub, dir) = hub(name);
        std::fs::create_dir_all(&dir).unwrap();
        let p = Pending { at, screen: "map".into(), panic_text: "boom".into(), settings: BTreeMap::new() };
        std::fs::write(dir.join(PENDING), serde_json::to_vec(&p).unwrap()).unwrap();
        (hub, dir)
    }

    #[test]
    fn a_crash_keeps_its_log_so_that_a_later_start_sends_that_log() {
        let _one = ASK_TESTS.lock().unwrap_or_else(|e| e.into_inner());
        let (hub, dir) = kept_setup("kept", 1_700_000_000);
        let first = dir.join("first.log");
        std::fs::write(&first, "[1.0] first run\n[1.5] first run again\n").unwrap();
        keep_log(&dir, Some(&first));
        assert_eq!(std::fs::read_to_string(dir.join("crash-pending-1700000000.log")).unwrap(), "[1.0] first run\n[1.5] first run again");
        // Start 2: the run that died early left another previous log, and the pending report is kept.
        let second = dir.join("second.log");
        std::fs::write(&second, "[2.0] second run\n").unwrap();
        keep_log(&dir, Some(&second));
        hub.set_consent(Consent::Yes, "1.5.4");
        let paths = Paths::default();
        assert!(collect(&hub, Some(&second), &paths, "dt", None).is_some());
        let item = hub.queue().metas().find(|m| m.path == paths::CRASH).cloned().expect("queued");
        let report: CrashReport = serde_json::from_slice(&hub.queue().body(item.seq).unwrap()).unwrap();
        assert_eq!(report.log, vec!["[1.0] first run".to_string(), "[1.5] first run again".to_string()]);
        assert!(!dir.join("crash-pending-1700000000.log").exists(), "the kept log is taken");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_consent_no_removes_the_pending_report_and_its_kept_log() {
        let (hub, dir) = kept_setup("kept-no", 1_700_000_000);
        let log = dir.join("previous.log");
        std::fs::write(&log, "[1.0] run\n").unwrap();
        keep_log(&dir, Some(&log));
        hub.set_consent(Consent::No, "1.5.4");
        assert!(collect(&hub, Some(&log), &Paths::default(), "dt", None).is_none());
        assert!(!dir.join(PENDING).exists());
        assert!(!dir.join("crash-pending-1700000000.log").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_newer_crash_replaces_the_kept_log() {
        let (_hub, dir) = kept_setup("kept-newer", 1_700_000_000);
        let old = dir.join("old.log");
        std::fs::write(&old, "[1.0] old run\n").unwrap();
        keep_log(&dir, Some(&old));
        // The next crash overwrites the pending report with a later `at`.
        let p = Pending { at: 1_700_000_500, screen: "map".into(), panic_text: "later".into(), settings: BTreeMap::new() };
        std::fs::write(dir.join(PENDING), serde_json::to_vec(&p).unwrap()).unwrap();
        let newer = dir.join("newer.log");
        std::fs::write(&newer, "[3.0] newer run\n").unwrap();
        keep_log(&dir, Some(&newer));
        assert!(!dir.join("crash-pending-1700000000.log").exists(), "the old kept log is removed");
        assert_eq!(std::fs::read_to_string(dir.join("crash-pending-1700000500.log")).unwrap(), "[3.0] newer run");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn without_a_kept_log_the_previous_log_is_sent() {
        let (hub, dir) = kept_setup("kept-none", 1_700_000_000);
        hub.set_consent(Consent::Yes, "1.5.4");
        let log = dir.join("previous.log");
        std::fs::write(&log, "[1.0] only run\n").unwrap();
        assert!(collect(&hub, Some(&log), &Paths::default(), "dt", None).is_some());
        let item = hub.queue().metas().find(|m| m.path == paths::CRASH).cloned().expect("queued");
        let report: CrashReport = serde_json::from_slice(&hub.queue().body(item.seq).unwrap()).unwrap();
        assert_eq!(report.log, vec!["[1.0] only run".to_string()]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_memory_exit_is_its_allocation_line_among_the_last_ten() {
        let line = "memory allocation of 1048576 bytes failed";
        assert_eq!(memory_exit(&format!("[1.0] tick\n{line}\n")), Some(line.to_string()));
        assert_eq!(memory_exit(&format!("[1.0] tick\n  {line}  \r\n")), Some(line.to_string()), "trimmed");
        let newer = "memory allocation of 16 bytes failed";
        assert_eq!(memory_exit(&format!("{line}\n{newer}\n")), Some(newer.to_string()), "the newest");
        let nine = format!("{line}\n{}", "[2.0] x\n".repeat(9));
        assert_eq!(memory_exit(&nine), Some(line.to_string()), "the tenth line from the end");
        let ten = format!("{line}\n{}", "[2.0] x\n".repeat(10));
        assert_eq!(memory_exit(&ten), None, "too far from the end");
    }

    #[test]
    fn a_memory_line_in_the_middle_of_a_line_or_with_other_text_is_no_match() {
        assert_eq!(memory_exit("x memory allocation of 16 bytes failed\n"), None);
        assert_eq!(memory_exit("memory allocation of 16 bytes failed, retry\n"), None);
        assert_eq!(memory_exit("memory allocation of  bytes failed\n"), None, "digits are needed");
        assert_eq!(memory_exit("memory allocation of 1a bytes failed\n"), None, "only digits");
        assert_eq!(memory_exit("[1.0] a plain log\n"), None);
    }

    #[test]
    fn a_memory_exit_writes_a_pending_report_dated_by_the_log_unless_one_exists() {
        let dir = std::env::temp_dir().join(format!("razdor-memory-exit-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let log = dir.join("previous.log");
        std::fs::write(&log, "[1.0] tick\nmemory allocation of 1048576 bytes failed\n").unwrap();
        std::fs::File::options().write(true).open(&log).unwrap()
            .set_modified(std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_700_000_123)).unwrap();
        note_memory_exit(&dir, Some(&log));
        let p: Pending = serde_json::from_slice(&std::fs::read(dir.join(PENDING)).unwrap()).unwrap();
        assert_eq!(p.at, 1_700_000_123);
        assert_eq!(p.screen, "unknown");
        assert_eq!(p.panic_text, "out of memory exit\nmemory allocation of 1048576 bytes failed");
        assert!(p.settings.is_empty());
        // An existing pending report is left alone.
        write_pending(&dir, "boom");
        note_memory_exit(&dir, Some(&log));
        let kept = std::fs::read(dir.join(PENDING)).unwrap();
        assert_eq!(serde_json::from_slice::<Pending>(&kept).unwrap().panic_text, "boom");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
