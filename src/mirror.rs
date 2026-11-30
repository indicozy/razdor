//! The built-in addresses Razdor reads and downloads from, each list in the order it is tried: the
//! owner's own server (`razdor.indicozy.dev/hub/`, see `docs/specs/own-mirror-2026-11-24.md`) or GitHub
//! first, by the kind of file ([`Prefer`]). They are the defaults of the remote config
//! (`remote_config::Config::builtin`): the lists in use are the config's, which the app takes from
//! `config.json` (see `remote_config`).
//!
//! The rule: the preferred host is tried first on every request (GitHub for big files, the own server
//! for small ones, the owner's decision of 2026-11-30), the other is only that request's fallback. Nothing is learned or remembered between requests or launches: a
//! failure in one request does not change the order of the next. The list is always the config's order
//! ([`order`]). A host paused by a throttle (429, 503) goes last for its requests while the pause lasts
//! (`throttled`, `wait_host`); a stalled own server pauses for [`OWN_STALL_PAUSE`]; the pauses are per
//! session. A `mirror-pref.json` left by an older build is deleted at start ([`remove_old_pref`]).
//! `RAZDOR_HUB` is one explicit source and is never reordered. Nothing here needs macroquad.

use std::collections::BTreeMap;
use std::fs;
use std::path::Path;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use web_time::Instant;

/// The owner's own server's root for the mirror (`/hub/`, filled from GitHub by `razdor-mirror`).
pub const OWN_HUB: &str = "https://razdor.indicozy.dev/hub";

/// The built-in update feed: the release list in the GitHub API's shape. The own server's generated copy
/// is tried first (small and often fetched, so it asks the own server first); the API is the fallback
/// (it allows 60 anonymous requests an hour per IP). GitHub's Pages copy was dead and is dropped. A copy
/// that is not there (404) gives way to the next.
pub const UPDATE_FEED: [&str; 2] = [
    "https://razdor.indicozy.dev/hub/pages/razdor-community/releases.json",
    "https://api.github.com/repos/indicozy/razdor/releases?per_page=30",
];

/// The built-in hub folders: the catalog's `index.json` names the files, resolved against the folder
/// that gave the catalog. The own server's copy comes first (the catalog is small and often fetched);
/// GitHub's is `hub::DEFAULT_SOURCE`, the fallback.
pub const HUB: [&str; 2] = ["https://razdor.indicozy.dev/hub/indicozy/razdor-community/releases/latest/download", crate::hub::DEFAULT_SOURCE];

/// The built-in game archive (`gdrive::game` gives the one in use): GitHub's release file, then the
/// own server's copy.
pub const GAME: [&str; 2] = [
    "https://github.com/indicozy/razdor-community/releases/download/game-cu-1.2/discord-times-cu.zip",
    "https://razdor.indicozy.dev/hub/indicozy/razdor-community/releases/download/game-cu-1.2/discord-times-cu.zip",
];

/// The file an older build saved its learned primary in, in the cache folder (`platform::cache_dir`).
/// Nothing writes it now; a leftover one is deleted at start ([`remove_old_pref`]).
const PREF_FILE: &str = "mirror-pref.json";

/// The hosts Razdor downloads from. GitHub is `github.com`, `api.github.com`, `*.github.io` and the
/// release file hosts; Own is the owner's server, and only its `/hub/` paths (its `/api` is the
/// telemetry and cloud API, which has no pauses of its own here).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Host {
    Own,
    GitHub,
}

/// The owner's GitHub repos the own server mirrors (`/hub/<owner>/<repo>/...`): nothing else has an
/// own copy.
const MIRRORED_OWNER: &str = "indicozy";
const MIRRORED_REPOS: [&str; 2] = ["razdor", "razdor-community"];

/// Which copy of a file is asked first. Small, often-fetched files (the update feed, the remote config,
/// the hub catalog) ask the own server first; big, rarely-fetched files (the program, the game archive,
/// the hub's maps and mods) ask GitHub first (owner, 2026-11-30, docs/specs/release-targets-2026-11-30.md).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Prefer {
    Own,
    GitHub,
}

/// How long a stalled own server is paused (see [`stalled`]).
pub const OWN_STALL_PAUSE: Duration = Duration::from_secs(60);

/// A big download (the `Prefer::GitHub` ones) slower than this for [`SLOW_SECONDS`] moves to the next
/// host (owner, 2026-11-30, docs/specs/release-targets-2026-11-30.md, B3). The last host never gets
/// the limit, so a slow line still finishes. Accepted trade-off: a player whose own line is under the
/// limit gets big downloads from the next host, which never fails them.
pub const SLOW_BYTES_PER_SEC: u64 = 200 * 1024;
/// The seconds a big download may stay under [`SLOW_BYTES_PER_SEC`] before it is cut (curl's `--speed-time`).
pub const SLOW_SECONDS: u64 = 20;
/// How long a host with a slow abort goes last (see [`slowed`]).
pub const SLOW_PAUSE: Duration = Duration::from_secs(10 * 60);

