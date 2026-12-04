# Platform test rigs: automated smoke tests on the real systems (plan, 2026-12-04)

Status: a plan. Nothing here is built except the Windows 10 rig (made by hand on 2026-12-04).
Machine paths, VM logins and hardware details are not in this file: they are in `CLAUDE.local.md` and in
each rig's own `README.md` outside git.

## Goal

For each system that Razdor ships for, one command starts a clean system, installs the release file a
player gets, runs a scenario and gives a verdict with the log and screenshots. Today the tests run on
Linux only (`cargo test`, off-screen snapshots), plus the Android update check
(`tools/release/android_update_check.py`). Faults of the Windows 7 build, the Mac build and the phone
builds are found by players.

## Verdicts

| Platform | Verdict | Rig | Effort |
|---|---|---|---|
| Windows 10 | works today | local QEMU/KVM VM, software OpenGL | 1 day to move it into the harness |
| Windows 7 | feasible, if the owner has install media | local QEMU/KVM VM, same harness | 2 days |
| Windows 8.1 | optional, same rig as 7 | local VM | +0.5 day |
| Windows XP | not feasible: Razdor cannot be built for it | none | none |
| macOS | feasible on GitHub's Mac runners only | CI job, started by hand | 1 day spike, then 1 day |
| iOS | Simulator only, needs a second build; no real device | CI job, started by hand | 2 days spike, uncertain |
| Android | feasible, most parts exist | local headless emulator; real phone optional | 1 to 2 days |

## The two scenarios

**S1, first start.** A clean system has no game and no Razdor data. Razdor starts, downloads the game
into its own folder and loads it.

- Desktop variant (Windows, macOS): the program is put into a folder that holds a different copy of the
  game (a mod install). Pass: the log has `game download: ended` and `install loaded`; the own folder
  (`<program folder>\DiscordTimes` on Windows) has the files and the maps; the player's folder is
  byte-identical before and after (a hash list); the process is alive; no `PANIC` line.
- Android variant: a fresh install of the APK. The game is always in the app's folder, so there is no
  "player's folder" check. Pass: the same two log lines in `files/Razdor/razdor.log`, no crash line in
  logcat for the process.
- iOS variant: iOS has no automatic download (`wiki/.../start/install-game.md`). Pass for the first
  start: the app starts in the Simulator, the title screen with the built-in art is drawn, the log has no
  panic. The game is then copied into the app's data container by the runner (see iOS).

**S2, short play.** A second start with the game in place, driven by the engine's own hooks, not by
synthetic input: `RAZDOR_SCENE=<scene>` with `RAZDOR_SNAPSHOT=<png>` for three or four scenes (`title`,
a map scene, a battle scene, one window), then `RAZDOR_SCENE=bench:run:mine` for some minutes of real
drawing (`docs/flows/testing-and-tools.md`). Pass: every PNG exists, is not one flat colour and is the
size asked for; the bench prints its `RazdorBench` lines; exit code 0; no `PANIC`. `RAZDOR_LOG` puts the
log where the runner collects it. A scene or snapshot run sends no telemetry (`telemetry::active`).
S2 does not compare pictures with the goldens: a software renderer differs by some pixels from a real
GPU. The UI regression check stays a Linux job.

Collected per case, on every rig: `razdor.log`, the stdout and stderr, the in-app snapshots, one screen
picture taken from outside (QMP `screendump`, `adb exec-out screencap`, `simctl io screenshot`,
`screencapture`), and a `result.json` (rig, build SHA-256, case, pass or fail, reasons, times).

## Windows 10 (works)

- Rig: the VM made today (its folder is named in `CLAUDE.local.md`). Windows 10 Enterprise evaluation,
  headless QEMU/KVM, user-mode network, a PowerShell agent in the guest that polls the host over HTTP,
  QMP screen pictures, one qcow2 overlay per case so the base image never changes.
- Known traps, both of the VM and not of Razdor: Mesa must run with `GALLIUM_DRIVER=llvmpipe` (its d3d12
  driver over the Basic Render Driver ends the process); the VM needs an HDA sound device (quad-snd
  panics with no audio endpoint).
- Install and drive: the host serves `Razdor.exe` and the mod's zip; the agent unpacks them and starts
  Razdor with the environment variables of the case.
- Work left: move the host scripts into `tools/platform-test/` (below), write S2, make the base image
  from `unattend/` with one script, so that a new image after the evaluation ends is not handwork.
- Cost: about 10 GB for the base, 1 to 3 GB per overlay (deleted after the case). 6 CPUs, 8 GB RAM, no
  GPU. A case takes 3 to 6 minutes; the download is most of it.
