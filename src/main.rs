// Release builds for Windows open no console window next to the game's.
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod ui;

use std::sync::Arc;

use macroquad::prelude::*;
use razdor::rules::content::Content;

use ui::assets::Assets;
use ui::App;

/// Only one Razdor at a time: an exclusive lock on `razdor.lock` in the runtime folder, held
/// until the process ends (the OS drops it on exit or crash). A second copy says so and quits
/// before opening a window. `conf` runs before the window exists, so the check lives there.
///
/// Not on Android (backlog 1732): miniquad runs `main` again in the SAME process when the activity
/// is re-created, the second `flock` fails, and `process::exit` aborts on a destroyed mutex. Android
/// runs one process per app, so there the lock is not taken at all.
#[cfg(all(unix, not(target_os = "android")))]
static LOCK: std::sync::OnceLock<std::fs::File> = std::sync::OnceLock::new();

#[cfg(all(unix, not(target_os = "android")))]
fn single_instance() {
    use std::os::unix::io::AsRawFd;
    let dir = std::env::var_os("XDG_RUNTIME_DIR").map(std::path::PathBuf::from).unwrap_or_else(std::env::temp_dir);
    let path = dir.join("razdor.lock");
    let Ok(file) = std::fs::OpenOptions::new().create(true).truncate(false).write(true).open(&path) else {
        return; // No lock file possible: do not stand in the way.
    };
    // SAFETY: flock on a descriptor we own; it only takes an advisory lock.
    if unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0 {
        razdor::diag!("Razdor is already running ({}).", path.display());
        std::process::exit(0);
    }
    let _ = LOCK.set(file);
}

#[cfg(not(all(unix, not(target_os = "android"))))]
fn single_instance() {}

/// Lets the next Razdor take the lock (the updated program started again as this one ends).
fn release_instance() {
    #[cfg(all(unix, not(target_os = "android")))]
    if let Some(file) = LOCK.get() {
        use std::os::unix::io::AsRawFd;
        // SAFETY: flock on a descriptor we own; it only drops the advisory lock.
        unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_UN) };
    }
}

fn conf() -> Conf {
    // `--replay <actions.jsonl>`: the diff test's script mode, played without a window
    // (`razdor::difftest`). `conf` runs before the window opens, so it ends here.
    let args: Vec<String> = std::env::args().skip(1).collect();
    if let Some(code) = razdor::difftest::cli(&args) {
        std::process::exit(code);
    }
    // `--map-picture <map.DTm> <out.png>`: the catalog pack's export of a map's own picture, no window
    // (`razdor::hub::export_cli`).
    if let Some(code) = razdor::hub::export_cli(&args) {
        std::process::exit(code);
    }
    // `--trailer <shot> [--plan | --preview] [--out <mp4>] [--frames <dir>] [--hashes <file>]`: the
    // trailer's shot, rendered frame-exact (dev-only, `ui::trailer`; `docs/trailer-shots.md`).
    if let Some(code) = ui::trailer::configure(&args) {
        std::process::exit(code);
    }
    // Android: the app's own folder, and whether the data has moved to it. Before the log opens: the
    // log's folder is fixed at its first use (`diag::log_path`), and the folders come from this.
    #[cfg(target_os = "android")]
    razdor::platform::set_android_files_dir(ui::android::files_dir());
    // The log of this start (`razdor.log`, see `razdor::diag`), before anything can fail.
    razdor::diag::init();
    // The performance lab's switches from the environment (`razdor::lab`); a bench run's trigger file sets its own.
    razdor::lab::set(razdor::lab::Flags::from_env());
    // `RAZDOR_DT_DIR` and the other settings may come from a `.env` file.
    razdor::dt::install::load_dotenv();
    single_instance();
    // Updates: the program's file, and what an update left behind.
    razdor::update::init();
    let (window_width, window_height) = ui::trailer::window_size().map(|(w, h)| (w as i32, h as i32)).or_else(ui::snapshot::size).unwrap_or((1280, 800));
    razdor::diag::step(&format!("opening the window ({window_width}x{window_height}, OpenGL)"));
    // On Linux the WM_CLASS is how `ui::display` finds the game's own X11 window. On Android
    // miniquad's own panic hook (logcat only) is off: it would replace Razdor's hook (`diag`), which
    // logs and writes the crash report, so a Rust panic left no `PANIC` line and no report (1728).
    let platform = macroquad::miniquad::conf::Platform {
        #[cfg(target_os = "linux")]
        linux_wm_class: ui::display::WM_CLASS,
        android_panic_hook: false,
        ..Default::default()
    };
    Conf {
        window_title: "Razdor".to_owned(),
        window_width,
        window_height,
        high_dpi: true,
        platform,
        icon: Some(window_icon()),
        ..Default::default()
    }
}

