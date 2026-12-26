---
name: release
description: Use for ANY Razdor release - "make a release", "release it", "выпусти", "new version", "bump version", "minor version", "tag it", "publish". Covers the version bump, the changelog files, tests, the release commit and tag, watching the pipeline, and the follow-up commit with the commit id and SHA-256.
---

# Cutting a Razdor release

Releases come straight from `main` (trunk). Pushing tag `vX.Y.Z` runs
`.github/workflows/release.yml`: it checks the tag against `Cargo.toml` and `CHANGELOG.md`, runs
the tests, builds `razdor` (Linux), `Razdor.exe` (Windows) and `razdor-macos`, and publishes the
release «Раздор X.Y.Z» with the changelog section and the SHA-256 as its notes. The game's
update window shows those notes up to their first `## ` heading.

The pipeline publishes every program twice: under its versioned name (`razdor-X.Y.Z-linux`,
`Razdor-X.Y.Z.exe`, `razdor-X.Y.Z-macos`, `razdor-X.Y.Z.apk`, `razdor-X.Y.Z.ipa`, and the translators
likewise) and under the old fixed name (`razdor`, `Razdor.exe`, `razdor-macos`, `razdor.apk`,
`razdor.ipa`, ...). The versioned copies are made in the "Versioned copies" step of `release.yml`.
The game's update check (`update::asset_name`, `update::versioned_asset`) takes the newest release's
versioned name and falls back to the old one, so old releases still update; installed copies whose
updater knows only the fixed names keep updating from the fixed-name copies. Keep both sets: the
old-named copies stay until the owner drops them. `SHA256SUMS` lists all 16 files. A release
without an Android or iOS file gets no offer on that system.

## Steps

1. All work for the release is committed; `git status` is clean (other agents' files: ask).
   If the previous release's `changelog/X.Y.Z.md` has no SHA-256 lines (the machine was shut
   down right after its tag, `CLAUDE.local.md`), do its follow-up (step 7) first.