/// The speed floor of the address at `index` in a list of `count` (in the order it is tried): every
/// address but the last has one, so a slow host gives way; the last takes whatever speed there is.
pub fn speed_floor(index: usize, count: usize) -> Option<u64> {
    (index + 1 < count).then_some(SLOW_BYTES_PER_SEC)
}

/// The floor one connection gets when a download runs `pieces` connections at once: the floor divided
/// among them, at least 1 byte a second.
pub fn per_connection(floor: u64, pieces: u64) -> u64 {
    (floor / pieces.max(1)).max(1)
}

impl Host {
    /// The word the saved file and the log use.
    pub fn name(self) -> &'static str {
        match self {
            Host::Own => "own",
            Host::GitHub => "github",
        }
    }

    /// The host of an `https://` address, or `None` for a host that is neither (a folder, a test server).
    pub fn of(url: &str) -> Option<Host> {
        let rest = url.strip_prefix("https://")?;
        let (host, path) = match rest.find(['/', '?', '#']) {
            Some(i) => (&rest[..i], &rest[i..]),
            None => (rest, ""),
        };
        let host = host.rsplit('@').next()?.split(':').next()?.to_ascii_lowercase();
        if host == "razdor.indicozy.dev" {
            return path.starts_with("/hub/").then_some(Host::Own);
        }
        let github = host == "github.com"
            || host == "api.github.com"
            || host.ends_with(".github.io")
            || host == "objects.githubusercontent.com"
            || host == "release-assets.githubusercontent.com";
        github.then_some(Host::GitHub)
    }
}

/// The own server's copy of a GitHub address, by the prefix swap of `docs/specs/own-mirror-2026-11-24.md`
/// (`https://github.com/<o>/<r>/<p>` -> `OWN_HUB/<o>/<r>/<p>`, `https://<o>.github.io/<r>/<p>` ->
/// `OWN_HUB/pages/<r>/<p>`), for the owner's repos only. `None` for any other address.
pub fn own_copy(url: &str) -> Option<String> {
    let rest = url.strip_prefix("https://")?;
    if let Some(path) = rest.strip_prefix("github.com/") {
        let mut parts = path.splitn(3, '/');
        let (owner, repo, tail) = (parts.next()?, parts.next()?, parts.next()?);
        return mirrored(owner, repo).then(|| format!("{OWN_HUB}/{owner}/{repo}/{tail}"));
    }
    let (host, path) = rest.split_once('/')?;
    let owner = host.strip_suffix(".github.io")?;
    let (repo, tail) = path.split_once('/')?;
    mirrored(owner, repo).then(|| format!("{OWN_HUB}/pages/{repo}/{tail}"))
}

/// The GitHub copy of an own-server address (the inverse of [`own_copy`]): `OWN_HUB/<o>/<r>/<p>` ->
/// `https://github.com/<o>/<r>/<p>` and `OWN_HUB/pages/<r>/<p>` -> `https://<o>.github.io/<r>/<p>`.
/// `None` for any other address.
pub fn github_copy(url: &str) -> Option<String> {
    let path = url.strip_prefix(OWN_HUB)?.strip_prefix('/')?;
    if let Some(pages) = path.strip_prefix("pages/") {
        let (repo, tail) = pages.split_once('/')?;
        return mirrored(MIRRORED_OWNER, repo).then(|| format!("https://{MIRRORED_OWNER}.github.io/{repo}/{tail}"));
    }
    let mut parts = path.splitn(3, '/');
    let (owner, repo, tail) = (parts.next()?, parts.next()?, parts.next()?);
    mirrored(owner, repo).then(|| format!("https://github.com/{owner}/{repo}/{tail}"))
}

/// True for the owner's own repos (the ones the own server mirrors).
fn mirrored(owner: &str, repo: &str) -> bool {
    owner == MIRRORED_OWNER && MIRRORED_REPOS.contains(&repo)
}

/// The addresses to try for one file, in order: both copies of an owner's file, the one `prefer` names
/// first (`[own, github]` for [`Prefer::Own`], `[github, own]` for [`Prefer::GitHub`]), whichever of the two
/// address is given. Any other address, and an API address with no copy, is alone. Nothing is learned:
/// the same list on every request.
pub fn expand(url: &str, prefer: Prefer) -> Vec<String> {
    let (github, own) = match Host::of(url) {
        Some(Host::GitHub) => (Some(url.to_string()), own_copy(url)),
        Some(Host::Own) => (github_copy(url), Some(url.to_string())),
        None => return vec![url.to_string()],
    };
    match prefer {
        Prefer::Own => own.into_iter().chain(github).collect(),
        Prefer::GitHub => github.into_iter().chain(own).collect(),
    }
}

/// How long a request to the address may stall or wait to connect before it gives way: 10 s for the own
/// server (a down server costs a few seconds), 30 s for the rest.
pub fn stall_seconds(url: &str) -> u64 {
    match Host::of(url) {
        Some(Host::Own) => 10,
        _ => 30,
    }
}

