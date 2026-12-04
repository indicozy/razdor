# Release targets and host order (2026-11-30)

Status: draft for the owner's review. Branch `release-targets-2026-11-30`.

## Goal

One tag builds one set of files. The same bytes go to every target: GitHub Releases, the owner's VPS mirror
(`razdor.indicozy.dev/hub/`), and itch.io. GitVerse gets one last feed entry and is then dropped. On the client,
small files that are fetched often come from the VPS first, and big files that are fetched rarely come from GitHub
first.

## Owner decisions (2026-11-30)

| # | Decision |
|---|---|
| D1 | Release on itch.io; Aterdux approved. ASSUMPTION until the owner confirms the approval's scope: free page, no payments, engine only (same files as GitHub; the game archive is downloaded at first run as today). |
| D2 | Small, frequent files: VPS first, then GitHub. Big, rare files: GitHub first, then VPS. This replaces "GitHub first everywhere" (CLAUDE.md "Mirrors", 2026-11-24). |
| D3 | GitVerse: one last feed entry for old copies, then never touched again. |
| D4 | Hub: `index.json` from the VPS; the files it names from GitHub first, then the VPS. |
| D5 | A big download that is too slow moves to the next host. Today it moves only when it stalls. |
| D6 | Existing installs get the new order through remote config. The code changes ship in the next release. |
| D7 | Installs managed by another launcher (itch app, Steam, Flatpak, Snap, store-installed APK, a marker file) skip the self-updater silently. No UI change. |

## What is there today (facts, 2026-11-30)

- `release.yml` publishes only to GitHub (`gh release create`, no `--prerelease`). The mirror sync (6a2), the
  GitVerse entry (6a3), the update checks (6b, 6c), the SHA-256 commit and the Discord post are manual steps in
  the `release` skill.
- Release files are bare binaries (`razdor-$V-linux`, `Razdor-$V.exe`, `razdor-$V-macos`, `razdor-$V.apk`), plus
  `razdor-ads-$V.zip` and `SHA256SUMS`. There is no archive with a folder layout. Windows is built with llvm-mingw
  (`x86_64-pc-windows-gnullvm`, `crt-static`), so it needs no runtime installer.
- `razdor-mirror` pulls from GitHub on a 15-minute timer (or `mirror_sync.py` over ssh). It skips drafts and
  prereleases, keeps the 3 newest releases, checks every file's SHA-256, and writes its own `releases.json` with
  links rewritten to the VPS. nginx serves it as static files.
- Client host order (`src/mirror.rs`):
  - `UPDATE_FEED` is: Pages (dead, 404), GitHub API (60 requests/hour per IP), then the VPS.
  - `remote_config::ADDRESSES` is: Pages, then the VPS.
  - `mirror::expand()` puts GitHub before the VPS for every URL of the owner's repos.
  - A download falls back only when it fails or stalls (curl `--speed-limit 1`).
- Hub: `catalog_from_mirrors` takes the first base that answers. `rebase` resolves file paths against that base.
  `file_addresses` (hub.rs:742) already sorts GitHub before the VPS for each file.
- Updater: `update::enabled()` (update.rs:342) is the only gate. It has no check for managed installs.
- Remote config ignores unknown fields, so a new field is safe for old clients.
- GitVerse feed: `indicozy.gitverse.site/razdor-community/releases.json`, written by
  `tools/gitverse/publish_feed_entry.py`. Its entries link to the VPS.

## Part A: the pipeline

### A1. Build once, publish many

`release.yml` keeps its build jobs and the `release` job (the GitHub release is the source of truth). New jobs run
after `release`. Each one:

- reads the files from the published GitHub release (`gh release download $TAG`), never rebuilds;
- checks them against `SHA256SUMS` before it publishes;
- has `continue-on-error: true`, so one target cannot fail the release or the others;
- is safe to run again for the same tag;
- can be run alone: `workflow_dispatch` gets inputs `tag` and `target` (`itch`, `mirror`, `all`). With `target`
  set, the dispatch skips the build jobs and only runs that target's job against the existing release.

A last `summary` job (`if: always()`, `needs` all target jobs) writes a table to the run summary: target, version,
ok or failed, and the reason. `continue-on-error` makes `needs.<job>.result` read `success` even when a step
failed, so each target job sets its own output `status` (`ok` or the failing step) and the summary reads those.
VERIFY this on the first dispatch run.