1a. The game links are alive: `bash scripts/check-game-link.sh` (network only, light; it reads the
   addresses from `src/mirror.rs` (`GAME`: the GitHub release file, then the own server's copy) and the size from
   `src/remote_config.rs` (the built-in game), and checks every address: a range request for the first
   1 KiB, redirects followed: 206 (or 200 with the full length), the total size, and a `PK` start). It is blocking, here and in
   `release.yml` (its step "The game download's link is alive"): exit 0 goes on; exit 1 means a link is
   dead, refused, or the archive changed (the script names the address): STOP the release and tell the owner, so he can
   put a new file on the release (or name a new link from the server's «ИГРУ КАЧАТЬ ЗДЕСЬ» thread), and the addresses in
   `src/mirror.rs`, the size and SHA-256 in `src/remote_config.rs` (and `data/game-manifest.json` if the files changed)
   are changed (a new commit, then this step again). Exit 2 is a network error on
   this machine: rerun it; if it persists, report it and do not skip the check.
2. Run the full suite with the install: `RAZDOR_DT_DIR=… cargo test --release` (with the core pinning prefix from `CLAUDE.local.md`, if present, and `RAZDOR_PERF_BUDGET_SCALE` on slow cores; lib and bins;
   this suite includes the io budget test (`tests/io_budget.rs`: no disk file touched more than once a second in a scene; needs `Xvfb` and `cc`);
   the lib failing stops cargo before the bins, so run `--bins` too if it does). Report any
   failure; a failure that also fails on the previous release's commit is pre-existing, say so.
   Also run the release job's own test step, without the install: `cargo test --no-default-features` (no sound). CI and
   the run above build with sound, so a test that needs it breaks only after the tag (1.7.7, 2026-12-26).
   Then the community map smoke test (`community_maps_smoke`, with `RAZDOR_COMMUNITY_DIR` from
   `CLAUDE.local.md`; the command is in `docs/flows/`): every map of every install must pass.
   Wiki: every `changelog/unreleased.md` line a player could look up has its wiki page (ru and
   en, the `wiki` skill); write the missing ones before the release.
3. Version: the last number by default; "minor version" bumps the middle (0.4.17 → 0.5.0).
   Set `version` in `Cargo.toml`, then `cargo build --release` (same prefix) so `Cargo.lock` follows.
3a. Performance check on the second RTX 5060 Ti, headless (the release default; details and the baseline files
   in `docs/flows/testing-and-tools.md`, «Performance check»). No window, no owner needed: a private Xvfb
   and VirtualGL on the 5060 Ti, about 8 minutes. Build the binary of step 3 (`target/release/razdor`), then
   run the one entry point `tools/perf/check.sh --bin target/release/razdor` (no arguments otherwise: it
   builds, benches on the 5060 Ti and compares with the newest baseline; `--against vPREV` names the previous
   release explicitly). Its results go to the folder it prints (`result.json`, `compare.md`), outside the
   repo. The bench first checks that the card at PCI 05:00.0 (its `/dev/dri/cardN`, looked up by address) is the second RTX 5060 Ti and that the renderer
   is NVIDIA; if not, it exits 3 and makes no run: STOP the release and tell the owner. Its exit code is
   compare's:
   - exit 0: no regression. Copy the printed `result.json` to `tools/perf/baselines/vX.Y.Z-gpu-5060ti.json` (it goes into the release commit).
   - exit 1 (a regression, or a cell or run that did not run): STOP the release. Give the owner the table
     (the `.md` of compare.py) and wait for his decision: fix it on `main` and run this step again, or
     accept it. Accepted: save the new baseline with the owner's reason in its `meta.accepted`.
   - exit 2 (not comparable: another backend, size or refresh; or the previous release's file is missing):
     the baseline is from another setup or not recorded yet; tell the owner (the file is recorded from the
     previous release's binary, see the docs), do not compare with `--force` on your own.
   - exit 3: not the second RTX 5060 Ti or not NVIDIA: the bench made no run. STOP and tell the owner.
   - The bench needs the install (`RAZDOR_DT_DIR`, from `.env`) and must not run while another heavy
     job is on CPUs 8–19 (the table's «busy machine» warning means the numbers are suspect: rerun).
   - Optional, only when the owner asks for it and is at the desk and not playing: the owner's monitor
     run, `--display :0 --workspace 6` (a fullscreen window on `:0`, 20 minutes), compared with
     `tools/perf/baselines/vPREV.json` the same way.
   Once per release, before the first 5060 Ti comparison (the main session, not part of the release):
   record the previous release's file from its Linux binary (its release download), with its commit:
   `nice -n 19 taskset -c 8-19 python3 -I -B tools/perf/bench.py --bin <previous release binary> --gpu-5060ti --commit <its short commit> --label vPREV --machine "RTX 5060 Ti (second, PCI 05:00) headless (VirtualGL, private Xvfb)" --out tools/perf/baselines/vPREV-gpu-5060ti.json`
   (v1.4.1: its commit is `31a85c96`). Commit it with the release that uses it.
   A missing bench (no 5060 Ti on the machine, the owner away and the 5060 Ti busy) does not stop the release by
   itself: say in the report that it was not run.
3b. Carry-over check before the tag (the owner's decision, 2026-11-15: the data an older release left must
   carry over, e.g. the picture cache, the converted game folders, the mods' compressed pictures). With the
   release binary of step 3 (`target/release/razdor`, built with `cargo build --release`), run it against the
   older releases in use (the `--from` list): `python3 -I tools/release/from_list.py --args` prints it (the
   previous release; the oldest release of each minor line that still had player downloads in the last 30 days,
   from the stats CSV; and v1.5.0 and v1.4.1 whenever they exist; its reasons go to stderr and stay private).
   Then `$(ai-resources prefix) python3 -I tools/release/update_check.py <that list> --jobs 5 --state-cache "$RAZDOR_CARRY_CACHE" --new-bin target/release/razdor`
   (`RAZDOR_DT_DIR` and `RAZDOR_COMMUNITY_DIR` from `.env`/`CLAUDE.local.md`, `RAZDOR_CARRY_CACHE` (the state cache folder) from `CLAUDE.local.md`; about 6 minutes per `--from`, so
   for ten or more versions it runs past an hour: start it in the background with a done-file and poll it in the
   foreground). Exit 0 goes on. Exit 1 = a
   carry-over row failed (a lost save, a mod that does not load, a changed file, a crash, a conversion that breaks
   the install): STOP the release, keep the scratch folder, and tell the owner with the rows and the logs the
   tool names; the fix is the owner's to decide. Exit 2 = the check could not run: rerun, report if it persists.
   Put the table (one row per `--from`: the conversion time, the screenshots' folder, the result) in the step-8 report.
3c. Android, before the tag (only when the release changes anything Android: the Android code, the manifest or
   the Android build). The pipeline's APK is unsigned (the signing job runs after the tag), and an APK that is not
   signed with the release key cannot install over a published one. So before the tag only the static rules can
   run, and only with a release-signed APK the owner has here: `python3 -I tools/release/android_update_check.py
   --from vPREV --new-apk <that APK> --static-only`. Otherwise say in the step-8 report that the emulator check
   follows in 6c.
3d. Old releases read the published files (the feed, the config, the hub catalog). Before any publish that
   changes them: the contract tests (`python3 -I -m unittest discover -s tools/release -p 'test_*.py'`, the
   gate; they cover each file's rules at v1.4.1 to v1.5.4). The catalog candidate check
   (`tools/release/hub_candidate_check.py`) is no step any more: it checks the GitVerse layout (the owner's decision,
   2026-11-24). The release's own check is the contract tests and step 6b (`update_check.py`, after the release).
4. Changelog (layout in `changelog/README.md`): move `changelog/unreleased.md`'s content to
   `changelog/X.Y.Z.md` under the heading `## X.Y.Z — YYYY-MM-DD`, leave `unreleased.md` empty
   (its header only), and regenerate `CHANGELOG.md` with `scripts/changelog.sh`. Sections inside
   a version are `###` (`Добавлено`, `Изменено`, `Исправлено`). Re-read the lines as a player:
   short plain Russian, no addresses, timings or internals; merge duplicates.
5. Commit `Razdor X.Y.Z`, push `main`, then `git tag vX.Y.Z` and push the tag.
6. Watch the run (`gh run list`, `gh run watch <id> --exit-status`). If it fails, fix on main,
   move the tag only after disabling the release workflow, and tell the owner.
   The run also has an `itch` and a `mirror` job (spec `docs/specs/release-targets-2026-11-30.md`, A1 to A3) and a
   summary table in the run's summary page (target, version, status). They are continue-on-error: a failed target does not
   fail the release, so read the table. Re-run one target alone against the existing release:
   `gh workflow run release.yml -f tag=vX.Y.Z -f target=itch` (or `mirror`, or `all`). Test itch on a branch, never
   on a release: `gh workflow run release.yml --ref <branch> -f target=itch-test` (it pushes the run's files to the
   `-test` channels and publishes nothing). The five `-test` channels (windows-test, linux-test, mac-test,
   android-test, ios-test) must exist and be hidden before that: the owner creates them once by hand on itch.io.
   butler creates a missing channel as public, and the workflow passes no `--hidden`.
6a2. Own mirror (the owner's decision, 2026-11-24: `razdor.indicozy.dev/hub/` is the second download source, after
   GitHub; the server pulls the files from GitHub every 15 minutes, `server/deploy/`). Once the GitHub release is
   published (after 6a too, when it ran): start the server's sync now and wait until its `status.json` lists the tag.
   Give it its own scratch folder for the done-file (the session scratchpad), and run it in the background:

       (python3 -I tools/release/mirror_sync.py --tag vX.Y.Z --timeout 1800; echo $? > <scratch>/mirror.done) &

   Then poll in the foreground, at most 4 minutes per call, and repeat in a new call until the file exists:

       for i in $(seq 1 8); do [ -f <scratch>/mirror.done ] && break; sleep 30; done; cat <scratch>/mirror.done 2>/dev/null

   The host is `RAZDOR_MIRROR_SSH` in `.env` (or `--ssh HOST`). The timeout is 30 minutes (a release is about 313 MiB
   to pull). Exit 0: the own mirror lists vX.Y.Z; go on to 6b. Exit 1: not complete in time (the sync failed or is
   slow): tell the owner with the server's sync log (`journalctl -u razdor-mirror-sync`); the release stands, GitHub
   is still the first source. Exit 2: the tool could not run (no host, ssh refused): tell the owner, do not block the
   release. The mirror is never a reason to hold a release.
6a3. GitVerse feed: once, at the first release after 2026-11-30: `python3 -I tools/gitverse/publish_feed_entry.py --tag vX.Y.Z --github-links`
   (with `--dry-run` first). Its links point at GitHub's release files, which keep every release; the own mirror keeps only 3.
   After that GitVerse is no longer updated (owner, 2026-11-30). A failure is reported to the owner and never holds the release.
6b. Update check (the owner's decision, 2026-11-15): after 6a (the GitHub Pages feed is read first from 1.5.x on, the owner's decision 2026-11-22),
   once the pipeline is green and the release is published,
   `$(ai-resources prefix) python3 -I tools/release/update_check.py <the list> --jobs 5 --state-cache "$RAZDOR_CARRY_CACHE" --to vX.Y.Z` (the list is
   `python3 -I tools/release/from_list.py --to vX.Y.Z --args`: the previous release and the older ones still in use,
   one `--from` each; the desktop part runs for each; the core pinning prefix from `CLAUDE.local.md`; see
   `tools/release/README.md` for the scratch folder and the Android SDK). The same run then checks the data carry-over from vPREV with the published Linux binary
   (`--from` and `--to` together do both; the README has the rows). The state cache folder (`$RAZDOR_CARRY_CACHE`) is named in `CLAUDE.local.md`. Exit 0 goes on; exit 1 = the previous release
   does not update to this one (or the APK cannot install over it), or its data does not carry over: tell the
   owner at once with the summary; exit 2 = network/tool error (or a refused `--to`, which is not the newest
   release): rerun, report if it persists. Put its result in the step-8 report.
   When 6a2 exited 0, run the same `update_check.py --to vX.Y.Z --feed own` too (the own mirror's list and files; the
   from-list is the same). Its exit codes mean the same; a failure there (with 6b passing) means the mirror serves a
   bad copy: report it and look at the mirror before anything else.
6c. Android update check, after the release (the APK over the previous one: the install, the version, the data,
   and a crash the old version does not have). Once 6b has run:
   `$(ai-resources prefix) python3 -I tools/release/android_update_check.py --from vPREV --to vX.Y.Z`
   It uses the published APKs and a private headless emulator (a copy of the scratch AVD on a private Xvfb; no GPU
   is used; see the emulator notes in `tools/release/README.md`). It takes about 9 minutes: start it in the
   background with a done-file and poll it in the foreground. It runs against vPREV, the release players update
   from; the older releases in use get the desktop check in 6b. Exit 0 goes on. Exit 1 = the new APK does not
   install over the previous one, its version or its data does not carry over, or the new app crashes where the
   old one does not: tell the owner at once with the table, and go to the Rollback section. Exit 2 = the check
   could not run (no emulator boot, network, a device already on the port): rerun, report if it persists. Put its
   table in the step-8 report.
7. Follow-up commit: take the SHA-256 from the **published release** (`gh release view vX.Y.Z`),
   never from a local build (the build embeds the git id). Under the version heading in
   `changelog/X.Y.Z.md` add:

   ```
   Коммит `<short id of the release commit>` (тег `vX.Y.Z`).

   SHA-256 выпущенных программ (собраны конвейером выпуска):
   ```
   then the `<sha256>  <name>` lines of every program in the release's `SHA256SUMS`, in a code
   block. Regenerate `CHANGELOG.md`, commit `Changelog: X.Y.Z's commit and the SHA-256 of its
   release`, push `main`.
7a. Website, every release: the site is the `gh-pages` branch (GitHub Pages,
   https://indicozy.github.io/razdor/; `index.html` Russian, `en.html` English, no build step).
   In a worktree of `origin/gh-pages` add the release to the «Изменения» / "Changes" window
   (the page's own article format, player words, newest first; group small releases as the page
   does), set the footer's version, and update anything the release changed on the page (the
   platforms, the requirements, the install steps, the video when the owner gives a new one).
   Commit `Site: X.Y.Z …`, push as a fast-forward to `gh-pages` (never force), remove the worktree.
8. Tell the owner: the version, the release link, what is in it (plain words), test results, and the
   own mirror's result (step 6a2), the GitVerse feed (6a3), the update checks (3b and 6b: the
   `--from` list and one row per `--from`; 6c: the Android table, or that it follows after the release).
   Add the download statistics: run `python3 -I tools/stats/downloads.py` (it appends a live
   snapshot to the private CSV; the default path needs no argument, or see `CLAUDE.local.md`)
   and paste its summary into the report to the owner (`tools/stats/README.md`). The numbers are
   private: never in the Discord post, the changelog or the site, unless the owner asks.
9. Discord announcement, every release (if the `discord-reports` MCP server is connected), done
   right after step 5 (see below), before watching the pipeline:
   - Reports shipped: the reports backlog's `fixed` entries (`discord-reports` skill §3) whose
     commits are in this release; set each to `released X.Y.Z` in its report and in INDEX.
     `reports_reporters` gives their reporters (the backlog id is the number they're linked
     under; older reports were linked under GitHub issue numbers).
   - Write a short Russian post in plain player words: «Вышел Раздор X.Y.Z» + the release link
     with «(сборка идёт: файлы появятся на странице примерно через час)» — the pipeline takes
     40–60 min (macOS is the slowest); never «через несколько минут» (a player's remark, 2026-10-27),
     the changelog lines, and after each line that came from a report «спасибо <@id>» (each
     reporter once per line). No internals, no issue numbers needed.
   - Put the custom `:yes:` reaction (`yes:1125874482498773074`, `discord-reports` skill §4) on
     the messages of every report this release ships.
   - Post it together with the release's start: right after the tag is pushed (step 5), without
     waiting for the pipeline (the owner's decision, 2026-10-27; the release page appears at the
     link when the pipeline ends). `reports_post` with `confirm=true`, no preview or approval
     needed (the owner's decision, 2026-10-22). **One post per release** (the owner's decision,
     2026-10-27): no follow-up post or reply when the files are built or a pipeline job is rerun;
     a failed pipeline is fixed quietly and reported to the owner only.
     Posting needs `DISCORD_ALLOW_POST=1`. Give the owner the post's link in the report back.

## Rollback (a bad release, no new release)

When: 6b exits 1 (the previous release does not update to this one, or its data does not carry over), 6c exits 1
(the new APK does not install or start over the previous one, or it crashes where the old one does not), or players
report a broken update or a crash on start. Run the dry run at once and send the owner its result (stolik,
kind "proactive", level "critical"); `--apply` is public, so it runs on the owner's yes.

1. Dry run: `python3 -I tools/release/rollback.py --to vPREV` (vPREV = the release players should be on). It prints
   the two changes: the bad release becomes a pre-release on GitHub (`gh release edit vBAD --prerelease`, so the API
   list the updaters read skips it), and the update feed `releases.json` on the razdor-community Pages is rewritten
   without the bad release. A blocker stops it (exit 1, nothing changed): report it to the owner; do not work around it.
2. Apply, after the owner's yes: `python3 -I tools/release/rollback.py --to vPREV --apply`. It writes the feed first (a commit on
   razdor-community `main`, then a wait until the address serves it), then flips GitHub, then checks that the newest
   published release is vPREV. It prints what it changed; a failure says what may have changed: check the feed and
   the GitHub release by hand. Then it starts the own download mirror's sync and waits until the mirror lists vPREV
   and no longer lists vBAD (`mirror_sync.py --tag vPREV --gone vBAD`). A mirror that does not confirm exits 2 with
   that command to run by hand, once the server is fixed; tell the owner. Also run `python3 -I tools/gitverse/publish_feed_entry.py --drop vBAD` (the GitVerse feed).
2a. Itch (manual): the dry run also prints the itch steps: `butler` cannot delete a build, so the previous version is
   pushed again as a new build (`--userversion vPREV-rollback`) to each channel. Run them after the same yes, with the
   owner's or the release skill's hands, once the apply is done.
3. Tell the owner at once (stolik, kind "proactive", one or two sentences): the bad release, the rollback's result
   and what it changed.
4. Players already on the bad release are not moved back: the updaters never offer an older release. They get the
   next fixed release, so say so to the owner. The bad release's files stay downloadable (as a pre-release).
5. config.json (`data/remote/config.json`) needs no change for a feed rollback. Change it only when the dry run
   warns that the live config names the bad tag or does not list the feed: edit the repo file on `main`, then
   push it to `main` (`pages.yml` publishes it, the own mirror copies it within 15 minutes), with the owner's yes first.
6. Android (APKs cannot be withdrawn from a phone): nothing to roll back there; the feed keeps the newer APK from
   being offered.

The rollback needs `gh` logged in as indicozy. Its tests run with the release tools
(`python3 -I -m unittest discover -s tools/release -p 'test_*.py'`).

Release notes are public at once: no personal data, nothing from the game.
