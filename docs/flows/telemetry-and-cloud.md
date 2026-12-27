# Telemetry and cloud saves

Specs: `docs/superpowers/specs/2026-11-22-analytics-design.md` (what is sent, retention, abuse) and
`docs/superpowers/specs/2026-11-22-cloud-saves-design.md` (accounts, saves, merges). The plan is
`docs/superpowers/plans/2026-11-22-analytics-and-cloud.md`. The shared formats are the `razdor-wire`
crate (`crates/wire`): every body, path and limit is there, and both sides call its `validate`.

## Server

The API is `server/` (package `razdor-server`): one binary, axum and tokio, SQLite (`stats.sqlite`,
`cloud.sqlite`, WAL) and zstd files (`battles/`, `crashes/`, and the cloud's `saves/<account>/`).
It runs in a Podman container behind nginx on `https://razdor.indicozy.dev/api` (one domain, a path; nginx
strips `/api`, so the routes are `/v1/...` on the service) and listens on 127.0.0.1. Deploy and operation:
`server/deploy/README.md`.

The website has two homes. The new site (`site/`, Astro) is served by the owner's server at the root of
`https://razdor.indicozy.dev/` (the `root-copy` job of `.github/workflows/pages.yml`, pulled by the server).
GitHub Pages and GitVerse Pages keep the old hand-made site (the `gh-pages` branch) with a notice bar that it moved
(`tools/site/moved_banner.py`, run by the Pages build and by `tools/gitverse/publish_site.py`); the wiki and `config.json` stay there.

### Endpoints

| Method and path | What | Auth |
|---|---|---|
| `POST /v1/ping` | the daily ping (3 a day per install) | none |
| `POST /v1/events` | a batch of play events, one by one; unknown kinds are skipped and counted | none |
| `POST /v1/perf` | one session's device, settings and frames | none |
| `POST /v1/crash` | a crash report; answers its `id` | none |
| `POST /v1/crash/save` | the save of a crash, framed (header: crash id, sha256, length) | none |
| `POST /v1/battles` | a battle record, framed | none |
| `POST /v1/verdicts` | the verifier's verdict on a battle | admin token |
| `GET /v1/battles/pending` | battles not judged yet | admin token |
| `GET /v1/battles` | all battles, paged (after\|since, limit, game, manual, pending, verdict) | admin token |
| `GET /v1/battles/{id}` | one battle's metadata and record, framed | admin token |
| `POST /v1/install/delete` | «Удалить мои данные» | none (the install id) |
| `POST /v1/account` | a new account; the answer carries its key. A body with a `key` the device brings answers with that key's account, created only once (idempotent) | none |
| `DELETE /v1/account` | deletes the account and its files | account key |
| `POST /v1/link` | a link code for a second device (10 minutes, once) | account key |
| `POST /v1/link/redeem` | the second device gives the code, gets the key | none |
| `GET /v1/saves`, `PUT /v1/saves` | the list and the quota; a save put, framed | account key |
| `GET /v1/saves/{id}`, `DELETE /v1/saves/{id}` | one save, framed; delete | account key |
| `GET /v1/marks`, `PUT /v1/marks` | completed-game marks, merged | account key |
| `GET /v1/settings`, `PUT /v1/settings` | synced settings, merged per key | account key |
| `GET /v1/hub`, `PUT /v1/hub` | installed Hub items | account key |
| `GET /v1/bench`, `POST /v1/bench` | performance test reports (last 50) | account key |
| `GET /v1/public/stats` | the site's counter: top maps of the last 7 days, the hardest maps (≥ 20 starts), top games; aggregates only, computed at most once an hour, CORS open | none |
| `GET /healthz` | `ok` | none |
| `GET /admin`, `POST /admin/login`, `POST /admin/unban`, `POST /admin/crash/status` | the dashboard (password, cookie session): overview cards with week-over-week changes, health badges, charts with release marks (`?days=7\|30\|90`), sortable maps and FPS tables, crash groups with a "new" tag and crashes per 100 players; works on phones and in dark mode. A crash group can be marked resolved or not solved: resolved groups are listed last, and their crashes received up to the mark are left out of the top counts and crashes per 100 players (a report that arrives after the mark counts again); a group's page shows each report's log tail (the last 60 lines, stack lines such as `N: name`, `at`, `lib…so+0x…` and `razdor+0x…` left out; the last map line is shown above when it is outside that tail) | password |
| `GET /admin/api/summary.json` | the dashboard's numbers as JSON (`?days=` as above) | admin token or session |

The admin listing `GET /v1/battles` pages by keyset on `(received_at, id)`: `limit` defaults to 1000 (at most
5000), each page's `next` is the cursor `<received_at>:<id>` for `after`, and it is null on a short page. `since=<battle id>`
starts after that battle instead (unknown id 404; not together with `after`).

Framed bodies (`razdor_wire::frame`): a `u32` length, a JSON header, the raw bytes.

### Link-outs (`POST /v1/out`)

An anonymous count of clicks on links to outside sites. No install id, no consent needed. Body: `link`
(the target's name), `from` (where the click came from, one of `LINK_OUT_FROM`), `first` (the person's first
click on that link that day), optional `day`. Two sources: the game's main-menu ad (`game-desktop`,
`game-phone-upright`, `game-phone-sideways`; sent whatever the consent) and the site's four Thorny Times
links (`site-footer`, `site-home-button`, `site-home-list`, `site-popup`; `sendBeacon`, `text/plain`).
The server keeps no IP. A click is stored in `daily_out(day, link, src, clicks, firsts)`; `day` is clamped to
the last 7 days; each IP counts at most 20 hits a day (`abuse::OUT_PER_IP_DAY`), the rest are dropped. The
admin page shows them in «Links out» and `summary.json` in `links_out`.