/// The list in the order it is tried: the config's order, with the addresses of a paused (throttled)
/// host last ([`held_last_by`]). Nothing is learned, so the order does not depend on earlier requests.
pub fn order<S: AsRef<str>>(list: &[S]) -> Vec<&str> {
    held_last_by(list.iter().map(|s| s.as_ref()).collect(), held_back)
}

/// The addresses whose host is held (paused) go after the others, each part in its order: a throttled
/// host is tried when the other addresses have failed, and then it waits its pause (see [`wait_host`]).
fn held_last_by(list: Vec<&str>, held: impl Fn(&str) -> bool) -> Vec<&str> {
    let (live, held): (Vec<&str>, Vec<&str>) = list.into_iter().partition(|u| !held(u));
    live.into_iter().chain(held).collect()
}

/// Tries the addresses in order ([`order`]): `attempt` reads what one of them gives, or says why not.
/// The first `Ok` is the answer. Each failure is logged with its address and reason; when none
/// answers, the last reason is the error.
pub fn first_ok<T, S: AsRef<str>>(what: &str, addresses: &[S], mut attempt: impl FnMut(&str) -> Result<T, String>) -> Result<T, String> {
    first_ok_floor(what, addresses, |address, _| attempt(address))
}

/// [`first_ok`] for a big download: `attempt` gets the address and its speed floor ([`speed_floor`] by
/// its place in the order), `None` for the last address.
pub fn first_ok_floor<T, S: AsRef<str>>(what: &str, addresses: &[S], mut attempt: impl FnMut(&str, Option<u64>) -> Result<T, String>) -> Result<T, String> {
    let tried = order(addresses);
    let count = tried.len();
    let mut last = String::from("no address");
    for (index, address) in tried.into_iter().enumerate() {
        match attempt(address, speed_floor(index, count)) {
            Ok(value) => {
                crate::diag!("{what}: from {address}");
                return Ok(value);
            }
            Err(why) => {
                crate::diag!("{what}: {address}: {why}");
                last = why;
            }
        }
    }
    Err(last)
}

/// The list ordered as [`order`], as owned strings (for a `Vec<String>` list).
pub fn ordered_owned(list: &[String]) -> Vec<String> {
    order(list).into_iter().map(String::from).collect()
}

/// The status and the Retry-After (seconds, when the server gave a number) of the Java side's reply
/// `HTTP <code>` or `HTTP <code> retry-after <seconds>`; None for any other reply.
pub fn http_reply(text: &str) -> Option<(u16, Option<u64>)> {
    let rest = text.strip_prefix("HTTP ")?;
    let (code, retry_after) = match rest.split_once(" retry-after ") {
        Some((code, retry)) => (code, retry.trim().parse().ok()),
        None => (rest, None),
    };
    Some((code.trim().parse().ok()?, retry_after))
}

/// True when a failure's reason is a throttle: HTTP 429 (rate limit) or 503 (busy), as the app's
/// requests and curl word them.
pub fn is_throttle(why: &str) -> bool {
    ["HTTP 429", "HTTP 503", "error: 429", "error: 503"]
        .iter()
        .any(|s| why.match_indices(s).any(|(i, _)| !why[i + s.len()..].starts_with(|c: char| c.is_ascii_digit())))
}

/// The host part of an `https://` address, for the log (`razdor.indicozy.dev`); "" for none.
fn host_of(url: &str) -> &str {
    let rest = url.strip_prefix("https://").unwrap_or(url);
    rest.split(['/', '?', '#']).next().unwrap_or("").rsplit('@').next().unwrap_or("").split(':').next().unwrap_or("")
}

/// The pauses per host (one shared pause for every request to that host, none for another host).
/// `level` counts the throttles in a row: the next pause without a `Retry-After` is longer.
#[derive(Debug, Clone, Copy)]
struct Pause {
    until: Instant,
    level: u32,
}

/// The pauses of all hosts. Pure: the caller gives the clock and the random unit (0..1) for jitter.
#[derive(Debug, Default)]
pub struct Pauses {
    hosts: BTreeMap<&'static str, Pause>,
    /// Hosts with a slow abort: until when they go last (ordering only, nothing waits for them).
    slow: BTreeMap<&'static str, Instant>,
}

impl Pauses {
    /// A throttle from `host` at `now`: its requests wait a while. The wait is the server's
    /// `Retry-After` (capped at [`crate::parts::MAX_RETRY_AFTER`]) or else 2, 4, 8 ... 60 s by the
    /// level, jittered to 75-125 %. Returns the wait given.
    pub fn throttled(&mut self, host: Host, now: Instant, retry_after: Option<u64>, unit: f64) -> Duration {
        let level = self.hosts.get(host.name()).map_or(0, |p| p.level);
        let base = match retry_after {
            Some(s) => Duration::from_secs(s.min(crate::parts::MAX_RETRY_AFTER)),
            None => Duration::from_secs((2u64 << level.min(5)).min(crate::parts::MAX_RETRY_AFTER)),
        };
        let wait = base.mul_f64(0.75 + 0.5 * unit.clamp(0.0, 1.0));
        let entry = self.hosts.entry(host.name()).or_insert(Pause { until: now, level: 0 });
        entry.until = entry.until.max(now + wait);
        entry.level = level + 1;
        wait
    }

