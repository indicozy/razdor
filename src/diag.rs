//! Diagnostics: a log of every start, and a report when the game fails.
//!
//! [`init`] opens `razdor.log` in the data folder (`%APPDATA%\razdor` on Windows,
//! `~/.local/share/razdor` on Linux; the one before is kept as `razdor.previous.log`) and
//! writes what is needed to tell why a start failed: version, system, program and working
//! folders, the `RAZDOR_*` variables, then each step of the start ([`step`]). Started without
//! a terminal (a double click, or a Windows release build), everything the program and its
//! libraries print goes into the log too. A panic is written with its backtrace and, on
//! Windows, shown in a message box naming the log; so is a crash (an unhandled exception).
//!
//! `RAZDOR_LOG=<file>` puts the log elsewhere. `RAZDOR_CRASH_TEST=panic` or `=crash` fails on
//! purpose right after the start is logged, to see the report on a player's machine.

use crate::local;
use std::fs::File;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use web_time::Instant;

struct Log {
    file: Option<File>,
    /// Standard error is the log file itself: [`log`] writes only once.
    stderr_is_file: bool,
}

static LOG: Mutex<Log> = Mutex::new(Log { file: None, stderr_is_file: false });
static START: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
/// The log's path, found on first use ([`log_path`]).
static PATH: Mutex<Option<Option<PathBuf>>> = Mutex::new(None);

local! {
    /// Panics expected and caught by the caller ([`quiet`]): logged, never shown.
    static QUIET: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
    /// Panics the caller catches on purpose ([`catching`]): logged and reported, but they do not end the game.
    static CATCHING: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
}

/// Writes a line to the log (and to the terminal when there is one).
#[macro_export]
macro_rules! diag {
    ($($arg:tt)*) => { $crate::diag::log(&format!($($arg)*)) };
}

/// The log file: `RAZDOR_LOG`, else `razdor.log` in the platform's data folder.
pub fn log_path() -> Option<PathBuf> {
    let mut path = PATH.lock().unwrap_or_else(|e| e.into_inner());
    path.get_or_insert_with(|| {
        std::env::var_os("RAZDOR_LOG")
            .map(PathBuf::from)
            .or_else(|| crate::platform::app_dir().map(|d| d.join("razdor.log")))
    })
    .clone()
}

fn elapsed() -> f64 {
    START.get_or_init(Instant::now).elapsed().as_secs_f64()
}

/// The time since the process started (the log's clock): the performance reports' load times count from here.
pub fn since_start() -> std::time::Duration {
    START.get_or_init(Instant::now).elapsed()
}

/// Writes `msg` to the log, one line per line, with the time since the start.
pub fn log(msg: &str) {
    let t = elapsed();
    let mut text = String::new();
    for line in msg.lines() {
        text.push_str(&format!("[{t:8.3}] {line}\n"));
    }
    let mut log = LOG.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(f) = log.file.as_mut() {
        let _ = f.write_all(text.as_bytes());
        let _ = f.flush();
    }
    if !log.stderr_is_file {
        let _ = std::io::stderr().write_all(text.as_bytes());
    }
}

/// The debug mode the player turns on in Settings («Режим отладки», `ui::audio::Settings::debug_mode`),
/// set each frame by the app (`set_debug`). It can change at run time.
static DEBUG: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Sets the debug mode (see [`DEBUG`]); the app calls it each frame with the setting's value.
pub fn set_debug(on: bool) {
    DEBUG.store(on, std::sync::atomic::Ordering::Relaxed);
}

/// Whether the debug mode is on (the Settings' switch).
pub fn debug_mode() -> bool {
    DEBUG.load(std::sync::atomic::Ordering::Relaxed)
}

