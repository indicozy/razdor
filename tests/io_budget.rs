//! The io budget: a scene does not touch a disk file more than once a second. The game runs off-screen
//! (a private Xvfb) under `tools/io-budget/shim.c`, an LD_PRELOAD logger of file calls; the calls on
//! each path in the window 10-25 s after the first logged call are counted. A per-frame file check
//! (the bench trigger, the cloud key) shows as hundreds of calls on one path.
//!
//! Needs Linux, `RAZDOR_DT_DIR` (the game's install), `Xvfb` and `cc` on PATH; otherwise it skips.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// The map is one of the install's maps (`Maps_Rus`).
/// The map the world map and battle scenes open (a file name in the install's `Maps_Rus`, without `.DTm`).
const MAP: &str = "РК1-Начало пути";
/// The run lasts until the shim's log covers this much time after its first call.
const RUN: Duration = Duration::from_secs(25);
/// Calls are counted from this many seconds after the first logged call, up to `RUN`.
const WINDOW_START: Duration = Duration::from_secs(10);
/// More calls than this on one path in the window fail the test (more than one a second).
const MAX_CALLS: usize = 15;
/// A run that has not covered `RUN` in its log by then is stopped (its window may be short).
const RUN_LIMIT: Duration = Duration::from_secs(90);

/// Kills the processes and removes the temp dirs when the test ends, also when it fails.
#[derive(Default)]
struct Guard {
    procs: Vec<Child>,
    dirs: Vec<PathBuf>,
}

impl Drop for Guard {
    fn drop(&mut self) {
        for child in &mut self.procs {
            let _ = child.kill();
            let _ = child.wait();
        }
        for dir in &self.dirs {
            let _ = fs::remove_dir_all(dir);
        }
    }
}

fn on_path(tool: &str) -> bool {
    std::env::var_os("PATH").is_some_and(|paths| std::env::split_paths(&paths).any(|dir| dir.join(tool).is_file()))
}

/// A directory the test owns (private to the user where the platform allows it).
fn private_dir(path: &Path) {
    fs::create_dir_all(path).expect("create a test directory");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(0o700)).expect("restrict a test directory");
    }
}

/// A free display number other than 0 (no socket or lock file for it yet).
fn free_display() -> u32 {
    (90..100)
        .find(|n| !Path::new(&format!("/tmp/.X{n}-lock")).exists() && !Path::new(&format!("/tmp/.X11-unix/X{n}")).exists())
        .expect("a free display number between 90 and 99")
}

/// One logged call: the time in nanoseconds since the shim's clock started, the path and the pid of the
/// process that made it.
struct Call {
    at_ns: u128,
    path: String,
    pid: u32,
}

fn parse_log(text: &str) -> Vec<Call> {
    text.lines()
        .filter_map(|line| {
            let mut f = line.split('\t');
            let (ts, _func, path, _ret, pid) = (f.next()?, f.next()?, f.next()?, f.next()?, f.next()?);
            let (secs, nanos) = ts.split_once('.')?;
            let at_ns = secs.parse::<u128>().ok()? * 1_000_000_000 + nanos.parse::<u128>().ok()?;
            Some(Call { at_ns, path: path.to_string(), pid: pid.parse().ok()? })
        })
        .collect()
}

/// The calls made by the process `pid`. The shim also logs the children razdor starts (curl for the
/// startup downloads), since they inherit LD_PRELOAD and SHIM_LOG; those are not razdor's own reads,
/// so they are not counted.
fn calls_of(calls: Vec<Call>, pid: u32) -> Vec<Call> {
    calls.into_iter().filter(|c| c.pid == pid).collect()
}

/// True for the calls that are not disk files: other fds, `/proc/`, `/sys/`, `/dev/`, no path.
fn is_disk_file(path: &str) -> bool {
    let is_fd = path.strip_prefix("fd").is_some_and(|rest| rest.starts_with(|c: char| c.is_ascii_digit()));
    !(path == "-" || path == "?" || is_fd || ["/proc/", "/sys/", "/dev/"].iter().any(|p| path.starts_with(p)))
}