    /// How long `host`'s requests still wait at `now`.
    pub fn remaining(&self, host: Host, now: Instant) -> Duration {
        self.hosts.get(host.name()).map_or(Duration::ZERO, |p| p.until.saturating_duration_since(now))
    }

    /// `host` stalled or could not connect at `now`: it is paused for [`OWN_STALL_PAUSE`] (the level of
    /// throttles is not changed).
    pub fn stalled(&mut self, host: Host, now: Instant) {
        let entry = self.hosts.entry(host.name()).or_insert(Pause { until: now, level: 0 });
        entry.until = entry.until.max(now + OWN_STALL_PAUSE);
    }

    /// `host` answered: its pause and its level are gone.
    pub fn answered(&mut self, host: Host) {
        self.hosts.remove(host.name());
    }

    /// A big download from `host` was too slow at `now`: the host goes last in the order for
    /// [`SLOW_PAUSE`]. Its answers do not end this (only the time does).
    pub fn slowed(&mut self, host: Host, now: Instant) {
        let until = self.slow.entry(host.name()).or_insert(now);
        *until = (*until).max(now + SLOW_PAUSE);
    }

    /// True while `host` is held last: throttled, or slow (see [`slowed`]). Nothing waits on this.
    pub fn held(&self, host: Host, now: Instant) -> bool {
        !self.remaining(host, now).is_zero() || self.slow.get(host.name()).is_some_and(|until| *until > now)
    }
}

/// The app's pauses (see [`Pauses`]).
static PAUSES: Mutex<Pauses> = Mutex::new(Pauses { hosts: BTreeMap::new(), slow: BTreeMap::new() });

fn pauses() -> std::sync::MutexGuard<'static, Pauses> {
    PAUSES.lock().unwrap_or_else(|e| e.into_inner())
}

/// A random unit (0..1) for the jitter: a xorshift stream seeded from the clock.
fn unit_random() -> f64 {
    static SEED: AtomicU64 = AtomicU64::new(0);
    let mut x = SEED.load(Ordering::Relaxed);
    if x == 0 {
        x = web_time::SystemTime::now().duration_since(web_time::UNIX_EPOCH).map(|d| d.as_nanos() as u64).unwrap_or(1) | 1;
    }
    x ^= x << 13;
    x ^= x >> 7;
    x ^= x << 17;
    SEED.store(x, Ordering::Relaxed);
    (x >> 11) as f64 / (1u64 << 53) as f64
}

/// The address's host is throttled (429 or 503): its requests wait a while ([`Pauses::throttled`]).
/// Other hosts are not held back. An address of no known host changes nothing.
pub fn throttled(url: &str, retry_after: Option<u64>) {
    let Some(host) = Host::of(url) else { return };
    let wait = pauses().throttled(host, Instant::now(), retry_after, unit_random());
    crate::diag!("http: {}: throttled, its requests wait {:.1} s", host_of(url), wait.as_secs_f64());
}

/// The address's host answered: its level of throttles starts again.
pub fn answered(url: &str) {
    if let Some(host) = Host::of(url) {
        pauses().answered(host);
    }
}

/// A stall or a failed connect to the address's host: the own server is paused for a minute
/// ([`Pauses::stalled`]); the other hosts change nothing.
pub fn stalled(url: &str) {
    if let Some(host @ Host::Own) = Host::of(url) {
        pauses().stalled(host, Instant::now());
        crate::diag!("http: {}: stalled, paused for {} s", host_of(url), OWN_STALL_PAUSE.as_secs());
    }
}

/// True while the address's host is paused.
pub fn paused(url: &str) -> bool {
    Host::of(url).is_some_and(|host| !pauses().remaining(host, Instant::now()).is_zero())
}

/// True while the address's host is held last in the order: paused, or slow ([`slowed`]).
fn held_back(url: &str) -> bool {
    Host::of(url).is_some_and(|host| pauses().held(host, Instant::now()))
}

/// A big download from the address's host was too slow ([`SLOW_BYTES_PER_SEC`]): the host goes last in
/// the order for [`SLOW_PAUSE`]. Only the order changes, nothing waits. It applies to every list, small
/// files too (accepted: those are own-first, and a slow GitHub is last for them as well).
pub fn slowed(url: &str) {
    if let Some(host) = Host::of(url) {
        pauses().slowed(host, Instant::now());
        crate::diag!("http: {}: too slow for a big download, it goes last for {} s", host_of(url), SLOW_PAUSE.as_secs());
    }
}

/// Waits until the address's host is not paused. `stopped` ends the wait early (a cancel).
pub fn wait_host(url: &str, stopped: &dyn Fn() -> bool) {
    let Some(host) = Host::of(url) else { return };
    loop {
        if stopped() {
            return;
        }
        let left = pauses().remaining(host, Instant::now());
        if left.is_zero() {
            return;
        }
        std::thread::sleep(left.min(Duration::from_millis(100)));
    }
}