/// The window's and the taskbar's icon: `data/icon/window-*.rgba`, made by `scripts/icon.py`.
fn window_icon() -> macroquad::miniquad::conf::Icon {
    macroquad::miniquad::conf::Icon {
        small: *include_bytes!("../data/icon/window-16.rgba"),
        medium: *include_bytes!("../data/icon/window-32.rgba"),
        big: *include_bytes!("../data/icon/window-64.rgba"),
    }
}

/// Debug: `RAZDOR_QUIT_AFTER=<frames>` asks to quit after that many frames, to test the exit
/// path without a window manager.
fn quit_after() -> Option<u64> {
    std::env::var("RAZDOR_QUIT_AFTER").ok()?.trim().parse().ok()
}

/// Makes every pixel of an RGBA buffer opaque. The window shows the frame without its alpha
/// channel; a PNG keeps it, and viewers then blend the transparent pixels with their
/// background, so the snapshot looks washed out.
fn opaque_rgba(rgba: &mut [u8]) {
    for px in rgba.chunks_exact_mut(4) {
        px[3] = 255;
    }
}

/// Writes an exit picture (`export_png`) and syncs it to disk, with `exit:` lines before and after: the
/// picture's size on disk, and whether the file was synced. The kernel keeps a written file when the process
/// dies later, so a crash after this still leaves the picture; the lines say whether it was written.
fn export_exit_png(shot: &Image, path: &str, what: &str) {
    razdor::diag::log(&format!("exit: writing the {what} to {path} ({} bytes of RGBA)", shot.bytes.len()));
    shot.export_png(path);
    let synced = std::fs::File::open(path).and_then(|f| f.sync_all()).is_ok();
    let size = std::fs::metadata(path).map(|m| m.len()).ok();
    razdor::diag::log(&format!("exit: {what} written: {size:?} bytes on disk, synced: {synced}"));
}

