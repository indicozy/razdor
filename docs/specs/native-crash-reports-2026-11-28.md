# Native crash reports (2026-11-28)

The owner's decision (2026-11-28, Telegram): every build reports crashes that are not Rust panics,
with Razdor's own small handler (no minidumps, no new server flow). Until now only panics were
reported (`src/telemetry/crash.rs`); a native crash, a Windows exception or Android killing the app
left nothing.

## What is reported

Every kind goes through the panic path that exists: a `crash-pending.json` in the telemetry folder
(`Pending { at, screen, panic_text }`), sent on the next start by `crash::collect` with the log tail
and the "send the save?" question. Wire, server and admin panel stay as they are: the server groups a
report by the first line of `panic_text` when it has no "panicked at" (`server/src/analytics.rs`
`panic_key`), so the first line names the kind and never holds a varying address.

`panic_text` layouts (first line fixed per kind, details below it):

```
native crash: SIGSEGV
fault address: 0x0000000000000010
module base: 0x000055d0c0a00000
frames:
0x000055d0c0b2a1f0 razdor+0x12a1f0
0x00007f3a1c0291c0
...
```

```
native crash: Windows exception 0xC0000005
fault address: 0x...
module base: 0x...
frames:
...
```

```
Android exit: low memory
description: <ApplicationExitInfo.getDescription()>
importance: 100
pss: 812345 kB, rss: 901234 kB
android: 34
```

## Part A: the in-process handler (all platforms)

New module `src/telemetry/native.rs`, armed by `telemetry::start` once the hub's folder is known
(`native::arm(&dir.join(PENDING))`), only in the game (start runs only there).

- Unix (Linux, macOS, Android): `sigaction` for SIGSEGV, SIGBUS, SIGILL, SIGFPE, SIGABRT with
  `SA_SIGINFO | SA_ONSTACK`; the old actions are kept. Rust's std already gives the main thread an
  alternate signal stack (its stack overflow guard); keep the handler's stack use small (static
  buffers, no big locals).
- Windows: `SetUnhandledExceptionFilter`; the filter writes the report and returns
  `EXCEPTION_CONTINUE_SEARCH`.