### A2. Target `mirror` (VPS)

- The mirror stays pull-only. CI gets no ssh key and no root.
- The job polls the public `https://razdor.indicozy.dev/hub/status.json` until it lists the tag (at most 30 min,
  covering the 15-minute timer). It then downloads the VPS `SHA256SUMS` and the VPS `releases.json` and checks
  that the tag's entry exists and every versioned file's link answers HEAD 200.
- The manual `mirror_sync.py` (skill step 6a2) stays as the fast path when the owner releases from this machine.
- Later, optionally: a token-protected "sync now" endpoint on the Razdor API, so CI can start the sync without
  ssh. This is not part of this round.

### A3. Target `itch`

- Secret `BUTLER_API_KEY` lives in a GitHub environment `itch`, limited to tags `v*` and to `main` (for the
  dispatch runs in A1 and A5). The job declares `environment: itch`; no other job can read the key, and a
  pull request from a fork cannot. butler comes from
  `https://broth.itch.zone/butler/linux-amd64/<pinned version>/archive/default`. Pin a version; never use `LATEST`.
- Project `indicozy/razdor` (name to confirm when the owner creates the page). Channels and the folder pushed to each:

| Channel | Folder content |
|---|---|
| `windows` | `Razdor.exe`, `LICENSE`, `.itch.toml` |
| `linux` | `razdor` (mode 755), `LICENSE`, `.itch.toml` |
| `mac` | `razdor` (the universal binary, mode 755), `LICENSE`, `.itch.toml` |
| `android` | `razdor.apk` |
| `ios` | `razdor.ipa` (unsigned, for sideloading; itch has no iOS tag, so it is a plain download) |

- Each push: `butler push <folder> indicozy/razdor:<channel> --userversion $V --if-changed`.
- `.itch.toml` has one `play` action per platform. The Linux and mac binaries need their execute bit inside the
  pushed folder.
- `ads/`: VERIFY how a GitHub copy gets the Thorny Times capsule at runtime (the release ships
  `razdor-ads-$V.zip`). The itch folders must give the same result. If the program expects `ads/` next to it, put
  it in the folders.
- Android: butler may zip a bare `.apk` (forum report, butler 15.21). Test on a hidden channel (A5). If it zips
  it, the Android file is uploaded on the web by hand at each release, and the skill says so.