### Gates, in order

Every analytics write goes through the same gates (`server/src/analytics.rs`, `admit`):

1. The IP: a ban (silent 200), or the per-IP request limit (429; past five minutes over it in an hour,
   the IP is banned for 1 h, doubling to 24 h).
2. The body: JSON, or the frame. Junk (not JSON, no install id) counts against the IP.
3. The install: a ban (silent 200), then the per-install minute limit (429, no ban).
4. The typed decode and `validate()`. A refusal is a 400 with the reason, and counts against the
   install: ten in a row, or over 20% invalid items in an hour, bans it.
5. The endpoint's own limits: pings per day, events per hour, battles per hour (each a ban), and
   overlapping battles (a ban).
   Battles, as the client sees them: over the hour's limit 429 (kept, retried; a gross volume bans),
   an overlap 409 (dropped, not banned), a re-sent record (same sha256) 200 once.
   The storage budget (`server/src/budget.rs`, A3) answers analytics writes with 429 while the data cap or the
   disk's free space is short; the client retries them with the backoff above.

A banned sender always gets `200 {}`, and nothing is stored. Bans are 24 h, then 7 days, then for good.
A ban quarantines the install's raw rows received since the offence window opened: they stay on disk
and are not counted. The dashboard lists bans with an Unban button; unban keeps the strikes.

The cloud uses the IP gate and per-account, per-redeem and new-account (per day) limits (429s, no bans).
Every 429 carries `Retry-After` in seconds: the time until its window frees (for a day's cap, the next UTC
midnight; for a ban, the time until it ends), and 60 where the server does not know it. The IP's ban
answer in the cloud is a 429 too, with the same header. nginx's own 429 (its per-address limit) sends
`Retry-After: 1`. Body caps are per route (`server/src/lib.rs`); a body over its cap is refused by the
framework before it is read.

### Storage and retention

- Pings: raw 90 days, then `daily_players` (installs per day, version, platform, game, language).
- Events: raw 180 days, then `daily_events` (kind, map, outcome, last screen; experiments per day).
  A package map is named `pack:<id>:<map>` in the events; the dashboard lists those apart (`package_maps`).
  Its players are counted from the raw events only, so they cover the 180 days.
- Performance: raw 180 days, then `daily_perf` (sums per day, GPU, phone, screen).
- Crash reports: 1 year (zstd file and row). Crash saves: 90 days (the file goes, the report stays).
- Battles and verdicts: forever. Link codes: removed when expired.
- The job runs daily (`server/src/retention.rs`); the clock is injected in the tests.
- Public stats (`server/src/public_stats.rs`) are aggregates only, with no install id and no player counts. A map or a game shows only when at least 5 distinct installs played it in the window. Package maps (`pack:` names) are left out.
- The server keeps no IP address. The address is used in memory for the rate limits and hashed (with a
  salt in `ip_salt` in the data folder) for the IP bans.

### Cloud rules

- The account key is 256 random bits, shown once to the game; the server keeps its SHA-256 only.
- A link code's key stays in the `links` table only until the code is redeemed or expires.
- Saves: a cap per device (`saves_per_device`, 100; the account's `saves_per_account` is 400, a safety
  net). Each row carries its device id and its raw hash. The 20 MB quota per account is counted on the
  stored (zstd, from the client) bytes; past the device cap, the account cap or the quota the server answers
  413 «Облако заполнено, удалите старые сохранения». The server deletes nothing to make room; the client makes
  room only when it uploads a newly chosen save (its own rows whose content is gone, then its kept-but-unchosen
  rows, oldest first, only as many as needed). Rows from before device ids carry an empty id and hash.
- Retries are idempotent. A save put whose content the account already holds for that device (the same
  device id, raw hash and sha256) answers with the existing row's id and the account's current used bytes,
  with 200. It writes nothing and counts nothing again, and it is checked before the device cap and the quota,
  so a retry never hits a cap. The same content under another name or pin keeps the existing row unchanged.
  There is no unique index on saves: rows written before this rule may be duplicates, and they stay.
- Account creation with a brought key (`AccountNew.key`) is idempotent: a stored key answers 200 with the same
  key and changes nothing; an unknown key creates the account. A body without a key makes a new key, as before.
  The gates (IP, junk, the day's new-account cap, the budget) run on both paths.
- Marks: per map, the better level wins (Green is best, then Grey, Yellow, Red); a tie takes the later
  date. Settings: per key, the newer `changed_at` wins. Hub: the list replaces the stored one when it
  is not older.

### Limits and configuration

The wire crate states the spec's numbers (`crates/wire/src/limits.rs`). The server's own numbers are
in `server/src/config.rs` (`Limits`), each overridable in the TOML file's `[limits]` table. Settings
come from the TOML file (`--config`, or `RAZDOR_CONFIG`) and `RAZDOR_*` environment variables.

### Tests and tools

- `cargo test --profile fasttest -p razdor-server` (unit tests and `server/tests/api.rs`, which drives
  the router without a socket: every endpoint, the refusals, bans, quarantine, the cloud limits, link
  codes, account deletion, retention and the dashboard).
- `cargo clippy -p razdor-server --all-targets -- -D warnings`.
- Load: `cargo run --release -p razdor-server --example load -- <addr> <installs> <batches> <concurrency> <pid>`
  (`server/tools/load.rs`; run the server with `trust_proxy = true`).
- The helpers `razdor-server hash-password` and `razdor-server token-hash` print the config's hashes.

## Client

### Shape

- `src/telemetry/mod.rs`: `Hub` (the state, the queue, the enqueue gates, the daily ping, the delete and
  new-id actions), `start` (called from `main.rs` after `remote_config::start`; it opens the queue and
  the sender only), `set_context` and `install_loaded` (called once the install and the language are
  set: they queue the day's ping with the game id (`dt`, or the active mod's id) and the interface
  language, and on the run's first call the last crash report with the newest save of the games'
  folder; the frame loop sets `crash::set_screen`), `active` (off under
  `cargo test`, in the snapshots and scenes, and with `RAZDOR_TELEMETRY=off`), `WHAT_WE_SEND_URL`.