- The handler only does async-signal-safe work: no allocation, no locks, no `std::fs`. It formats
  into a static byte buffer (hex by hand) and writes with `libc::open/write/close` (Windows:
  `CreateFileW/WriteFile/CloseHandle` with the UTF-16 path made at arm time). The pending path, the
  module base and the screen are prepared at arm time or kept lock-free:
  - path: a static buffer filled by `arm`;
  - module base: Unix `libc::dladdr` on a function of ours (`dli_fbase`), Windows
    `GetModuleHandleW(null)`; kept in an `AtomicUsize`;
  - screen: `crash::set_screen` also copies the name (ASCII, at most 63 bytes, `"` `\` and control
    characters dropped) into a static `[AtomicU8; 64]` + length; the handler reads it from there.
  - `at`: `libc::clock_gettime(CLOCK_REALTIME)` on Unix, `GetSystemTimeAsFileTime` on Windows (or
    the time stored at arm when that is simpler).
- Frames: `backtrace::trace_unsynchronized` (new dependency `backtrace = "0.3"`), at most 48
  frames, each printed as the absolute address and, when it is at or above the module base,
  `razdor+0x<offset>`. Best effort: a broken stack gives fewer frames.
- Guards: a re-entry flag (a crash inside the handler goes straight to the old action); a
  `PANICKED` flag set by `crash::note_panic`, so the abort after a panic does not overwrite the
  panic's report.
- After writing: restore the old action for that signal and return (a fault re-executes and the
  old action ends the process as before; for SIGABRT re-raise with `libc::raise`). Windows: return
  `EXCEPTION_CONTINUE_SEARCH`.
- Sound device failures stay unreported as now (they are panics, not touched here).
- The panic hook's trace (backlog 1728, 2026-12-08): Android SIGABRTs ended with Rust's "thread
  caused non-unwinding panic" and no line from Razdor's hook. The hook's first statement now calls
  `native::note_hook_entry` (a counter, and the first message in a static ASCII buffer of 200
  bytes), and every native report ends with `panic hook: entered N` and, when one was kept,
  `panic message: …`. `entered 0` on an abort means another hook ran. miniquad's own Android hook
  (logcat only) is off (`Platform::android_panic_hook = false`, `main::conf`).

## Part A2: the Windows report lines

A Windows exception report keeps the lines of Part A and adds, after `module base:`, up to four lines.
Each one is left out when it is not known, so an older report reads the same.

- `access: read`, `access: write` or `access: execute`: from the access violation's
  `ExceptionInformation[0]` (0, 1 or 8). Other exceptions have no such line.
- `instruction: 0x…`: the address of the faulting instruction (`ExceptionAddress`), labelled
  `razdor+0x…` when it is in Razdor's image, else `?+0x…` with its absolute address.
- `thread: arming` or `thread: other`: whether the faulting thread is the one that armed the handler
  (the game's main thread). A crash on another thread is often a worker's, not the main loop's.
- `memory: 512 of 8192 MB free, commit 300 of 9000 MB free, razdor 45 MB` (Windows only, from
  `GlobalMemoryStatusEx` and `K32GetProcessMemoryInfo`, read first in the handler): the PC's free and
  total physical memory (RAM), then the commit charge still free and the commit limit (RAM plus page
  file: the room before Windows refuses memory), then Razdor's private commit (its own share of it).
  The same line starts the log (`diag::summary`). A low commit figure with a small razdor figure means
  the PC was already full: the game was not the one using the memory. A large razdor figure with little
  free means the game was the one using it. The line is left out when the query fails.
- `frames:` as in Part A, then `stack scan:`: the return addresses found on the stack, for when the
  unwinder gives few frames. The scan reads the live stack from the faulting stack pointer up, within
  the committed, readable part of the stack and at most 64 KiB, and keeps the first 48 words that
  point into Razdor's code and follow a call instruction (`E8` call rel32, or `FF` with ModRM reg 2).
  Razdor's code range comes from the PE header of its image (`SizeOfCode` at `BaseOfCode`, the
  image's `SizeOfImage` for its end). The scan is a guess: a stale return address can match. The
  stack scan is made only for the complete report; the first, frameless write has no scan.

The line order is: `native crash`, `fault address`, `module base`, `access`, `instruction`,
`thread`, `memory`, `jobs`, `frames:`, `stack scan:`, `panic hook`.

## Part A3: the running jobs

`jobs: cloud, music` is written before `frames:` when a background job runs at the crash (see
`docs/flows/telemetry-and-cloud.md`, Jobs). The names come from the job counters in `src/jobs.rs`,
read with atomic loads only, so the handler stays async-signal-safe. The line is left out when no
job runs; the Unix report text does not change in that case.

A report with every field filled, 48 frames, 48 scan entries, the longest screen name and hook
message, and all jobs running is tested to fit the 8192-byte buffer (`a_worst_case_report_fits_the_buffer`).

## Part A4: the lifecycle line, the library labels and the three writes

`lifecycle:` is written after `jobs:` (the line is left out when no job runs) and before `frames:`,
only when there is an event to show. It lists the last events, newest first, up to 8:

```
lifecycle: frame end 3 ms, surface changed 120 ms, resume 5210 ms, pause 9800 ms
```

- The events are `pause`, `resume`, `surface created`, `surface changed` and `surface destroyed`.
  Android notes them through `MainActivity.razdorLifecycle` (`src/ui/android.rs`): `onPause` (first
  statement), `onResume`, and a `SurfaceHolder.Callback` registered in `onCreate` on every API level.
  Each is kept in a ring of 8 slots with its monotonic time (`note_lifecycle`).
- `frame end` is the end of the last frame the main loop finished (`note_frame`, before its wait for
  the next frame). It shows whether the loop was still running at the crash.
- Each age is measured from the moment the handler entered: `N ms` means N ms before the crash.
  `after` means the event's time is later than the handler's entry (a race with the crash: the
  event came in while the handler ran). A missing line means no event was kept (an old build, or
  no Android event yet). Ages are not wall-clock times; compare them with each other only.
- The Java side calls the native method through a helper that catches `UnsatisfiedLinkError`: a
  build without the export still runs, and the line is then missing.

Library labels: a frame outside Razdor's range prints `libX.so+0x<offset>` when the library-name
pass found the object that holds it (`dl_iterate_phdr`, Linux and Android), with the file name after
the last `/`, printable ASCII only and cut to 40 bytes. Otherwise it stays `?+0x<absolute address>`.
The offset is the address minus the object's load base (`dl_phdr_info.dlpi_addr`), so it matches the
symbol addresses of that library file (`llvm-addr2line` or `addr2line` with the kept symbols).

The report is written three times, in this order:

1. no frames, no library names, before anything enters the dynamic linker (a crash in the unwinder
   still leaves this report);
2. the frames, no library names (the unwinder has used the linker by now);
3. the frames with the library labels (the name pass ran; a fault in it leaves writes 1 and 2).

Each write replaces the pending file (`O_TRUNC`), so the file holds the last write that finished. The
third write is the complete report; a file with no library labels is the second, and one without
frames is the first. Reading the ages: each age is the time before the crash, so the smallest ages
are the latest events. A `frame end` age that is much larger than the `resume` age means the frame
loop had not finished a frame since the resume.

## Part A5: the log of the crashed run, and out-of-memory exits

- The log sent with a pending report is the crashed run's log, kept when the run starts, not the
  log of whichever run first loads the install. `telemetry::start` calls `crash::keep_log`, which
  writes the last 200 lines of `razdor.previous.log` to `crash-pending-<at>.log` (once per `at`;
  other kept logs are removed). `collect` sends that file's lines and falls back to
  `razdor.previous.log` when none was kept. A sent or refused report removes its kept log; an
  unanswered consent keeps both.
- On Windows, `start` calls `crash::note_memory_exit` first. Rust's abort there is `int 0x29` (fail
  fast), which calls no exception filter, so the in-process handler writes nothing. The log then
  ends with `memory allocation of N bytes failed`. When no pending report exists and the newest of
  the log's last 10 lines is that message (`crash::memory_exit`), a pending report is written with
  `at` = the log's modification time, screen `unknown` and the panic text `out of memory exit`
  followed by that line. The handler cannot do this itself: the fail fast ends the process inside the
  abort, before any filter or handler runs, so the next run can only find the line in the log.
- Test: `a_windows_memory_exit_writes_no_report` (Windows child, `handle_alloc_error` for 1 MiB).

## Part B: Android exit reasons

New `src/telemetry/android_exit.rs` (`#[cfg(target_os = "android")]`), called in
`telemetry::set_context` just before `crash::collect` (on the thread that already makes JNI calls,
through `src/jni.rs` and `attach_jni_env`). Android 11+ (API 30) only; older ones skip.

- `activity.getSystemService("activity")` → `ActivityManager.getHistoricalProcessExitReasons(null,
  0, 1)` → the newest `ApplicationExitInfo`: `getReason()`, `getTimestamp()`, `getDescription()`,
  `getImportance()`, `getPss()`, `getRss()`.
- Reported reasons: CRASH (4), CRASH_NATIVE (5), ANR (6), INITIALIZATION_FAILURE (7),
  EXCESSIVE_RESOURCE_USAGE (9), and LOW_MEMORY (3) only when the importance was foreground or
  visible (≤ 200). Others (the user closed it, the system killed it in the background) are not.
- Each exit is reported once: the newest timestamp seen is kept in the telemetry folder
  (`android-exit-seen`, a plain number); the first run after the update only records it.
- When a pending file exists already (a panic or Part A wrote one), the exit is only marked seen.
- The report is a pending file in the same format (`at` = timestamp / 1000, screen `unknown`), so
  `crash::collect` sends it right after.

## Part C: symbols

Release builds keep `.symtab` (the release profile has no `strip`), so function names resolve from
the shipped binary. `scripts/dist.sh`, `scripts/dist-android.sh` and `scripts/dist-macos.sh` copy each
built game binary (Linux `razdor`, `Razdor.exe`, the APK's `librazdor.so` per ABI, one thin `razdor`
per Mac architecture) to `$RAZDOR_SYMBOLS_DIR/<version>/<platform>/` when that variable is set, with
the commit id in a `COMMIT` file beside it (the folder is machine-local, never in git). The Android
build passes `--nostrip` in that case: cargo-quad-apk strips release `.so` files at link time
otherwise. `tools/crash/symbolize.py <binary> <report.txt>` turns each `razdor+0x…` into function and
line with `llvm-addr2line -f -C` (or `addr2line`), adding the PE ImageBase for `.exe` files, the
`__TEXT` address for Mach-O and the load base for ELF; see `tools/crash/README.md`.