/// A run asked for profiling for itself (the performance test's `profile` line in its trigger file,
/// `ui::bench`): set for that run only, and cleared when it ends. Unlike the debug mode it shows no strip
/// and writes no setting; it turns profiling and the frame probe's debug-mode GPU samples on.
static FORCED_PROFILE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Tests that turn [`FORCED_PROFILE`] on and off hold this, so a parallel test cannot switch it off mid-way
/// (a release's macOS run failed on that race, 2026-11-15).
#[cfg(test)]
pub(crate) static PROFILE_TEST_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// Sets the run-scoped profiling switch (see [`FORCED_PROFILE`]).
pub fn set_forced_profile(on: bool) {
    FORCED_PROFILE.store(on, std::sync::atomic::Ordering::Relaxed);
}

/// The run-scoped profiling switch is on (see [`set_forced_profile`]).
pub fn forced_profile() -> bool {
    FORCED_PROFILE.load(std::sync::atomic::Ordering::Relaxed)
}

/// Profiling is on: the debug mode is on ([`set_debug`]), or a run asked for it ([`set_forced_profile`]),
/// or `RAZDOR_PROFILE` is set, or the app folder (`platform::app_dir`) has a `profile` file (how Android
/// turned it on before the setting existed, where env vars cannot be set: `<app folder>/profile`). Slow
/// frames and slow loads are logged, and the frame probe (`frame_probe`) summarises frames.
pub fn profiling() -> bool {
    static ENV: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    debug_mode()
        || forced_profile()
        || *ENV.get_or_init(|| {
            std::env::var_os("RAZDOR_PROFILE").is_some()
                || crate::platform::app_dir().is_some_and(|d| d.join("profile").is_file())
        })
}

/// A frame over this many ms is logged as slow (with [`profiling`]): `RAZDOR_PROFILE=<ms>`,
/// else the `profile` file's content (the same), else 100. Values under 2 mean just "on".
pub fn slow_frame_ms() -> u128 {
    static MS: std::sync::OnceLock<u128> = std::sync::OnceLock::new();
    *MS.get_or_init(|| {
        let env = std::env::var("RAZDOR_PROFILE").ok();
        let file = crate::platform::app_dir().and_then(|d| std::fs::read_to_string(d.join("profile")).ok());
        threshold_from(env.as_deref()).or_else(|| threshold_from(file.as_deref())).unwrap_or(100)
    })
}

/// A threshold in ms from a setting's text: an integer of 2 or more, else none.
fn threshold_from(s: Option<&str>) -> Option<u128> {
    s?.trim().parse::<u128>().ok().filter(|&ms| ms >= 2)
}

/// Runs `f`; with [`profiling`] on, logs `what` when it took over 2 ms.
pub fn timed<T>(what: impl FnOnce() -> String, f: impl FnOnce() -> T) -> T {
    if !profiling() {
        return f();
    }
    let started = Instant::now();
    let r = f();
    let ms = started.elapsed().as_secs_f64() * 1000.0;
    if ms > 2.0 {
        log(&format!("slow load: {} {ms:.1} ms", what()));
    }
    r
}

/// A step of the start or of the game: if the log ends here, this is where it stopped.
pub fn step(what: &str) {
    log(&format!("-- {what}"));
}

/// Runs `f`, whose panics the caller catches and handles: they are logged, not reported.
pub fn quiet<T>(f: impl FnOnce() -> T) -> T {
    QUIET.with(|q| q.set(q.get() + 1));
    let r = f();
    QUIET.with(|q| q.set(q.get() - 1));
    r
}

/// Decrements `CATCHING` on drop, so a panic through `catching` leaves the count right.
struct CatchingGuard;

impl Drop for CatchingGuard {
    fn drop(&mut self) {
        let _ = CATCHING.try_with(|c| c.set(c.get().saturating_sub(1)));
    }
}

/// Runs `f`, whose panics the caller catches on purpose (`catch_unwind`, backlog 1728). They are logged and
/// reported as any panic, but a game thread's panic does not end the process (see `catching_now`).
pub fn catching<T>(f: impl FnOnce() -> T) -> T {
    CATCHING.with(|c| c.set(c.get() + 1));
    let _guard = CatchingGuard;
    f()
}