/// Starts razdor on `scene`, with its logs, saves and stdout in `dir` and its XDG folders under `xdg`.
/// Returns the index of the child in `guard.procs`.
fn spawn_razdor(guard: &mut Guard, dir: &Path, xdg: &Path, dt: &std::ffi::OsStr, display: u32, shim: &Path, scene: &str) -> usize {
    private_dir(dir);
    for sub in ["data", "config", "cache", "runtime"] {
        private_dir(&xdg.join(sub));
    }
    let saves = dir.join("saves");
    private_dir(&saves);
    let stdout = fs::File::create(dir.join("stdout.txt")).expect("create stdout file");
    let stderr = stdout.try_clone().expect("clone stdout file");
    let child = Command::new(env!("CARGO_BIN_EXE_razdor"))
        .env("XDG_DATA_HOME", xdg.join("data"))
        .env("XDG_CONFIG_HOME", xdg.join("config"))
        .env("XDG_CACHE_HOME", xdg.join("cache"))
        .env("XDG_RUNTIME_DIR", xdg.join("runtime"))
        .env("RAZDOR_LOG", dir.join("razdor.log"))
        .env("RAZDOR_SAVE_DIR", &saves)
        .env("RAZDOR_DT_DIR", dt)
        .env("RAZDOR_SIZE", "1280x800")
        .env("RAZDOR_SCENE", scene)
        .env("DISPLAY", format!(":{display}"))
        .env("LD_PRELOAD", shim)
        .env("SHIM_LOG", dir.join("shim.log"))
        .stdin(Stdio::null())
        .stdout(stdout)
        .stderr(stderr)
        .spawn()
        .unwrap_or_else(|e| panic!("start razdor for scene {scene}: {e}"));
    guard.procs.push(child);
    guard.procs.len() - 1
}

/// True when a file under `dir` (at any depth) has a name ending in `suffix`.
fn has_file_ending(dir: &Path, suffix: &str) -> bool {
    let Ok(entries) = fs::read_dir(dir) else { return false };
    entries.flatten().any(|e| {
        let path = e.path();
        if path.is_dir() {
            has_file_ending(&path, suffix)
        } else {
            path.to_string_lossy().ends_with(suffix)
        }
    })
}

/// Runs the main menu once on the shared XDG folder, not counted, until its one-time work is done.
///
/// A fresh data folder does one-time work at the main menu, not per-frame work, so the scenes below share
/// this folder and are measured only after it is done:
/// - the holiday mod is built once (a copy of the base into `game.tmp`, then a rename to `game`);
/// - the English maps are installed once (the log's `english maps:` line reaches its outcome, and the
///   temporary `*.razdor-tmp` files under `hub/` are gone).
///
/// Then the menu runs 5 more quiet seconds, and the warm-up ends.
fn warm_up(guard: &mut Guard, root: &Path, xdg: &Path, dt: &std::ffi::OsStr, display: u32, shim: &Path) {
    const WARM_UP_LIMIT: Duration = Duration::from_secs(180);
    const QUIET: Duration = Duration::from_secs(5);
    let dir = root.join("warm-up");
    let idx = spawn_razdor(guard, &dir, xdg, dt, display, shim, "title");
    let mods = xdg.join("data/razdor/hub/mods");
    let hub = xdg.join("data/razdor/hub");
    let log = dir.join("razdor.log");
    let mod_dirs = || -> Vec<PathBuf> { fs::read_dir(&mods).map(|rd| rd.flatten().map(|e| e.path()).collect()).unwrap_or_default() };
    let ready = || {
        let dirs = mod_dirs();
        let built = dirs.iter().any(|m| m.join("game").is_dir());
        let building = dirs.iter().any(|m| m.join("game.tmp").exists());
        let english_done = fs::read_to_string(&log).unwrap_or_default().lines().any(|l| {
            l.contains("english maps:") && (l.contains("installed") || l.contains("no catalog") || l.contains("without a result"))
        });
        built && !building && english_done && !has_file_ending(&hub, ".razdor-tmp")
    };
    let started = Instant::now();
    let mut quiet_since: Option<Instant> = None;
    loop {
        std::thread::sleep(Duration::from_millis(500));
        if ready() {
            let since = *quiet_since.get_or_insert_with(Instant::now);
            if since.elapsed() >= QUIET {
                break;
            }
        } else {
            quiet_since = None;
        }
        let exited = guard.procs[idx].try_wait().ok().flatten().is_some();
        assert!(
            !exited,
            "warm-up: razdor exited before its one-time work was done (see {})",
            dir.join("stdout.txt").display()
        );
        assert!(
            started.elapsed() < WARM_UP_LIMIT,
            "warm-up: the one-time work (holiday mod, English maps) was not done within {WARM_UP_LIMIT:?} (see {})",
            log.display()
        );
    }
    let child = &mut guard.procs[idx];
    let _ = child.kill();
    let _ = child.wait();
}