- Limit: the software renderer does not test real GPU drivers. That stays with players' reports.

## Windows 7 (and 8.1)

- What ships: `Razdor-win7.exe` with `curl.exe` beside it (`scripts/dist-win7.sh`, the `windows7` job of
  `release.yml`): Rust's tier-3 target `x86_64-win7-windows-gnu`, 64-bit only, with three patches
  (`scripts/win7/`). No one tests it before a release today, so this rig has the most value.
- Rig: a second VM of the same kind, Windows 7 SP1 x64. Differences from the Windows 10 rig:
  - the guest agent must run on PowerShell 2.0 (no `Invoke-WebRequest`, `Get-FileHash`,
    `Expand-Archive`): write the agent with `System.Net.WebClient` and .NET hashing, or use the bundled
    `curl.exe`; unpack with a small unzip tool served by the host;
  - devices that a plain Windows 7 has drivers for: no xHCI (use a USB 2 tablet), HDA sound through the
    system's class driver, and the network card (`e1000e` or `e1000`) to be confirmed in the spike;
  - software OpenGL: mesa-dist-win still lists Windows 7 as supported in its current releases (26.3.1,
    the x64 builds have llvmpipe); that it starts there is to be confirmed in the spike. Without Mesa,
    Windows 7 in a VM has OpenGL 1.1 only and Razdor cannot draw;
  - HTTPS: a clean Windows 7 has old root certificates and no TLS 1.2 by default. That is the reason
    for the bundled `curl.exe`, and it is the thing S1 tests here. Do not install updates that hide it:
    keep one image at plain SP1 and, if wanted, one fully updated.
- Windows 8.1: the same exe, the same harness, one more image. Only if the owner wants it.
- Cost: about 15 GB per image, 4 CPUs, 4 GB RAM, no GPU.
- Effort: 2 days (the unattended install, the PS 2.0 agent, Mesa, the two scenarios).

## Windows XP: not feasible

Nothing in the repository targets XP: the only old-Windows target is `x86_64-win7-windows-gnu`. The
reasons XP cannot be added cheaply:

- Rust's standard library needs Windows 10 on the normal targets and Windows 7 on the `win7` targets.
  No official target supports XP or Vista (rustc's platform support page). The unofficial `rust9x`
  fork is a patched beta compiler that calls itself not stable; its 64-bit XP support is untested. It
  is not the pinned toolchain (`rust-toolchain.toml`), and Razdor's dependencies (TLS, the ONNX runtime
  `tract`, `rfd`, `gilrs`, miniquad) would each need work on top of it.
- Almost every XP system is 32-bit; Razdor ships no 32-bit Windows build.
- miniquad asks for an OpenGL 3 class context; an XP machine of its time often has less.
- XP cannot reach GitHub over today's TLS without a bundled client and certificates.

A test rig for a platform with no build has nothing to run. If players on XP matter, the honest answer
for them is the original game. Recommendation: do not start this.

## macOS

- A Mac VM on this PC is not an option: Apple's licence allows macOS, VMs included, only on Apple
  hardware (the licence text itself was not re-read for this plan). GitHub's
  hosted Mac runners are Apple hardware and are free for a public repository.
- Rig: a new workflow `.github/workflows/platform-smoke.yml`, started by hand (`workflow_dispatch`, input:
  a release tag or a run id whose `razdor-macos` artifact is used). It never runs on a push or a tag.
  Jobs: `macos-15` (Apple silicon) and `macos-15-intel` for the x86_64 half of the universal binary.
- Install and drive: download the artifact, `chmod +x`, make a folder with a mod install copy (taken at
  run time from the public `razdor-community` release, never from git), start `razdor-macos` with the
  case's environment. S1 then S2. The hooks are environment variables, so no input tool is needed.
- Collect: `RAZDOR_LOG`, the in-app snapshots, one `screencapture` picture, uploaded as an artifact.
- Unknown until tried: whether a windowed OpenGL program gets a context on a hosted runner (the runners
  have a logged-in desktop session, and Razdor uses miniquad's default OpenGL backend on macOS, not
  Metal). The first step is a one-job spike on a branch that only starts Razdor with `RAZDOR_SCENE=title
  RAZDOR_SNAPSHOT=…` and uploads the PNG and the log.
- Not covered: Gatekeeper's first-open dialog for an unsigned download (a runner does not set the
  quarantine flag as a browser does; `xattr -w com.apple.quarantine` can imitate it, but the dialog
  itself needs a click), real GPUs, older macOS versions than the runner images have.