/// Whether the calling thread is inside `catching`: its panic is one the caller handles, not a fatal one.
/// `try_with`: the hook can run in thread-local destructors, where `with` would panic again.
fn catching_now() -> bool {
    CATCHING.try_with(|c| c.get() > 0).unwrap_or(false)
}

/// Opens the log, redirects the output there when there is no terminal, installs the panic
/// and crash reports and writes the system summary. Call first, once.
pub fn init() {
    elapsed();
    PLAY_ON.store(true, std::sync::atomic::Ordering::Relaxed);
    let path = log_path();
    let file = path.as_ref().and_then(|p| {
        let _ = std::fs::rename(p, p.with_file_name("razdor.previous.log"));
        create_log_file(p).ok()
    });
    let stderr_is_file = file.as_ref().is_some_and(redirect_output);
    *LOG.lock().unwrap_or_else(|e| e.into_inner()) = Log { file, stderr_is_file };
    install_panic_hook();
    platform::install_crash_handler();
    summary(path.as_deref());
    match std::env::var("RAZDOR_CRASH_TEST").as_deref() {
        Ok("panic") => panic!("RAZDOR_CRASH_TEST=panic"),
        // SAFETY: not safe at all: a deliberate access violation, to test the crash report.
        Ok("crash") => unsafe { std::ptr::null_mut::<u8>().write_volatile(1) },
        _ => {}
    }
}

/// Opens the log when [`init`] could not (on Android the data folder may not exist yet: the
/// not-found screen's poll and the install's load call this): the file is made now, the output
/// goes there and the summary is written again, so the crashes of this run are logged. Does
/// nothing when the log is open.
pub fn reopen_log() {
    let Some(path) = log_path() else { return };
    {
        let mut log = LOG.lock().unwrap_or_else(|e| e.into_inner());
        if log.file.is_some() {
            return;
        }
        let Ok(file) = create_log_file(&path) else { return };
        log.stderr_is_file = redirect_output(&file);
        log.file = Some(file);
    }
    summary(Some(&path));
}

/// Creates (truncates) the log file, making its folder first when it is missing: on Android the
/// data folder is made only once the install is loaded, after [`init`] has run.
fn create_log_file(path: &Path) -> std::io::Result<File> {
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    File::create(path)
}

/// The author's credit, from Cargo.toml's `authors`. The start of the log prints it, so it
/// stays in every build of the program as one string (`strings Razdor.exe` finds it).
pub const CREDIT: &str = concat!("made by ", env!("CARGO_PKG_AUTHORS"));

fn summary(path: Option<&std::path::Path>) {
    let mut s = format!(
        "Razdor {} ({}), {}, {} {}",
        env!("CARGO_PKG_VERSION"),
        option_env!("RAZDOR_GIT").unwrap_or("unknown commit"),
        CREDIT,
        std::env::consts::OS,
        std::env::consts::ARCH
    );
    if let Some(v) = platform::os_version() {
        s.push_str(&format!(", {v}"));
    }
    if let Some(m) = crate::mem_probe::system_memory() {
        s.push_str(&format!(
            "\nmemory: {} of {} MB free, commit {} of {} MB free, razdor {} MB",
            m.phys_free_mb, m.phys_total_mb, m.commit_free_mb, m.commit_total_mb, m.process_mb
        ));
    }
    s.push_str(&format!("\nlog: {}", path.map_or("(none)".into(), |p| p.display().to_string())));
    s.push_str(&format!("\nprogram: {:?}", std::env::current_exe().ok()));
    s.push_str(&format!("\nworking folder: {:?}", std::env::current_dir().ok()));
    s.push_str(&format!("\narguments: {:?}", std::env::args().skip(1).collect::<Vec<_>>()));
    for (k, v) in std::env::vars_os() {
        if k.to_string_lossy().starts_with("RAZDOR_") {
            s.push_str(&format!("\n{}={:?}", k.to_string_lossy(), v));
        }
    }
    log(&s);
}