/// A failed HTTP request, logged with its host, reason and `Retry-After`. A throttle (429 or 503)
/// pauses that host ([`throttled`]).
pub fn note_failure(url: &str, why: &str, retry_after: Option<u64>) {
    let retry = retry_after.map_or_else(|| "none".to_string(), |s| s.to_string());
    crate::diag!("http: {}: {why} (retry-after {retry})", host_of(url));
    if why == crate::update::STALLED {
        stalled(url);
    }
    if is_throttle(why) {
        throttled(url, retry_after);
    }
}

/// Extra tries a request gets after a throttle (429 or 503), each one after the host's pause.
pub const THROTTLE_RETRIES: u32 = 2;

/// Runs `attempt`, and runs it again (up to [`THROTTLE_RETRIES`] times) while it fails with a
/// throttle. Any other failure, or the last one, is the result.
pub fn retrying<T>(what: &str, mut attempt: impl FnMut() -> Result<T, String>) -> Result<T, String> {
    let mut left = THROTTLE_RETRIES;
    loop {
        match attempt() {
            Err(why) if is_throttle(&why) && left > 0 => {
                left -= 1;
                crate::diag!("{what}: throttled, another try after the host's pause: {why}");
            }
            other => return other,
        }
    }
}

/// Deletes the leftover `mirror-pref.json` of an older build, which saved a learned primary host. This
/// build never reads it. Best effort: an error is ignored.
pub fn remove_old_pref() {
    #[cfg(not(test))]
    {
        if let Some(path) = crate::platform::cache_dir().map(|d| d.join(PREF_FILE)) {
            remove_pref_file(&path);
        }
    }
}