/// Starts razdor for one scene and returns the calls it logged (the window is counted by the caller).
fn run_scene(guard: &mut Guard, root: &Path, xdg: &Path, dt: &std::ffi::OsStr, display: u32, shim: &Path, scene: &str) -> (String, Vec<Call>) {
    let dir = root.join(scene.replace(':', "_"));
    let log = dir.join("shim.log");
    let idx = spawn_razdor(guard, &dir, xdg, dt, display, shim, scene);
    let child = &mut guard.procs[idx];
    let pid = child.id();

    // Run until the log covers RUN after its first call (or the child exits, or RUN_LIMIT passes).
    let started = Instant::now();
    loop {
        std::thread::sleep(Duration::from_millis(250));
        let calls = calls_of(parse_log(&fs::read_to_string(&log).unwrap_or_default()), pid);
        if let (Some(first), Some(last)) = (calls.first(), calls.last()) {
            if last.at_ns - first.at_ns >= RUN.as_nanos() {
                break;
            }
        }
        if started.elapsed() > RUN_LIMIT || child.try_wait().ok().flatten().is_some() {
            break;
        }
    }
    let _ = child.kill();
    let _ = child.wait();
    let calls = calls_of(parse_log(&fs::read_to_string(&log).unwrap_or_default()), pid);
    let stdout_text = fs::read_to_string(dir.join("stdout.txt")).unwrap_or_default();
    let tail: Vec<&str> = stdout_text.lines().rev().take(3).collect();
    (format!("exit/stdout tail: {tail:?}"), calls)
}

#[test]
fn no_disk_file_is_touched_every_frame() {
    if !cfg!(target_os = "linux") {
        eprintln!("io budget: skipped (Linux only)");
        return;
    }
    let Some(dt) = std::env::var_os("RAZDOR_DT_DIR").filter(|v| !v.is_empty()) else {
        eprintln!("io budget: skipped (RAZDOR_DT_DIR is not set: no game install)");
        return;
    };
    for tool in ["Xvfb", "cc"] {
        if !on_path(tool) {
            eprintln!("io budget: skipped ({tool} is not on PATH)");
            return;
        }
    }

    let nanos = SystemTime::now().duration_since(UNIX_EPOCH).expect("clock after 1970").as_nanos();
    let root = std::env::temp_dir().join(format!("razdor-io-budget-{}-{nanos}", std::process::id()));
    let mut guard = Guard::default();
    guard.dirs.push(root.clone());
    private_dir(&root);

    // The shim, built from the repository's source.
    let shim = root.join("shim.so");
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("tools/io-budget/shim.c");
    let cc = Command::new("cc")
        .args(["-shared", "-fPIC", "-O2", "-o"])
        .arg(&shim)
        .arg(&src)
        .args(["-ldl", "-lpthread"])
        .output()
        .expect("run cc");
    assert!(cc.status.success(), "cc failed on the shim:\n{}", String::from_utf8_lossy(&cc.stderr));

    // A private X server, no TCP listener.
    let display = free_display();
    let xvfb = Command::new("Xvfb")
        .arg(format!(":{display}"))
        .args(["-nolisten", "tcp", "-screen", "0", "1280x800x24"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("start Xvfb");
    guard.procs.push(xvfb);
    let socket = PathBuf::from(format!("/tmp/.X11-unix/X{display}"));
    let ready = Instant::now();
    while !socket.exists() {
        assert!(ready.elapsed() < Duration::from_secs(15), "Xvfb :{display} did not start");
        std::thread::sleep(Duration::from_millis(100));
    }

    let scenes = [
        ("main menu", "title".to_string()),
        ("world map", format!("map:{MAP}")),
        ("battle", format!("battle:{MAP}:1")),
    ];
    // One XDG folder for all scenes, built once by the warm-up.
    let xdg = root.join("xdg");
    warm_up(&mut guard, &root, &xdg, &dt, display, &shim);

    let mut failures = Vec::new();
    for (label, scene) in &scenes {
        let (note, calls) = run_scene(&mut guard, &root, &xdg, &dt, display, &shim, scene);
        let Some(first) = calls.first().map(|c| c.at_ns) else {
            failures.push(format!("scene {label} ({scene}): the shim logged no call ({note})"));
            continue;
        };
        let lo = first + WINDOW_START.as_nanos();
        let hi = first + RUN.as_nanos();
        let mut per_path: BTreeMap<&str, usize> = BTreeMap::new();
        for call in calls.iter().filter(|c| c.at_ns >= lo && c.at_ns <= hi && is_disk_file(&c.path)) {
            *per_path.entry(call.path.as_str()).or_default() += 1;
        }
        let mut top: Vec<(&str, usize)> = per_path.iter().map(|(p, n)| (*p, *n)).collect();
        top.sort_by(|a, b| b.1.cmp(&a.1));
        eprintln!("io budget: {label} ({scene}), calls in the window: {} paths", top.len());
        for (path, n) in top.iter().take(3) {
            eprintln!("io budget:   {n:>6} calls  {path}");
        }
        if per_path.is_empty() {
            failures.push(format!("scene {label} ({scene}): the window 10-25 s has no disk call ({note})"));
        }
        for (path, n) in &top {
            if *n > MAX_CALLS {
                failures.push(format!("scene {label} ({scene}): {n} calls on {path} in 10-25 s (more than {MAX_CALLS})"));
            }
        }
    }
    assert!(failures.is_empty(), "io budget exceeded:\n{}", failures.join("\n"));
}