/// The game's thread (backlog 1728): on Android it is unnamed, so its panic is treated as the main thread's
/// (it ends the game). Set by `mark_game_thread` at the start of the game's main.
static GAME_THREAD: std::sync::OnceLock<std::thread::ThreadId> = std::sync::OnceLock::new();

/// Marks the calling thread as the game's thread (see `GAME_THREAD`). Called once, at the start of the game.
pub fn mark_game_thread() {
    let _ = GAME_THREAD.set(std::thread::current().id());
}

/// Whether the calling thread is the game's (`mark_game_thread`).
fn on_game_thread() -> bool {
    GAME_THREAD.get() == Some(&std::thread::current().id())
}

/// The most frames a panic's `frames:` block lists.
#[cfg(unix)]
const FRAMES_LISTED: usize = 64;

/// The `frames:` block of a panic (backlog 1728): each return address as `module+0xoffset`, the module being
/// the file name (no folder) of the object holding the address, the offset from its base. An address in no
/// object is `?+0xaddress`. The std backtrace shows `<unknown>` for every frame on Android, so this is the
/// readable one. Unix only.
#[cfg(unix)]
fn frames_text() -> String {
    let mut ips = Vec::with_capacity(FRAMES_LISTED);
    // SAFETY: the callback only collects the instruction pointers; the trace runs on the panicking thread.
    unsafe {
        backtrace::trace_unsynchronized(|frame| {
            ips.push(frame.ip() as usize);
            ips.len() < FRAMES_LISTED
        });
    }
    let mut out = String::from("\nframes:");
    for ip in ips {
        let mut info: libc::Dl_info = unsafe { std::mem::zeroed() };
        // SAFETY: `dladdr` fills the zeroed info for any address; the name is read only when it is set.
        let known = unsafe { libc::dladdr(ip as *const libc::c_void, &mut info) != 0 };
        if known && !info.dli_fname.is_null() && !info.dli_fbase.is_null() {
            // SAFETY: `dli_fname` is a NUL-terminated name owned by the loader while the object is loaded.
            let path = unsafe { std::ffi::CStr::from_ptr(info.dli_fname) }.to_string_lossy();
            let name = Path::new(&*path).file_name().map_or(String::new(), |n| n.to_string_lossy().into_owned());
            let offset = ip - info.dli_fbase as usize;
            out.push_str(&format!("\n  {name}+0x{offset:x}"));
        } else {
            out.push_str(&format!("\n  ?+0x{ip:x}"));
        }
    }
    out
}

