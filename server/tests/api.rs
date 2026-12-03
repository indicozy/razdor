//! The service end to end, through the router (axum's test client, no socket): every endpoint's
//! happy path and refusals, the bans and the quarantine, the cloud's limits, the link codes, the
//! deletion, the retention job (time injected) and the dashboard.

use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::Arc;

use axum::body::{to_bytes, Body};
use axum::http::{header, HeaderMap, Request, StatusCode};
use axum::Router;
use razdor_server::civil::{day_of, ymd, DAY};
use razdor_server::clock::Clock;
use razdor_server::cloud;
use razdor_server::config::{Config, Limits};
use razdor_server::http::ApiError;
use razdor_server::abuse;
use razdor_server::state::{sha256_hex, AppState};
use razdor_server::{admin, retention, router, summary};
use razdor_wire::{frame, paths};
use rusqlite::params;
use serde_json::{json, Value};
use tower::ServiceExt;

const NOW: i64 = 1_769_000_000;
const TOKEN: &str = "test-admin-token";

static COUNTER: AtomicUsize = AtomicUsize::new(0);

/// A data directory that is removed when the test ends.
struct Dir(PathBuf);

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

struct Harness {
    st: AppState,
    _dir: Dir,
}

fn harness(name: &str, limits: Limits) -> Harness {
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!("{name}-{}-{n}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let st = open_in(&dir, limits);
    Harness { st, _dir: Dir(dir) }
}

/// Opens the service on `dir` (a restart, when the directory already holds a service's data).
fn open_in(dir: &std::path::Path, limits: Limits) -> AppState {
    let cfg = Config {
        data_dir: dir.to_path_buf(),
        trust_proxy: true,
        secure_cookies: false,
        admin_token_sha256: Some(sha256_hex(&[TOKEN.as_bytes()])),
        admin_password_hash: Some(admin::hash_password("pw").expect("hashes")),
        limits,
        ..Config::default()
    };
    AppState::open(cfg, Clock::fixed(NOW)).expect("opens")
}

struct Resp {
    status: StatusCode,
    body: Vec<u8>,
    headers: HeaderMap,
}

impl Resp {
    fn json(&self) -> Value {
        serde_json::from_slice(&self.body).unwrap_or(Value::Null)
    }
}

async fn call(app: &Router, method: &str, uri: &str, headers: &[(&str, String)], body: Vec<u8>) -> Resp {
    let mut req = Request::builder().method(method).uri(uri).header("x-real-ip", "203.0.113.7");
    for (k, v) in headers {
        req = req.header(*k, v.as_str());
    }
    let resp = app.clone().oneshot(req.body(Body::from(body)).expect("request")).await.expect("served");
    let status = resp.status();
    let headers = resp.headers().clone();
    let body = to_bytes(resp.into_body(), usize::MAX).await.expect("body").to_vec();
    Resp { status, body, headers }
}

async fn post_json(h: &Harness, uri: &str, v: &Value) -> Resp {
    call(&router(h.st.clone()), "POST", uri, &[("content-type", "application/json".into())], v.to_string().into_bytes())
        .await
}

fn install(n: u32) -> String {
    format!("{:032x}", 0xabcdef00u64 << 32 | u64::from(n))
}

fn ping_body(id: &str) -> Value {
    json!({ "schema": 1, "install_id": id, "razdor": "1.5.4", "platform": "linux x86_64 64", "game": "dt", "lang": "ru" })
}

fn progress_event(at: i64) -> Value {
    json!({ "at": at, "kind": "progress", "day": 3, "hero_level": 2, "army_size": 9 })
}

async fn count(h: &Harness, sql: &'static str) -> i64 {
    h.st.stats.call(move |c| Ok(c.query_row(sql, [], |r| r.get::<_, i64>(0))?)).await.expect("count")
}

async fn cloud_count(h: &Harness, sql: &'static str) -> i64 {
    h.st.cloud.call(move |c| Ok(c.query_row(sql, [], |r| r.get::<_, i64>(0))?)).await.expect("count")
}

fn battle_frame(id: &str, started: u64, ended: u64, record: &[u8]) -> Vec<u8> {
    battle_frame_tagged(id, started, ended, record, "dt", json!([]))
}

fn battle_frame_tagged(id: &str, started: u64, ended: u64, record: &[u8], game: &str, tags: Value) -> Vec<u8> {
    let header = json!({
        "schema": 1, "install_id": id, "razdor": "1.5.4", "platform": "linux x86_64 64", "game": game,
        "map": "map01.dtm", "map_hash": "0123456789abcdef", "rules": 42, "experiments": ["six-cells"], "tags": tags,
        "outcome": { "winner": "player", "turns": 3, "player_losses": 1, "foe_losses": 2 },
        "started_at": started, "ended_at": ended,
        "record_sha256": sha256_hex(&[record]), "record_len": record.len()
    });
    frame::encode(&header, record).expect("frames")
}

async fn account(h: &Harness) -> String {
    let r = post_json(h, "/v1/account", &json!({ "schema": 1 })).await;
    assert_eq!(r.status, StatusCode::OK);
    r.json()["key"].as_str().expect("key").to_string()
}

fn key_header(key: &str) -> Vec<(&'static str, String)> {
    vec![("x-razdor-key", key.to_string())]
}

const DEVICE_A: &str = "0123456789abcdef0123456789abcdef";
const DEVICE_B: &str = "fedcba9876543210fedcba9876543210";

fn save_frame(game: &str, map: &str, kind: &str, bytes: &[u8]) -> Vec<u8> {
    save_frame_from(DEVICE_A, game, map, kind, bytes)
}

/// A framed save uploaded by `device` (its id, empty for none); the raw hash is the content's.
fn save_frame_from(device: &str, game: &str, map: &str, kind: &str, bytes: &[u8]) -> Vec<u8> {
    let meta = json!({
        "schema": 1, "game": game, "map": map, "kind": kind, "device_id": device, "device": "PC", "name": "slot",
        "saved_at": NOW, "razdor": "1.5.4", "size": bytes.len(), "sha256": sha256_hex(&[bytes]),
        "raw_sha256": sha256_hex(&[bytes]), "pinned": false
    });
    frame::encode(&meta, bytes).expect("frames")
}

// Analytics.

#[tokio::test]
async fn ping_is_stored_and_answered() {
    let h = harness("ping", Limits::default());
    let r = post_json(&h, "/v1/ping", &ping_body(&install(1))).await;
    assert_eq!(r.status, StatusCode::OK);
    assert_eq!(count(&h, "SELECT COUNT(*) FROM pings").await, 1);
}

#[tokio::test]
async fn a_ping_refusal_is_a_400_with_the_reason() {
    let h = harness("ping-bad", Limits::default());
    let mut body = ping_body(&install(1));
    body["schema"] = json!(9);
    let r = post_json(&h, "/v1/ping", &body).await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST);
    assert!(r.json()["error"].as_str().unwrap_or("").contains("schema"));
    assert_eq!(count(&h, "SELECT COUNT(*) FROM pings").await, 0);
}