- iOS (owner, 2026-11-30): the same unsigned `.ipa` as GitHub, for sideloading (AltStore, SideStore,
  Sideloadly; signed with the player's own Apple ID, re-signed every 7 days with a free one). The page links a new
  wiki page "Установка на iPhone/iPad" (ru and en). The VPS mirror excludes `.ipa`, so iOS downloads come from
  GitHub and itch only. If butler zips the `.ipa`, that is acceptable (the zip holds the `.ipa`); the page says so.
- Payments: none. The page stays in draft until the owner publishes it. Its text is Russian with an English part,
  goes through the humanizer, and is approved by the owner.
- Rollback: butler cannot delete a build. A rollback pushes the previous version again (`--userversion
  $PREV-rollback`). `tools/release/rollback.py` gets an `itch` step.

### A4. GitVerse: the last entry

- Once, for the next release: run `publish_feed_entry.py` with a new `--github-links` flag. The entry's links
  point at GitHub release files, not the VPS. The VPS keeps only 3 releases, so its links would break later;
  GitHub keeps every release.
- The 1.6.0 updater expands GitHub links to the VPS copy, so it gets the fallback too. VERIFY against the 1.6.0
  source (`git show v1.6.0:src/mirror.rs`).
- After that: remove step 6a3 from the `release` skill, mark `tools/gitverse/` as unused in its README, and keep
  the feed file as it is. A 1.6.0 copy that updates reads the new built-in feeds from then on.

### A5. Test run without a real version

A tag cannot be used: the `release` job requires `Cargo.toml` and `changelog/X.Y.Z.md` to match the tag, so a
`-rc` tag fails before it publishes anything. Instead:

- `workflow_dispatch` with `target=itch-test` on a branch. The build jobs run as on any dispatch (they upload
  `razdor-<sha>` artifacts and publish nothing).
- The itch job takes those artifacts instead of a GitHub release, and pushes to hidden channels (`windows-test`,
  `linux-test`, `mac-test`, `android-test`, created once with `--hidden`) with `--userversion <sha>`.
- No GitHub release, no mirror, no feed: no player can see it.
- The hidden channels stay for the next test.

### A6. Rollback under the new order

`tools/release/rollback.py` already works with the VPS feed. It turns the bad release into a GitHub prerelease,
starts the mirror sync and waits until the VPS `status.json` drops it (the mirror skips prereleases, so the bad
release leaves the VPS `releases.json`). It writes nothing to the Pages feed. With the VPS feed first, a rollback
reaches players at that sync. The only addition is the itch step from A3.

### A7. Known failures folded in

- The Pages feed (`indicozy.github.io/razdor-community/releases.json`) is dead. Drop it from `UPDATE_FEED` and
  from `data/remote/config.json`.
- Skill steps 6b and 6c were not run after 1.6.2. The next release runs them, plus 6b against the itch Windows
  build when it is downloaded in a browser.
- `razdor-menu-art-$V.zip` is built but never published. Out of scope; noted in OPEN_QUESTIONS.

## Part B: the client

### B1. Host preference per kind of file

Replace the fixed GitHub-first rule in `mirror::expand()` with a preference passed by the caller:

```text
enum Prefer { Own, GitHub }
expand(url, prefer) -> [own_copy, github] or [github, own_copy]
```

| What | Prefer | Where |
|---|---|---|
| Remote config | Own | `remote_config::ADDRESSES`: own first, then Pages |
| Update feed | Own | `UPDATE_FEED`: own, then GitHub API (Pages dropped) |
| Hub catalog (`index.json`) | Own | `mirror::HUB`: own first |
| Server status, API | Own | already own only |
| Program, APK, `SHA256SUMS` | GitHub | `update::install_now` |
| Game archive | GitHub | `mirror::GAME`, `gdrive::download_game` |
| Hub files (maps, mods) | GitHub | `hub::file_addresses` (already GitHub first) |

The 3-entry `mirror::order()` pause logic stays as it is.

### B2. Hub: catalog from the VPS, files from GitHub

- The catalog is read from the VPS copy first (B1).
- `file_addresses` keeps GitHub first.
- Fix the `latest` risk: the VPS catalog is `…/releases/latest/download/index.json`. Its GitHub copy by
  `github_copy` is GitHub's `latest`, which can already be a newer catalog. Resolve the catalog's file paths against
  the catalog's own tag, not against `latest`. VERIFY whether `index.json` names its tag. If it does not, the mirror
  writes the tag into `status.json`, or the client reads it from the VPS release list.
- Every file is checked by SHA-256 as today, so a mixed catalog and file host is safe.

### B3. Slow downloads move to the next host

- Applies only to big downloads (the B1 rows with Prefer GitHub), and only while another host is left to try.
  The last host keeps today's settings, so a slow download still finishes.
- Threshold: under 200 KB/s for 20 s. With `parts.rs` (8 parallel pieces), the limit per connection is the
  threshold divided by the pieces in flight.
- curl: `--speed-limit <bytes> --speed-time 20` in place of `--speed-limit 1 --speed-time S`. A slow abort counts
  like a stall: the `.part` file is kept and the next host continues it with a range request.
- After a slow abort on a host, that host goes last for big downloads for 10 minutes (like the own server's
  stall pause, extended to GitHub). Otherwise every Hub file would wait 20 s on slow GitHub again.
- Accepted trade-off: a player whose own line is under 200 KB/s gets every big download from the VPS (where it then
  runs without the limit). That costs VPS traffic but never fails a download.
- Constants live in one place (`mirror.rs`), with a test that the last host never gets the speed limit.

### B4. Managed installs skip the self-updater

New `update::managed_by() -> Option<&'static str>`, a table of named checks where the first match wins:

| Name | Check |
|---|---|
| `marker` | a `razdor-managed` file next to the program (any packager can add it) |
| `itch` | a `.itch/` folder in the program's folder or a parent folder up to 2 levels (VERIFY on a real itch-app install) |
| `steam` | `steam_appid.txt` next to the program, or the `SteamAppId` variable and a `steamapps` folder in the program's path |
| `flatpak` | the `FLATPAK_ID` variable and the program under `/app/` |
| `snap` | the `SNAP` variable and the program under `$SNAP` |

Variables alone are not enough: a launcher or terminal running in Flatpak, Snap or Steam passes them to every
child process, and a false match silently stops updates. Each variable check also needs the program's path.

Deferred: an Android `store` row (installer package via JNI `getInstallSourceInfo`). There is no store build yet.

- `enabled()` returns false when `managed_by()` returns `Some`, and logs one line: `update: managed by <name>,
  skipped`.
- Nothing else changes: the Hub, cloud, remote config and game download still run.
- Unit tests for each check, with a temp folder and set variables.

### B5. Remote config for existing installs

`data/remote/config.json` (published by `pages.yml` from `main`, also mirrored to the VPS):
- `update_feed`: own first, then the GitHub API; drop Pages. The feed and the config fetch do not go through
  `expand()` (`first_ok` over the list as given), so old clients follow this order at once.
- `game.links`: GitHub first, then own (unchanged).
- `hub`: NOT reordered yet. Old clients would read the VPS catalog (`…/latest/download/index.json`) and then ask
  GitHub's `latest` first for its files, which can be a newer catalog (the B2 risk). The `hub` line changes once
  the release with B2 is out.

The remote config change reaches players only when the owner merges it into `main`.

### B6. Player data and the itch app

Settings and saves live in the user's config folder (`platform::config_dir()`: `dirs::config_dir()/razdor` on
desktop), not next to the program, so an itch-app update cannot touch them. VERIFY where the downloaded game
archive is unpacked on desktop (`gdrive`, `platform::unpack_dir`); it must not be the program's folder either.