fn install_panic_hook() {
    std::panic::set_hook(Box::new(|info| {
        // First thing: a native abort after this point (backlog 1728) shows that the hook ran, and
        // its message. Built from the payload and location only; no thread lookup yet.
        let first = info
            .payload()
            .downcast_ref::<&str>()
            .map(|s| s.to_string())
            .or_else(|| info.payload().downcast_ref::<String>().cloned())
            .unwrap_or_else(|| "(no message)".into());
        let first_place = info.location().map_or(String::new(), |l| format!(" at {}:{}", l.file(), l.line()));
        crate::telemetry::native::note_hook_entry(&format!("{first}{first_place}"));
        let thread = std::thread::current();
        let name = thread.name().unwrap_or("unnamed").to_string();
        let msg = info
            .payload()
            .downcast_ref::<&str>()
            .map(|s| s.to_string())
            .or_else(|| info.payload().downcast_ref::<String>().cloned())
            .unwrap_or_else(|| "(no message)".into());
        let place = info.location().map_or(String::new(), |l| format!(" at {}:{}", l.file(), l.line()));
        // Razdor's guard: the hook can run inside the thread-local destructors (the process
        // ending from inside a system DLL, backlog 1721), where `with` panics again and aborts
        // the log, so ask the flag with `try_with`.
        let quiet = QUIET.try_with(|q| q.get() > 0).unwrap_or(false);
        if quiet {
            log(&format!("caught panic in thread '{name}'{place}: {msg}"));
            return;
        }
        // Razdor's guard: macroquad's own audio context (made at start; Razdor does not use it
        // on Windows, `ui::audio::output`) panics this way in its audio thread when the machine
        // has no sound device (backlog 1722). The game runs on without sound: one line, no
        // backtrace, no crash report.
        if audio_thread_panic(&name, info.location().map_or("", |l| l.file())) {
            log(&format!("audio: the sound thread stopped (no output device?){place}: {msg}"));
            return;
        }
        let bt = std::backtrace::Backtrace::force_capture();
        #[cfg(unix)]
        let frames = frames_text();
        #[cfg(not(unix))]
        let frames = String::new();
        log(&format!("PANIC in thread '{name}'{place}: {msg}\nbacktrace:\n{bt}{frames}"));
        // The crash report of the next start (`telemetry::crash`): a plain file write, nothing else.
        crate::telemetry::crash::note_panic(&format!("{msg}{place}\n{bt}{frames}"));
        // Only the main thread's (and the game's) panic ends the game (the audio thread's does not), and
        // not one the caller catches on purpose (`catching`, backlog 1728).
        if (name == "main" || on_game_thread()) && !catching_now() {
            log("exit: the main thread panicked, the process ends after this report");
            match known_cause(&msg) {
                Some(help) => {
                    log(help);
                    fatal(&format!("{help}\n\n({msg})"));
                }
                None => fatal(&format!("{msg}{place}")),
            }
            // Razdor's guard, 1728: on Android the game's unnamed thread ends the process here, after the
            // report. `_exit` skips the atexit teardown and a second native report.
            #[cfg(target_os = "android")]
            // SAFETY: `_exit` only ends the process; nothing after it runs.
            unsafe {
                libc::_exit(1)
            };
        }
    }));
}

/// Whether this is macroquad's own audio thread giving up on the sound device: macroquad makes
/// its audio context at start and, on Windows, panics in it ("GetDefaultAudioEndPoint failed")
/// when the machine has no output device (backlog 1722). Razdor does not use that context on
/// Windows (`ui::audio::output`), so it is not Razdor's failure: the game runs on without sound.
fn audio_thread_panic(thread: &str, file: &str) -> bool {
    thread != "main" && file.contains("quad-snd")
}

/// What a player can do about a failure that has a known cause outside the game, in Russian
/// and English (it can come before the interface language is known).
fn known_cause(msg: &str) -> Option<&'static str> {
    // miniquad needs WGL_ARB_pixel_format (and a real OpenGL 2 context) from the Windows
    // driver. Windows' own fallback, OpenGL 1.1 "GDI Generic", has neither: no graphics
    // driver, or a Remote Desktop session, which hides the GPU from OpenGL programs.
    (msg.contains("WGL_ARB_pixel_format") || msg.starts_with("WGL:")).then_some(
        "Не найден драйвер OpenGL. Так бывает в сеансе удалённого рабочего стола (RDP) или без драйвера видеокарты.\n\
         Что сделать: положите opengl32.dll из Mesa (github.com/pal1000/mesa-dist-win, папка x64) рядом с Razdor.exe; \
         или подключитесь не через RDP (Parsec, VNC, консоль ВМ); или установите драйвер видеокарты.\n\n\
         No OpenGL driver was found. This happens in a Remote Desktop (RDP) session or without a graphics driver.\n\
         What to do: put Mesa's opengl32.dll (github.com/pal1000/mesa-dist-win, x64 folder) next to Razdor.exe; \
         or connect another way than RDP (Parsec, VNC, the VM's console); or install the graphics driver.",
    )
}