/// Ends the process without running the C `atexit` handlers.
///
/// A normal return from `main` crashed with SIGSEGV every time: `exit` runs the exit handlers
/// of the native libraries (GL / X11 / ALSA under miniquad), and one of them calls into code
/// that is no longer mapped. Everything Razdor writes (saves, `audio.json`) is written and
/// closed synchronously before this, so skipping the handlers loses nothing.
fn exit_now(app: &mut App, how: &str) -> ! {
    ui::analytics::session_end();
    ui::cloud_store::finish_on_exit();
    razdor::diag::step("quitting");
    razdor::diag::log(&format!("exit: path: {how}"));
    // Android: the app leaves the screen first, so the slow writes below happen off the screen
    // (on a phone the window would stay frozen on it until the process is gone). The activity's
    // onPause then flushes the session slot on its UI thread (`ui::android`, `razdorOnPause`),
    // which is harmless: `session::flush_now` writes nothing that is already written.
    #[cfg(target_os = "android")]
    {
        razdor::diag::log("exit: hiding the app (Android, before the saves)");
        ui::display::hide_for_exit();
    }
    let timed = razdor::diag::profiling();
    let t0 = web_time::Instant::now();
    razdor::diag::log("exit: frame probe summary");
    razdor::frame_probe::flush();
    razdor::diag::log("exit: frame probe done, waiting for the autosave writer");
    let t1 = web_time::Instant::now();
    // The noon autosave still being written on its thread is finished first (the file is whole).
    razdor::rules::save::finish_pending_writes();
    razdor::diag::log("exit: autosave writer done, app shutdown (replay, session slot, music, settings)");
    let t2 = web_time::Instant::now();
    app.shutdown();
    razdor::diag::log("exit: app shutdown done");
    let t3 = web_time::Instant::now();
    // The saves are written: the window goes now, so the memory the process frees below is
    // freed off the screen (the kernel frees it before the X connection closes, and the window
    // would stay up meanwhile). Android hid the app before the saves (above).
    #[cfg(not(target_os = "android"))]
    {
        razdor::diag::log("exit: hiding the window");
        ui::display::hide_for_exit();
        razdor::diag::log("exit: window hidden");
    }
    let t4 = web_time::Instant::now();
    // "Restart now" after an update: the new program, once the lock is free.
    razdor::diag::log("exit: releasing razdor.lock");
    release_instance();
    razdor::diag::log("exit: razdor.lock released, update restart check");
    razdor::update::restart();
    razdor::diag::log("exit: flushing the standard output and error");
    use std::io::Write;
    let _ = std::io::stdout().flush();
    let _ = std::io::stderr().flush();
    if timed {
        let ms = |a: web_time::Instant, b: web_time::Instant| (b - a).as_secs_f64() * 1000.0;
        razdor::diag!(
            "exit timing: frame probe {:.1} ms, autosave join {:.1} ms, app shutdown {:.1} ms, hide {:.1} ms, restart {:.1} ms",
            ms(t0, t1),
            ms(t1, t2),
            ms(t2, t3),
            ms(t3, t4),
            ms(t4, web_time::Instant::now())
        );
    }
    razdor::diag::log("exit: ending the process now (the last line of a clean exit)");
    // SAFETY: `_exit` only ends the process; no Rust state is used after it.
    #[cfg(unix)]
    unsafe {
        libc::_exit(0)
    }
    // Windows: `TerminateProcess` on this process, as the unix `_exit` above (not `ExitProcess`: it still calls the
    // exe's TLS callbacks with DLL_PROCESS_DETACH, where std runs the thread-local destructors). `std::process::exit` runs this thread's thread-local
    // destructors, and a `local!` value whose drop reads another `local!` panics there ("cannot access a thread
    // local during or after destruction"); the panic hook then panics again and the process aborts at quit (the
    // player's report 1660, Windows 10, 1.5.2). Everything is written before this point (the log's last line too).
    #[cfg(windows)]
    unsafe {
        TerminateProcess(GetCurrentProcess(), 0);
        std::process::abort()
    }
    #[cfg(not(any(unix, windows)))]
    std::process::exit(0)
}

#[cfg(windows)]
extern "system" {
    /// Kernel32's `TerminateProcess`: ends the process at once, with no DLL detach, TLS callbacks or C runtime exit.
    fn TerminateProcess(process: *mut std::ffi::c_void, exit_code: u32) -> i32;
    /// Kernel32's `GetCurrentProcess`: the pseudo handle of this process.
    fn GetCurrentProcess() -> *mut std::ffi::c_void;
}

/// Android: dropped only when miniquad's loop ended because the activity finished (BACK, or the system
/// closing it). `exit_now` never returns, so it does not pass here. Then the process is ended here:
/// reopening the app would run `main` a second time in the same process (macroquad's `CONTEXT` would
/// drop the old context and free its pipeline twice).
#[cfg(target_os = "android")]
struct ActivityGone;