- `src/telemetry/state.rs`: `<app data>/telemetry/state.json`: the install id (32 hex digits), the consent
  (`unknown`/`yes`/`no`), the version the question was last asked in, the last ping day, the crash
  reports' server ids by local token. A file of its own: not the saves, not the settings. The file is written only when a value changed; reads never write it.
  `question_due` (asked every frame) stops reading the file once the consent is answered.
- `src/telemetry/queue.rs`: `<app data>/telemetry/queue/<seq>.item`. One line of JSON (the item's
  `Meta`: path, class, frame header, token, `after`, tries, `not_before`), then the body. Cap
  `razdor_wire::limits::CLIENT_QUEUE_BYTES` (5 MB); the oldest go first; an item bigger than the cap is
  refused.
- `src/telemetry/worker.rs`: `step` sends at most one due item. It takes the item under the queue's lock,
  releases the lock, posts, then takes the lock again to record the answer. `run` is the thread's loop
  (kill switch first; waits on `Hub::wait_kick`, a Condvar that `kick` notifies, until a kick or the next
  due time: no 1 s poll).
- `src/telemetry/transport.rs`: `Transport` (a trait, so the tests inject their own) and `Live`, which
  calls `update::post`.
- `src/update.rs` `post` (desktop: `curl` with the body on stdin) and `src/update/phone.rs` `post`
  (Android: `razdorPost` in `android/MainActivityInject.java`, the body through a cache file; iOS: no
  POST yet, the items stay queued).
- `src/telemetry/native.rs`: the in-process handler for native crashes (signals, Windows exceptions),
  armed by `start` with the pending file's path; it formats and writes the report from a signal
  context (no allocation, no `std::fs`), and skips it after a panic (`note_panicked`).