## Part C: docs to update

- `CLAUDE.md` "Mirrors": the new split (D2), itch.io as a target, GitVerse dropped after its last entry.
- `.claude/skills/release/SKILL.md`: the new jobs, the summary table, itch's manual Android step if needed, 6a3
  removed, rollback with itch.
- `docs/flows/app-and-ui.md` (mirrors, downloads, updater) and `docs/flows/testing-and-tools.md` (release).
- `docs/specs/own-mirror-2026-11-24.md`: a note that the order changed here.
- `docs/OPEN_QUESTIONS.md`: the itch install marker, the Android apk on butler, the menu-art zip.
- `changelog/unreleased.md`: «Раздор теперь есть на itch.io.» and «Загрузки быстрее: если GitHub качает
  медленно, игра переходит на наше зеркало.» (humanizer first).
- Wiki (ru and en): install page gets itch.io; a new page on sideloading the iOS build; README gets the itch link.

## Implementation plan (Haiku agents, one worktree each, onto this branch)

| Step | Work | Tests |
|---|---|---|
| 1 | B1 + B5: `Prefer`, `expand(url, prefer)`, the built-in lists, `config.json` | `mirror::`, `remote_config::` |
| 2 | B3: slow fallback | `mirror::`, `update::`, `parts::` |
| 3 | B2: hub catalog tag | `hub::` |
| 4 | B4: `managed_by()` (desktop checks only) | `update::` |
| 5 | A1–A3, A5: `release.yml` jobs, `.itch.toml`, `rollback.py` itch step | workflow lint (`actionlint`), a dispatch run on an rc tag |
| 6 | A4: `--github-links` in `publish_feed_entry.py` | its `--dry-run` |
| 7 | Part C docs | review |

Every brief carries: `CARGO_BUILD_JOBS=12 $(ai-resources prefix) cargo test --profile fasttest <module>::` (blast
radius only), `cargo clippy --all-targets -- -D warnings`, `CARGO_TARGET_DIR` under
`/mnt/ai_models/razdor-scratch/release-targets/`, done-file polling, no `.env` reads beyond `RAZDOR_DT_DIR`.

## Owner steps (not automatable)

1. Create the itch.io project (draft), set "No payments", and add `BUTLER_API_KEY` to the repo secrets.
2. Approve the itch page text.
3. Approve the rc test run, then the first real release with itch.
4. Check the VPS traffic quota: VPS-first small files cost little, but Russian players may fall back to the VPS for big
   files often (`txwatch` alerts at 1 GB/hour).