/// The play log, `razdor-play.log` next to [`log_path`] (the one before kept as
/// `razdor-play.previous.log`): what the player did and what the game did, with the in-game
/// time, for reading back when something played wrong. Opened on the first line.
static PLAY: Mutex<Option<File>> = Mutex::new(None);
/// The play log runs only in the game ([`init`]); tests and tools write none.
static PLAY_ON: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Where the play log is written.
pub fn play_log_path() -> Option<PathBuf> {
    log_path().map(|p| p.with_file_name("razdor-play.log"))
}

/// Writes `msg` (one or more lines) to the play log, each line after `when` (the in-game date
/// and time, or a label such as "menu").
pub fn play(when: &str, msg: &str) {
    if !PLAY_ON.load(std::sync::atomic::Ordering::Relaxed) {
        return;
    }
    let mut f = PLAY.lock().unwrap_or_else(|e| e.into_inner());
    if f.is_none() {
        let Some(path) = play_log_path() else { return };
        let _ = path.parent().map(std::fs::create_dir_all);
        let _ = std::fs::rename(&path, path.with_file_name("razdor-play.previous.log"));
        *f = File::create(&path).ok();
    }
    if let Some(file) = f.as_mut() {
        let t = elapsed();
        let mut text = String::new();
        for line in msg.lines() {
            text.push_str(&format!("[{t:8.1}] {when} | {line}\n"));
        }
        let _ = file.write_all(text.as_bytes());
        let _ = file.flush();
    }
}

/// Tells the player the game has failed and where the log is.
pub fn fatal(what: &str) {
    let log = log_path().map_or(String::new(), |p| format!("\n\nDetails: {}", p.display()));
    platform::message_box("Razdor has failed", &format!("Razdor has failed to run:\n\n{what}{log}"));
}

/// Without a terminal, standard output and error go into the log file. True when they do.
fn redirect_output(file: &File) -> bool {
    platform::redirect_output(file)
}

#[cfg(test)]
mod tests {
    use super::{audio_thread_panic, create_log_file, catching, catching_now, known_cause, threshold_from};

    #[test]
    fn a_panic_caught_inside_catching_is_handled_and_the_count_returns_to_zero() {
        assert!(!catching_now());
        let caught = catching(|| {
            assert!(catching_now(), "inside catching the panic is the caller's");
            std::panic::catch_unwind(|| panic!("handled on purpose"))
        });
        assert!(caught.is_err(), "the panic is caught");
        assert!(!catching_now(), "the count is back to zero after catching");
        let through = std::panic::catch_unwind(|| catching::<()>(|| panic!("escapes")));
        assert!(through.is_err());
        assert!(!catching_now(), "a panic through catching still leaves the count at zero");
    }

    #[test]
    fn the_debug_mode_turns_the_profiling_on_and_off_at_run_time() {
        super::set_debug(true);
        assert!(super::debug_mode() && super::profiling(), "the setting turns profiling on at once");
        super::set_debug(false);
        assert!(!super::debug_mode(), "and off again, without a restart");
    }

    #[test]
    fn a_run_profiles_itself_without_the_debug_mode() {
        let _lock = super::PROFILE_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        super::set_forced_profile(true);
        assert!(super::forced_profile() && super::profiling(), "a run's switch turns profiling on");
        super::set_forced_profile(false);
        assert!(!super::forced_profile(), "the run's switch ends with the run");
    }

    #[test]
    fn the_slow_frame_threshold_is_read_from_a_number_of_ms_of_two_or_more() {
        assert_eq!(threshold_from(None), None);
        assert_eq!(threshold_from(Some("1")), None, "1 only means on");
        assert_eq!(threshold_from(Some("0")), None);
        assert_eq!(threshold_from(Some("")), None);
        assert_eq!(threshold_from(Some("slow")), None);
        assert_eq!(threshold_from(Some(" 250\n")), Some(250));
        assert_eq!(threshold_from(Some("8")), Some(8));
    }