#[tokio::test]
async fn a_release_version_must_look_like_one() {
    let h = harness("version", Limits::default());
    let mut body = ping_body(&install(1));
    body["razdor"] = json!("dev-build");
    assert_eq!(post_json(&h, "/v1/ping", &body).await.status, StatusCode::BAD_REQUEST);
    body["razdor"] = json!("1.5");
    assert_eq!(post_json(&h, "/v1/ping", &body).await.status, StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn an_oversize_body_is_refused_before_it_is_read() {
    let h = harness("oversize", Limits::default());
    let big = "x".repeat(8 * 1024);
    let mut body = ping_body(&install(1));
    body["lang"] = json!(big);
    let r = post_json(&h, "/v1/ping", &body).await;
    assert_eq!(r.status, StatusCode::PAYLOAD_TOO_LARGE);
}

#[tokio::test]
async fn junk_that_is_not_json_is_a_400() {
    let h = harness("junk", Limits::default());
    let r = call(&router(h.st.clone()), "POST", "/v1/ping", &[], b"not json".to_vec()).await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn ten_bad_requests_in_a_row_ban_the_install_silently() {
    let h = harness("bad-run", Limits::default());
    let id = install(2);
    let mut bad = ping_body(&id);
    bad["schema"] = json!(9);
    for _ in 0..9 {
        assert_eq!(post_json(&h, "/v1/ping", &bad).await.status, StatusCode::BAD_REQUEST);
    }
    // The tenth refusal brings the ban: a silent 200.
    let tenth = post_json(&h, "/v1/ping", &bad).await;
    assert_eq!(tenth.status, StatusCode::OK);
    assert_eq!(tenth.json(), json!({}));
    // A valid ping now goes nowhere, and says nothing.
    let valid = post_json(&h, "/v1/ping", &ping_body(&id)).await;
    assert_eq!(valid.status, StatusCode::OK);
    assert_eq!(count(&h, "SELECT COUNT(*) FROM pings").await, 0);
}

fn ping_for(id: &str, day: i64) -> Value {
    let mut v = ping_body(id);
    v["day"] = json!(day);
    v
}

#[tokio::test]
async fn a_backlog_of_claimed_days_is_stored_and_never_banned() {
    // An honest client offline for five days sends them all at once: each is its own day.
    let h = harness("pings-backlog", Limits::default());
    let id = install(3);
    let today = NOW / 86_400;
    for d in 1..=5 {
        assert_eq!(post_json(&h, "/v1/ping", &ping_for(&id, today - d)).await.status, StatusCode::OK);
    }
    assert_eq!(count(&h, "SELECT COUNT(*) FROM pings WHERE quarantined = 0").await, 5);
    // A re-send of a stored day is the same ping: answered, not counted twice.
    assert_eq!(post_json(&h, "/v1/ping", &ping_for(&id, today - 1)).await.status, StatusCode::OK);
    assert_eq!(count(&h, "SELECT COUNT(*) FROM pings").await, 5);
    // A day in the future, or older than the window, is refused (400) without a strike.
    assert_eq!(post_json(&h, "/v1/ping", &ping_for(&id, today + 5)).await.status, StatusCode::BAD_REQUEST);
    assert_eq!(post_json(&h, "/v1/ping", &ping_for(&id, today - 61)).await.status, StatusCode::BAD_REQUEST);
    assert_eq!(count(&h, "SELECT COUNT(*) FROM bans").await, 0);
}

#[tokio::test]
async fn an_old_client_without_a_day_still_gets_one_ping_a_day() {
    let h = harness("pings-old", Limits::default());
    let id = install(7);
    assert_eq!(post_json(&h, "/v1/ping", &ping_body(&id)).await.status, StatusCode::OK);
    assert_eq!(post_json(&h, "/v1/ping", &ping_body(&id)).await.status, StatusCode::OK);
    assert_eq!(count(&h, "SELECT COUNT(*) FROM pings").await, 1);
    assert_eq!(count(&h, "SELECT COUNT(*) FROM bans").await, 0);
}

#[tokio::test]
async fn pings_over_the_limit_are_refused_then_a_gross_flood_bans() {
    let limits = Limits { pings_per_day: 2, ..Limits::default() };
    let h = harness("pings-gross", limits);
    let id = install(4);
    let today = NOW / 86_400;
    for d in 1..=2 {
        assert_eq!(post_json(&h, "/v1/ping", &ping_for(&id, today - d)).await.status, StatusCode::OK);
    }
    // Forty refusals in the hour (twenty times the limit): 429 each, no ban.
    for d in 3..=42 {
        assert_eq!(post_json(&h, "/v1/ping", &ping_for(&id, today - d)).await.status, StatusCode::TOO_MANY_REQUESTS);
    }
    assert_eq!(count(&h, "SELECT COUNT(*) FROM bans").await, 0);
    // The forty-first refusal is gross: the install is banned and answered silently.
    let r = post_json(&h, "/v1/ping", &ping_for(&id, today - 43)).await;
    assert_eq!(r.json(), json!({}));
    assert_eq!(count(&h, "SELECT COUNT(*) FROM bans WHERE kind = 'install'").await, 1);
}

#[tokio::test]
async fn a_second_ban_lasts_seven_days_and_a_third_is_for_good() {
    let h = harness("escalate", Limits::default());
    let id = install(4);
    razdor_server::abuse::ban_install(&h.st, &id, "test", NOW).await.expect("bans");
    razdor_server::abuse::ban_install(&h.st, &id, "test", NOW).await.expect("bans");
    let until: i64 = h
        .st
        .stats
        .call(|c| Ok(c.query_row("SELECT until FROM bans WHERE kind = 'install'", [], |r| r.get(0))?))
        .await
        .expect("row");
    assert_eq!(until, NOW + 7 * 86_400);
    razdor_server::abuse::ban_install(&h.st, &id, "test", NOW).await.expect("bans");
    let until: i64 = h
        .st
        .stats
        .call(|c| Ok(c.query_row("SELECT until FROM bans WHERE kind = 'install'", [], |r| r.get(0))?))
        .await
        .expect("row");
    assert_eq!(until, i64::MAX);
}

#[tokio::test]
async fn events_skip_unknown_kinds_and_store_the_rest() {
    let h = harness("events", Limits::default());
    let id = install(5);
    let batch = json!({
        "schema": 1, "install_id": id, "razdor": "1.5.4",
        "events": [
            progress_event(NOW),
            { "at": NOW, "kind": "from_the_future", "x": 1 },
            { "at": NOW, "kind": "map_start", "map": "map01.dtm", "map_hash": "0123456789abcdef",
              "difficulty": "normal", "ai_strength": "standard", "experiments": ["six-cells"] },
            { "at": NOW, "kind": "map_end", "map": "map01.dtm", "outcome": "abandoned", "last_day": 4,
              "last_screen": "map", "last_battle": null, "seconds_in_map": 600 }
        ]
    });
    let r = post_json(&h, "/v1/events", &batch).await;
    assert_eq!(r.status, StatusCode::OK);
    assert_eq!(r.json(), json!({ "stored": 3, "skipped": 1, "invalid": 0 }));
    assert_eq!(count(&h, "SELECT COUNT(*) FROM events WHERE map = 'map01.dtm'").await, 2);
    assert_eq!(count(&h, "SELECT COUNT(*) FROM events WHERE outcome = 'abandoned' AND last_screen = 'map'").await, 1);
}

#[tokio::test]
async fn an_hourly_event_limit_bans_the_install() {
    let limits = Limits { events_per_hour: 5, ..Limits::default() };
    let h = harness("events-hour", limits);
    let id = install(6);
    let batch = |n: usize| json!({ "schema": 1, "install_id": id, "razdor": "1.5.4",
        "events": (0..n).map(|_| progress_event(NOW)).collect::<Vec<_>>() });
    assert_eq!(post_json(&h, "/v1/events", &batch(3)).await.json()["stored"], 3);
    // Over the hour's limit: refused with 429, not banned.
    assert_eq!(post_json(&h, "/v1/events", &batch(3)).await.status, StatusCode::TOO_MANY_REQUESTS);
    assert_eq!(count(&h, "SELECT COUNT(*) FROM events").await, 3);
    assert_eq!(count(&h, "SELECT COUNT(*) FROM bans").await, 0);
}

#[tokio::test]
async fn performance_is_stored_with_its_device() {
    let h = harness("perf", Limits::default());
    let body = json!({
        "schema": 1, "install_id": install(7), "razdor": "1.5.4",
        "device": { "os": "linux", "os_version": "6", "gpu": "RTX 4060 Ti", "gpu_driver": "550", "cpu_cores": 8,
                    "ram_mb": 32000, "screen_w": 1920, "screen_h": 1080, "scale_pct": 100 },
        "quality": { "preset": "high" },
        "screens": [ { "screen": "map", "median_ms": 16.0, "p99_ms": 25.0, "p999_ms": 40.0, "minutes": 2.0 } ],
        "loads": [], "memory": { "low_memory_warnings": 0 }, "profile": []
    });
    assert_eq!(post_json(&h, "/v1/perf", &body).await.status, StatusCode::OK);
    assert_eq!(count(&h, "SELECT COUNT(*) FROM perf WHERE gpu = 'RTX 4060 Ti' AND median_ms = 16.0").await, 1);
}

#[tokio::test]
async fn a_crash_and_its_save_are_kept_as_files() {
    let h = harness("crash", Limits::default());
    let id = install(8);
    let report = json!({
        "schema": 1, "install_id": id, "razdor": "1.5.4", "platform": "linux", "game": "dt", "screen": "map",
        "at": NOW, "settings": { "speed": "fast" },
        "panic_text": "thread 'main' panicked at src/rules/battle.rs:12:5:\nindex out of bounds",
        "log": ["started", "battle"], "has_save": true
    });
    let r = post_json(&h, "/v1/crash", &report).await;
    assert_eq!(r.status, StatusCode::OK);
    let crash = r.json()["id"].as_str().expect("an id").to_string();
    assert_eq!(count(&h, "SELECT COUNT(*) FROM crashes WHERE panic_loc = 'src/rules/battle.rs:12:5'").await, 1);

    let save = b"zstd-or-not, the server keeps the bytes".to_vec();
    let header = json!({ "schema": 1, "install_id": id, "crash_id": crash, "sha256": sha256_hex(&[&save]), "len": save.len() });
    let framed = frame::encode(&header, &save).expect("frames");
    let r = call(&router(h.st.clone()), "POST", "/v1/crash/save", &[], framed.clone()).await;
    assert_eq!(r.status, StatusCode::OK);
    assert_eq!(count(&h, "SELECT COUNT(*) FROM crashes WHERE save_file IS NOT NULL").await, 1);

    // Another install cannot attach a save to this crash.
    let mut other = header.clone();
    other["install_id"] = json!(install(9));
    let framed_other = frame::encode(&other, &save).expect("frames");
    assert_eq!(call(&router(h.st.clone()), "POST", "/v1/crash/save", &[], framed_other).await.status, StatusCode::NOT_FOUND);

    // A save whose sha256 does not match is refused.
    let mut wrong = header.clone();
    wrong["sha256"] = json!("0".repeat(64));
    let framed_wrong = frame::encode(&wrong, &save).expect("frames");
    assert_eq!(call(&router(h.st.clone()), "POST", "/v1/crash/save", &[], framed_wrong).await.status, StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn crash_and_perf_reports_over_the_day_cap_are_429_without_a_ban() {
    let limits = Limits { crash_per_day: 2, perf_per_day: 1, ..Limits::default() };
    let h = harness("day-caps", limits);
    let id = install(9);
    let crash = json!({
        "schema": 1, "install_id": id, "razdor": "1.5.4", "platform": "linux", "game": "dt", "screen": "map",
        "at": NOW, "settings": {}, "panic_text": "panicked at src/x.rs:1:1:\nboom", "log": [], "has_save": false
    });
    for _ in 0..2 {
        assert_eq!(post_json(&h, "/v1/crash", &crash).await.status, StatusCode::OK);
    }
    for _ in 0..3 {
        assert_eq!(post_json(&h, "/v1/crash", &crash).await.status, StatusCode::TOO_MANY_REQUESTS);
    }
    assert_eq!(count(&h, "SELECT COUNT(*) FROM crashes").await, 2);

    let perf = json!({
        "schema": 1, "install_id": id, "razdor": "1.5.4",
        "device": { "os": "linux", "os_version": "6", "gpu": "g", "gpu_driver": "550", "cpu_cores": 8,
                    "ram_mb": 32000, "screen_w": 1920, "screen_h": 1080, "scale_pct": 100 },
        "quality": { "preset": "high" },
        "screens": [ { "screen": "map", "median_ms": 16.0, "p99_ms": 25.0, "p999_ms": 40.0, "minutes": 2.0 } ],
        "loads": [], "memory": { "low_memory_warnings": 0 }, "profile": []
    });
    assert_eq!(post_json(&h, "/v1/perf", &perf).await.status, StatusCode::OK);
    assert_eq!(post_json(&h, "/v1/perf", &perf).await.status, StatusCode::TOO_MANY_REQUESTS);
    assert_eq!(count(&h, "SELECT COUNT(*) FROM perf").await, 1);

    // Refusals by the cap are not strikes: no ban row, and the install still sends pings.
    assert_eq!(count(&h, "SELECT COUNT(*) FROM bans").await, 0);
    assert_eq!(post_json(&h, "/v1/ping", &ping_body(&id)).await.status, StatusCode::OK);
}

#[tokio::test]
async fn a_battle_is_stored_checked_and_judged() {
    let h = harness("battle", Limits::default());
    let id = install(10);
    let record = b"the record's bytes".to_vec();
    let app = router(h.st.clone());
    let r = call(&app, "POST", "/v1/battles", &[], battle_frame(&id, 100, 200, &record)).await;
    assert_eq!(r.status, StatusCode::OK);
    let battle = r.json()["id"].as_str().expect("an id").to_string();

    // A record whose length differs from its header is refused.
    let mut short = record.clone();
    short.pop();
    let bad = battle_frame(&id, 300, 400, &record);
    let header_len = u32::from_le_bytes([bad[0], bad[1], bad[2], bad[3]]) as usize;
    let mut tampered = bad[..4 + header_len].to_vec();
    tampered.extend_from_slice(&short);
    assert_eq!(call(&app, "POST", "/v1/battles", &[], tampered).await.status, StatusCode::BAD_REQUEST);

    // Admin: no token, no access; the verifier's token lists and reads the battle.
    let pending = call(&app, "GET", "/v1/battles/pending", &[], vec![]).await;
    assert_eq!(pending.status, StatusCode::UNAUTHORIZED);
    let token = vec![("x-razdor-admin", TOKEN.to_string())];
    let pending = call(&app, "GET", "/v1/battles/pending", &token, vec![]).await;
    assert_eq!(pending.json().as_array().map(Vec::len), Some(1));
    let one = call(&app, "GET", &format!("/v1/battles/{battle}"), &token, vec![]).await;
    assert_eq!(one.status, StatusCode::OK);
    let (meta, rec): (Value, &[u8]) = frame::decode(&one.body).expect("framed");
    assert_eq!(meta["id"], json!(battle));
    assert_eq!(rec, &record[..]);

    let verdict = json!({ "schema": 1, "battle_id": battle, "kind": "suspicious", "reason": "turn 2 differs" });
    let r = call(&app, "POST", "/v1/verdicts", &[("x-razdor-admin", TOKEN.into())], verdict.to_string().into_bytes()).await;
    assert_eq!(r.status, StatusCode::OK);
    let pending = call(&app, "GET", "/v1/battles/pending", &token, vec![]).await;
    assert_eq!(pending.json().as_array().map(Vec::len), Some(0));
    let missing = json!({ "schema": 1, "battle_id": "nope", "kind": "ok" });
    let r = call(&app, "POST", "/v1/verdicts", &token, missing.to_string().into_bytes()).await;
    assert_eq!(r.status, StatusCode::NOT_FOUND);
}

/// A battle frame as `battle_frame_tagged` builds it, with `extra` fields merged into the header.
fn battle_frame_with(id: &str, started: u64, ended: u64, record: &[u8], extra: Value) -> Vec<u8> {
    let mut header = json!({
        "schema": 1, "install_id": id, "razdor": "1.6.2", "platform": "linux x86_64 64", "game": "dt",
        "map": "map01.dtm", "map_hash": "0123456789abcdef", "rules": 42, "experiments": [], "tags": [],
        "outcome": { "winner": "player", "turns": 3, "player_losses": 1, "foe_losses": 2 },
        "started_at": started, "ended_at": ended,
        "record_sha256": sha256_hex(&[record]), "record_len": record.len()
    });
    header.as_object_mut().expect("an object").extend(extra.as_object().expect("an object").clone());
    frame::encode(&header, record).expect("frames")
}

#[tokio::test]
async fn a_battle_upload_with_and_without_the_commit_and_ai_settings() {
    let h = harness("battle-meta", Limits::default());
    let app = router(h.st.clone());
    let token = vec![("x-razdor-admin", TOKEN.to_string())];
    let id = install(30);
    let record = b"the record's bytes".to_vec();

    // With both: the commit and the AI switches come back in the battle's metadata.
    let with = json!({ "commit": "9f2c1ab7d3e4", "ai": { "improved": true, "max": false, "max_guard": true } });
    let r = call(&app, "POST", "/v1/battles", &[], battle_frame_with(&id, 100, 200, &record, with)).await;
    assert_eq!(r.status, StatusCode::OK);
    let with_id = r.json()["id"].as_str().expect("an id").to_string();

    // Without either (a build from before them): both read null, the upload is still accepted.
    let r = call(&app, "POST", "/v1/battles", &[], battle_frame_with(&id, 300, 400, b"another record", json!({}))).await;
    assert_eq!(r.status, StatusCode::OK);
    let without_id = r.json()["id"].as_str().expect("an id").to_string();

    // A commit that is not short hex (or "unknown") is refused.
    let bad = json!({ "commit": "not a commit" });
    let r = call(&app, "POST", "/v1/battles", &[], battle_frame_with(&id, 500, 600, b"a third record", bad)).await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST);

    let one = call(&app, "GET", &format!("/v1/battles/{with_id}"), &token, vec![]).await;
    let (meta, _): (Value, &[u8]) = frame::decode(&one.body).expect("framed");
    assert_eq!(meta["commit"], json!("9f2c1ab7d3e4"));
    assert_eq!(meta["ai"], json!({ "improved": true, "max": false, "max_guard": true }));

    let one = call(&app, "GET", &format!("/v1/battles/{without_id}"), &token, vec![]).await;
    let (meta, _): (Value, &[u8]) = frame::decode(&one.body).expect("framed");
    assert!(meta["commit"].is_null());
    assert!(meta["ai"].is_null());

    // The pending list carries the same fields.
    let pending = call(&app, "GET", "/v1/battles/pending", &token, vec![]).await;
    let rows = pending.json();
    let row = rows.as_array().expect("a list").iter().find(|r| r["id"] == json!(with_id)).expect("the battle").clone();
    assert_eq!(row["commit"], json!("9f2c1ab7d3e4"));
    assert_eq!(row["ai"]["max_guard"], json!(true));
}

#[tokio::test]
async fn the_battle_list_pages_filters_and_refuses_bad_input() {
    let h = harness("battle-list", Limits::default());
    let app = router(h.st.clone());
    let token = vec![("x-razdor-admin", TOKEN.to_string())];
    assert_eq!(call(&app, "GET", "/v1/battles", &[], vec![]).await.status, StatusCode::UNAUTHORIZED);

    let (a, b, c) = (install(21), install(22), install(23));
    let sent = [
        battle_frame_tagged(&a, 100, 200, b"one", "dt", json!([])),
        battle_frame_tagged(&b, 300, 400, b"two", "dt", json!(["autobattle"])),
        battle_frame_tagged(&c, 500, 600, b"three", "other", json!([])),
    ];
    for frame in sent {
        assert_eq!(call(&app, "POST", "/v1/battles", &[], frame).await.status, StatusCode::OK);
    }

    // Paging: two rows and a cursor, then the last row and no cursor.
    let first = call(&app, "GET", "/v1/battles?limit=2", &token, vec![]).await;
    assert_eq!(first.status, StatusCode::OK);
    let page1 = first.json();
    assert_eq!(page1["rows"].as_array().map(Vec::len), Some(2));
    let next = page1["next"].as_str().expect("a cursor after a full page").to_string();
    let row = &page1["rows"][0];
    assert_eq!(row["verdict"], Value::Null);
    // Rows with the same received_at (the test clock is fixed) are ordered by the random id, so any of the
    // three records may come first: "one" and "two" are 3 bytes, "three" is 5.
    assert!([json!(3), json!(5)].contains(&row["record_len"]));
    assert!(row["install_id"].is_string() && row["razdor"] == json!("1.5.4") && row["platform"].is_string());
    let second = call(&app, "GET", &format!("/v1/battles?limit=2&after={next}"), &token, vec![]).await.json();
    assert_eq!(second["rows"].as_array().map(Vec::len), Some(1));
    assert_eq!(second["next"], Value::Null);
    let mut ids: Vec<String> = page1["rows"]
        .as_array()
        .unwrap()
        .iter()
        .chain(second["rows"].as_array().unwrap().iter())
        .map(|r| r["id"].as_str().unwrap().to_string())
        .collect();
    ids.sort();
    ids.dedup();
    assert_eq!(ids.len(), 3);

    // Filters: manual drops the autobattle one, game is exact, pending keeps all unjudged ones.
    let all = call(&app, "GET", "/v1/battles", &token, vec![]).await.json();
    assert_eq!(all["rows"].as_array().map(Vec::len), Some(3));
    let manual = call(&app, "GET", "/v1/battles?manual=1", &token, vec![]).await.json();
    assert_eq!(manual["rows"].as_array().map(Vec::len), Some(2));
    let other = call(&app, "GET", "/v1/battles?game=other", &token, vec![]).await.json();
    assert_eq!(other["rows"].as_array().map(Vec::len), Some(1));
    let pending = call(&app, "GET", "/v1/battles?pending=1", &token, vec![]).await.json();
    assert_eq!(pending["rows"].as_array().map(Vec::len), Some(3));

    // since=<battle id>: the battles received after it, the same as after=<its received_at>:<id>.
    let all_ids: Vec<String> = all["rows"].as_array().unwrap().iter().map(|r| r["id"].as_str().unwrap().to_string()).collect();
    let since = call(&app, "GET", &format!("/v1/battles?since={}", all_ids[0]), &token, vec![]).await.json();
    let since_ids: Vec<String> = since["rows"].as_array().unwrap().iter().map(|r| r["id"].as_str().unwrap().to_string()).collect();
    assert_eq!(since_ids, all_ids[1..].to_vec());
    assert_eq!(call(&app, "GET", "/v1/battles?since=no-such-battle", &token, vec![]).await.status, StatusCode::NOT_FOUND);
    let both = format!("/v1/battles?since={}&after={next}", all_ids[0]);
    assert_eq!(call(&app, "GET", &both, &token, vec![]).await.status, StatusCode::BAD_REQUEST);

    // A bad cursor and a bad limit are 400s.
    assert_eq!(call(&app, "GET", "/v1/battles?after=nonsense", &token, vec![]).await.status, StatusCode::BAD_REQUEST);
    assert_eq!(call(&app, "GET", "/v1/battles?limit=many", &token, vec![]).await.status, StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn a_resent_battle_is_answered_once_and_stored_once() {
    // The first answer was lost, so the client sends the same record again: no overlap, no ban.
    let h = harness("resend", Limits::default());
    let id = install(12);
    let app = router(h.st.clone());
    let frame = battle_frame(&id, 100, 200, b"same record");
    assert_eq!(call(&app, "POST", "/v1/battles", &[], frame.clone()).await.status, StatusCode::OK);
    assert_eq!(call(&app, "POST", "/v1/battles", &[], frame).await.status, StatusCode::OK);
    assert_eq!(count(&h, "SELECT COUNT(*) FROM battles").await, 1);
    assert_eq!(count(&h, "SELECT COUNT(*) FROM bans").await, 0);
}

#[tokio::test]
async fn an_overlapping_battle_is_refused_without_a_ban() {
    // Two PCs with one copied install folder can play at once: the later battle is refused (409).
    let h = harness("overlap", Limits::default());
    let id = install(11);
    let app = router(h.st.clone());
    assert_eq!(call(&app, "POST", "/v1/battles", &[], battle_frame(&id, 100, 200, b"a")).await.status, StatusCode::OK);
    let r = call(&app, "POST", "/v1/battles", &[], battle_frame(&id, 150, 250, b"b")).await;
    assert_eq!(r.status, StatusCode::CONFLICT);
    assert_eq!(count(&h, "SELECT COUNT(*) FROM battles").await, 1);
    assert_eq!(count(&h, "SELECT COUNT(*) FROM bans").await, 0);
}

#[tokio::test]
async fn install_delete_removes_the_install_and_its_files() {
    let h = harness("delete", Limits::default());
    let id = install(12);
    post_json(&h, "/v1/ping", &ping_body(&id)).await;
    let app = router(h.st.clone());
    let r = call(&app, "POST", "/v1/battles", &[], battle_frame(&id, 100, 200, b"rec")).await;
    let battle = r.json()["id"].as_str().expect("id").to_string();
    let file = h.st.root.join("battles").join(format!("{battle}.rec.zst"));
    assert!(file.exists());
    let r = post_json(&h, "/v1/install/delete", &json!({ "schema": 1, "install_id": id })).await;
    assert_eq!(r.status, StatusCode::OK);
    assert_eq!(count(&h, "SELECT COUNT(*) FROM pings").await, 0);
    assert_eq!(count(&h, "SELECT COUNT(*) FROM battles").await, 0);
    assert!(!file.exists());
}

#[tokio::test]
async fn the_ip_flood_limit_refuses_then_bans_silently() {
    let limits = Limits { ip_per_minute: 2, ip_flood_strikes: 1, ..Limits::default() };
    let h = harness("flood", limits);
    assert_eq!(post_json(&h, "/v1/ping", &ping_body(&install(13))).await.status, StatusCode::OK);
    assert_eq!(post_json(&h, "/v1/ping", &ping_body(&install(13))).await.status, StatusCode::OK);
    // Third within the minute: a strike, and with one strike allowed, the IP is banned (silent).
    let third = post_json(&h, "/v1/ping", &ping_body(&install(14))).await;
    assert_eq!(third.json(), json!({}));
    let fourth = post_json(&h, "/v1/ping", &ping_body(&install(15))).await;
    assert_eq!(fourth.json(), json!({}));
    assert_eq!(count(&h, "SELECT COUNT(*) FROM bans WHERE kind = 'ip'").await, 1);
}

#[tokio::test]
async fn bans_survive_a_restart_and_the_request_path_reads_no_database() {
    let limits = Limits { ip_per_minute: 2, ip_flood_strikes: 1, ..Limits::default() };
    let h = harness("restart", limits.clone());
    for n in 0..3 {
        post_json(&h, "/v1/ping", &ping_body(&install(20 + n))).await;
    }
    let banned_ip: std::net::IpAddr = "203.0.113.7".parse().expect("an address");
    let Harness { st, _dir } = h;
    assert!(abuse::is_banned(&st, "ip", &abuse::ip_key(&st, banned_ip)));
    drop(st);

    // A restart: the ban is read back from the table at start.
    let st = open_in(&_dir.0, limits.clone());
    let before = st.stats.queries();
    assert!(matches!(abuse::ip_gate(&st, banned_ip).await, Err(ApiError::Silent)));
    assert!(abuse::install_gate(&st, &install(21), false).await.is_ok());
    assert_eq!(st.stats.queries(), before, "the request path reads no database");

    // Install strikes persist too: the second ban of an id is the 7-day one.
    abuse::ban_install(&st, &install(30), "test", NOW).await.expect("bans");
    drop(st);
    let st = open_in(&_dir.0, Limits::default());
    abuse::ban_install(&st, &install(30), "test", NOW).await.expect("bans");
    let until: i64 = st
        .stats
        .call(|c| Ok(c.query_row("SELECT until FROM bans WHERE kind = 'install' AND key = ?1", [install(30)], |r| r.get(0))?))
        .await
        .expect("a row");
    assert_eq!(until, NOW + 7 * DAY);
}

// Cloud saves.

#[tokio::test]
async fn an_account_saves_lists_fetches_and_deletes() {
    let h = harness("saves", Limits::default());
    let key = account(&h).await;
    assert_eq!(key.len(), 64);
    let app = router(h.st.clone());
    let saved = b"a save file, zstd in the real client".to_vec();
    let r = call(&app, "PUT", "/v1/saves", &key_header(&key), save_frame("dt", "map01.dtm", "manual", &saved)).await;
    assert_eq!(r.status, StatusCode::OK);
    let id = r.json()["id"].as_str().expect("id").to_string();
    assert_eq!(r.json()["used_bytes"], json!(saved.len()));

    let list = call(&app, "GET", "/v1/saves", &key_header(&key), vec![]).await.json();
    assert_eq!(list["saves"].as_array().map(Vec::len), Some(1));
    assert_eq!(list["quota_bytes"], json!(20 * 1024 * 1024));

    let got = call(&app, "GET", &format!("/v1/saves/{id}"), &key_header(&key), vec![]).await;
    assert_eq!(got.status, StatusCode::OK);
    let (meta, bytes): (Value, &[u8]) = frame::decode(&got.body).expect("framed");
    assert_eq!(meta["map"], json!("map01.dtm"));
    assert_eq!(bytes, &saved[..]);

    let del = call(&app, "DELETE", &format!("/v1/saves/{id}"), &key_header(&key), vec![]).await;
    assert_eq!(del.status, StatusCode::OK);
    assert_eq!(call(&app, "GET", &format!("/v1/saves/{id}"), &key_header(&key), vec![]).await.status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn a_device_keeps_its_cap_and_another_device_has_its_own() {
    let limits = Limits { saves_per_device: 2, ..Limits::default() };
    let h = harness("per-device", limits);
    let key = account(&h).await;
    let app = router(h.st.clone());
    // Each save has its own content: the same bytes on the same device are a retry, not a new save.
    for map in ["map02.dtm", "map03.dtm"] {
        let r = call(&app, "PUT", "/v1/saves", &key_header(&key), save_frame_from(DEVICE_A, "dt", map, "manual", map.as_bytes())).await;
        assert_eq!(r.status, StatusCode::OK);
    }
    // No per-map window any more: the device's cap refuses the third save, whatever its map or kind.
    let third = call(&app, "PUT", "/v1/saves", &key_header(&key), save_frame_from(DEVICE_A, "dt", "map02.dtm", "quick", b"third")).await;
    assert_eq!(third.status, StatusCode::PAYLOAD_TOO_LARGE);
    assert!(third.json()["error"].as_str().unwrap_or("").contains("Облако заполнено"));
    assert_eq!(cloud_count(&h, "SELECT COUNT(*) FROM saves").await, 2, "nothing was deleted");
    // The other device has its own room.
    let other = call(&app, "PUT", "/v1/saves", &key_header(&key), save_frame_from(DEVICE_B, "dt", "map02.dtm", "manual", b"s")).await;
    assert_eq!(other.status, StatusCode::OK);
    // A save with no device id is a 400: its row must say whose it is.
    let no_device = save_frame_from("", "dt", "map04.dtm", "manual", b"t");
    assert_eq!(call(&app, "PUT", "/v1/saves", &key_header(&key), no_device).await.status, StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn the_list_shows_every_device_with_its_device_id_and_raw_hash() {
    let h = harness("list-devices", Limits::default());
    let key = account(&h).await;
    let app = router(h.st.clone());
    call(&app, "PUT", "/v1/saves", &key_header(&key), save_frame_from(DEVICE_A, "dt", "a.dtm", "manual", b"one")).await;
    call(&app, "PUT", "/v1/saves", &key_header(&key), save_frame_from(DEVICE_B, "dt", "a.dtm", "manual", b"two")).await;
    let list = call(&app, "GET", "/v1/saves", &key_header(&key), vec![]).await.json();
    let saves = list["saves"].as_array().expect("saves");
    assert_eq!(saves.len(), 2);
    assert!(saves.iter().any(|s| s["meta"]["device_id"] == json!(DEVICE_A)));
    assert!(saves.iter().any(|s| s["meta"]["device_id"] == json!(DEVICE_B)));
    assert!(saves.iter().all(|s| s["meta"]["raw_sha256"].as_str().is_some_and(|h| h.len() == 64)));
}

#[tokio::test]
async fn the_twenty_megabyte_quota_refuses_the_save_that_overflows_it() {
    let h = harness("quota", Limits::default());
    let key = account(&h).await;
    let app = router(h.st.clone());
    // Each save has its own content (the same bytes again would be a retry, see put_save).
    let big = |tag: u8| {
        let mut b = vec![7u8; 7 * 1024 * 1024];
        b[0] = tag;
        b
    };
    for (tag, map) in [(1u8, "a.dtm"), (2u8, "b.dtm")] {
        let r = call(&app, "PUT", "/v1/saves", &key_header(&key), save_frame("dt", map, "manual", &big(tag))).await;
        assert_eq!(r.status, StatusCode::OK);
    }
    let third = call(&app, "PUT", "/v1/saves", &key_header(&key), save_frame("dt", "c.dtm", "manual", &big(3))).await;
    assert_eq!(third.status, StatusCode::PAYLOAD_TOO_LARGE);
    assert!(third.json()["error"].as_str().unwrap_or("").contains("Облако заполнено"));
    // Nothing was deleted to make room.
    assert_eq!(cloud_count(&h, "SELECT COUNT(*) FROM saves").await, 2);
}

#[tokio::test]
async fn a_save_whose_bytes_do_not_match_its_header_is_refused() {
    let h = harness("save-sha", Limits::default());
    let key = account(&h).await;
    let mut framed = save_frame("dt", "map01.dtm", "manual", b"abc");
    let last = framed.len() - 1;
    framed[last] ^= 1;
    let r = call(&router(h.st.clone()), "PUT", "/v1/saves", &key_header(&key), framed).await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn a_wrong_key_is_unauthorized() {
    let h = harness("key", Limits::default());
    let _ = account(&h).await;
    let app = router(h.st.clone());
    let none = call(&app, "GET", "/v1/saves", &[], vec![]).await;
    assert_eq!(none.status, StatusCode::UNAUTHORIZED);
    let wrong = call(&app, "GET", "/v1/saves", &key_header(&"f".repeat(64)), vec![]).await;
    assert_eq!(wrong.status, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn a_link_code_gives_the_same_key_once_and_only_within_ten_minutes() {
    let h = harness("link", Limits::default());
    let key = account(&h).await;
    let app = router(h.st.clone());
    let issued = call(&app, "POST", "/v1/link", &key_header(&key), vec![]).await;
    assert_eq!(issued.status, StatusCode::OK);
    let code = issued.json()["code"].as_str().expect("code").to_string();
    assert_eq!(code.len(), 9);
    assert_eq!(&code[4..5], "-");
    assert_eq!(issued.json()["expires_at"], json!(NOW + 600));

    let typed = code.replace('-', "").to_lowercase();
    let body = json!({ "schema": 1, "code": typed }).to_string().into_bytes();
    let redeemed = call(&app, "POST", "/v1/link/redeem", &[], body.clone()).await;
    assert_eq!(redeemed.status, StatusCode::OK);
    assert_eq!(redeemed.json()["key"], json!(key));
    // Used: a second redeem finds nothing.
    assert_eq!(call(&app, "POST", "/v1/link/redeem", &[], body).await.status, StatusCode::BAD_REQUEST);

    // An expired code is refused.
    let again = call(&app, "POST", "/v1/link", &key_header(&key), vec![]).await.json();
    h.st.clock.set(NOW + 601);
    let late = json!({ "schema": 1, "code": again["code"] }).to_string().into_bytes();
    assert_eq!(call(&app, "POST", "/v1/link/redeem", &[], late).await.status, StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn marks_merge_the_best_level_per_map() {
    let h = harness("marks", Limits::default());
    let key = account(&h).await;
    let app = router(h.st.clone());
    let pc = json!({ "schema": 1, "updated_at": 0, "maps": {
        "map01.dtm": { "level": "green", "date": "2026-01-02", "mark": { "won": true } } } });
    call(&app, "PUT", "/v1/marks", &key_header(&key), pc.to_string().into_bytes()).await;
    let phone = json!({ "schema": 1, "updated_at": 0, "maps": {
        "map01.dtm": { "level": "red", "date": "2026-01-09", "mark": { "cheat": true } },
        "map02.dtm": { "level": "grey", "date": "2026-01-09", "mark": {} } } });
    let merged = call(&app, "PUT", "/v1/marks", &key_header(&key), phone.to_string().into_bytes()).await.json();
    assert_eq!(merged["maps"]["map01.dtm"]["level"], json!("green"));
    assert_eq!(merged["maps"]["map02.dtm"]["level"], json!("grey"));
    let got = call(&app, "GET", "/v1/marks", &key_header(&key), vec![]).await.json();
    assert_eq!(got["maps"].as_object().map(|m| m.len()), Some(2));
}

#[tokio::test]
async fn settings_merge_per_key_and_the_newest_change_wins() {
    let h = harness("settings", Limits::default());
    let key = account(&h).await;
    let app = router(h.st.clone());
    let a = json!({ "schema": 1, "values": { "speed": { "value": "fast", "changed_at": 100 } } });
    call(&app, "PUT", "/v1/settings", &key_header(&key), a.to_string().into_bytes()).await;
    let b = json!({ "schema": 1, "values": {
        "speed": { "value": "slow", "changed_at": 50 }, "lang": { "value": "en", "changed_at": 60 } } });
    let merged = call(&app, "PUT", "/v1/settings", &key_header(&key), b.to_string().into_bytes()).await.json();
    assert_eq!(merged["values"]["speed"]["value"], json!("fast"));
    assert_eq!(merged["values"]["lang"]["value"], json!("en"));
}

#[tokio::test]
async fn hub_and_bench_are_stored_for_the_account() {
    let h = harness("hub-bench", Limits::default());
    let key = account(&h).await;
    let app = router(h.st.clone());
    let hub = json!({ "schema": 1, "updated_at": 10, "items": [ { "id": "community-pack", "kind": "map", "version": "1" } ] });
    call(&app, "PUT", "/v1/hub", &key_header(&key), hub.to_string().into_bytes()).await;
    let got = call(&app, "GET", "/v1/hub", &key_header(&key), vec![]).await.json();
    assert_eq!(got["items"].as_array().map(Vec::len), Some(1));
    let bench = json!({ "schema": 1, "razdor": "1.5.4", "at": NOW, "device": {
        "os": "linux", "os_version": "6", "gpu": "x", "gpu_driver": "1", "cpu_cores": 4, "ram_mb": 8000,
        "screen_w": 1280, "screen_h": 720, "scale_pct": 100 }, "settings": {}, "scenes": [
        { "name": "map", "median_ms": 12.0, "p99_ms": 20.0, "frames": 600 } ] });
    assert_eq!(call(&app, "POST", "/v1/bench", &key_header(&key), bench.to_string().into_bytes()).await.status, StatusCode::OK);
    let list = call(&app, "GET", "/v1/bench", &key_header(&key), vec![]).await.json();
    assert_eq!(list.as_array().map(Vec::len), Some(1));
}

#[tokio::test]
async fn deleting_the_account_removes_its_files_and_its_key() {
    let h = harness("account-delete", Limits::default());
    let key = account(&h).await;
    let app = router(h.st.clone());
    let r = call(&app, "PUT", "/v1/saves", &key_header(&key), save_frame("dt", "map01.dtm", "manual", b"s")).await;
    assert_eq!(r.status, StatusCode::OK);
    let account_dir = h.st.root.join("saves");
    assert!(std::fs::read_dir(&account_dir).expect("dir").next().is_some());
    assert_eq!(call(&app, "DELETE", "/v1/account", &key_header(&key), vec![]).await.status, StatusCode::OK);
    assert_eq!(cloud_count(&h, "SELECT COUNT(*) FROM accounts").await, 0);
    assert_eq!(cloud_count(&h, "SELECT COUNT(*) FROM saves").await, 0);
    assert_eq!(std::fs::read_dir(&account_dir).expect("dir").count(), 0);
    assert_eq!(call(&app, "GET", "/v1/saves", &key_header(&key), vec![]).await.status, StatusCode::UNAUTHORIZED);
}

// Retention, the dashboard and the health check.

#[tokio::test]
async fn retention_folds_old_rows_into_daily_aggregates() {
    let h = harness("retention", Limits::default());
    let id = install(20);
    post_json(&h, "/v1/ping", &ping_body(&id)).await;
    let batch = json!({ "schema": 1, "install_id": id, "razdor": "1.5.4", "events": [
        progress_event(NOW),
        { "at": NOW, "kind": "map_start", "map": "map01.dtm", "map_hash": "0123456789abcdef",
          "difficulty": "normal", "ai_strength": "standard", "experiments": ["six-cells"] } ] });
    post_json(&h, "/v1/events", &batch).await;
    assert_eq!(count(&h, "SELECT COUNT(*) FROM pings").await, 1);

    h.st.clock.set(NOW + 200 * 86_400);
    let report = retention::run_once(&h.st).await.expect("runs");
    assert_eq!(report.pings, 1);
    assert_eq!(report.events, 2);
    assert_eq!(count(&h, "SELECT COUNT(*) FROM pings").await, 0);
    assert_eq!(count(&h, "SELECT COUNT(*) FROM events").await, 0);
    assert_eq!(count(&h, "SELECT SUM(installs) FROM daily_players").await, 1);
    assert_eq!(count(&h, "SELECT SUM(count) FROM daily_events WHERE kind = 'progress'").await, 1);
    assert_eq!(count(&h, "SELECT SUM(count) FROM daily_events WHERE kind = 'experiment' AND outcome = 'six-cells'").await, 1);
    // Running it again adds nothing.
    let again = retention::run_once(&h.st).await.expect("runs");
    assert_eq!(again.pings + again.events, 0);
    assert_eq!(count(&h, "SELECT SUM(installs) FROM daily_players").await, 1);
}

#[tokio::test]
async fn the_dashboard_needs_the_password_and_shows_the_numbers() {
    let h = harness("admin", Limits::default());
    post_json(&h, "/v1/ping", &ping_body(&install(21))).await;
    let app = router(h.st.clone());
    let form = |pw: &str| format!("password={pw}").into_bytes();
    let form_header = [("content-type", "application/x-www-form-urlencoded".to_string())];
    let wrong = call(&app, "POST", "/admin/login", &form_header, form("nope")).await;
    assert_eq!(wrong.status, StatusCode::UNAUTHORIZED);

    let ok = call(&app, "POST", "/admin/login", &form_header, form("pw")).await;
    assert_eq!(ok.status, StatusCode::SEE_OTHER);
    let set = ok.headers.get(header::SET_COOKIE).and_then(|v| v.to_str().ok()).expect("cookie").to_string();
    let token = set.split(';').next().expect("pair").to_string();

    let page = call(&app, "GET", "/admin", &[("cookie", token.clone())], vec![]).await;
    assert_eq!(page.status, StatusCode::OK);
    let html = String::from_utf8_lossy(&page.body).to_string();
    assert!(html.contains("Players per day"));
    assert!(html.contains("1.5.4"));

    let anon = call(&app, "GET", "/admin", &[], vec![]).await;
    assert!(String::from_utf8_lossy(&anon.body).contains("type=\"password\""));

    let api = call(&app, "GET", "/admin/api/summary.json", &[("x-razdor-admin", TOKEN.into())], vec![]).await;
    assert_eq!(api.status, StatusCode::OK);
    assert_eq!(api.json()["players_per_day"][0]["value"], json!(1));
    let no_token = call(&app, "GET", "/admin/api/summary.json", &[], vec![]).await;
    assert_eq!(no_token.status, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn the_dashboard_escapes_player_text() {
    let h = harness("escape", Limits::default());
    let report = json!({
        "schema": 1, "install_id": install(22), "razdor": "1.5.4", "platform": "linux", "game": "dt", "screen": "map",
        "at": NOW, "settings": {}, "panic_text": "panicked at src/x.rs:1:1:\n<script>alert(1)</script>",
        "log": [], "has_save": false
    });
    post_json(&h, "/v1/crash", &report).await;
    let sm = summary::build(&h.st, 30).await.expect("builds");
    assert_eq!(sm.crashes.len(), 1);
    let html = admin::render(&sm);
    assert!(!html.contains("<script>alert"));
    assert!(html.contains("&lt;script&gt;"));
}

/// Seeds raw rows directly (install, day, razdor, quarantined) and crash rows (location, message,
/// day, razdor, quarantined), then reads the summary's numbers.
#[tokio::test]
async fn the_summary_has_overview_versions_releases_and_crash_rates() {
    let h = harness("summary-data", Limits::default());
    let t = day_of(NOW);
    let pings: Vec<(String, i64, &str, i64)> = vec![
        (install(1), t - 20, "1.5.4", 0),
        (install(1), t - 2, "1.5.4", 0),
        (install(2), t - 10, "1.5.4", 0),
        (install(2), t - 1, "1.6.0", 0),
        (install(3), t - 3, "1.6.0", 0),
        (install(3), t, "1.6.0", 0),
        (install(4), t - 1, "1.6.0", 0),
        (install(5), t, "1.6.0", 1), // quarantined: counts nowhere
        (install(6), t - 1, "1.10.0", 0),
    ];
    let crashes: Vec<(&str, &str, i64, &str, i64)> = vec![
        ("a.rs:1", "boom", t - 1, "1.6.0", 0),
        ("a.rs:1", "boom", t - 3, "1.6.0", 0),
        ("b.rs:2", "oops", t - 10, "1.5.4", 0),
        ("b.rs:2", "oops", t - 12, "1.5.4", 1), // quarantined
        ("c.rs:3", "old", t - 20, "1.5.4", 0),
        ("d.rs:4", "new", t, "1.10.0", 0),
    ];
    h.st.stats
        .call(move |c| {
            for (install_id, day, razdor, q) in &pings {
                c.execute(
                    "INSERT INTO pings (install_id, day, received_at, razdor, platform, game, lang, quarantined)
                     VALUES (?1, ?2, ?3, ?4, 'linux', 'dt', 'ru', ?5)",
                    params![install_id, day, *day * DAY, razdor, q],
                )?;
            }
            for (i, (loc, msg, day, razdor, q)) in crashes.iter().enumerate() {
                c.execute(
                    "INSERT INTO crashes (id, install_id, received_at, day, razdor, platform, game, screen,
                       panic_loc, panic_msg, report_file, quarantined)
                     VALUES (?1, ?2, ?3, ?4, ?5, 'linux', 'dt', 'map', ?6, ?7, '', ?8)",
                    params![format!("crash-{i}"), install(9), *day * DAY, day, razdor, loc, msg, q],
                )?;
            }
            Ok(())
        })
        .await
        .expect("seeds");

    let sm = summary::build(&h.st, 30).await.expect("builds");
    assert_eq!(sm.range_days, 30);
    assert_eq!(
        sm.overview,
        summary::Overview {
            players_7d: 5,
            players_prev_7d: 1,
            new_installs_7d: 3,
            new_installs_prev_7d: 1,
            crashes_7d: 3,
            crashes_prev_7d: 1,
        }
    );
    let per_day: Vec<(String, String, i64)> =
        sm.versions_per_day.iter().map(|v| (v.day.clone(), v.version.clone(), v.installs)).collect();
    let expected: Vec<(String, String, i64)> = vec![
        (ymd(t - 20), "1.5.4".into(), 1),
        (ymd(t - 10), "1.5.4".into(), 1),
        (ymd(t - 3), "1.6.0".into(), 1),
        (ymd(t - 2), "1.5.4".into(), 1),
        (ymd(t - 1), "1.10.0".into(), 1),
        (ymd(t - 1), "1.6.0".into(), 2),
        (ymd(t), "1.6.0".into(), 1),
    ];
    assert_eq!(per_day, expected);
    let releases: Vec<(String, String)> =
        sm.releases.iter().map(|r| (r.version.clone(), r.first_day.clone())).collect();
    assert_eq!(
        releases,
        vec![
            ("1.5.4".to_string(), ymd(t - 20)),
            ("1.6.0".to_string(), ymd(t - 3)),
            ("1.10.0".to_string(), ymd(t - 1)),
        ]
    );
    assert_eq!(sm.latest_version, "1.10.0");
    assert_eq!(sm.previous_version, "1.6.0");
    let rates: Vec<(String, i64, i64)> =
        sm.crash_rates.iter().map(|r| (r.version.clone(), r.crashes, r.installs)).collect();
    assert_eq!(
        rates,
        vec![
            ("1.10.0".to_string(), 1, 1),
            ("1.6.0".to_string(), 2, 3),
            ("1.5.4".to_string(), 2, 2),
        ]
    );
    let row = |loc: &str| sm.crashes.iter().find(|c| c.location == loc).expect("row");
    let group_a = row("a.rs:1");
    assert_eq!((group_a.count, group_a.first_day.as_str(), group_a.first_version.as_str()), (2, ymd(t - 3).as_str(), "1.6.0"));
    assert!(!group_a.is_new);
    assert!(row("d.rs:4").is_new, "a group that began on the newest version is new");
    assert!(!row("b.rs:2").is_new);
    assert_eq!(row("b.rs:2").count, 1, "the quarantined crash is not counted");

    // The chart range: 7 days keeps only the releases that began in the last week; 45 is clamped to 30.
    let week = summary::build(&h.st, 7).await.expect("builds");
    assert_eq!(week.range_days, 7);
    assert_eq!(week.releases.iter().map(|r| r.version.as_str()).collect::<Vec<_>>(), ["1.6.0", "1.10.0"]);
    assert_eq!(week.versions_per_day.len(), 5);
    assert_eq!(summary::build(&h.st, 45).await.expect("builds").range_days, 30);
}

#[tokio::test]
async fn healthz_answers_ok() {
    let h = harness("health", Limits::default());
    let r = call(&router(h.st.clone()), "GET", "/healthz", &[], vec![]).await;
    assert_eq!(r.status, StatusCode::OK);
    assert_eq!(r.body, b"ok");
}

#[tokio::test]
async fn a_redeemed_or_expired_link_row_is_gone() {
    let h = harness("links-sweep", Limits::default());
    let key = account(&h).await;
    let app = router(h.st.clone());
    let issued = call(&app, "POST", paths::LINK, &key_header(&key), vec![]).await.json();
    let code = issued["code"].as_str().expect("code").to_string();
    let body = json!({ "schema": 1, "code": code }).to_string().into_bytes();
    assert_eq!(call(&app, "POST", paths::LINK_REDEEM, &[], body).await.status, StatusCode::OK);
    assert_eq!(cloud_count(&h, "SELECT COUNT(*) FROM links").await, 0, "a redeemed code is deleted");

    // An expired code that nobody redeems is swept by the minute job (its key goes with it).
    call(&app, "POST", paths::LINK, &key_header(&key), vec![]).await;
    assert_eq!(cloud_count(&h, "SELECT COUNT(*) FROM links").await, 1);
    assert_eq!(cloud::sweep_links(&h.st).await.expect("sweeps"), 0, "a live code stays");
    h.st.clock.set(NOW + 601);
    assert_eq!(cloud::sweep_links(&h.st).await.expect("sweeps"), 1);
    assert_eq!(cloud_count(&h, "SELECT COUNT(*) FROM links").await, 0);
}

#[tokio::test]
async fn saves_per_account_zero_size_and_map_names_are_checked() {
    let limits = Limits { saves_per_account: 2, ..Limits::default() };
    let h = harness("save-caps", limits);
    let key = account(&h).await;
    let app = router(h.st.clone());
    let headers = key_header(&key);
    let put = |game: &str, map: &str, bytes: &[u8]| {
        let body = save_frame(game, map, "manual", bytes);
        let headers = headers.clone();
        let app = app.clone();
        async move { call(&app, "PUT", "/v1/saves", &headers, body).await }
    };
    // An empty save and an over-long or control-character map name are 400s.
    assert_eq!(put("dt", "Карта", b"").await.status, StatusCode::BAD_REQUEST);
    assert_eq!(put("dt", &"а".repeat(201), b"x").await.status, StatusCode::BAD_REQUEST);
    assert_eq!(put("dt", "Карта\nдве", b"x").await.status, StatusCode::BAD_REQUEST);
    // The row cap: two saves stored, the third is the cloud-full refusal (413), nothing deleted.
    assert_eq!(put("dt", "Карта1", b"one").await.status, StatusCode::OK);
    assert_eq!(put("dt", "Карта2", b"two").await.status, StatusCode::OK);
    let third = put("dt", "Карта3", b"three").await;
    assert_eq!(third.status, StatusCode::PAYLOAD_TOO_LARGE);
    assert!(third.json()["error"].as_str().unwrap_or("").contains("Облако заполнено"));
    assert_eq!(cloud_count(&h, "SELECT COUNT(*) FROM saves").await, 2);
}

#[tokio::test]
async fn idle_accounts_expire_with_their_saves_after_the_expiry() {
    let h = harness("expiry", Limits::default());
    let key = account(&h).await;
    let app = router(h.st.clone());
    let r = call(&app, "PUT", "/v1/saves", &key_header(&key), save_frame("dt", "map01.dtm", "manual", b"s")).await;
    assert_eq!(r.status, StatusCode::OK);
    // A cloud request on day 80 marks the account used: its ninety days start again then.
    h.st.clock.set(NOW + 80 * 86_400);
    assert_eq!(call(&app, "GET", "/v1/hub", &key_header(&key), vec![]).await.status, StatusCode::OK);
    h.st.clock.set(NOW + 150 * 86_400);
    let report = retention::run_once(&h.st).await.expect("runs");
    assert_eq!(report.accounts, 0);
    assert_eq!(cloud_count(&h, "SELECT COUNT(*) FROM accounts").await, 1);
    // Day 171: idle since day 80, past the ninety days. The row and its save files go.
    h.st.clock.set(NOW + 171 * 86_400);
    let report = retention::run_once(&h.st).await.expect("runs");
    assert_eq!(report.accounts, 1);
    assert_eq!(cloud_count(&h, "SELECT COUNT(*) FROM accounts").await, 0);
    assert_eq!(cloud_count(&h, "SELECT COUNT(*) FROM saves").await, 0);
    assert_eq!(std::fs::read_dir(h.st.root.join("saves")).expect("dir").count(), 0);
}

#[tokio::test]
async fn expiry_zero_keeps_every_account() {
    let limits = Limits { account_expiry_days: 0, ..Limits::default() };
    let h = harness("expiry-off", limits);
    account(&h).await;
    h.st.clock.set(NOW + 1000 * 86_400);
    let report = retention::run_once(&h.st).await.expect("runs");
    assert_eq!(report.accounts, 0);
    assert_eq!(cloud_count(&h, "SELECT COUNT(*) FROM accounts").await, 1);
}

#[tokio::test]
async fn an_old_cloud_database_counts_its_accounts_as_used_at_the_upgrade() {
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!("old-cloud-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("dir");
    let _dir = Dir(dir.clone());
    {
        let c = rusqlite::Connection::open(dir.join("cloud.sqlite")).expect("opens");
        c.execute_batch(
            "CREATE TABLE accounts (id TEXT PRIMARY KEY, key_hash TEXT NOT NULL UNIQUE, created_at INTEGER NOT NULL);
             INSERT INTO accounts VALUES ('old', 'hash', 5);",
        )
        .expect("the old schema");
    }
    let cfg = Config { data_dir: dir.clone(), ..Config::default() };
    let st = AppState::open(cfg, Clock::fixed(NOW)).expect("opens over the old file");
    let last: i64 = st
        .cloud
        .call(|c| Ok(c.query_row("SELECT last_active FROM accounts WHERE id = 'old'", [], |r| r.get(0))?))
        .await
        .expect("reads");
    assert_eq!(last, NOW);
}

#[tokio::test]
async fn an_old_saves_table_gets_the_device_columns_with_empty_defaults() {
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!("old-saves-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("dir");
    let _dir = Dir(dir.clone());
    {
        let c = rusqlite::Connection::open(dir.join("cloud.sqlite")).expect("opens");
        c.execute_batch(
            "CREATE TABLE saves (id TEXT PRIMARY KEY, account_id TEXT NOT NULL, game TEXT NOT NULL, map TEXT NOT NULL,
             kind TEXT NOT NULL, device TEXT NOT NULL, name TEXT NOT NULL, saved_at INTEGER NOT NULL, razdor TEXT NOT NULL,
             size INTEGER NOT NULL, sha256 TEXT NOT NULL, pinned INTEGER NOT NULL, created_at INTEGER NOT NULL);
             INSERT INTO saves VALUES ('old-row', 'acc', 'dt', 'a.dtm', 'manual', 'PC', 'slot', 5, '1.5.4', 3, 'aa', 0, 5);",
        )
        .expect("the old saves table");
    }
    let cfg = Config { data_dir: dir.clone(), ..Config::default() };
    let st = AppState::open(cfg, Clock::fixed(NOW)).expect("opens over the old file");
    let (device, raw): (String, String) = st
        .cloud
        .call(|c| Ok(c.query_row("SELECT device_id, raw_sha256 FROM saves WHERE id = 'old-row'", [], |r| Ok((r.get(0)?, r.get(1)?)))?))
        .await
        .expect("reads");
    assert_eq!((device.as_str(), raw.as_str()), ("", ""), "an old row belongs to no device");
}

/// A harness whose disk's free bytes are read from `free` (the service's statvfs is replaced).
fn harness_disk(name: &str, limits: Limits, free: Arc<AtomicU64>) -> Harness {
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!("{name}-{}-{n}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let cfg = Config {
        data_dir: dir.clone(),
        trust_proxy: true,
        secure_cookies: false,
        admin_token_sha256: Some(sha256_hex(&[TOKEN.as_bytes()])),
        admin_password_hash: Some(admin::hash_password("pw").expect("hashes")),
        limits,
        ..Config::default()
    };
    let disk = Box::new(move || free.load(Ordering::Relaxed));
    let st = AppState::open_with(cfg, Clock::fixed(NOW), disk).expect("opens");
    Harness { st, _dir: Dir(dir) }
}

#[tokio::test]
async fn over_the_storage_budget_uploads_are_refused_and_the_rest_works() {
    let limits = Limits { max_data_bytes: 1, ..Limits::default() };
    let h = harness_disk("budget-bytes", limits, Arc::new(AtomicU64::new(1 << 40)));
    let key = account(&h).await;
    let app = router(h.st.clone());
    let id = install(20);
    // The budget is not yet spent: the first save goes in and takes it past its one byte.
    let put = call(&app, "PUT", "/v1/saves", &key_header(&key), save_frame("dt", "map01.dtm", "manual", b"s")).await;
    assert_eq!(put.status, StatusCode::OK);
    let save = put.json()["id"].as_str().expect("an id").to_string();
    let crash = json!({
        "schema": 1, "install_id": id, "razdor": "1.5.4", "platform": "linux", "game": "dt", "screen": "map",
        "at": NOW, "settings": {}, "panic_text": "panicked at src/x.rs:1:1:\nboom", "log": [], "has_save": false
    });
    assert_eq!(post_json(&h, "/v1/crash", &crash).await.status, StatusCode::TOO_MANY_REQUESTS);
    assert_eq!(call(&app, "POST", "/v1/battles", &[], battle_frame(&id, 100, 200, b"rec")).await.status, StatusCode::TOO_MANY_REQUESTS);
    let more = call(&app, "PUT", "/v1/saves", &key_header(&key), save_frame("dt", "map02.dtm", "manual", b"t")).await;
    assert_eq!(more.status, StatusCode::INSUFFICIENT_STORAGE);
    assert!(more.json()["error"].as_str().unwrap_or("").contains("Облако заполнено"));
    assert_eq!(post_json(&h, "/v1/account", &json!({ "schema": 1 })).await.status, StatusCode::INSUFFICIENT_STORAGE);
    // Pings and reads keep working.
    assert_eq!(post_json(&h, "/v1/ping", &ping_body(&id)).await.status, StatusCode::OK);
    assert_eq!(call(&app, "GET", "/v1/hub", &key_header(&key), vec![]).await.status, StatusCode::OK);
    assert_eq!(count(&h, "SELECT COUNT(*) FROM battles").await, 0);
    // Deleting the save gives its bytes back: the budget is under its cap and a battle is stored.
    assert_eq!(call(&app, "DELETE", &format!("/v1/saves/{save}"), &key_header(&key), vec![]).await.status, StatusCode::OK);
    assert_eq!(h.st.budget.used(), 0);
    assert_eq!(call(&app, "POST", "/v1/battles", &[], battle_frame(&id, 100, 200, b"rec")).await.status, StatusCode::OK);
}

#[tokio::test]
async fn under_the_free_space_floor_uploads_wait_for_space() {
    let free = Arc::new(AtomicU64::new(1 << 40));
    let limits = Limits { min_free_bytes: 1000, ..Limits::default() };
    let h = harness_disk("budget-free", limits, free.clone());
    let key = account(&h).await;
    let app = router(h.st.clone());
    free.store(10, Ordering::Relaxed);
    let hdr = key_header(&key);
    let put = || call(&app, "PUT", "/v1/saves", &hdr, save_frame("dt", "map01.dtm", "manual", b"s"));
    assert_eq!(put().await.status, StatusCode::INSUFFICIENT_STORAGE);
    assert_eq!(post_json(&h, "/v1/ping", &ping_body(&install(21))).await.status, StatusCode::OK);
    free.store(1 << 40, Ordering::Relaxed);
    assert_eq!(put().await.status, StatusCode::OK);
}

#[tokio::test]
async fn the_stored_bytes_are_counted_again_at_start() {
    let h = harness("budget-scan", Limits::default());
    let id = install(22);
    assert_eq!(call(&router(h.st.clone()), "POST", "/v1/battles", &[], battle_frame(&id, 100, 200, b"rec")).await.status, StatusCode::OK);
    let used = h.st.budget.used();
    assert!(used > 0);
    let cfg = Config { data_dir: h.st.root.clone(), ..Config::default() };
    let again = AppState::open(cfg, Clock::fixed(NOW)).expect("opens");
    assert_eq!(again.budget.used(), used);
}

// Retries: a lost answer is sent again, and the server answers it without a second copy.

#[tokio::test]
async fn a_retried_save_is_one_row_with_the_same_id() {
    let h = harness("save-retry", Limits::default());
    let key = account(&h).await;
    let app = router(h.st.clone());
    let bytes = b"a save retried after a lost answer".to_vec();
    let frame = save_frame("dt", "map01.dtm", "manual", &bytes);
    let first = call(&app, "PUT", "/v1/saves", &key_header(&key), frame.clone()).await;
    let second = call(&app, "PUT", "/v1/saves", &key_header(&key), frame).await;
    assert_eq!(first.status, StatusCode::OK);
    assert_eq!(second.status, StatusCode::OK);
    assert_eq!(first.json()["id"], second.json()["id"]);
    assert_eq!(second.json()["used_bytes"], json!(bytes.len()), "counted once");
    assert_eq!(cloud_count(&h, "SELECT COUNT(*) FROM saves").await, 1);

    // The same bytes and device under another name, pinned: the existing row, unchanged.
    let raw = sha256_hex(&[bytes.as_slice()]);
    let renamed_meta = json!({
        "schema": 1, "game": "dt", "map": "map01.dtm", "kind": "quick", "device_id": DEVICE_A, "device": "PC",
        "name": "renamed", "saved_at": NOW, "razdor": "1.5.4", "size": bytes.len(), "sha256": raw,
        "raw_sha256": raw, "pinned": true
    });
    let renamed = frame::encode(&renamed_meta, &bytes).expect("frames");
    let again = call(&app, "PUT", "/v1/saves", &key_header(&key), renamed).await;
    assert_eq!(again.status, StatusCode::OK);
    assert_eq!(again.json()["id"], first.json()["id"]);
    assert_eq!(cloud_count(&h, "SELECT COUNT(*) FROM saves WHERE pinned = 1").await, 0, "the row keeps its own pin");
    assert_eq!(cloud_count(&h, "SELECT COUNT(*) FROM saves").await, 1);
}

#[tokio::test]
async fn a_save_with_other_content_is_a_new_row() {
    let h = harness("save-other", Limits::default());
    let key = account(&h).await;
    let app = router(h.st.clone());
    let bytes = b"the first save".to_vec();
    let other = b"a different save".to_vec();
    let first = call(&app, "PUT", "/v1/saves", &key_header(&key), save_frame("dt", "map01.dtm", "manual", &bytes)).await;
    let second = call(&app, "PUT", "/v1/saves", &key_header(&key), save_frame("dt", "map01.dtm", "manual", &other)).await;
    assert_eq!(second.status, StatusCode::OK);
    assert_ne!(first.json()["id"], second.json()["id"]);
    assert_eq!(second.json()["used_bytes"], json!(bytes.len() + other.len()));
    assert_eq!(cloud_count(&h, "SELECT COUNT(*) FROM saves").await, 2);
}

#[tokio::test]
async fn a_retried_account_creation_with_the_same_key_makes_one_account() {
    let h = harness("account-retry", Limits::default());
    let key = "ab".repeat(32);
    let body = json!({ "schema": 1, "key": key });
    let first = post_json(&h, "/v1/account", &body).await;
    let second = post_json(&h, "/v1/account", &body).await;
    assert_eq!(first.status, StatusCode::OK);
    assert_eq!(second.status, StatusCode::OK);
    assert_eq!(first.json()["key"], json!(key));
    assert_eq!(second.json()["key"], json!(key));
    assert_eq!(cloud_count(&h, "SELECT COUNT(*) FROM accounts").await, 1);
    let app = router(h.st.clone());
    assert_eq!(call(&app, "GET", "/v1/saves", &key_header(&key), vec![]).await.status, StatusCode::OK);

    // Without a key the server makes one, as before.
    let made = account(&h).await;
    assert_eq!(made.len(), 64);
    assert_ne!(made, key);
    assert_eq!(cloud_count(&h, "SELECT COUNT(*) FROM accounts").await, 2);
}

#[tokio::test]
async fn an_invalid_account_key_is_a_bad_request() {
    let h = harness("account-bad-key", Limits::default());
    for key in ["zz".repeat(32), "ab".repeat(8)] {
        let r = post_json(&h, "/v1/account", &json!({ "schema": 1, "key": key })).await;
        assert_eq!(r.status, StatusCode::BAD_REQUEST, "key {key}");
    }
    assert_eq!(cloud_count(&h, "SELECT COUNT(*) FROM accounts").await, 0);
}

#[tokio::test]
async fn a_429_says_how_long_to_wait() {
    let limits = Limits { ip_per_minute: 1, ip_flood_strikes: 5, ..Limits::default() };
    let h = harness("retry-after", limits);
    assert_eq!(post_json(&h, "/v1/ping", &ping_body(&install(21))).await.status, StatusCode::OK);
    let refused = post_json(&h, "/v1/ping", &ping_body(&install(22))).await;
    assert_eq!(refused.status, StatusCode::TOO_MANY_REQUESTS);
    // The minute window opened at NOW, so the honest wait is the whole minute.
    assert_eq!(refused.headers.get(header::RETRY_AFTER).and_then(|v| v.to_str().ok()), Some("60"));
}

#[tokio::test]
async fn an_unverified_verdict_is_listed_filtered_and_migrated_from_suspicious() {
    let h = harness("verdict-unverified", Limits::default());
    let app = router(h.st.clone());
    let token = vec![("x-razdor-admin", TOKEN.to_string())];
    let (a, b, c) = (install(31), install(32), install(33));
    let mut ids = Vec::new();
    for (id, record) in [(&a, &b"one"[..]), (&b, &b"two"[..]), (&c, &b"three"[..])] {
        let r = call(&app, "POST", "/v1/battles", &[], battle_frame_tagged(id, 100, 200, record, "dt", json!([]))).await;
        assert_eq!(r.status, StatusCode::OK);
        ids.push(r.json()["id"].as_str().expect("an id").to_string());
    }
    let (first, second, third) = (ids[0].clone(), ids[1].clone(), ids[2].clone());

    // unverified needs a reason, as suspicious does.
    let bare = json!({ "schema": 1, "battle_id": first, "kind": "unverified" });
    assert_eq!(call(&app, "POST", "/v1/verdicts", &token, bare.to_string().into_bytes()).await.status, StatusCode::BAD_REQUEST);
    let verdicts = [("unverified", &first, "a mod's unit"), ("suspicious", &second, "turn 2 differs")];
    for (kind, id, reason) in verdicts {
        let v = json!({ "schema": 1, "battle_id": id, "kind": kind, "reason": reason });
        assert_eq!(call(&app, "POST", "/v1/verdicts", &token, v.to_string().into_bytes()).await.status, StatusCode::OK);
    }

    let list = call(&app, "GET", "/v1/battles", &token, vec![]).await.json();
    let verdict_of = |id: &str| -> Value {
        list["rows"].as_array().unwrap().iter().find(|r| r["id"] == json!(id)).unwrap()["verdict"].clone()
    };
    assert_eq!(verdict_of(&first), json!("unverified"));
    assert_eq!(verdict_of(&second), json!("suspicious"));
    assert_eq!(verdict_of(&third), Value::Null);
    let only = call(&app, "GET", "/v1/battles?verdict=unverified", &token, vec![]).await.json();
    assert_eq!(only["rows"].as_array().map(Vec::len), Some(1));
    assert_eq!(only["rows"][0]["id"], json!(first));
    assert_eq!(call(&app, "GET", "/v1/battles?verdict=maybe", &token, vec![]).await.status, StatusCode::BAD_REQUEST);
    let pending = call(&app, "GET", "/v1/battles?pending=1", &token, vec![]).await.json();
    assert_eq!(pending["rows"].as_array().map(Vec::len), Some(1));

    // An old server stored the verifier's unverified as suspicious with the prefix: the startup migration
    // moves it, leaves a real suspicious alone, and a second run changes nothing.
    let old = first.clone();
    h.st.stats
        .call(move |c| {
            c.execute(
                "UPDATE battles SET verdict = 'suspicious', verdict_reason = 'unverified: a mod''s unit' WHERE id = ?1",
                params![old],
            )?;
            Ok(())
        })
        .await
        .expect("the old row");
    for _ in 0..2 {
        h.st.stats.call(|c| Ok(razdor_server::schema::migrate_stats(c)?)).await.expect("the migration");
    }
    let check = first.clone();
    let row = h
        .st
        .stats
        .read(move |c| {
            Ok(c.query_row("SELECT verdict, verdict_reason FROM battles WHERE id = ?1", params![check], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
            })?)
        })
        .await
        .expect("the row");
    assert_eq!(row, ("unverified".to_string(), "a mod's unit".to_string()));
    let still = call(&app, "GET", "/v1/battles?verdict=suspicious", &token, vec![]).await.json();
    assert_eq!(still["rows"].as_array().map(Vec::len), Some(1));
    assert_eq!(still["rows"][0]["id"], json!(second));
}

/// A link-out body (`/v1/out`): the link, the place it was clicked from, and whether it was the
/// sender's first click on that link.
fn out_body(link: &str, from: &str, first: bool) -> Value {
    json!({ "link": link, "from": from, "first": first })
}

#[tokio::test]
async fn a_link_out_counts_a_click_and_its_first() {
    let h = harness("out", Limits::default());
    let r = post_json(&h, "/v1/out", &out_body("thorny-times", "site-footer", true)).await;
    assert_eq!(r.status, StatusCode::NO_CONTENT);
    assert_eq!(count(&h, "SELECT COALESCE(SUM(clicks), 0) FROM daily_out").await, 1);
    assert_eq!(count(&h, "SELECT COALESCE(SUM(firsts), 0) FROM daily_out").await, 1);
    let again = post_json(&h, "/v1/out", &out_body("thorny-times", "site-footer", false)).await;
    assert_eq!(again.status, StatusCode::NO_CONTENT);
    assert_eq!(count(&h, "SELECT COALESCE(SUM(clicks), 0) FROM daily_out").await, 2);
    assert_eq!(count(&h, "SELECT COALESCE(SUM(firsts), 0) FROM daily_out").await, 1);
}

#[tokio::test]
async fn a_link_out_sent_as_text_plain_is_accepted() {
    let h = harness("out-text", Limits::default());
    let body = out_body("thorny-times", "site-home-button", true).to_string().into_bytes();
    let r = call(&router(h.st.clone()), "POST", "/v1/out", &[("content-type", "text/plain;charset=UTF-8".into())], body)
        .await;
    assert_eq!(r.status, StatusCode::NO_CONTENT);
    assert_eq!(count(&h, "SELECT COALESCE(SUM(clicks), 0) FROM daily_out").await, 1);
}

#[tokio::test]
async fn a_link_out_from_an_unknown_place_is_a_400() {
    let h = harness("out-bad", Limits::default());
    let r = post_json(&h, "/v1/out", &out_body("thorny-times", "elsewhere", true)).await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST);
    assert_eq!(count(&h, "SELECT COUNT(*) FROM daily_out").await, 0);
}

#[tokio::test]
async fn the_21st_link_out_from_one_ip_in_a_day_is_not_counted() {
    let h = harness("out-cap", Limits::default());
    for _ in 0..21 {
        let r = post_json(&h, "/v1/out", &out_body("thorny-times", "game-desktop", false)).await;
        assert_eq!(r.status, StatusCode::NO_CONTENT);
    }
    assert_eq!(count(&h, "SELECT COALESCE(SUM(clicks), 0) FROM daily_out").await, 20);
}

#[tokio::test]
async fn a_link_out_day_is_clamped_to_the_last_week() {
    let h = harness("out-day", Limits::default());
    let today = day_of(NOW);
    let mut body = out_body("thorny-times", "site-popup", false);
    body["day"] = json!(today - 30);
    assert_eq!(post_json(&h, "/v1/out", &body).await.status, StatusCode::NO_CONTENT);
    assert_eq!(count(&h, "SELECT MIN(day) FROM daily_out").await, today - 7);
}

#[tokio::test]
async fn the_summary_and_the_dashboard_show_the_link_outs() {
    let h = harness("out-summary", Limits::default());
    let empty = summary::build(&h.st, 30).await.expect("builds");
    assert!(empty.links_out.is_empty());
    assert!(admin::render(&empty).contains("none yet"));

    post_json(&h, "/v1/out", &out_body("thorny-times", "site-footer", true)).await;
    post_json(&h, "/v1/out", &out_body("thorny-times", "site-footer", false)).await;
    post_json(&h, "/v1/out", &out_body("thorny-times", "game-desktop", true)).await;
    post_json(&h, "/v1/out", &out_body("evolution", "site-home-list", true)).await;
    let sm = summary::build(&h.st, 30).await.expect("builds");
    assert_eq!(sm.links_out.len(), 3);
    assert_eq!(sm.links_out[0].link, "thorny-times");
    assert_eq!(sm.links_out[0].from, "site-footer");
    assert_eq!((sm.links_out[0].clicks, sm.links_out[0].firsts), (2, 1));
    let html = admin::render(&sm);
    assert!(html.contains("Links out"));
    assert!(html.contains("<td>thorny-times</td><td>site-footer</td>"));
    assert!(html.contains("<th>Total</th>"));
}
