//! The analytics endpoints (`2026-11-22-analytics-design.md`): the daily ping, play events, the
//! performance report, crash reports and their saves, battle records, the verifier's verdicts and
//! «Удалить мои данные». Every ingest goes through [`admit`] (IP gate, JSON or frame, the install's
//! gate), then [`typed`] (decode and validate, refusals counted), then its own limits, then the store.

use std::collections::HashMap;
use std::net::IpAddr;

use axum::body::Bytes;
use axum::extract::{Path, Query, State};
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use razdor_wire::analytics::{
    BattleUpload, CrashReport, CrashSaveHeader, Event, EventBatch, EventKind, InstallDelete, Outcome, Ping,
    LinkOut, PerfReport, Verdict,
};
use razdor_wire::{frame, limits, Ack, InstallId, Validate};
use rusqlite::types::Value as SqlValue;
use rusqlite::{params, OptionalExtension};
use serde::de::DeserializeOwned;
use serde::Deserialize;
use serde_json::Value;

use crate::abuse;
use crate::admin;
use crate::budget;
use crate::civil;
use crate::files::{self, BATTLES, CRASHES};
use crate::geo;
use crate::http::{client_ip, json, release_ok, ApiError, Peer};
use crate::state::{sha256_hex, AppState};

/// The event kinds this server knows. An unknown kind from a newer client is skipped and counted.
const KNOWN_KINDS: [&str; 8] = [
    "session_start",
    "session_end",
    "map_start",
    "progress",
    "map_end",
    "older_save_loaded",
    "settings_changed",
    "ui_counters",
];

/// A request that passed the gates: its JSON (or frame header), its install, and a framed body's bytes.
pub struct Admitted<'a> {
    pub value: Value,
    pub install: String,
    pub rest: &'a [u8],
}

pub fn ip_of(st: &AppState, headers: &HeaderMap, peer: Peer) -> IpAddr {
    client_ip(st, headers, peer.0)
}

/// The gates every analytics write passes: the IP's, the body's shape, the install's.
/// `allow_banned` is for «Удалить мои данные» only.
pub async fn admit<'a>(
    st: &AppState,
    ip: IpAddr,
    body: &'a [u8],
    framed: bool,
    allow_banned: bool,
) -> Result<Admitted<'a>, ApiError> {
    abuse::ip_gate(st, ip).await?;
    let parsed: Option<(Value, &'a [u8])> = if framed {
        frame::decode::<Value>(body).ok()
    } else {
        serde_json::from_slice::<Value>(body).ok().map(|v| (v, &body[body.len()..]))
    };
    let Some((value, rest)) = parsed else {
        let msg = if framed { "not a framed body" } else { "not JSON" };
        return Err(abuse::junk(st, ip, msg).await);
    };
    let install = value
        .get("install_id")
        .and_then(Value::as_str)
        .filter(|s| InstallId::parse(s).is_ok())
        .map(str::to_string);
    let Some(install) = install else {
        return Err(abuse::junk(st, ip, "no valid install id").await);
    };
    abuse::install_gate(st, &install, allow_banned).await?;
    Ok(Admitted { value, install, rest })
}

/// Decodes and validates. A refusal is counted against the install (and may ban it).
pub async fn typed<T>(st: &AppState, install: &str, value: Value, items: u32) -> Result<T, ApiError>
where
    T: DeserializeOwned + Validate,
{
    let parsed = serde_json::from_value::<T>(value).map_err(|e| e.to_string()).and_then(|t| {
        t.validate().map(|()| t).map_err(|e| e.to_string())
    });
    match parsed {
        Ok(t) => Ok(t),
        Err(msg) => Err(abuse::reject(st, install, items, msg).await),
    }
}

/// The release check: `X.Y.Z` (or the configured list).
pub async fn release(st: &AppState, install: &str, version: &str) -> Result<(), ApiError> {
    if release_ok(version, &st.cfg.allowed_versions) {
        Ok(())
    } else {
        Err(abuse::reject(st, install, 1, format!("not a release version: {version}")).await)
    }
}

/// The answer of a stored write: its id, when it made one.
fn stored(id: Option<String>) -> Response {
    json(&Ack { id, ok: false })
}

fn name_of<T: serde::Serialize>(v: &T) -> String {
    serde_json::to_value(v).ok().and_then(|v| v.as_str().map(str::to_string)).unwrap_or_default()
}

fn outcome_name(o: Outcome) -> &'static str {
    match o {
        Outcome::Win => "win",
        Outcome::Loss => "loss",
        Outcome::Abandoned => "abandoned",
    }
}

/// The denormalized columns of one event: its kind, map, outcome and last screen.
fn columns(kind: &EventKind) -> (&'static str, String, String, String) {
    let none = String::new;
    match kind {
        EventKind::SessionStart { .. } => ("session_start", none(), none(), none()),
        EventKind::SessionEnd { .. } => ("session_end", none(), none(), none()),
        EventKind::MapStart { map, .. } => ("map_start", map.clone(), none(), none()),
        EventKind::Progress { .. } => ("progress", none(), none(), none()),
        EventKind::MapEnd { map, outcome, last_screen, .. } => {
            ("map_end", map.clone(), outcome_name(*outcome).to_string(), last_screen.clone())
        }
        EventKind::OlderSaveLoaded { .. } => ("older_save_loaded", none(), none(), none()),
        EventKind::SettingsChanged { .. } => ("settings_changed", none(), none(), none()),
        EventKind::UiCounters { .. } => ("ui_counters", none(), none(), none()),
    }
}

#[derive(Deserialize)]
struct RawBatch {
    schema: u32,
    razdor: String,
    events: Vec<Value>,
}

/// A gross volume is this many times the honest limit before an install is banned (a 429 below it).
pub const BAN_FACTOR: i64 = 20;
/// How far back a ping's claimed UTC day may be (a client's queue keeps a few weeks of days).
pub const PING_MAX_AGE_DAYS: i64 = 60;