- Cost: no local disk or CPU. About 10 minutes of runner time per run.

## iOS

- A real iPhone test is not possible: no device, no Mac, and the `.ipa` is unsigned (the player's
  AltStore signs it). No free device cloud takes an unsigned ad-hoc build.
- The Simulator on a hosted Mac runner is possible in principle, with two conditions:
  - the shipped `razdor.ipa` is built for `aarch64-apple-ios` (a device). The Simulator on Apple
    silicon needs a build for `aarch64-apple-ios-sim` (a tier-2 Rust target). So the job builds a
    second app; it tests the same source, not the shipped file;
  - it is unproven that the forked miniquad builds and draws for the simulator target (OpenGL ES in the
    Simulator is deprecated and translated). This is a spike with an uncertain result.
- Drive: `xcrun simctl boot`, `install`, `launch` with `SIMCTL_CHILD_RAZDOR_SCENE=…` and
  `SIMCTL_CHILD_RAZDOR_SNAPSHOT=…` (simctl passes `SIMCTL_CHILD_*` to the app); the game folder is
  copied into the data container found with `simctl get_app_container <id> data`. Collect the log and
  the snapshots from the container, plus `simctl io booted screenshot`.
- First scenario: the iOS variant of S1 (starts, title drawn, no panic), then the game copied in and S2.
  The "Unpack the game archive" button needs a tap; simctl has no tap command, so that button is not
  tested.
- Effort: 2 days for the spike. Stop after the spike if the app does not draw; the iOS build is marked
  experimental and has few players.

## Android

- What exists (scratch folder named in `CLAUDE.local.md`): the SDK, an android-34 `google_apis` x86_64
  system image, one AVD, the NDK, JDK and cargo-quad-apk; and `tools/release/android_update_check.py`,
  which already boots a private headless emulator (a copy of the AVD, a private Xvfb, `-gpu host` with
  Mesa forced so that no GPU is used, pinned CPUs), installs APKs, starts the app, pulls the log and
  reads logcat. Its notes in `tools/release/README.md` list the traps (swiftshader segfaults; one GL
  app per emulator boot; read files with `adb pull`; `adb root` and `chown` after a push).
- Rig: reuse that emulator code (move the boot and device helpers into the shared harness). The APK has
  an x86_64 library, so the release APK itself is what runs.
- S1: uninstall, install, start, wait for the two log lines (the app downloads the game itself).
- S2: Android has no environment variables. Today's switches are files in the app's folder (`profile`).
  Two ways: (a) `adb shell input tap` at fixed points; the emulator's screen size is fixed, and it is
  not the owner's display, but the points break when a screen changes; (b) a small engine hook: a
  `scene` file in the app's folder read like `RAZDOR_SCENE`. (b) is sturdier and adds no UI; it is an
  engine change, so the owner decides.
- Collect: `adb pull` of `files/Razdor/razdor.log` and the snapshots, `adb exec-out screencap -p`,
  `adb logcat -d` filtered by the app's pid.
- Real phone: the emulator is x86_64 with a software renderer, so arm64 code and phone GPUs stay
  untested. A cheap phone on USB (adb, scrcpy are installed) runs the same cases with no code change.
  The Samsung Remote Test Lab stays a manual tool: its remote adb never connected (run of 2026-11-12).
- Cost: the SDK is there (about 17 GB with build output); a run copies the AVD (2.4 GB, removed after).
  4 CPUs, 4 GB RAM, no GPU. About 6 minutes for S1 and S2.
- Effort: 1 day with taps, 2 days with the scene file.

## Shared harness

In the repository, `tools/platform-test/` (scripts only, English, no game files, no paths of this PC):

- `run.py <rig> <case> --build <file>`: the one host-side runner. It checks `ai-resources` and
  free disk, prepares a clean system, starts the control server, runs the case, collects the files,
  writes `result.json`, stops everything it started and deletes the overlay. Exit 0 pass, 1 fail,
  2 could not run (the convention of `tools/release/`).
- `rigs/`: one small driver per kind of system with the same six calls (`start`, `put`, `run`,
  `fetch`, `screenshot`, `stop`): `qemu_windows.py` (overlay, QMP, the HTTP agent), `android_emulator.py`
  (from `android_update_check.py`), `macos_local.sh` and `ios_sim.sh` (run on the CI runner itself).
- `cases/`: S1 and S2 as data (environment, files to place, log lines to wait for, pass rules), so a
  case is written once and each rig maps it to PowerShell, adb or sh.
- `guest/`: the guest agents (PowerShell 5 and PowerShell 2.0) and the `autounattend.xml` templates
  without keys or passwords.