    #[test]
    fn the_log_is_made_in_a_folder_that_does_not_exist_yet() {
        let root = std::env::temp_dir().join(format!("razdor-log-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let path = root.join("a").join("b").join("razdor.log");
        let file = create_log_file(&path);
        let made = file.is_ok() && path.is_file();
        drop(file);
        let _ = std::fs::remove_dir_all(&root);
        assert!(made, "the log file and its folders should be created");
    }

    #[test]
    fn a_missing_opengl_driver_is_explained() {
        assert!(known_cause("WGL_ARB_pixel_format is required").is_some_and(|h| h.contains("opengl32.dll")));
        assert!(known_cause("WGL: Failed to create dummy context").is_some());
        assert!(known_cause("index out of bounds: the len is 3 but the index is 7").is_none());
    }

    #[cfg(unix)]
    #[test]
    fn the_panic_frames_name_a_module_and_an_offset_for_each_frame() {
        let text = super::frames_text();
        assert!(text.starts_with("\nframes:"), "{text}");
        let frames: Vec<&str> = text.lines().skip(2).collect();
        assert!(!frames.is_empty(), "the test's own frames are listed");
        for f in &frames {
            let f = f.trim();
            assert!(f.contains("+0x"), "{f}: a module name then the offset");
            assert!(!f.contains('/'), "{f}: the file name only, no folder");
        }
    }

    #[test]
    fn the_game_thread_is_the_one_marked() {
        assert!(!super::on_game_thread(), "nothing is marked before mark_game_thread");
        super::mark_game_thread();
        assert!(super::on_game_thread());
        assert!(!std::thread::spawn(super::on_game_thread).join().unwrap(), "another thread is not the game's");
    }

    #[test]
    fn the_audio_thread_panic_of_a_missing_sound_device_is_recognised() {
        // macroquad's quad-snd panics here with no output device (backlog 1722).
        let quad_snd = "C:\\cargo\\registry\\src\\quad-snd-0.2.8\\src\\wasapi_snd.rs";
        assert!(audio_thread_panic("unnamed", quad_snd));
        assert!(!audio_thread_panic("main", quad_snd), "the main thread is not the audio thread");
        assert!(!audio_thread_panic("unnamed", "src/ui/map.rs"), "only quad-snd's own files");
    }
}

#[cfg(windows)]
mod platform {
    use std::ffi::c_void;
    use std::fs::File;
    use std::os::windows::io::AsRawHandle;

    type Handle = *mut c_void;
    const ATTACH_PARENT_PROCESS: u32 = u32::MAX;
    const STD_OUTPUT_HANDLE: u32 = -11i32 as u32;
    const STD_ERROR_HANDLE: u32 = -12i32 as u32;
    const MB_ICONERROR: u32 = 0x10;
    const EXCEPTION_CONTINUE_SEARCH: i32 = 0;

    #[repr(C)]
    struct ExceptionRecord {
        code: u32,
        flags: u32,
        record: *mut ExceptionRecord,
        address: *mut c_void,
        parameters: u32,
        information: [usize; 15],
    }

    #[repr(C)]
    struct ExceptionPointers {
        record: *mut ExceptionRecord,
        context: *mut c_void,
    }

    #[repr(C)]
    struct OsVersionInfo {
        size: u32,
        major: u32,
        minor: u32,
        build: u32,
        platform: u32,
        service_pack: [u16; 128],
    }

    type Filter = unsafe extern "system" fn(*mut ExceptionPointers) -> i32;

    #[link(name = "kernel32")]
    extern "system" {
        fn AttachConsole(pid: u32) -> i32;
        fn GetConsoleWindow() -> Handle;
        fn SetStdHandle(which: u32, handle: Handle) -> i32;
        fn SetUnhandledExceptionFilter(filter: Option<Filter>) -> Option<Filter>;
    }

    #[link(name = "user32")]
    extern "system" {
        fn MessageBoxW(wnd: Handle, text: *const u16, caption: *const u16, kind: u32) -> i32;
    }

    #[link(name = "ntdll")]
    extern "system" {
        fn RtlGetVersion(info: *mut OsVersionInfo) -> i32;
    }

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    pub fn message_box(caption: &str, text: &str) {
        let (caption, text) = (wide(caption), wide(text));
        // SAFETY: both strings are NUL-terminated UTF-16 that outlive the call.
        unsafe { MessageBoxW(std::ptr::null_mut(), text.as_ptr(), caption.as_ptr(), MB_ICONERROR) };
    }

    /// Started from a console (`cmd`, PowerShell), the output goes there; otherwise into the
    /// log file.
    pub fn redirect_output(file: &File) -> bool {
        // SAFETY: plain Win32 calls; the handle is the log file's, kept open for the whole run
        // by the log.
        unsafe {
            if !GetConsoleWindow().is_null() || AttachConsole(ATTACH_PARENT_PROCESS) != 0 {
                return false;
            }
            let h = file.as_raw_handle() as Handle;
            SetStdHandle(STD_OUTPUT_HANDLE, h) != 0 && SetStdHandle(STD_ERROR_HANDLE, h) != 0
        }
    }

    unsafe extern "system" fn on_crash(info: *mut ExceptionPointers) -> i32 {
        // SAFETY: Windows passes valid exception pointers to the filter.
        let (code, address) = unsafe {
            let r = &*(*info).record;
            (r.code, r.address)
        };
        let what = format!("crash: exception 0x{code:08X} at {address:?}{}", name_of(code));
        super::log(&format!("{what}\nbacktrace:\n{}", std::backtrace::Backtrace::force_capture()));
        super::fatal(&what);
        EXCEPTION_CONTINUE_SEARCH
    }

    fn name_of(code: u32) -> &'static str {
        match code {
            0xC000_0005 => " (access violation)",
            0xC000_001D => " (illegal instruction: the processor lacks an instruction)",
            0xC000_00FD => " (stack overflow)",
            0xC000_0135 => " (a DLL was not found)",
            0xC000_0139 => " (an entry point was not found in a DLL)",
            0xC000_0409 => " (stack buffer overrun / fast fail)",
            _ => "",
        }
    }

    pub fn install_crash_handler() {
        // SAFETY: installs a process-wide filter; `on_crash` has the required signature.
        unsafe { SetUnhandledExceptionFilter(Some(on_crash)) };
    }

    pub fn os_version() -> Option<String> {
        let mut v = OsVersionInfo { size: 0, major: 0, minor: 0, build: 0, platform: 0, service_pack: [0; 128] };
        v.size = std::mem::size_of::<OsVersionInfo>() as u32;
        // SAFETY: `v` is a properly sized OSVERSIONINFOW.
        (unsafe { RtlGetVersion(&mut v) } == 0).then(|| format!("Windows {}.{} build {}", v.major, v.minor, v.build))
    }
}

#[cfg(unix)]
mod platform {
    use std::fs::File;
    use std::os::unix::io::AsRawFd;

    pub fn message_box(_caption: &str, _text: &str) {}

    /// Without a terminal on standard error (a double click in a file manager), the output
    /// goes into the log file.
    pub fn redirect_output(file: &File) -> bool {
        // SAFETY: isatty and dup2 on descriptors we own; the log file stays open.
        unsafe {
            if libc::isatty(2) == 1 {
                return false;
            }
            libc::dup2(file.as_raw_fd(), 1) >= 0 && libc::dup2(file.as_raw_fd(), 2) >= 0
        }
    }

    pub fn install_crash_handler() {}

    pub fn os_version() -> Option<String> {
        let text = std::fs::read_to_string("/etc/os-release").ok()?;
        let name = text.lines().find_map(|l| l.strip_prefix("PRETTY_NAME="))?;
        Some(name.trim_matches('"').to_string())
    }
}

#[cfg(not(any(windows, unix)))]
mod platform {
    pub fn message_box(_caption: &str, _text: &str) {}
    pub fn redirect_output(_file: &std::fs::File) -> bool {
        false
    }
    pub fn install_crash_handler() {}
    pub fn os_version() -> Option<String> {
        None
    }
}