- `src/telemetry/crash.rs`: `note_panic` (from `diag.rs`'s panic hook, after the quiet check), `collect`
  (at the first `set_context` of the run: queues the pending report with the consent yes, with the cleaned last 200 lines of
  `razdor.previous.log`, and the last `map: file=` line first when it falls outside those 200 (`crash::log_tail`)), `answer` and `queue_save` (the save item waits for the report's server id).
  `keep_log` (at `start`) keeps that log as `crash-pending-<at>.log`, so a later run's log is not sent; `note_memory_exit` (Windows, at `start`) writes a report for an out-of-memory exit that left only its log line (spec, Part A5).
- `src/telemetry/sanitize.rs`: `Paths` replaces the home folder, the install folder, the saves folder and
  the save names by `<home>`, `<dt>`, `<saves>`, `<save>`. The longest names go first, both separators,
  ASCII case ignored.
- `src/remote_config.rs`: `API_BUILTIN` (the one const for the API address, a placeholder), the `api`
  list and the `telemetry` send switch (`false` stops every send). Both come from the config. The built-in
  address is `remote_config::API_BUILTIN` = `https://razdor.indicozy.dev/api`; the switch is off by default
  (the built-in config and a config without the key both say `false`), so nothing is sent until the remote
  config says `"telemetry": true`. Consent can be given before that: the queue holds the items (5 MB cap) until
  the send is on.
- `src/telemetry/perf.rs`: the performance numbers (pure, time passed in). `Collector` keeps per screen a
  histogram of frame times (0.5 ms bins up to 100 ms, then an overflow bin: median, p99, p99.9 within half a
  bin) and the seconds there (a gap between frames counts at most 1 s); at most 16 screens, the rest fold into
  `other`. Loads (at most 32), the low-memory warnings. `report` builds a `PerfReport` from a window, and
  `take` empties it, so each report covers only its own window. `enqueue` queues it at `paths::PERF` with
  `Class::Consent`. The peak RAM (`VmHWM`), the RAM total and the OS release are read on Linux only.
- `src/ui/perf_analytics.rs`: the UI hooks for `telemetry::perf`. `frame` (`main.rs`, before the wait for the
  next frame: the frame's work and drawing) records the frame time and screen, the `start` load at the first
  frame and the device and quality settings once (the GL strings, the display, the catalog names of the
  graphics preset and the map's parts). `map_requested` (`ui::analytics::campaign_started` and `save_loaded`)
  and `battle_requested` (`saves::battle`) start the `map` and `battle_entry` loads. A window is sent every
  ten minutes and at `session_end`; nothing is sent without the consent yes.
- `src/telemetry/events.rs`: `Tracker`, the play events (pure, time-injected: every call takes `now` and the
  hub). Records only with the consent yes (`Hub::consent_now`, read without writing the state: the answer is kept
  a minute in memory and updated at once by `set_consent`, so the state file is not read every second); batches at most
  once a minute (at once at 200 pending, and at the session's end) into `paths::EVENTS` with `Class::Consent`.
  The open map run is `<app data>/telemetry/runs.json` (temporary name, then rename; a read error is no run).
  A run with no time in the map for 7 days is closed as Abandoned at its last time in the map (`sweep`, on the
  session start and on each flush). `fnv1a64_hex` is the map hash. `run_map` names a run: the file and its hash, or
  `pack:<id>:<map>` with the package's hash (none for the demo, or for a name the wire would refuse). `differing_settings` sends the names and
  keys only (a string goes out only in lower-case snake case).
- `src/telemetry/battles.rs`: the battle records (pure: the time is passed in). `pack` turns one battle's
  captured start and entries into the record (`rules::recording::file::cut_bytes`: the replay file's magic and
  format, a header block, the battle's start block and an entries block, the stream's encoding) and the
  `BattleUpload` header (schema, install id, game, map and its hash, rules, experiments, tags, outcome, times,
  the record's SHA-256 and length, and two optional fields: `commit`, the build's commit (`RAZDOR_COMMIT`, set
  by `build.rs`: short hex or `unknown`), and `ai`, the AI switches of the header's settings (`improved`, `max`,
  `max_guard`)), validated before it is returned. The server keeps both in nullable columns of `battles` (the
  migration `migrate_battle_meta` in `server/src/schema.rs`); a record from an older build reads null for both. `submit` queues it at `paths::BATTLES` with
  `Class::Consent` and `not_before` = the next UTC hour (`send_at`: 10:59:59 waits for 11:00:00) plus the
  slot's offset: 0 to 900 s (`jitter::slot_offset_secs`, drawn from the install's seed and the hour's index).
  The offset is kept in `state.json` (`battle_offset`, one slot, a serde default), so a restart keeps it.
  At most `BATTLES_PER_HOUR` (60) records wait for one send time: the next one is refused, counted in
  `Hub::battles_dropped`, and never queued. `Hub::enqueue_frame_at` is the queueing with a `not_before`.
- `src/telemetry/jitter.rs`: the send-time jitter. A splitmix64 generator seeded from the install id (FNV-1a
  over it), separate from the rules' RNG; it takes numbers only. `slot_offset_secs(seed, slot)` is in
  0..=900; `jittered(base, seed, attempt)` is within base ±25% (integer maths, rounded inwards).
- `src/rules/recording/hook.rs` `arm_battle_tap` / `take_battle_tap`: the capture for the battle records. It
  is a copy beside the recorder (the replay session keeps its own; the hook has one recorder slot): armed only
  for a campaign game with the consent yes (`arm_battles`, from `campaign_started` and `save_loaded`), it takes
  the battle's start (`record_battle_start`) and every entry reported after it (`record_input`, `record_at`) and
  nothing else. `recording()` is also true while armed, so the rules report the start and the entries; with
  the tap off the rules do what they did before.
- `src/ui/analytics.rs`: the UI's hooks, all no-ops without the hub. `session_start` (`main.rs`, after
  `App::new`) and `session_end` (`main.rs` `exit_now`, every exit); `frame` (`App::frame`: the screens and the
  dialogs as windows, the settings when the options close, and one poll a second: the time in the map, the
  progress, the map's end; none of them in the studio's play); `campaign_started` (`screens::start_game_with_rules` and a
  package's «Начать» in `take_package_request`: the run starts at the next frame, when the app's settings are at hand);
  `save_loaded` (`App::load`, no run in the studio's play); `battle_ended`
  (`battle_view`, after each `resolve_battle`: the play event, then `battle_record`, which takes the capture,
  packs it with `ReplayHeader::of` and the install hash, and submits it; the battle's start second is the
  frame the battle screen was first shown); `battle_autobattle` (`battle_view`'s `quick_battle`: the tag); the
  reload flag (`save_loaded` while a capture is open); `hint_opened` (`main_menu::help_button`, the «?» buttons).
- `src/ui/telemetry_view.rs`: the consent window (`«Помочь Раздору?»`, asked at the first start and once
  until answered; the answer is kept across updates), the crash question, and the three Settings panels (show id with copy, delete my data,
  new id). `src/ui/main_menu.rs` `Row::Telemetry*`: the four rows in the Other group.

### Rules that hold (tests pin them)

- Only the daily ping is queued without consent (`Class::Always`). Everything else is `Class::Consent`
  and is refused at queueing unless the consent is yes, and sent only while it is yes. A no (or a new
  id, or a delete) purges the queued consent items.
- The ping is once a UTC day (`last_ping_day`).
- The sender never holds the queue's lock during a request, so a frame never waits for the network.
- 2xx sends. 408, 429 and 5xx, and transport failures, wait: 1 minute, doubled each time, at most six
  hours, each wait with ±25% jitter (`worker::retry_wait`, `jitter::jittered`, seeded from the install id).
  A `Retry-After` longer than that wait is the wait (`update::post` reads it, `Reply.retry_after`). Any other
  4xx is dropped (a refused body is never sent again: the server bans senders that
  keep sending invalid data). A 429 or 503 also pauses the host (`mirror::throttled`, with the same
  `Retry-After`).
- The mirror's pauses are per host: `worker::step` takes the first address of the `api` list that is not
  paused.
- The panic hook writes a file only. Nothing is queued from the hook; the next start queues it.
- The first panic of a run is the report's panic; later ones (secondary panics, such as miniquad's JNI
  callbacks after the game thread died) are appended after a `later panic:` line (`crash::note_panic`).
  The hook adds a `frames:` block of `module+0xoffset` per frame (Unix), readable with the kept symbols.
- The game's thread (`diag::mark_game_thread`, unnamed on Android) ends the game like `main` does; on
  Android the hook calls `_exit(1)` after the report. Panics inside `diag::catching` (every non-test
  `catch_unwind`) are logged and reported but do not end the game.
- The report's `settings` carry the last `settings:` line and the startup `device:`/`gl:` facts
  (`crash::set_facts`, fed by `ui::perf_log`), cut to the wire limits.
- Native reports name each frame's module: frames outside Razdor's loaded range print `libX.so+0x<offset>`
  (the library's file name and its offset from the load base), or `?+0x<address>` when no library is found.
- Windows native reports carry a `memory:` line after `thread:` (the PC's free and total RAM and commit
  charge, and Razdor's private commit, in MB); the log's start (`diag::summary`) has the same line. Details:
  the native crash spec, Part A2.
- Native reports carry a `lifecycle:` line when the app noted events: pause, resume and the surface
  created, changed and destroyed (Android: `onPause` first, `onResume`, a surface callback on every API
  level, via `MainActivity.razdorLifecycle`), plus `frame end` (the last finished frame). Each is shown
  as its age before the crash in ms. The report is written three times (no frames; frames; frames with
  library labels); the file holds the last one that finished. Details: the native crash spec, Part A4.
- The server groups a crash by its first real panic: a secondary group ("panic in a function that cannot
  unwind", miniquad's `android.rs` SendError) takes the first other `PANIC in thread` line of the log
  (`analytics::crash_key`); old rows are re-keyed at start (`analytics::rekey_secondary`).

### Not built yet (the client, phase 3)

- The session's end is the clean exit only (`exit_now`): there is no heartbeat file yet, so a crash, a killed
  process or an Android kill sends no SessionEnd, and the events still pending in memory are lost.
- Performance: the profiler pass (10 s on the map, the top five frame parts, sessions over 5 min) is not
  built: the frame probe times its stages only with profiling on, which changes the frame times, so the
  reports leave `profile` empty. The Android low-memory warnings have no callback yet (the count stays 0).
  The phone's model and the VRAM are None.
  A window's `peak_ram_mb` is the process peak so far (`VmHWM` is not reset per window).
- Native crashes (Unix signals, Windows exceptions) are written by `telemetry::native` into the same
  pending file and sent the same way (see `docs/specs/native-crash-reports-2026-11-28.md`).
- Jobs: `src/jobs.rs` counts the background jobs that run: `cloud` (the cloud worker's requests, named
  by kind only: `cloud Push`, never a code, key or save id), `hub` (the hub catalog fetch and its
  retries), `music` (a track read on the `music-load` thread, named by the track) and `session` (the
  session writer's flush). A start and an end line go to the log, e.g. `job: cloud Push: start` and
  `job: cloud Push: end, 120 ms`; `session` logs nothing (it runs every 30 s). A native crash report
  lists the running jobs in a `jobs: cloud, music` line before `frames:` (only when one runs).
- `RAZDOR_HEAP_CHECK=1` (read once; off by default; Windows only): each job's end checks the process
  heap with `HeapValidate`. A broken heap is logged as `heap check: broken after job <name>`, and the
  process then ends with a deliberate access violation, so the native crash handler writes its report
  with the jobs and the stack. Elsewhere it does nothing. Use it when hunting heap corruption; it
  costs a heap walk per job end.
- Android exit reasons (a crash, ANR, low memory in the foreground, ...) are read by
  `telemetry::android_exit` (Android 11+) from the system's exit history and written into the same
  pending file; the newest timestamp seen is kept in `android-exit-seen`.
- The phones' `razdorPost` is written but not compiled or run here.

### Battle records: what is not verified

The record is packed and read back in the tests (`file::read_cut`), and the
capture is tested with synthetic starts (`hook::tap_tests`). The verifier (`razdor-verify`, `telemetry::verify`)
replays a battle on the owner's install: its test plays a real battle and checks the honest record, a changed
result and an illegal act (it needs `RAZDOR_DT_DIR`). It reads the battle as `GET /v1/battles/{id}` returns it;
the server checked the record's hash on ingest, so the verifier does not. The battle screen records a computer turn
it plays itself as `HeroAutoStep` (not only the player's acts), so the verifier accepts `HeroAutoStep` on either
side (`try_apply_battle`; the other acts still need the player's turn). The replay runs under the record's own
experimental rules (`header.experimental`, applied to the install's content), not the install's defaults. The
formation is the record's (`BattleStart::formation_cols`, recorded from 2026-12); a record from before it has none,
and the adapter (`formations_to_try`) tries the install's formation and then the other one, or wide alone when a
player's unit or bench cell is in column 4 or 5. The verifier loads the install of the battle's game (`razdor-verify --installs DIR`, folders made by
`razdor-verify-installs`); with no install for that game the battle is `unverified`. A «Максимум» enemy's turns
replay their recorded moves after a legality check (`max_move_is_legal`); a «Максимум» turn with no recorded move
is `unverified`. A replay that does not match, where the record's install hash differs from the verifier's, is
`unverified` (another version), not suspicious. `tools/stats/verify_battles.py` runs it
on the pending battles (all pages of `GET /v1/battles?pending=1`, or `--limit N`) and posts the `ok` verdicts;
a `suspicious` verdict is printed and left pending unless `--post-suspicious` is given; an `unverified` one is posted.

The verifier's installs (`razdor-verify-installs --hub DIR --installs DIR [--only id,…]`): it fetches the Hub
catalog the way the game does, installs every mod (kind `mod`) into its own hub folder (never the game's), builds
each mod's merged game folder (`hub::prepare_mod`, over `RAZDOR_DT_DIR`) and links it as `<installs>/<id>`;
`<installs>/dt` links the base install. A mod already installed is installed again only when its version changed.
One line per mod (`<id>: ok <version>` or `<id>: failed <reason>`); exit 1 when any failed. On the owner's PC the
folders are `/mnt/ai_models/razdor-stats/battles/hub` and `.../installs`.

Verdict kinds (`VerdictKind`, wire): `ok`, `suspicious` (the replay did not match) and `unverified` (the verifier
cannot replay the battle). `suspicious` and `unverified` need a `reason`. `verdict IS NULL` is "not judged yet"
(`pending=1`). `GET /v1/battles?verdict=<kind>` lists one kind (bound parameter; any other value is 400).
The server deploys before the verifier: an older server refuses `unverified` with 400.
The migration in `schema::migrate_stats` (it runs on every open of `stats.sqlite`, after `STATS`) moves the rows
an older server stored as `suspicious` with a reason `unverified: <text>` to `unverified` with reason `<text>`:
`UPDATE battles SET verdict = 'unverified', verdict_reason = ltrim(substr(verdict_reason, 12)) WHERE verdict =
'suspicious' AND verdict_reason LIKE 'unverified:%'` (the prefix is 11 characters; 12 starts at the space after
the colon). Idempotent: a moved row no longer matches.

The decision analysis (`razdor-decisions`, `telemetry::decisions`, driven by `tools/stats/battle_decisions.py`)
replays the same battles and, for each decision the player made by hand, gives the original AI's and «Максимум»'s
choice in that position, whether the player's act matches either, and the three positions' rollout scores.
It writes one JSONL row per decision and a Markdown summary. It is analysis only: no rule, AI, record or
server change, no posts, and the output stays in a private folder. Open points:
`mod_hash` is always none (the client keeps no hub mod hash); the reload tag is set when a save is loaded
while a battle is open; whether the battle screen can load a save at all was not checked, so the tag may never be sent;
the hour cap counts only the items queued for one send time (boundary plus offset), so backlog from earlier hours that retries into
the same hour can go past the server's 60; the consent is read when a campaign starts or a save loads, so
a yes given during a game takes effect at the next one.

### Tests

`cargo test --profile fasttest --lib -- telemetry:: remote_config::` covers the performance numbers (the
percentiles of known distributions, the overflow bin, the 1 s gap cap, the 16-screen fold, the load cap, a
window emptied by `take`, the report's validation, the consent gate of the queue and the `/proc` fields), and
covers the events tracker (consent off
records nothing, the batch validates, the 7-day sweep, the run's restart, progress every five days, the batch
cadence, the counters once a session, the older save, the settings diff, the map hash), and covers the state file, the queue
(reopen, cap, refusal, purge), the gates (before consent only the ping; no, delete and new id), the
sender (2xx, refusal, throttle backoff, consent items never sent without consent, an unreachable host
that does not block enqueueing and keeps the queue under 5 MB), the crash report (cleaned log with the last map line kept, no
question without a yes, the save only on «Отправить») and the sanitizer. `ui::main_menu::tests` covers
the new rows' list. `telemetry::battles::tests` covers the packing (deterministic, the header validates, the
hash and length match the bytes, the record reads back), the send time (the next UTC hour), no record without
consent, the shared send time for one hour and the cap (60 queued, the 61st dropped and counted), the stored
offset kept across a reopen (`the_send_offset_is_within_fifteen_minutes_and_kept_across_a_restart`), `telemetry::jitter::tests`
(the offset within 0..=900, spread, the same seed and slot the same, the jitter within ±25% for many attempts),
the state file from before `battle_offset` (`a_state_file_from_before_the_battle_offset_loads_with_it_unset`), and
`ui::analytics::tests` the tags. `rules::recording::hook::tap_tests` covers the capture (after the start only,
read-only sections skipped, the recorder untouched, a new start replacing an open capture).

Off-screen: `RAZDOR_SCENE_CONSENT=1`, `RAZDOR_SCENE_CRASH=save|none`, `RAZDOR_SCENE_TELEMETRY=id|delete|newid`
(with `RAZDOR_SNAPSHOT`), and `RAZDOR_SCENE=options:other` for the rows.

## Cloud saves (client)

The code is `src/cloud/` (no macroquad). The UI phase calls only `cloud::Cloud`; the rest is behind it.

- `account.rs`: the account key (`<cloud folder>/account.key`, 0600 on unix, written through a temporary
  file and a rename; `key_changes` counts each store and removal, so the menu's `has_account` cache, kept a
  minute, is read again at once after one). The device makes that key itself (`account::new_key`: 32 random bytes from the OS, as
  64 lowercase hex). Creating an account sends it: `POST /v1/account` with `AccountNew { key }`, so a retry
  of a lost answer gets the same account back. The key is stored first as `<cloud folder>/pending.key`
  (0600, `account::pending_key`); a retry reuses it, and a success keeps the answer's key as `account.key`
  and deletes the pending file. The worker's `CreateAccount` does nothing when the device is already linked,
  so a retry that runs after the player's own try never makes a second account. `phrase` and `key_from_phrase` turn the key into 53 characters of the link alphabet
  (52 base-31 digits and a check digit) and back; a typo fails the check. The key is never the analytics
  install id.
- `device.id` (`account::device_id`): this device's random id, 32 hex, made once in the cloud folder. Its rows
  are the only ones it uploads and deletes.
- `select.rs`: `choose` picks this device's mirror: pinned first, then «Продолжить», then the newest, at most
  the device's cap (`cloud_saves_per_device`) and the bytes left of the 20 MB after the other rows. A save
  that does not fit stays local. Two local saves with one raw hash are one cloud save. `state` gives the load
  list's icon: `InCloud` (a row of this device holds the same content), `WaitingUpload` (chosen, not yet
  there), `LocalOnly`.
- `merge.rs`: marks merge as a union (the better level per map; a tie takes the later date); synced settings
  take the newest change per key; `session_name` gives «Продолжить (ПК, 21:40)» for a save downloaded from
  another device; `newer_version` finds the saves of a newer Razdor.
- `pack.rs`: zstd (level 9) on the client, the SHA-256 of the packed bytes (the hash the server checks), and
  the limits in both directions.
- `http.rs`: the `Net` transport. Desktop runs `curl` (the key in the `x-razdor-key` header, the body on
  stdin). The response headers go to a private dump file (`curl -D`, 0600), and the `Retry-After` of the
  last response is read from it (`retry_after_of`: integer seconds only, an HTTP date is no wait, a value
  past a day is cut to a day). Android's `razdorRequest` and `razdorPost` put it in their status line
  (`HTTP <code> retry-after <s>`), which `update::http_status` reads. `Reply.retry_after` carries it up. Android and iOS have no transport yet: their requests fail as offline. Every API request (cloud,
  telemetry, the health probe) also sends `x-razdor-version` (the app version) and `x-razdor-commit` (the
  build's commit, `unknown` without git): `build_headers`, on desktop and Android alike; the downloads do not.
- `api.rs`: the typed calls over `Net`, every body validated both ways. A status maps onto `CloudError`:
  409 `Conflict`, 413 `Full`, 404 `NotFound`, 401 and 403 `Unauthorized`, 408, 429 and 5xx `Throttled { why,
  retry_after }` (offline-like: retried, the server's `Retry-After` in seconds, 0 when it sent none), no
  answer at all `Offline`, any other 4xx `Refused`, a bad answer `Bad`.
- `sync.rs`: over the `Local` trait (this device's saves and documents, implemented by the game's store).
  - `push` (the mirror): lists the account, then `sort_rows` splits this device's own rows: a row whose raw
    hash is no longer on the device (a save deleted or overwritten here), or a second row of one content, is
    deleted now. A row still on the device but not chosen (over the cap or the quota) is kept: it stays in the
    cloud, with the cloud mark (`InCloud`), until a chosen save needs its room. Then the chosen saves the
    account lacks are uploaded; before each, `select::make_room` names the oldest kept-but-unchosen rows to
    delete, only as many as the device cap, the account's row cap or the quota needs. If it cannot make room,
    the round stops as full. Nothing is deleted while a local save cannot be read (its hash is unknown). Rows
    of a newer Razdor are never touched. Then marks, settings, the Hub list and the benchmark reports.
  - `refresh` (the «Облако» tab): the list only. `others` are the other devices' saves whose raw hash this
    device does not hold; `newer` are the saves of a newer Razdor (listed locked).
  - `pull`: `refresh` plus marks, settings and the Hub offer. `sync` is pull, then push.
  - `download(id)`: one other device's save, on demand. It is checked (its raw hash, a newer Razdor refused,
    this device's own rows refused), kept as an ordinary local save with its origin device (a session
    lands as a manual save named after its device and time), and not written twice when the content is
    already here.
  - The quota is the account's 20 MB after zstd; `push` takes the bytes of the other rows off it first.
- `mod.rs`: `Cloud` runs the jobs (`Job::CreateAccount`, `Link`, `Redeem`, `DeleteAccount`, `Sync` (start and
  the button), `Pull`, `Push` (exit and minimise), `Refresh` (the «Облако» tab), `Download(id)`) on one
  background thread. `request` only queues; `snapshot` gives the `Shared` state (phase, states, others,
  newer saves, quota, the last link code, errors); `state_of` gives one save's icon. Offline (`Offline` or
  `Throttled`), a retryable job (the syncs, `Refresh`, `CreateAccount`) retries after 1 minute, doubling up
  to 6 hours. Each wait is `jittered(backoff, random)`: the backoff times a factor from 0.8 to 1.2 (the OS's
  random bytes; never under 1 s). The wait is then `max(` that, the server's `Retry-After` `)`
  (`retry_wait_secs`). Without an account nothing is sent. While that retry waits (`Shared::retry_pending`,
  set when the worker stores it, cleared when it is taken or a job succeeds), `request` also drops the
  automatic Sync, Pull, Push and Refresh (logged), so the backoff is not bypassed.
  A failed sync (any error but offline or full) sets `paused`: `request` then drops the automatic
  Sync, Pull, Push and Refresh (the start, the exit, minimising) and logs each drop. Only the player's
  requests run, through `request_by_player` («Синхронизировать», the recovery phrase, turning the cloud on),
  which lifts the pause; a restart lifts it too (the pause is in memory only). Each failed job is logged.
  The state line shows a short reason (`cloud_view::state_line`: «Ошибка синхронизации: …»); the row's «?»
  shows the detail (`cloud_view::failure_detail`, the server's text cut to 200 characters) and that the game
  does not retry by itself.
  An installed Hub item may have an empty version: `HubList` validates it with `opt_text`.
- Tests: `cargo test --profile fasttest cloud::`. `e2e.rs` runs `razdor-server`'s router on a local port with
  two devices (linked by a code): a device's mirror and the other device's list (no download, same names kept
  apart), the download on demand (kept once, then it joins the mirror), a deleted save leaving the cloud while
  the other device's rows stay, the device cap (the oldest stays local; a row over the cap stays in the cloud until a new save needs its room, oldest evicted first), a newer Razdor's save listed locked,
  the marks and settings, the account deletion, and the background worker.

The game's side (`src/ui/cloud_store.rs`, `src/ui/cloud_view.rs`; the bin, not the lib):

- Remote switch `cloud` (`remote_config::cloud_allowed`; `false` in the built-in config, in
  `data/remote/config.json` and when the key is absent). Off, the game shows none of the cloud: no settings
  rows (`main_menu`'s `Row::shown` through `cloud_view::rows_visible`), no load-list marks (`saves` passes no
  cloud state, no origin device), no Hub offer (`check_offer`). `cloud_store::active` checks it too, so no
  worker starts and no request is queued, even with an account key on the device (the key stays, idle).
  On: everything below. The appearance is the owner's switch, not a build's.

- `cloud_store::Store` implements `sync::Local` over this device. Saves: the install's manual folder
  (`save::games_dir`), where a quick save is a manual save named «Quick save» and the «Продолжить» slot
  is the auto folder's `session.rzsave`; the map is the save's scenario (`demo` or the map's slot key).
  A save downloaded from another device is written as its own `cloud-<hash>.rzsave` beside the local ones;
  its origin device and a session's title live in a `<save>.rzsave.cloud` sidecar (the load list reads it).
  A «Продолжить» from the cloud lands as an ordinary save; the session slot stays this device's own.
  Marks: `rules::marks::Records` (merged in `set_marks`, written by the worker). Synced settings: the
  speeds, hints, keys and AI strength (`audio.json`). The language is not synced: it stays on each device
  (owner, 2026-12-13), and a pulled `"language"` value from an older device or the cloud is ignored;
  `cloud/synced.json` keeps each key's value and when this device first saw it. A pulled value reaches the
  running game too: `take_cloud_pulled` (each frame) applies it to the in-memory settings and the keymap.
  Hub: the installed items (`installed.json`). Benchmark reports: each finished run is kept as a pending
  report (`cloud/bench/<at>.json`, the newest 20); `bench::cloud_report` builds the wire body, and the
  worker posts it (`sync.rs`).
- Start: `cloud_store::start_if_on` after the install is loaded, only with an account and the cloud on.
  The worker starts on a thread of its own (the remote config's API list is read there), with
  `platform_net(30)`. Push: on exit (`finish_on_exit` waits up to 4 s), on minimise (the window's focus
  watch) and when the app is left (`session::flush_now`, the phone's pause). Nothing without an account.
- Off switch: `cloud/off` in the cloud folder; the key stays. Turning on creates the account when there is
  none (`Job::CreateAccount`), else syncs.
- Settings rows (Прочее, under the analytics rows): «Облачные сохранения», «Состояние облака» (state line,
  «?» help with the 20 MB rule), «Место в облаке», «Синхронизировать сейчас», «Привязать устройство»
  (the code, 10 minutes), «Ввести код», «Фраза восстановления» (shows the phrase; restores from a typed one),
  «Удалить аккаунт» (confirmed). Windows: `cloud_view::Panel`.
- Load list: a cloud (in the cloud) or an hourglass (waiting to upload, during a push), drawn with shapes at the
  row's left edge (the selected row's, left of its pin); a cloud copy from another device names its
  device in the scenario line («Начало пути — телефон, 21:46»), not the name line (the name is cut on phones).
- «Облако» tab (load window, after the two tabs; shown while the cloud is on and an account exists): opening
  it requests `Job::Refresh`; its lines are `cloud_view::cloud_lines` (the other devices' saves grouped by
  device id, a header each; a newer Razdor's save is locked, «Нужна новая версия»). «Загрузить» (or a second
  press) requests `Job::Download(id)`; the row shows «Скачивается…»; when `Shared::landed` names it, «Личные»
  opens with the save selected. Empty, offline and loading states are texts in place of the rows.
- Hub offer (`cloud_view`): the worker's installed Hub list (`cloud_store::HUB_OFFER`) is checked once per
  set (`check_offer`, each frame). The items this device lacks (`missing_items`, by `installed.json`) make
  the window «Установить то же самое?» (`should_ask`: not when the set's fingerprint is already in
  `cloud/hub_offer.txt`). «Установить» installs them on a thread through the Hub's cached catalog (as the
  lacking-mod download); «Нет», the cross or Esc only records the set. Snapshot `RAZDOR_SCENE_CLOUD=hub-offer`.
- Snapshots: `RAZDOR_SNAPSHOT` with `RAZDOR_SCENE_CLOUD=off|synced|offline|full|working|link|enter|phrase|
  delete|saves|hub-offer` shows made-up states (no worker, no key); `saves` also marks the save files by name
  and lists one made-up newer save.

Not built (left for part 2 of the minimal design): the «Облако» tab of the load window (the list, the download
on demand through `Job::Download`, and the refresh on open through `Job::Refresh`), and the per-device list
marks («не в облаке» for saves past the cap). The phone's transport is also not built (Android and iOS are
offline until `http.rs` gets one).

## Server status mark (main menu)

`src/server_status.rs` (no macroquad) and `ui::main_menu::server_mark` draw the top-right mark: a dot and
a short text, «Сервер: в сети» (green), «Сервер: нет связи» (grey) or «Сервер: выключено» (grey, when sending
is off by the remote config and there is no cloud account). Nothing is drawn while enabled but not yet
answered.

- The state comes from answers the game already gets: each telemetry post (`worker::step` calls `note`),
  and the cloud phase (`Idle`, `Full`, `Failed` = answered; `Offline` = silent; `Working` and `Off` tell
  nothing). The cloud phase wins when it is decisive; else the launch's last post outcome.
- An HTTP answer below 500 is «в сети», a 429 included. A 5xx or no answer is «нет связи».
- The healthz rule: when nothing is enabled-and-answered yet, the analytics run, and the device is
  not `RAZDOR_TELEMETRY=off`, one `GET {api}/healthz` goes out in the background after the install is
  loaded (`start_probe`, called from `main.rs`). It runs once per launch, never in the snapshots.
- Snapshots draw the mark only when `RAZDOR_SERVER_STATUS=online|offline|off|unknown` forces it, so the
  UI regression shots keep their look.
- Tests: `cargo test --profile fasttest --lib -- server_status::`.