- `server.py`: today's control server, with one port per rig and a command queue in place of the single
  command slot. It binds to 127.0.0.1 only.
- Hermetic tests of the runner with fakes, as `tools/release/testkit.py` does.

Outside git: the VM images, ISOs, Mesa builds, the game archive and mod zips, overlays and results.
Images that are kept go to the VM folder; results and overlays go to the scratch folder and are deleted
after each run except the last result. Each image has a README with how it was made and its expiry date.

The game archive: by default every S1 run downloads it from GitHub, which is the real path but adds
to the download counts and takes minutes. `RAZDOR_HUB` names the catalog's source, and the download
uses the game links that catalog offers, but only `https` ones (`src/ui/game_import.rs`, the catalog
branch of the auto download); otherwise it falls back to the remote config's link. So a host mirror
needs a catalog with an `https` game link the guest trusts (a local certificate installed in the base
image), served by `tools/range-server/` or similar. Then the normal run uses it, and one case a week
uses the real mirrors.

Rules for every local rig: one rig runs at a time; every process starts with `$(ai-resources prefix)`;
nothing opens a window on the owner's display (QEMU `-display none`, the emulator on a private Xvfb);
no GPU is used; a run stops if the free disk is under 20 GB.

## OS images and licences

- Windows 11 Enterprise (and IoT Enterprise LTSC 2024): Microsoft's Evaluation Center gives free ISOs
  for testing, valid 90 days. The Windows 10 Enterprise evaluation page now redirects to the
  end-of-support notice, so a new Windows 10 ISO may no longer be offered (not confirmed). Today's
  Windows 10 image is such an evaluation and its setup ISO is no longer in the VM folder: when the 90
  days end, the choices are a Windows 10 ISO if one can still be had from Microsoft, or a Windows 11
  image. The image build must be scripted either way.
- Windows 7 and 8.1: no free download or test VM from Microsoft was found. The legal source is the owner's own media and key, used within that licence. ISOs from
  archive sites are not licensed copies: the plan does not use them without the owner's decision.
- Windows XP: the same, and no build exists.
- macOS and the iOS Simulator: only on Apple hardware. GitHub's hosted runners meet that.
- Android system images: free with the SDK under its licence.

## Order of work

1. Harness skeleton with the Windows 10 rig moved into it; S1 as a case; scripted base image.
2. S2 on Windows 10. This settles the scene list and the pass rules for every other rig.
3. Android emulator rig (S1, then S2), reusing the update check's emulator code.
4. macOS spike on a branch (one job, title snapshot). If it draws: S1 and S2 in `platform-smoke.yml`.
5. Windows 7 rig, once the owner has given the media. Its spike: devices, PowerShell 2.0 agent, Mesa.
6. iOS Simulator spike. Stop there if it does not build or draw.
7. A step in the `release` skill: run the local rigs on the release candidate's files before the tag,
   and start `platform-smoke.yml` on the built artifacts after it.

Total: about 7 to 9 working days, without iOS.

## What not to do

- No Windows XP rig and no XP build.
- No macOS VM on this PC, and no rented Mac unless the owner decides to pay for one.
- No synthetic mouse or keyboard input on the desktop rigs; use the engine's hooks.
- No picture comparison with the Linux goldens on these rigs.
- No GPU passthrough to a VM: both cards are in use (desktop, local models), and a software renderer
  is enough for a smoke test.
- No game files, screenshots, VM images, keys, logins or machine paths in git.
- No Windows Update in the base images, and no network for the guest beyond the user-mode NAT.
- No run on every push: the rigs run by hand and before a release.
- No test builds made by the rigs: they test the files a release ships.

## Open questions for the owner

0. Windows 10 or Windows 11 for the modern-Windows rig once the evaluation ends (about 2027-03-04)?
1. Windows 7: do you have install media and a key (or an old licensed machine to image)? Without them
   the Windows 7 rig waits. Is Windows 8.1 wanted at all?
2. macOS and iOS runs upload screenshots that show the original's art as artifacts of a public
   repository (visible to any signed-in GitHub user until they expire). Allowed, or log-only artifacts
   with the pictures checked inside the job (size, not one colour)?
3. Android S2: fixed taps, or the small `scene` file hook in the engine?
4. S1 from the real mirrors on every run, or a host mirror with one real run a week?
5. Is a real Android phone on USB available as a permanent test device?
6. iOS: is a 2-day spike with an uncertain result worth it now, or parked?
7. Should a failed rig block a release, or only warn (as the `windows7` job does today)?