/// Deletes the file at `path` if it is there; any error is ignored.
fn remove_pref_file(path: &Path) {
    let _ = fs::remove_file(path);
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    const OWN: &str = "https://razdor.indicozy.dev/hub/pages/razdor-community/releases.json";
    const OWN2: &str = "https://razdor.indicozy.dev/hub/indicozy/razdor/releases/download/v1/razdor-1-linux";
    const GH: &str = "https://api.github.com/repos/indicozy/razdor/releases?per_page=30";
    const GH2: &str = "https://github.com/indicozy/razdor-community/releases/download/game-cu-1.2/discord-times-cu.zip";
    const OTHER: &str = "https://other.example/x.json";

    #[test]
    fn the_first_answer_wins_and_later_addresses_are_not_asked() {
        let asked = RefCell::new(Vec::new());
        let got = first_ok("test", &["a", "b", "c"], |a| {
            asked.borrow_mut().push(a.to_string());
            if a == "a" { Err("connection refused".into()) } else { Ok(a.to_uppercase()) }
        });
        assert_eq!(got, Ok("B".to_string()));
        assert_eq!(asked.borrow().as_slice(), &["a", "b"], "c is never asked");
    }

    #[test]
    fn every_fallback_reason_moves_on_and_the_last_reason_is_the_error() {
        let reasons = ["curl: (6) could not resolve", "HTTP 404", "stalled", "reply: expected value at line 1", "size is wrong"];
        let addresses = ["a1", "a2", "a3", "a4", "a5"];
        let asked = RefCell::new(0usize);
        let got: Result<(), String> = first_ok("test", &addresses, |_| {
            let n = *asked.borrow();
            *asked.borrow_mut() += 1;
            Err(reasons[n].to_string())
        });
        assert_eq!(*asked.borrow(), 5, "every address is tried");
        assert_eq!(got, Err("size is wrong".to_string()));
    }

    #[test]
    fn the_small_lists_ask_the_own_server_first_and_the_game_asks_github_first() {
        assert_eq!(UPDATE_FEED[0], "https://razdor.indicozy.dev/hub/pages/razdor-community/releases.json", "the own copy first");
        assert!(UPDATE_FEED[1].starts_with("https://api.github.com/"), "the API is the fallback");
        assert_eq!(UPDATE_FEED.len(), 2, "the dead Pages copy is dropped");
        assert!(HUB[0].starts_with("https://razdor.indicozy.dev/hub/"), "the own catalog first");
        assert!(HUB[1].starts_with("https://github.com/"));
        assert_eq!(HUB[1], crate::hub::DEFAULT_SOURCE);
        assert!(GAME[0].starts_with("https://github.com/"));
        assert!(GAME[1].starts_with("https://razdor.indicozy.dev/hub/"));
        for list in [&UPDATE_FEED[..], &HUB[..], &GAME[..]] {
            assert!(list.iter().all(|u| !u.contains("gitverse")), "no GitVerse address is built in");
        }
    }

    #[test]
    fn each_address_belongs_to_its_host_and_others_to_none() {
        assert_eq!(Host::of(OWN), Some(Host::Own));
        assert_eq!(Host::of(OWN2), Some(Host::Own));
        assert_eq!(Host::of(GH), Some(Host::GitHub));
        assert_eq!(Host::of(GH2), Some(Host::GitHub));
        assert_eq!(Host::of("https://indicozy.github.io/razdor/config.json"), Some(Host::GitHub));
        assert_eq!(Host::of("https://objects.githubusercontent.com/x"), Some(Host::GitHub));
        assert_eq!(Host::of("https://release-assets.githubusercontent.com/x"), Some(Host::GitHub));
        assert_eq!(Host::of("https://RAZDOR.indicozy.dev:443/hub/x"), Some(Host::Own), "the host is not case sensitive");
        assert_eq!(Host::of("https://razdor.indicozy.dev/api/v1/telemetry"), None, "the API has no mirror pauses");
        assert_eq!(Host::of("https://razdor.indicozy.dev/hubx/x"), None, "only the /hub/ paths");
        assert_eq!(Host::of("https://razdor.indicozy.dev.evil.example/hub/x"), None);
        assert_eq!(Host::of(OTHER), None);
        assert_eq!(Host::of("http://indicozy.github.io/x"), None, "https only");
        assert_eq!(Host::of("https://github.com.evil.example/x"), None);
        assert_eq!(Host::of("https://gitverse.ru/api/attachments/x"), None, "GitVerse is no mirror any more");
    }

    #[test]
    fn own_copy_and_github_copy_are_inverse_and_only_for_the_owners_repos() {
        let gh = "https://github.com/indicozy/razdor-community/releases/latest/download/index.json";
        let own = "https://razdor.indicozy.dev/hub/indicozy/razdor-community/releases/latest/download/index.json";
        assert_eq!(own_copy(gh).as_deref(), Some(own));
        assert_eq!(github_copy(own).as_deref(), Some(gh));
        let pages = "https://indicozy.github.io/razdor/config.json";
        let own_pages = "https://razdor.indicozy.dev/hub/pages/razdor/config.json";
        assert_eq!(own_copy(pages).as_deref(), Some(own_pages));
        assert_eq!(github_copy(own_pages).as_deref(), Some(pages));
        assert_eq!(own_copy("https://github.com/someone/razdor/x"), None, "another owner has no own copy");
        assert_eq!(own_copy("https://github.com/indicozy/other/x"), None, "another repo has no own copy");
        assert_eq!(own_copy("https://api.github.com/repos/indicozy/razdor/releases"), None, "the API has no own copy");
        assert_eq!(github_copy("https://razdor.indicozy.dev/hub/someone/razdor/x"), None);
        assert_eq!(github_copy("https://razdor.indicozy.dev/api/x"), None);
        assert_eq!(own_copy(OWN), None, "an own address is not a GitHub one");
    }

    #[test]
    fn expand_puts_the_preferred_copy_first_and_the_other_after_it() {
        let gh = "https://github.com/indicozy/razdor/releases/download/v1.6.0/razdor-1.6.0-linux";
        let own = "https://razdor.indicozy.dev/hub/indicozy/razdor/releases/download/v1.6.0/razdor-1.6.0-linux";
        assert_eq!(expand(gh, Prefer::GitHub), vec![gh.to_string(), own.to_string()]);
        assert_eq!(expand(gh, Prefer::Own), vec![own.to_string(), gh.to_string()]);
        assert_eq!(expand(own, Prefer::GitHub), vec![gh.to_string(), own.to_string()], "an own address is tried as its GitHub copy first");
        assert_eq!(expand(own, Prefer::Own), vec![own.to_string(), gh.to_string()], "an own address keeps its own copy first");
        assert_eq!(expand(OTHER, Prefer::Own), vec![OTHER.to_string()], "any other address is alone");
        assert_eq!(expand(OTHER, Prefer::GitHub), vec![OTHER.to_string()], "any other address is alone");
        assert_eq!(expand(GH, Prefer::Own), vec![GH.to_string()], "an API address has no copy");
        assert_eq!(expand(GH, Prefer::GitHub), vec![GH.to_string()], "an API address has no copy");
    }

    #[test]
    fn the_own_host_has_ten_second_timeouts_and_others_thirty() {
        assert_eq!(stall_seconds(OWN), 10);
        assert_eq!(stall_seconds(GH), 30);
        assert_eq!(stall_seconds(OTHER), 30);
    }

    #[test]
    fn a_stalled_own_host_is_paused_for_a_minute_and_a_github_stall_changes_nothing() {
        let now = Instant::now();
        let mut pauses = Pauses::default();
        pauses.stalled(Host::Own, now);
        assert_eq!(pauses.remaining(Host::Own, now), OWN_STALL_PAUSE);
        assert_eq!(pauses.remaining(Host::GitHub, now), Duration::ZERO, "GitHub is not held back");
        assert_eq!(pauses.throttled(Host::Own, now, None, 0.5), Duration::from_secs(2), "a stall does not raise the throttle level");
        pauses.answered(Host::Own);
        assert_eq!(pauses.remaining(Host::Own, now), Duration::ZERO);
    }

    #[test]
    fn an_api_throttle_does_not_pause_the_mirror() {
        let now = Instant::now();
        let mut pauses = Pauses::default();
        let api = "https://razdor.indicozy.dev/api/v1/telemetry";
        assert_eq!(Host::of(api), None);
        pauses.throttled(Host::GitHub, now, Some(5), 0.5);
        assert_eq!(pauses.remaining(Host::Own, now), Duration::ZERO, "the own host is not paused by a GitHub throttle");
    }

    #[test]
    fn the_java_side_reply_gives_its_status_and_retry_after() {
        assert_eq!(http_reply("HTTP 429 retry-after 30"), Some((429, Some(30))));
        assert_eq!(http_reply("HTTP 503"), Some((503, None)));
        assert_eq!(http_reply("HTTP 429 retry-after Wed, 21 Oct 2026 07:28:00 GMT"), Some((429, None)), "a date is no number of seconds");
        assert_eq!(http_reply("206 1234"), None);
        assert_eq!(http_reply("stalled: timeout"), None);
    }

    #[test]
    fn a_throttle_is_recognised_in_every_words_it_comes_in() {
        for why in ["HTTP 429", "the server answered HTTP 503 to a range request", "the server refused the file (HTTP 429)", "curl: (22) The requested URL returned error: 429"] {
            assert!(is_throttle(why), "{why}");
        }
        for why in ["stalled", "HTTP 404", "HTTP 4290", "reply: expected value at line 1", "curl: (6) could not resolve"] {
            assert!(!is_throttle(why), "{why}");
        }
    }

    #[test]
    fn a_throttled_host_is_held_last_and_the_others_keep_their_order() {
        let list = [OWN, GH, OTHER, OWN2];
        let held = |u: &str| Host::of(u) == Some(Host::Own);
        assert_eq!(held_last_by(list.to_vec(), held), vec![GH, OTHER, OWN, OWN2]);
        assert_eq!(held_last_by(list.to_vec(), |_| false), list.to_vec(), "nothing held: the list as it is");
    }

    #[test]
    fn a_pause_is_shared_by_one_host_grows_without_a_retry_after_and_is_reset_by_an_answer() {
        let now = Instant::now();
        let mut pauses = Pauses::default();
        let first = pauses.throttled(Host::Own, now, None, 0.5);
        assert_eq!(first, Duration::from_secs(2), "no Retry-After: 2 s at the middle of the jitter");
        let second = pauses.throttled(Host::Own, now, None, 0.5);
        assert_eq!(second, Duration::from_secs(4), "the next throttle in a row is longer");
        assert_eq!(pauses.remaining(Host::Own, now), Duration::from_secs(4), "one pause for the whole host");
        assert_eq!(pauses.remaining(Host::GitHub, now), Duration::ZERO, "another host is not held back");
        assert_eq!(pauses.throttled(Host::Own, now, Some(7), 0.5), Duration::from_secs(7), "Retry-After is honoured");
        assert_eq!(pauses.throttled(Host::Own, now, Some(999), 0.5), Duration::from_secs(60), "and capped");
        pauses.answered(Host::Own);
        assert_eq!(pauses.remaining(Host::Own, now), Duration::ZERO);
        assert_eq!(pauses.throttled(Host::Own, now, None, 0.5), Duration::from_secs(2), "the level starts again");
    }

    #[test]
    fn the_jitter_keeps_a_pause_within_75_to_125_percent() {
        let now = Instant::now();
        let low = Pauses::default().throttled(Host::GitHub, now, Some(20), 0.0);
        let high = Pauses::default().throttled(Host::GitHub, now, Some(20), 1.0);
        assert_eq!(low, Duration::from_secs(15));
        assert_eq!(high, Duration::from_secs(25));
        let long = Pauses::default().throttled(Host::GitHub, now, None, 1.0);
        assert!(long <= Duration::from_secs(75), "the cap holds with the jitter: {long:?}");
    }

    #[test]
    fn retrying_tries_again_after_a_throttle_only_and_gives_up_at_the_limit() {
        let calls = RefCell::new(0u32);
        let got = retrying("test", || {
            *calls.borrow_mut() += 1;
            if *calls.borrow() == 1 { Err("HTTP 503".to_string()) } else { Ok(5) }
        });
        assert_eq!(got, Ok(5));
        assert_eq!(*calls.borrow(), 2);

        let calls = RefCell::new(0u32);
        let got: Result<(), String> = retrying("test", || {
            *calls.borrow_mut() += 1;
            Err("HTTP 429".to_string())
        });
        assert_eq!(got, Err("HTTP 429".to_string()));
        assert_eq!(*calls.borrow(), 1 + THROTTLE_RETRIES, "the first try and the retries");

        let calls = RefCell::new(0u32);
        let got: Result<(), String> = retrying("test", || {
            *calls.borrow_mut() += 1;
            Err("stalled".to_string())
        });
        assert_eq!(got, Err("stalled".to_string()));
        assert_eq!(*calls.borrow(), 1, "a stall is not retried here");
    }

    #[test]
    fn the_order_is_the_configs_whatever_came_before() {
        let list = [GH, OWN, OTHER, GH2, OWN2];
        assert_eq!(order(&list), list.to_vec(), "the config's order: no learned primary");
        let owned: Vec<String> = list.iter().map(|s| s.to_string()).collect();
        assert_eq!(ordered_owned(&owned), owned, "the owned list is ordered the same");
    }

    #[test]
    fn a_github_failure_in_one_request_does_not_change_the_next_requests_order() {
        let list = [GH, OWN];
        let got = first_ok("test", &list, |url| if url == GH { Err("stalled".into()) } else { Ok(9) });
        assert_eq!(got, Ok(9), "the own server answers this request as its fallback");
        let asked = RefCell::new(Vec::new());
        let got = first_ok("test", &list, |url| {
            asked.borrow_mut().push(url.to_string());
            Ok(10)
        });
        assert_eq!(got, Ok(10));
        assert_eq!(asked.borrow().as_slice(), &[GH], "the next request asks GitHub first and stops there");
    }

    #[test]
    fn a_throttled_host_goes_last_while_its_pause_lasts_and_the_rest_keep_their_order() {
        let now = Instant::now();
        let mut pauses = Pauses::default();
        pauses.throttled(Host::GitHub, now, Some(30), 0.5);
        let held = |u: &str| Host::of(u).is_some_and(|h| !pauses.remaining(h, now).is_zero());
        let list = [GH, OWN, OTHER, GH2, OWN2];
        assert_eq!(held_last_by(list.to_vec(), held), vec![OWN, OTHER, OWN2, GH, GH2], "GitHub is paused: last, in its order");
        pauses.answered(Host::GitHub);
        let held = |u: &str| Host::of(u).is_some_and(|h| !pauses.remaining(h, now).is_zero());
        assert_eq!(held_last_by(list.to_vec(), held), list.to_vec(), "the answer ends the pause: GitHub first again");
    }

    #[test]
    fn the_last_address_has_no_speed_floor_and_every_other_one_has_the_limit() {
        assert_eq!(speed_floor(0, 1), None, "a single address is the last one");
        assert_eq!(speed_floor(0, 2), Some(SLOW_BYTES_PER_SEC));
        assert_eq!(speed_floor(1, 2), None, "the last host never gets the limit");
        assert_eq!((0..3).map(|i| speed_floor(i, 3)).collect::<Vec<_>>(), [Some(SLOW_BYTES_PER_SEC), Some(SLOW_BYTES_PER_SEC), None]);
        assert_eq!(SLOW_BYTES_PER_SEC, 200 * 1024, "owner, 2026-11-30: 200 KB/s");
        assert_eq!(SLOW_SECONDS, 20);
    }

    #[test]
    fn the_floor_of_one_connection_is_the_floor_divided_by_the_pieces_and_never_under_a_byte() {
        assert_eq!(per_connection(SLOW_BYTES_PER_SEC, 8), 25 * 1024, "eight pieces share the floor");
        assert_eq!(per_connection(SLOW_BYTES_PER_SEC, 1), SLOW_BYTES_PER_SEC, "one stream has all of it");
        assert_eq!(per_connection(5, 8), 1, "at least one byte a second");
        assert_eq!(per_connection(SLOW_BYTES_PER_SEC, 0), SLOW_BYTES_PER_SEC, "no pieces counts as one");
    }

    #[test]
    fn a_slow_host_goes_last_for_ten_minutes_and_nothing_waits_for_it() {
        let now = Instant::now();
        let mut pauses = Pauses::default();
        pauses.slowed(Host::GitHub, now);
        assert!(pauses.held(Host::GitHub, now), "held last at once");
        assert!(pauses.held(Host::GitHub, now + SLOW_PAUSE - Duration::from_secs(1)));
        assert!(!pauses.held(Host::GitHub, now + SLOW_PAUSE), "the ten minutes are over");
        assert_eq!(pauses.remaining(Host::GitHub, now), Duration::ZERO, "a request is not made to wait");
        assert!(!pauses.held(Host::Own, now), "the other host is not held");
        pauses.answered(Host::GitHub);
        assert!(pauses.held(Host::GitHub, now), "an answer does not end a slow hold, only the time does");
        let held = |u: &str| Host::of(u).is_some_and(|h| pauses.held(h, now));
        assert_eq!(held_last_by(vec![GH, OWN, GH2], held), vec![OWN, GH, GH2], "GitHub last, in its order");
    }

    #[test]
    fn a_slow_own_host_is_held_last_too_and_a_later_slow_abort_extends_it() {
        let now = Instant::now();
        let mut pauses = Pauses::default();
        pauses.slowed(Host::Own, now);
        pauses.slowed(Host::Own, now + Duration::from_secs(300));
        assert!(pauses.held(Host::Own, now + SLOW_PAUSE), "the second abort counts from its own time");
        assert!(!pauses.held(Host::Own, now + SLOW_PAUSE + Duration::from_secs(300)));
    }

    #[test]
    fn a_leftover_saved_primary_is_deleted_and_a_missing_one_is_no_error() {
        let dir = std::env::temp_dir().join(format!("razdor-mirror-old-pref-{}", std::process::id()));
        let _ = fs::create_dir_all(&dir);
        let path = dir.join(PREF_FILE);
        fs::write(&path, br#"{"host":"github","since":1763000000,"order":2}"#).unwrap();
        remove_pref_file(&path);
        assert!(!path.exists(), "the old file is removed");
        remove_pref_file(&path);
        let _ = fs::remove_dir_all(&dir);
    }

}
