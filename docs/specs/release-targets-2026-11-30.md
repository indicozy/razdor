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
| D1 | Release on itch.io. Aterdux approved. Free page, no payments, engine only (same files as GitHub; the game archive is downloaded at first run as today). |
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

A last `summary` job writes a table to the run summary: target, version, ok or failed, and the reason.

### A2. Target `mirror` (VPS)

- The mirror stays pull-only. CI gets no ssh key and no root.
- The job polls the public `https://razdor.indicozy.dev/hub/status.json` until it lists the tag (at most 30 min,
  covering the 15-minute timer). It then downloads the VPS `SHA256SUMS` and the VPS `releases.json` and checks
  that the tag's entry exists and every versioned file's link answers HEAD 200.
- The manual `mirror_sync.py` (skill step 6a2) stays as the fast path when the owner releases from this machine.
- Later, optionally: a token-protected "sync now" endpoint on the Razdor API, so CI can start the sync without
  ssh. This is not part of this round.

### A3. Target `itch`

- Secret `BUTLER_API_KEY`, passed only on tag runs (the repo is public). butler comes from
  `https://broth.itch.zone/butler/linux-amd64/<pinned version>/archive/default`. Pin a version; never use `LATEST`.
- Project `indicozy/razdor` (name to confirm when the owner creates the page). Channels and the folder pushed to each:

| Channel | Folder content |
|---|---|
| `windows` | `Razdor.exe`, `LICENSE`, `.itch.toml` |
| `linux` | `razdor` (mode 755), `LICENSE`, `.itch.toml` |
| `mac` | `razdor` (the universal binary, mode 755), `LICENSE`, `.itch.toml` |
| `android` | `razdor.apk` |

- Each push: `butler push <folder> indicozy/razdor:<channel> --userversion $V --if-changed`.
- `.itch.toml` has one `play` action per platform. The Linux and mac binaries need their execute bit inside the
  pushed folder.
- `ads/`: VERIFY how a GitHub copy gets the Thorny Times capsule at runtime (the release ships
  `razdor-ads-$V.zip`). The itch folders must give the same result. If the program expects `ads/` next to it, put
  it in the folders.
- Android: butler may zip a bare `.apk` (forum report, butler 15.21). Test on a hidden channel (A5). If it zips
  it, the Android file is uploaded on the web by hand at each release, and the skill says so.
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

- A tag `vX.Y.Z-rcN` makes `release.yml` create the GitHub release with `--prerelease`.
- The mirror and the updater both skip prereleases, so no player sees it.
- The itch job pushes to hidden channels (`windows-test`, …, created once with `--hidden`).
- The `mirror` job is skipped for prereleases.
- After the test: delete the prerelease and its tag. The hidden itch channels stay for the next test.

### A6. Known failures folded in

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
- Constants live in one place (`mirror.rs`), with a test that the last host never gets the speed limit.

### B4. Managed installs skip the self-updater

New `update::managed_by() -> Option<&'static str>`, a table of named checks where the first match wins:

| Name | Check |
|---|---|
| `marker` | a `razdor-managed` file next to the program (any packager can add it) |
| `itch` | a `.itch/` folder in the program's folder or a parent folder up to 2 levels (VERIFY on a real itch-app install) |
| `steam` | `steam_appid.txt` next to the program, or the `SteamAppId` variable |
| `flatpak` | the `FLATPAK_ID` variable |
| `snap` | the `SNAP` variable |
| `store` | Android: the installer package is a store (`com.android.vending` and others; JNI `getInstallSourceInfo`, API 30+) |

- `enabled()` returns false when `managed_by()` returns `Some`, and logs one line: `update: managed by <name>,
  skipped`.
- Nothing else changes: the Hub, cloud, remote config and game download still run.
- Unit tests for each check, with a temp folder and set variables.

### B5. Remote config for existing installs

`data/remote/config.json` (published by `pages.yml` from `main`, also mirrored to the VPS):
- `update_feed`: own first, then the GitHub API; drop Pages.
- `hub`: own first, then GitHub.
- `game.links`: GitHub first, then own (unchanged).

Old clients run GitHub-first `expand()`, so their ordering helps only partly until they update. That is expected.
This change reaches players only when the owner merges it into `main`.

## Part C: docs to update

- `CLAUDE.md` "Mirrors": the new split (D2), itch.io as a target, GitVerse dropped after its last entry.
- `.claude/skills/release/SKILL.md`: the new jobs, the summary table, itch's manual Android step if needed, 6a3
  removed, rollback with itch.
- `docs/flows/app-and-ui.md` (mirrors, downloads, updater) and `docs/flows/testing-and-tools.md` (release).
- `docs/specs/own-mirror-2026-11-24.md`: a note that the order changed here.
- `docs/OPEN_QUESTIONS.md`: the itch install marker, the Android apk on butler, the menu-art zip.
- `changelog/unreleased.md`: «Раздор теперь есть на itch.io.» and «Загрузки быстрее: если GitHub качает
  медленно, игра переходит на наше зеркало.» (humanizer first).
- Wiki (ru and en): install page gets itch.io; README gets the itch link.

## Implementation plan (Haiku agents, one worktree each, onto this branch)

| Step | Work | Tests |
|---|---|---|
| 1 | B1 + B5: `Prefer`, `expand(url, prefer)`, the built-in lists, `config.json` | `mirror::`, `remote_config::` |
| 2 | B3: slow fallback | `mirror::`, `update::`, `parts::` |
| 3 | B2: hub catalog tag | `hub::` |
| 4 | B4: `managed_by()` (desktop checks; Android JNI as its own step) | `update::` |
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