#[cfg(target_os = "android")]
impl Drop for ActivityGone {
    fn drop(&mut self) {
        // A panic is already being reported (the panic hook logs it); the process ends as it did before.
        if std::thread::panicking() {
            return;
        }
        razdor::diag::log("activity gone: the game's loop ended, saving and ending the process");
        ui::analytics::session_end();
        razdor::rules::save::finish_pending_writes();
        razdor::diag::log("activity gone: process ended");
        // SAFETY: `_exit` only ends the process; no Rust state is used after it, and the writes above are done.
        unsafe { libc::_exit(0) }
    }
}

#[macroquad::main(conf)]
async fn main() {
    // The `local!` reads of this thread skip the table from now on (see `local::mark_main_thread`).
    razdor::local::mark_main_thread();
    // Razdor's guard, 1728: the game's thread is marked, so its panic ends the game like the main thread's
    // (on Android the game's thread is unnamed).
    razdor::diag::mark_game_thread();
    // Dropped at the end of `main` when the activity finished (see `ActivityGone`).
    #[cfg(target_os = "android")]
    let _activity_gone_first = ActivityGone;
    // Closing the window sets a flag instead of leaving the loop, so the exit goes through
    // `exit_now`.
    prevent_quit();
    // An import («Обновить игру из архива…») interrupted while it swapped the game's folders puts the
    // old game back, before the install is looked for (`dt::game_import::recover`).
    if let Some(dir) = razdor::platform::unpack_dir() {
        razdor::dt::game_import::recover(&dir);
    }
    // The picture cache's folder on Android (the app's private cache, not the shared storage).
    #[cfg(target_os = "android")]
    razdor::platform::set_private_cache_dir(ui::android::private_cache_dir());
    // The phones' folders are tidied off the main thread (the old picture cache goes, `.nomedia`).
    razdor::remote_config::start();
    // The analytics (`telemetry`) open here; the day's ping and the last run's crash report are queued
    // once the install is loaded (`telemetry::install_loaded`, below), when the game id is known.
    razdor::telemetry::start(std::env::var_os("RAZDOR_DT_DIR").map(std::path::PathBuf::from).as_deref());
    std::thread::spawn(razdor::platform::tidy_app_dir);
    // The picture cache's folders of other releases, its old flat files and stale temporary files
    // go too (off the main thread; the current folder's entries are never touched).
    std::thread::spawn(razdor::dt::picture_cache::prune);
    {
        let gl = unsafe { get_internal_gl() };
        let info = gl.quad_context.info();
        razdor::diag::step(&format!("window open: {:?}, {}", info.backend, info.gl_version_string));
        // The device, the GL driver and the display, for a player's report (`ui::perf_log`).
        ui::perf_log::startup();
    }
    // One black frame before the loading: the loading below runs inside a single frame and
    // handles none of the system's messages, so without it the window just shown would wait
    // seconds for its first messages and its first picture (on Windows it may be taken as not
    // responding meanwhile; players' reports of a black window at start).
    clear_background(BLACK);
    next_frame().await;
    razdor::diag::step("first black frame shown");
    ui::widgets::load_font().await;
    razdor::diag::step("fonts loaded");
    ui::language::init();
    let content = Arc::new(Content::builtin());
    razdor::diag::step("loading the art and sounds");
    // The install is read here, unless a mod's build waits for the first start's picture conversion: then the
    // install is read on a thread while the menu (drawn from the title art) and the line wait (`ui::prep_line`).
    let (install, waiting) = ui::prep_line::start();
    let assets = Assets::load_with(content.clone(), install).await;
    // With no install, the first screen's art is Razdor's own copy (`ui::menu_art`); an install
    // replaces it when it is loaded (`ui::assets::announce_install`).
    if assets.dt.is_none() {
        if let Some(dir) = ui::menu_art::root_or_extract().await {
            razdor::diag!("menu art: {}", dir.display());
            ui::chrome::set_install(dir);
        }
    }
    // The analytics' game id (the active mod, or «dt») and language (the chosen one, else the system's),
    // now that the install and the language are set.
    razdor::telemetry::install_loaded(assets.dt.is_some());
    ui::cloud_store::start_if_on();
    // The server's status mark's one probe, if nothing has been answered yet (`server_status`).
    razdor::server_status::start_probe(ui::cloud_store::has_account());
    let mut app = App::new(assets, content);
    // Declared after `app`, so it drops before it: the same exit, once the app exists (see `ActivityGone`).
    #[cfg(target_os = "android")]
    let _activity_gone = ActivityGone;
    // The play events' session (a no-op without the analytics): the window's size and the settings.
    ui::analytics::session_start(&app);
    // The hub's catalog, read once for the launch (the promo ad and the game check; `ui::launch`).
    ui::launch::start();
    if let Some(job) = waiting {
        ui::prep_line::wait(&mut app, job).await;
    }
    razdor::diag::step("started");
    // The session slot is written when the game is ended by a signal (the desktop) or when the
    // app goes to the background (iOS; Android's pause is a JNI call, `ui::android`).
    #[cfg(all(unix, not(any(target_os = "android", target_os = "ios"))))]
    ui::session::install_exit_hooks();
    #[cfg(target_os = "ios")]
    ui::ios::observe_app_state();
    // `--editor`: start in the map editor.
    if std::env::args().skip(1).any(|a| a == "--editor") {
        app.open_editor();
    }
    // `--studio [<folder>]`: start in Razdor Studio, on the given package folder
    // (the last-used default when none is named).
    #[cfg(feature = "studio")]
    if let Some(result) = ui::studio::requested() {
        match result {
            Ok(folder) => {
                if let Err(e) = app.open_studio(&folder) {
                    eprintln!("--studio: {e}");
                    std::process::exit(2);
                }
            }
            Err(e) => {
                eprintln!("{e}");
                std::process::exit(2);
            }
        }
    }
    // `--pack <folder> [--map <id>] [--hero <class>]`: the package opened straight into the game
    // (Razdor's package feature; no studio, so no return to it).
    if let Some(result) = ui::pack_requested() {
        match result {
            Ok(req) => {
                if let Err(e) = app.start_package(&req.folder, req.map.as_deref(), req.hero, "", razdor::rules::content::ExperimentalRules::default()) {
                    eprintln!("--pack: {e}");
                    std::process::exit(2);
                }
            }
            Err(e) => {
                eprintln!("{e}");
                std::process::exit(2);
            }
        }
    }
    ui::snapshot::stage(&mut app);
    let snapshot = ui::snapshot::target();
    // An off-screen scene run (`RAZDOR_SCENE`): its frames keep the cap (`frame_cap::background_cap`).
    let scene_run = std::env::var_os("RAZDOR_SCENE").is_some();
    let quiet = ui::snapshot::quiet();
    let quit_after = quit_after();
    let mut frames = 0u64;
    // The frame rate cap (`ui::frame_cap`): the frames start a period apart. Snapshots and the trailer never sleep.
    let mut pacer = ui::frame_cap::Pacer::default();
    // Profiling (`diag::profiling`): frames over `diag::slow_frame_ms` (100 ms by default) are
    // logged with their screen, and the frame probe takes every frame.
    // Read each frame (not once here): the debug mode's switch (Settings) turns it on and off at run time.
    // With RAZDOR_PROFILE, the frames after a window opens are logged whatever they take.
    let mut opened = 0u32;
    loop {
        // The window's size and DPI for this frame, read once here (`ui::frame_state`).
        ui::frame_state::refresh();
        ui::crt::begin_frame();
        let started = web_time::Instant::now();
        let before = app.screen_name();
        if ui::snapshot::open_later(&mut app, frames) {
            opened = 6;
        }
        ui::snapshot::preset_later(&mut app, frames);
        // The text-size and touch probes list the texts and the touch targets of this frame
        // (`RAZDOR_TEXT_PROBE`, `RAZDOR_TOUCH_PROBE`, off otherwise).
        ui::text_probe::begin_frame();
        ui::touch_probe::begin_frame();
        // A trailer run sets its camera and timed actions for this frame (`ui::trailer`).
        ui::trailer::before_frame(&mut app);
        app.frame();
        // The performance log: a game's world map opening and a settings window closing (against the screen the
        // frame began on), and the debug mode's thermal line every 60 s (`ui::perf_log`).
        ui::perf_log::after_frame(&app, before);
        ui::perf_log::tick();
        // The FPS counter, the keyboard strip and the pointer stay where the screen is.
        ui::pan::end_frame();
        app.draw_fps();
        ui::snapshot::draw_overlay();
        // On mobile, the text being typed, over the frame (the keyboard covers its field).
        ui::widgets::draw_keyboard_strip();
        // The debug mode's strip over every screen (Settings → «Прочее»); it takes no input.
        ui::debug_banner::draw();
        // The original draws its pointer last, over everything (0x474a81).
        // A trailer run has no pointer in its pictures.
        if !ui::trailer::active() {
            ui::cursor::draw();
        }
        // The CRT effect's pass: the frame in the stand-in goes to the screen (before the captures below read it).
        ui::crt::end_frame();
        // A performance test's mid-run picture (`RAZDOR_BENCH_MID=<png>`, `RAZDOR_BENCH_MID_CELL=<n>`): one frame of
        // the cell being measured, then the run goes on.
        if ui::bench::take_mid_shot() {
            if let Ok(path) = std::env::var("RAZDOR_BENCH_MID") {
                let mut shot = get_screen_data();
                opaque_rgba(&mut shot.bytes);
                shot.export_png(&path);
            }
        }
        // A performance test's end picture (`RAZDOR_BENCH_END=<png>`, a lab's or a test's run): the results are drawn, then the process ends.
        if ui::bench::take_end_shot() {
            if let Ok(path) = std::env::var("RAZDOR_BENCH_END") {
                let mut shot = get_screen_data();
                opaque_rgba(&mut shot.bytes);
                export_exit_png(&shot, &path, "performance test end picture");
            }
            exit_now(&mut app, "performance test: end picture (RAZDOR_BENCH_END)");
        }
        // The frame is drawn: a trailer run records it, and ends when its last frame is written.
        if ui::trailer::after_frame(&mut app) {
            exit_now(&mut app, "trailer: last frame written");
        }
        if quiet {
            app.dialogs.clear();
            // `RAZDOR_SCENE_QUIET`: the map's opening windows are not shown. Each frame one that is open closes as
            // its OK closes it (`event_window_closed`), so a window that opens a frame late does not stay.
            if let Some(game) = app.game.as_mut() {
                if game.event_window().is_some() {
                    let _ = game.event_window_closed();
                    game.drain_events();
                }
            }
        }
        let work = started.elapsed();
        frames += 1;
        // The snapshot clock moves one frame on (live runs: no-op).
        ui::clock::tick();
        // The real frame counter (live too) for the terrain's variant cache.
        ui::clock::bump_draw_frame();
        if let Some((path, n)) = &snapshot {
            // `RAZDOR_SNAPSHOT_SERIES=<count>:<every>`: a picture every `every` frames from `n` (numbered), and the
            // run ends with the last of them. Without it, the one picture at `n`, as before.
            let series = ui::snapshot::series();
            let at = frames.saturating_sub(*n);
            let save = match series {
                None => frames >= *n,
                Some((_, every)) => frames >= *n && at % every == 0,
            };
            let last = match series {
                None => *n,
                Some((count, every)) => *n + (count - 1) * every,
            };
            if save {
                ui::text_probe::write();
                ui::touch_probe::write();
                let mut shot = get_screen_data();
                opaque_rgba(&mut shot.bytes);
                match series {
                    None => export_exit_png(&shot, path, "snapshot"),
                    // Only the series' last picture is logged: one line per picture would flood the log.
                    Some(_) if frames < last => shot.export_png(&ui::snapshot::series_path(path, at)),
                    Some(_) => export_exit_png(&shot, &ui::snapshot::series_path(path, at), "snapshot"),
                }
            }
            if frames >= last {
                exit_now(&mut app, "snapshot taken (RAZDOR_SNAPSHOT), the run ends");
            }
        }
        if is_quit_requested() || app.quit || quit_after.is_some_and(|n| frames >= n) {
            let how = if is_quit_requested() {
                "window closed or quit requested"
            } else if app.quit {
                "quit from a menu or the game"
            } else {
                "RAZDOR_QUIT_AFTER frames reached"
            };
            exit_now(&mut app, how);
        }
        ui::widgets::sync_keyboard();
        // The map frame's last GPU wait (profiling, Android): the frame's draws, cursor included.
        ui::gpu_probe::gpu_wait_ui();
        // The lab's GPU finish and swap interval (off by default; see `razdor::lab`).
        ui::gpu_probe::finish_before_swap();
        if let Some(interval) = razdor::lab::take_swap() {
            macroquad::miniquad::window::set_swap_interval(interval);
        }
        // The performance reports' frame time: the work and the drawing, without the wait for the next frame (`ui::perf_analytics`).
        ui::perf_analytics::frame(&app, started.elapsed());
        // The frame's end for the crash report's ages (`telemetry::native::note_frame`, Android).
        #[cfg(target_os = "android")]
        razdor::telemetry::native::note_frame();
        next_frame().await;
        // Razdor's own: an unfocused or minimised window draws at most `IDLE_FPS` a second (`frame_cap::background_cap`).
        // The frames that measure or show the game (a snapshot, an off-screen scene, a running performance test, the trailer) keep their cap.
        let exempt = snapshot.is_some() || scene_run || ui::bench::running() || ui::trailer::active();
        let cap = ui::frame_cap::background_cap(ui::frame_cap::current(), ui::cursor::has_focus(), exempt);
        pacer.pace(cap, snapshot.is_none() && !ui::trailer::active());
        // The performance test's frame: its work and its whole time (`ui::bench`, a no-op when no test runs).
        ui::bench::sample(&mut app, work, started.elapsed());
        if frames == 1 {
            razdor::diag::step("first frame shown");
        }
        // The screen a crash report names, every frame (cheap: the store is skipped when the name is the same).
        razdor::telemetry::crash::set_screen(app.screen_name());
        if razdor::diag::profiling() {
            // The whole frame: the game's work, then drawing and the GPU (textures and font
            // atlases go up there), vsync included (~16 ms). Over the threshold is a hitch.
            let total = started.elapsed();
            ui::gpu_probe::take_submit(razdor::frame_probe::Stage::Submit);
            // The run's frame cap and swap interval, once (`profile:`).
            ui::perf_log::profile_once();
            // The screen the frame drew (after its input): the other screens' lines are per screen.
            razdor::frame_probe::set_screen(app.screen_name());
            razdor::frame_probe::end_frame(work, total);
            if total.as_millis() > razdor::diag::slow_frame_ms() || opened > 0 {
                opened = opened.saturating_sub(1);
                let (w, r) = (work.as_secs_f32() * 1000.0, (total - work).as_secs_f32() * 1000.0);
                // A menu-like screen's frame names its stages over 1 ms (empty for the map and battle kinds).
                let stages = razdor::frame_probe::last_frame_stages();
                let stages = if stages.is_empty() { String::new() } else { format!(" | stages: {stages}") };
                razdor::diag!("slow frame: {:.0} ms = work {w:.0} + render {r:.0} ({before} -> {}){stages}", w + r, app.screen_name());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::opaque_rgba;

    #[test]
    fn opaque_rgba_sets_every_alpha_and_keeps_rgb() {
        let mut px = vec![1, 2, 3, 0, 4, 5, 6, 128, 7, 8, 9, 255];
        opaque_rgba(&mut px);
        assert_eq!(px, vec![1, 2, 3, 255, 4, 5, 6, 255, 7, 8, 9, 255]);
    }
}