/// The volume that bans: `BAN_FACTOR` times the honest limit, counted over refusals in the hour.
fn gross(limit: i64) -> u32 {
    u32::try_from(limit * BAN_FACTOR).unwrap_or(u32::MAX)
}

enum PingOutcome {
    Duplicate,
    Stored,
    Over,
}

/// `POST /v1/ping`: the daily ping, one per install and UTC day. Over the limit of the last day: 429.
pub async fn ping(
    State(st): State<AppState>,
    peer: Peer,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, ApiError> {
    let ip = ip_of(&st, &headers, peer);
    // The address is used for this lookup only: the country is stored, the address is not.
    let country = st.geo.as_ref().map_or_else(|| geo::UNKNOWN.to_string(), |g| g.country(ip));
    let adm = admit(&st, ip, &body, false, false).await?;
    let p: Ping = typed(&st, &adm.install, adm.value, 1).await?;
    release(&st, &adm.install, &p.razdor).await?;
    let now = st.clock.now();
    let today = civil::day_of(now);
    // The UTC day the client claims (a backlog sends old days). Without it (old clients), today.
    let day = p.day.unwrap_or(today);
    if day > today + 1 || day < today - PING_MAX_AGE_DAYS {
        // Plain 400, no strike: an honest client with a stale queue must not be banned for it.
        return Err(ApiError::BadRequest("the ping's day is outside the accepted window".into()));
    }
    let limit = i64::from(st.cfg.limits.pings_per_day);
    let install = adm.install.clone();
    let outcome = st
        .stats
        .call(move |c| {
            // One ping per install and UTC day: a re-send of a stored day is the same ping.
            let dup: i64 = c.query_row(
                "SELECT COUNT(*) FROM pings WHERE install_id = ?1 AND day = ?2",
                params![install, day],
                |r| r.get(0),
            )?;
            if dup > 0 {
                return Ok(PingOutcome::Duplicate);
            }
            let recent: i64 = c.query_row(
                "SELECT COUNT(*) FROM pings WHERE install_id = ?1 AND received_at > ?2 AND quarantined = 0",
                params![install, now - 86_400],
                |r| r.get(0),
            )?;
            if recent >= limit {
                return Ok(PingOutcome::Over);
            }
            c.execute(
                "INSERT INTO pings (install_id, day, received_at, razdor, platform, game, lang, country)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
                params![install, day, now, p.razdor, p.platform, p.game, p.lang, country],
            )?;
            Ok(PingOutcome::Stored)
        })
        .await?;
    match outcome {
        PingOutcome::Over => {
            if abuse::gross_refusals(&st, &adm.install, 1, gross(limit)) {
                abuse::ban_install(&st, &adm.install, "far more pings in a day than a player can send", now - 86_400)
                    .await?;
                return Err(ApiError::Silent);
            }
            Err(ApiError::Limited(civil::secs_to_next_day(now)))
        }
        PingOutcome::Duplicate | PingOutcome::Stored => {
            abuse::tally(&st, &adm.install, 1, 0, false).await?;
            Ok(stored(None))
        }
    }
}

/// `POST /v1/out`: a click on a link to an outside site, from the game or the site. Anonymous: no
/// install id, no key, no consent needed, and no address is stored. The body is JSON whatever its
/// Content-Type. A hit past the per-IP daily cap is answered and not counted.
pub async fn out(State(st): State<AppState>, peer: Peer, headers: HeaderMap, body: Bytes) -> Result<Response, ApiError> {
    let ip = ip_of(&st, &headers, peer);
    abuse::ip_gate(&st, ip).await?;
    let v: LinkOut = serde_json::from_slice(&body)
        .map_err(|_| ApiError::BadRequest("the link-out body is not a JSON link-out".into()))?;
    v.validate().map_err(|e| ApiError::BadRequest(e.to_string()))?;
    let now = st.clock.now();
    let today = civil::day_of(now);
    // The day the client claims, kept to the last week; without it, today.
    let day = v.day.map_or(today, |d| d.clamp(today - 7, today));
    if !abuse::out_counts(&st, ip, today) {
        return Ok(StatusCode::NO_CONTENT.into_response());
    }
    let first = i64::from(v.first);
    st.stats
        .call(move |c| {
            c.execute(
                "INSERT INTO daily_out (day, link, src, clicks, firsts) VALUES (?1, ?2, ?3, 1, ?4)
                 ON CONFLICT (day, link, src) DO UPDATE SET clicks = clicks + 1, firsts = firsts + excluded.firsts",
                params![day, v.link, v.from, first],
            )?;
            Ok(())
        })
        .await?;
    Ok(StatusCode::NO_CONTENT.into_response())
}

/// `POST /v1/events`: a batch of play events. Each event is decoded alone: an unknown kind is
/// skipped (and counted in the answer), an invalid one is dropped and counted against the install.
pub async fn events(
    State(st): State<AppState>,
    peer: Peer,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, ApiError> {
    let adm = admit(&st, ip_of(&st, &headers, peer), &body, false, false).await?;
    let raw: RawBatch = match serde_json::from_value(adm.value) {
        Ok(r) => r,
        Err(e) => return Err(abuse::reject(&st, &adm.install, 1, format!("json: {e}")).await),
    };
    if raw.events.len() > limits::MAX_EVENTS_PER_BATCH {
        return Err(abuse::reject(&st, &adm.install, 1, "more events than a batch takes".into()).await);
    }
    let install_id = InstallId::parse(&adm.install).map_err(|e| ApiError::Internal(e.to_string()))?;
    let header = EventBatch { schema: raw.schema, install_id, razdor: raw.razdor.clone(), events: Vec::new() };
    if let Err(e) = header.validate() {
        return Err(abuse::reject(&st, &adm.install, 1, e.to_string()).await);
    }
    release(&st, &adm.install, &raw.razdor).await?;
    budget::analytics_gate(&st)?;

    let mut events: Vec<Event> = Vec::with_capacity(raw.events.len());
    let mut skipped = 0u32;
    let mut invalid = 0u32;
    for v in raw.events {
        let unknown = v.get("kind").and_then(Value::as_str).is_some_and(|k| !KNOWN_KINDS.contains(&k));
        if unknown {
            skipped += 1;
            continue;
        }
        match serde_json::from_value::<Event>(v) {
            Ok(e) if e.validate().is_ok() => events.push(e),
            _ => invalid += 1,
        }
    }
    let stored_n = events.len() as u32;
    let now = st.clock.now();
    let limit = i64::from(st.cfg.limits.events_per_hour);
    let install = adm.install.clone();
    let recent = st
        .stats
        .call(move |c| {
            let n: i64 = c.query_row(
                "SELECT COUNT(*) FROM events WHERE install_id = ?1 AND received_at > ?2 AND quarantined = 0",
                params![install, now - 3600],
                |r| r.get(0),
            )?;
            Ok(n)
        })
        .await?;
    // Over the hour's limit: refused with 429 (the client keeps the batch and retries); banned only at a
    // gross volume (a backlog sent after an outage is slow, not a bot).
    if recent + i64::from(stored_n) > limit {
        if abuse::gross_refusals(&st, &adm.install, stored_n.max(1), gross(limit)) {
            abuse::ban_install(&st, &adm.install, "far more events in an hour than a player can play", now - 3600)
                .await?;
            return Err(ApiError::Silent);
        }
        // The hour's window is rolling: its end is not known here, so the client gets the usual minute.
        return Err(ApiError::Limited(60));
    }
    abuse::tally(&st, &adm.install, stored_n, invalid, false).await?;

    let install = adm.install.clone();
    let razdor = raw.razdor;
    st.stats
        .call(move |c| {
            let tx = c.transaction()?;
            for e in &events {
                let (kind, map, outcome, last_screen) = columns(&e.kind);
                let payload = serde_json::to_string(e).map_err(|err| ApiError::Internal(err.to_string()))?;
                tx.execute(
                    "INSERT INTO events (install_id, received_at, day, razdor, kind, map, outcome, last_screen, payload)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
                    params![install, now, civil::day_of(now), razdor, kind, map, outcome, last_screen, payload],
                )?;
            }
            tx.commit()?;
            Ok(())
        })
        .await?;
    Ok(json(&serde_json::json!({ "stored": stored_n, "skipped": skipped, "invalid": invalid })))
}

/// Rows `install` stored today in `table` (`crashes` or `perf`): the per-day caps count them.
async fn stored_today(st: &AppState, table: &'static str, install: &str) -> Result<i64, ApiError> {
    let install = install.to_string();
    let day = civil::day_of(st.clock.now());
    st.stats
        .call(move |c| {
            let n: i64 = c.query_row(
                &format!("SELECT COUNT(*) FROM {table} WHERE install_id = ?1 AND day = ?2"),
                params![install, day],
                |r| r.get(0),
            )?;
            Ok(n)
        })
        .await
}

/// `POST /v1/perf`: the device, the settings and the frames of one session.
pub async fn perf(
    State(st): State<AppState>,
    peer: Peer,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, ApiError> {
    let adm = admit(&st, ip_of(&st, &headers, peer), &body, false, false).await?;
    let p: PerfReport = typed(&st, &adm.install, adm.value, 1).await?;
    release(&st, &adm.install, &p.razdor).await?;
    // Over the day's cap: 429, no strike and no ban (the client keeps the report).
    if stored_today(&st, "perf", &adm.install).await? >= i64::from(st.cfg.limits.perf_per_day) {
        return Err(ApiError::Limited(civil::secs_to_next_day(st.clock.now())));
    }
    budget::analytics_gate(&st)?;
    let n = p.screens.len().max(1) as f32;
    let median = p.screens.iter().map(|s| s.median_ms).sum::<f32>() / n;
    let p99 = p.screens.iter().map(|s| s.p99_ms).sum::<f32>() / n;
    let screen = format!("{}x{}", p.device.screen_w, p.device.screen_h);
    let gpu = p.device.gpu.clone();
    let phone = p.device.phone.clone().unwrap_or_default();
    let payload = serde_json::to_string(&p).map_err(|e| ApiError::Internal(e.to_string()))?;
    let now = st.clock.now();
    let install = adm.install.clone();
    st.stats
        .call(move |c| {
            c.execute(
                "INSERT INTO perf (install_id, received_at, day, razdor, gpu, phone, screen, median_ms, p99_ms, payload)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
                params![install, now, civil::day_of(now), p.razdor, gpu, phone, screen, median, p99, payload],
            )?;
            Ok(())
        })
        .await?;
    abuse::tally(&st, &adm.install, 1, 0, false).await?;
    Ok(stored(None))
}

/// The panic's location and message, for grouping: `panicked at <loc>` and the line after it.
pub fn panic_key(text: &str) -> (String, String) {
    let lines: Vec<&str> = text.lines().collect();
    let (loc, msg) = match lines.iter().position(|l| l.contains("panicked at")) {
        Some(i) => {
            let loc = lines[i].split("panicked at").nth(1).unwrap_or("").trim().trim_end_matches(':');
            let msg = lines.get(i + 1).map(|s| s.trim()).unwrap_or("");
            (loc.to_string(), msg.to_string())
        }
        None => (String::new(), lines.first().map(|s| s.trim()).unwrap_or("").to_string()),
    };
    (loc.chars().take(200).collect(), msg.chars().take(300).collect())
}

/// Whether a panic follows another one, so its location and message name the secondary panic and not the
/// cause (backlog 1728): an abort through an `extern` function (`panic in a function that cannot unwind`),
/// or miniquad's Android `SendError` (`android.rs`).
pub fn is_secondary(loc: &str, msg: &str) -> bool {
    msg.starts_with("panic in a function that cannot unwind")
        || (loc.contains("android.rs") && (loc.contains("SendError") || msg.contains("SendError")))
}

/// The text of a report before its later panics (`later panic:` sections after the first one).
fn first_part(text: &str) -> &str {
    text.split("later panic:").next().unwrap_or(text)
}

/// A `PANIC in thread '…' at LOC: MSG` line (the game's panic hook) as (loc, msg).
fn parse_panic_line(line: &str) -> Option<(String, String)> {
    let rest = line.split("PANIC in thread '").nth(1)?;
    let (loc, msg) = rest.split_once("' at ")?.1.split_once(": ")?;
    Some((loc.trim().to_string(), msg.trim().to_string()))
}

/// The group of a crash report (backlog 1728): the first panic of its log, then of its panic text (both
/// before any later panic), that is not secondary. The panic text's own group when there is none, or when
/// it is not secondary.
pub fn crash_key(panic_text: &str, log: &[String]) -> (String, String) {
    let text = first_part(panic_text);
    let (loc, msg) = panic_key(text);
    if !is_secondary(&loc, &msg) {
        return (loc, msg);
    }
    let from_log = log.iter().flat_map(|entry| entry.lines()).filter_map(parse_panic_line);
    let from_text = text.lines().filter_map(parse_panic_line);
    match from_log.chain(from_text).find(|(l, m)| !is_secondary(l, m)) {
        Some((l, m)) => (l.chars().take(200).collect(), m.chars().take(300).collect()),
        None => (loc, msg),
    }
}

/// The (panic text, log) of a stored report file under `root`'s crash folder, for the re-key.
pub fn stored_report(root: &std::path::Path, file: &str) -> Option<(String, Vec<String>)> {
    let zst = std::fs::read(files::path(root, CRASHES, file)).ok()?;
    let json = files::unzstd(&zst).ok()?;
    let c: CrashReport = serde_json::from_slice(&json).ok()?;
    Some((c.panic_text, c.log))
}

/// The start-up re-key (backlog 1728): a row whose group is secondary takes the group of its report's first
/// real panic. `report` gives the (panic text, log) of a row's stored report, or None when it cannot be read
/// (the row keeps its group). Touches only the secondary rows, so a second run changes nothing.
pub fn rekey_secondary(
    c: &rusqlite::Connection,
    report: impl Fn(&str) -> Option<(String, Vec<String>)>,
) -> rusqlite::Result<usize> {
    let rows: Vec<(String, String, String, String)> = c
        .prepare(
            "SELECT id, report_file, panic_loc, panic_msg FROM crashes
             WHERE panic_msg LIKE 'panic in a function that cannot unwind%'
                OR (panic_loc LIKE '%android.rs%' AND (panic_loc LIKE '%SendError%' OR panic_msg LIKE '%SendError%'))",
        )?
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?
        .collect::<rusqlite::Result<_>>()?;
    let mut moved = 0;
    for (id, file, loc, msg) in rows {
        if !is_secondary(&loc, &msg) {
            continue;
        }
        let Some((panic_text, log)) = report(&file) else { continue };
        let (new_loc, new_msg) = crash_key(&panic_text, &log);
        if (new_loc.as_str(), new_msg.as_str()) != (loc.as_str(), msg.as_str()) {
            c.execute(
                "UPDATE crashes SET panic_loc = ?2, panic_msg = ?3 WHERE id = ?1",
                params![id, new_loc, new_msg],
            )?;
            moved += 1;
        }
    }
    Ok(moved)
}

/// `POST /v1/crash`: a crash report. The server keeps its JSON as a zstd file and answers the id
/// the save upload refers to.
pub async fn crash(
    State(st): State<AppState>,
    peer: Peer,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, ApiError> {
    let adm = admit(&st, ip_of(&st, &headers, peer), &body, false, false).await?;
    let c: CrashReport = typed(&st, &adm.install, adm.value, 1).await?;
    release(&st, &adm.install, &c.razdor).await?;
    // Over the day's cap: 429, no strike and no ban.
    if stored_today(&st, "crashes", &adm.install).await? >= i64::from(st.cfg.limits.crash_per_day) {
        return Err(ApiError::Limited(civil::secs_to_next_day(st.clock.now())));
    }
    budget::analytics_gate(&st)?;
    let (loc, msg) = crash_key(&c.panic_text, &c.log);
    let id = files::new_id()?;
    let report = serde_json::to_vec(&c).map_err(|e| ApiError::Internal(e.to_string()))?;
    budget::analytics_gate(&st)?;
    let zst = files::zstd_blocking(report).await?;
    let file = format!("{id}.json.zst");
    write_blocking(&st, st.file(CRASHES, &file), zst).await?;
    let now = st.clock.now();
    let row = id.clone();
    let install = adm.install.clone();
    st.stats
        .call(move |conn| {
            conn.execute(
                "INSERT INTO crashes (id, install_id, received_at, day, razdor, platform, game, screen, panic_loc,
                 panic_msg, has_save, report_file) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)",
                params![
                    row,
                    install,
                    now,
                    civil::day_of(now),
                    c.razdor,
                    c.platform,
                    c.game,
                    c.screen,
                    loc,
                    msg,
                    c.has_save,
                    file
                ],
            )?;
            Ok(())
        })
        .await?;
    abuse::tally(&st, &adm.install, 1, 0, false).await?;
    Ok(stored(Some(id)))
}

/// `POST /v1/crash/save`: the save of a crash the player chose to send (framed).
pub async fn crash_save(
    State(st): State<AppState>,
    peer: Peer,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, ApiError> {
    let adm = admit(&st, ip_of(&st, &headers, peer), &body, true, false).await?;
    let h: CrashSaveHeader = typed(&st, &adm.install, adm.value, 1).await?;
    if adm.rest.len() as u64 != h.len {
        return Err(abuse::reject(&st, &adm.install, 1, "save length differs from its header".into()).await);
    }
    if sha256_hex(&[adm.rest]) != h.sha256 {
        return Err(abuse::reject(&st, &adm.install, 1, "save sha256 differs from its header".into()).await);
    }
    let install = adm.install.clone();
    let crash = h.crash_id.clone();
    let owned = st
        .stats
        .call({
            let (install, crash) = (install.clone(), crash.clone());
            move |c| {
                let found: Option<i64> = c
                    .query_row(
                        "SELECT 1 FROM crashes WHERE id = ?1 AND install_id = ?2",
                        params![crash, install],
                        |r| r.get(0),
                    )
                    .optional()?;
                Ok(found.is_some())
            }
        })
        .await?;
    if !owned {
        return Err(ApiError::NotFound("no such crash"));
    }
    budget::analytics_gate(&st)?;
    let zst = files::zstd_blocking(adm.rest.to_vec()).await?;
    let file = format!("{crash}.save.zst");
    write_blocking(&st, st.file(CRASHES, &file), zst).await?;
    let now = st.clock.now();
    st.stats
        .call(move |c| {
            c.execute(
                "UPDATE crashes SET has_save = 1, save_file = ?1, save_at = ?2 WHERE id = ?3",
                params![file, now, crash],
            )?;
            Ok(())
        })
        .await?;
    abuse::tally(&st, &adm.install, 1, 0, false).await?;
    Ok(stored(None))
}

/// `POST /v1/battles`: a battle record (framed: the header, then the record's bytes).
pub async fn battles(
    State(st): State<AppState>,
    peer: Peer,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, ApiError> {
    let adm = admit(&st, ip_of(&st, &headers, peer), &body, true, false).await?;
    let b: BattleUpload = typed(&st, &adm.install, adm.value, 1).await?;
    release(&st, &adm.install, &b.razdor).await?;
    if adm.rest.len() as u64 != b.record_len {
        return Err(abuse::reject(&st, &adm.install, 1, "record length differs from its header".into()).await);
    }
    if sha256_hex(&[adm.rest]) != b.record_sha256 {
        return Err(abuse::reject(&st, &adm.install, 1, "record sha256 differs from its header".into()).await);
    }
    let now = st.clock.now();
    let (started, ended) = (b.started_at as i64, b.ended_at as i64);
    let limit = i64::from(st.cfg.limits.battles_per_hour);
    let install = adm.install.clone();
    let record_sha = b.record_sha256.clone();
    let (same, recent, overlaps): (i64, i64, i64) = st
        .stats
        .call({
            let install = install.clone();
            move |c| {
                // A re-send of a stored record (the first answer was lost) is the same battle.
                let same = c.query_row(
                    "SELECT COUNT(*) FROM battles WHERE install_id = ?1 AND record_sha256 = ?2",
                    params![install, record_sha],
                    |r| r.get(0),
                )?;
                let recent = c.query_row(
                    "SELECT COUNT(*) FROM battles WHERE install_id = ?1 AND received_at > ?2 AND quarantined = 0",
                    params![install, now - 3600],
                    |r| r.get(0),
                )?;
                let overlaps = c.query_row(
                    "SELECT COUNT(*) FROM battles WHERE install_id = ?1 AND quarantined = 0
                     AND started_at < ?2 AND ended_at > ?3",
                    params![install, ended, started],
                    |r| r.get(0),
                )?;
                Ok((same, recent, overlaps))
            }
        })
        .await?;
    if same > 0 {
        return Ok(stored(None));
    }
    // Over the hour's limit: refused (429, the client keeps it and retries), banned only at a gross
    // volume no player reaches (a backlog sent after an outage is slow, not a bot).
    if recent + 1 > limit {
        if abuse::gross_refusals(&st, &install, 1, gross(limit)) {
            abuse::ban_install(&st, &install, "far more battles in an hour than a player can fight", now - 3600)
                .await?;
            return Err(ApiError::Silent);
        }
        return Err(ApiError::Limited(60));
    }
    // Overlapping in time: a copied game folder (one install id on two PCs) can make two real battles
    // overlap. The later one is refused (409, dropped by the client), not banned.
    if overlaps > 0 {
        return Err(ApiError::Conflict("overlaps a stored battle of this install".into()));
    }
    let id = files::new_id()?;
    let zst = files::zstd_blocking(adm.rest.to_vec()).await?;
    let file = format!("{id}.rec.zst");
    budget::analytics_gate(&st)?;
    write_blocking(&st, st.file(BATTLES, &file), zst).await?;
    let row = id.clone();
    let inserted = st
        .stats
        .call({
            let file = file.clone();
            move |c| {
                c.execute(
                    "INSERT INTO battles (id, install_id, received_at, day, started_at, ended_at, razdor, platform, game,
                     map, map_hash, mod_hash, rules, experiments, tags, winner, turns, player_losses, foe_losses,
                     record_sha256, record_len, file, \"commit\", ai_improved, ai_max, ai_max_guard)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19,
                     ?20, ?21, ?22, ?23, ?24, ?25, ?26)",
                    params![
                        row,
                        install,
                        now,
                        civil::day_of(now),
                        started,
                        ended,
                        b.razdor,
                        b.platform,
                        b.game,
                        b.map,
                        b.map_hash,
                        b.mod_hash,
                        b.rules as i64,
                        serde_json::to_string(&b.experiments).unwrap_or_default(),
                        serde_json::to_string(&b.tags).unwrap_or_default(),
                        name_of(&b.outcome.winner),
                        b.outcome.turns,
                        b.outcome.player_losses,
                        b.outcome.foe_losses,
                        b.record_sha256,
                        b.record_len as i64,
                        file,
                        b.commit,
                        b.ai.map(|a| i64::from(a.improved)),
                        b.ai.map(|a| i64::from(a.max)),
                        b.ai.map(|a| i64::from(a.max_guard))
                    ],
                )?;
                Ok(())
            }
        })
        .await;
    if let Err(e) = inserted {
        budget::remove(&st.budget, &st.file(BATTLES, &file));
        return Err(e);
    }
    abuse::tally(&st, &adm.install, 1, 0, false).await?;
    Ok(stored(Some(id)))
}

/// `POST /v1/verdicts` (admin token): the verifier's verdict on a battle.
pub async fn verdict(State(st): State<AppState>, headers: HeaderMap, body: Bytes) -> Result<Response, ApiError> {
    if !admin::token_ok(&st, &headers) {
        return Err(ApiError::Unauthorized("admin token"));
    }
    let v: Verdict = serde_json::from_slice(&body).map_err(|e| ApiError::BadRequest(e.to_string()))?;
    v.validate().map_err(|e| ApiError::BadRequest(e.to_string()))?;
    let kind = name_of(&v.kind);
    let reason = v.reason.clone();
    let battle = v.battle_id.clone();
    let n = st
        .stats
        .call(move |c| {
            Ok(c.execute(
                "UPDATE battles SET verdict = ?1, verdict_reason = ?2 WHERE id = ?3",
                params![kind, reason, battle],
            )?)
        })
        .await?;
    if n == 0 {
        return Err(ApiError::NotFound("no such battle"));
    }
    Ok(stored(None))
}

fn battle_meta(row: &rusqlite::Row<'_>) -> rusqlite::Result<Value> {
    Ok(serde_json::json!({
        "id": row.get::<_, String>(0)?,
        "game": row.get::<_, String>(1)?,
        "map": row.get::<_, String>(2)?,
        "map_hash": row.get::<_, String>(3)?,
        "mod_hash": row.get::<_, Option<String>>(4)?,
        "rules": row.get::<_, i64>(5)? as u64,
        "experiments": serde_json::from_str::<Value>(&row.get::<_, String>(6)?).unwrap_or(Value::Null),
        "tags": serde_json::from_str::<Value>(&row.get::<_, String>(7)?).unwrap_or(Value::Null),
        "winner": row.get::<_, String>(8)?,
        "turns": row.get::<_, u32>(9)?,
        "player_losses": row.get::<_, u32>(10)?,
        "foe_losses": row.get::<_, u32>(11)?,
        "started_at": row.get::<_, i64>(12)?,
        "ended_at": row.get::<_, i64>(13)?,
        "received_at": row.get::<_, i64>(14)?,
        "commit": row.get::<_, Option<String>>(15)?,
        "ai": match row.get::<_, Option<i64>>(16)? {
            Some(improved) => serde_json::json!({
                "improved": improved != 0,
                "max": row.get::<_, Option<i64>>(17)?.unwrap_or(0) != 0,
                "max_guard": row.get::<_, Option<i64>>(18)?.unwrap_or(0) != 0,
            }),
            None => Value::Null,
        },
    }))
}

const BATTLE_COLUMNS: &str = "id, game, map, map_hash, mod_hash, rules, experiments, tags, winner, turns,
     player_losses, foe_losses, started_at, ended_at, received_at, \"commit\", ai_improved, ai_max, ai_max_guard";

/// `GET /v1/battles/pending` (admin token): the battles the verifier has not judged yet.
pub async fn battles_pending(State(st): State<AppState>, headers: HeaderMap) -> Result<Response, ApiError> {
    if !admin::token_ok(&st, &headers) {
        return Err(ApiError::Unauthorized("admin token"));
    }
    let rows = st
        .stats
        .read(|c| {
            let mut s = c.prepare(&format!(
                "SELECT {BATTLE_COLUMNS} FROM battles WHERE verdict IS NULL AND quarantined = 0
                 ORDER BY received_at LIMIT 200"
            ))?;
            let rows = s.query_map([], battle_meta)?.collect::<Result<Vec<Value>, _>>()?;
            Ok(rows)
        })
        .await?;
    Ok(json(&rows))
}

/// One row of `GET /v1/battles`: [`battle_meta`] plus the sender's install, build, platform, verdict and
/// record length. A separate mapper, so `battle_meta` (pending, one battle) stays as it is.
fn battle_list_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<Value> {
    let mut meta = battle_meta(row)?;
    if let Some(o) = meta.as_object_mut() {
        o.insert("install_id".into(), row.get::<_, String>(19)?.into());
        o.insert("razdor".into(), row.get::<_, String>(20)?.into());
        o.insert("platform".into(), row.get::<_, String>(21)?.into());
        o.insert("verdict".into(), row.get::<_, Option<String>>(22)?.into());
        o.insert("record_len".into(), row.get::<_, i64>(23)?.into());
    }
    Ok(meta)
}

/// `GET /v1/battles` (admin token): every battle, in `(received_at, id)` order, paged by keyset.
/// Query: `after` (the previous page's `next`, `<received_at>:<id>`) or `since` (a battle id: the battles
/// received after it; unknown id 404; not with `after`), `limit` (default 1000, 1..=5000),
/// `game` (exact), `manual=1` (no autobattle tag), `pending=1` (no verdict, not quarantined),
/// `verdict=<ok|suspicious|unverified>` (exact; another value is 400).
pub async fn battles_list(
    State(st): State<AppState>,
    headers: HeaderMap,
    Query(q): Query<HashMap<String, String>>,
) -> Result<Response, ApiError> {
    if !admin::token_ok(&st, &headers) {
        return Err(ApiError::Unauthorized("admin token"));
    }
    let limit = match q.get("limit") {
        None => 1000,
        Some(v) => v
            .trim()
            .parse::<i64>()
            .map_err(|_| ApiError::BadRequest("limit must be a whole number".into()))?
            .clamp(1, 5000),
    };
    if q.contains_key("since") && q.contains_key("after") {
        return Err(ApiError::BadRequest("since and after cannot be used together".into()));
    }
    if let Some(kind) = q.get("verdict") {
        if !matches!(kind.as_str(), "ok" | "suspicious" | "unverified") {
            return Err(ApiError::BadRequest("verdict must be ok, suspicious or unverified".into()));
        }
    }
    // The keyset start: `after` as given, or `since` (a battle id) looked up to its received_at.
    let cursor: Option<(i64, String)> = if let Some(since) = q.get("since") {
        let lookup = since.clone();
        let at = st
            .stats
            .read(move |c| {
                Ok(c.query_row("SELECT received_at FROM battles WHERE id = ?1", params![lookup], |r| r.get::<_, i64>(0))
                    .optional()?)
            })
            .await?;
        Some((at.ok_or(ApiError::NotFound("no such battle"))?, since.clone()))
    } else if let Some(after) = q.get("after") {
        let bad = || ApiError::BadRequest("after must be <received_at>:<id>".into());
        let (at, id) = after.split_once(':').ok_or_else(bad)?;
        let at: i64 = at.parse().map_err(|_| bad())?;
        if id.is_empty() {
            return Err(bad());
        }
        Some((at, id.to_string()))
    } else {
        None
    };
    let mut conds: Vec<String> = Vec::new();
    let mut binds: Vec<SqlValue> = Vec::new();
    if let Some((at, id)) = cursor {
        binds.push(SqlValue::Integer(at));
        binds.push(SqlValue::Text(id));
        conds.push("(received_at > ?1 OR (received_at = ?1 AND id > ?2))".into());
    }
    if let Some(game) = q.get("game") {
        binds.push(SqlValue::Text(game.clone()));
        conds.push(format!("game = ?{}", binds.len()));
    }
    if q.get("manual").map(String::as_str) == Some("1") {
        conds.push("tags NOT LIKE '%\"autobattle\"%'".into());
    }
    if q.get("pending").map(String::as_str) == Some("1") {
        conds.push("verdict IS NULL AND quarantined = 0".into());
    }
    if let Some(kind) = q.get("verdict") {
        // Checked above: ok, suspicious or unverified. Bound, never spliced into the SQL.
        binds.push(SqlValue::Text(kind.clone()));
        conds.push(format!("verdict = ?{}", binds.len()));
    }
    let where_sql = if conds.is_empty() { String::new() } else { format!("WHERE {}", conds.join(" AND ")) };
    binds.push(SqlValue::Integer(limit));
    let sql = format!(
        "SELECT {BATTLE_COLUMNS}, install_id, razdor, platform, verdict, record_len FROM battles {where_sql}
         ORDER BY received_at, id LIMIT ?{}",
        binds.len()
    );
    let rows = st
        .stats
        .read(move |c| {
            let mut s = c.prepare(&sql)?;
            let rows = s
                .query_map(rusqlite::params_from_iter(binds.iter()), battle_list_row)?
                .collect::<Result<Vec<Value>, _>>()?;
            Ok(rows)
        })
        .await?;
    // A full page may have more after it; a short one is the end.
    let next = if rows.len() as i64 >= limit {
        rows.last().and_then(|r| Some(format!("{}:{}", r["received_at"].as_i64()?, r["id"].as_str()?)))
    } else {
        None
    };
    Ok(json(&serde_json::json!({ "rows": rows, "next": next })))
}

/// `GET /v1/battles/{id}` (admin token): the battle's metadata and its record, framed.
pub async fn battle_get(
    State(st): State<AppState>,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    if !admin::token_ok(&st, &headers) {
        return Err(ApiError::Unauthorized("admin token"));
    }
    let (meta, file) = st
        .stats
        .read({
            let id = id.clone();
            move |c| {
                let found = c
                    .query_row(
                        &format!("SELECT {BATTLE_COLUMNS}, file FROM battles WHERE id = ?1"),
                        params![id],
                        |r| Ok((battle_meta(r)?, r.get::<_, String>(19)?)),
                    )
                    .optional()?;
                Ok(found)
            }
        })
        .await?
        .ok_or(ApiError::NotFound("no such battle"))?;
    let zst = tokio::fs::read(st.file(BATTLES, &file))
        .await
        .map_err(|e| ApiError::Internal(format!("battle file: {e}")))?;
    let record = tokio::task::spawn_blocking(move || files::unzstd(&zst))
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?
        .map_err(|e| ApiError::Internal(format!("battle file: {e}")))?;
    let framed = frame::encode(&meta, &record).map_err(|e| ApiError::Internal(e.to_string()))?;
    Ok((StatusCode::OK, [(header::CONTENT_TYPE, "application/octet-stream")], framed).into_response())
}

/// `POST /v1/install/delete`: «Удалить мои данные». Everything of the install id goes, its files too.
/// The ban record stays (the strikes of an id are not reset by deleting it).
pub async fn install_delete(
    State(st): State<AppState>,
    peer: Peer,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, ApiError> {
    let adm = admit(&st, ip_of(&st, &headers, peer), &body, false, true).await?;
    let d: InstallDelete = typed(&st, &adm.install, adm.value, 1).await?;
    let install = d.install_id.as_str().to_string();
    let root = st.root.clone();
    let counted = st.clone();
    st.stats
        .call(move |c| {
            let tx = c.transaction()?;
            let mut doomed: Vec<(&'static str, String)> = Vec::new();
            {
                let mut s = tx.prepare("SELECT file FROM battles WHERE install_id = ?1")?;
                for f in s.query_map(params![install], |r| r.get::<_, String>(0))? {
                    doomed.push((BATTLES, f?));
                }
            }
            {
                let mut s = tx.prepare("SELECT report_file, save_file FROM crashes WHERE install_id = ?1")?;
                for row in s.query_map(params![install], |r| {
                    Ok((r.get::<_, String>(0)?, r.get::<_, Option<String>>(1)?))
                })? {
                    let (report, save) = row?;
                    doomed.push((CRASHES, report));
                    if let Some(save) = save {
                        doomed.push((CRASHES, save));
                    }
                }
            }
            for table in ["pings", "events", "perf", "battles", "crashes"] {
                tx.execute(&format!("DELETE FROM {table} WHERE install_id = ?1"), params![install])?;
            }
            tx.commit()?;
            for (folder, name) in doomed {
                budget::remove(&counted.budget, &files::path(&root, folder, &name));
            }
            Ok(())
        })
        .await?;
    Ok(stored(None))
}

/// Writes a stored file on the blocking pool, counted by the storage budget.
pub async fn write_blocking(st: &AppState, path: std::path::PathBuf, bytes: Vec<u8>) -> Result<(), ApiError> {
    let st = st.clone();
    tokio::task::spawn_blocking(move || budget::write(&st.budget, &path, &bytes))
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?
        .map_err(|e| ApiError::Internal(format!("write: {e}")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn secondary_panics_take_the_first_real_panic_of_the_log() {
        // The Android shape: ndk-context's panic, then miniquad's SendError and the abort of a panic in a
        // function that cannot unwind (the panic text names the secondary one).
        let log = vec![
            "[ 360.861] PANIC in thread 'main' at /r/ndk-context-0.1.1/src/lib.rs:72: android context was not initialized".to_string(),
            "[ 360.862] PANIC in thread 'unnamed' at /r/miniquad-0.4.5/src/native/android.rs:93: called `Result::unwrap()` on an `Err` value: SendError { .. }".to_string(),
        ];
        let text = "thread 'main' panicked at library/core/src/panicking.rs:225:5:\npanic in a function that cannot unwind\nstack";
        assert_eq!(
            crash_key(text, &log),
            ("/r/ndk-context-0.1.1/src/lib.rs:72".to_string(), "android context was not initialized".to_string())
        );
        // The egui_dock shape, and only the text before a later panic counts.
        let log = vec![
            "[ 9.000] PANIC in thread 'main' at /r/egui_dock-0.1.0/src/dock_area/leaf.rs:1093: assertion `left != right` failed".to_string(),
        ];
        let text = "thread 'main' panicked at library/core/src/panicking.rs:225:5:\npanic in a function that cannot unwind\nlater panic: thread 'main' panicked at src/other.rs:1:1:\nboom";
        assert_eq!(
            crash_key(text, &log),
            (
                "/r/egui_dock-0.1.0/src/dock_area/leaf.rs:1093".to_string(),
                "assertion `left != right` failed".to_string()
            )
        );
        // No real panic anywhere: the original group stays.
        let text = "thread 'main' panicked at library/core/src/panicking.rs:225:5:\npanic in a function that cannot unwind";
        assert_eq!(crash_key(text, &[]).1, "panic in a function that cannot unwind");
        // A real panic is kept as it is.
        assert_eq!(crash_key("thread 'main' panicked at src/a.rs:1:2:\nboom", &log).1, "boom");
    }

    #[test]
    fn rekey_moves_only_the_secondary_rows_and_is_idempotent() {
        let c = rusqlite::Connection::open_in_memory().unwrap();
        c.execute_batch(crate::schema::STATS).unwrap();
        let secondary = "panic in a function that cannot unwind";
        for (id, loc, msg, file) in [
            ("a", "library/core/src/panicking.rs:225", secondary, "a.json.zst"),
            ("b", "library/core/src/panicking.rs:225", secondary, "gone.json.zst"),
            ("c", "src/real.rs:3", "boom", "c.json.zst"),
        ] {
            c.execute(
                "INSERT INTO crashes (id, install_id, received_at, day, razdor, platform, game, screen, panic_loc,
                 panic_msg, has_save, report_file) VALUES (?1, 'i', 0, 0, 'v', 'p', 'g', 's', ?2, ?3, 0, ?4)",
                params![id, loc, msg, file],
            )
            .unwrap();
        }
        let report = |file: &str| match file {
            "a.json.zst" => Some((
                "thread 'main' panicked at library/core/src/panicking.rs:225:5:\npanic in a function that cannot unwind".to_string(),
                vec!["[ 1.0] PANIC in thread 'main' at src/lib.rs:72: android context was not initialized".to_string()],
            )),
            _ => None,
        };
        assert_eq!(rekey_secondary(&c, report).unwrap(), 1);
        let group = |id: &str| -> (String, String) {
            c.query_row("SELECT panic_loc, panic_msg FROM crashes WHERE id = ?1", [id], |r| Ok((r.get(0)?, r.get(1)?)))
                .unwrap()
        };
        assert_eq!(group("a"), ("src/lib.rs:72".to_string(), "android context was not initialized".to_string()));
        assert_eq!(group("b"), ("library/core/src/panicking.rs:225".to_string(), secondary.to_string()));
        assert_eq!(group("c"), ("src/real.rs:3".to_string(), "boom".to_string()));
        // The second run finds nothing to move.
        assert_eq!(rekey_secondary(&c, report).unwrap(), 0);
    }

    #[test]
    fn panic_grouping_takes_location_and_message() {
        let text = "thread 'main' panicked at src/rules/battle.rs:12:5:\nindex out of bounds\nstack...";
        let (loc, msg) = panic_key(text);
        assert_eq!(loc, "src/rules/battle.rs:12:5");
        assert_eq!(msg, "index out of bounds");
        let (loc, msg) = panic_key("plain text");
        assert_eq!(loc, "");
        assert_eq!(msg, "plain text");
    }
}
