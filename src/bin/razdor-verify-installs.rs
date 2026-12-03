//! `razdor-verify-installs`: installs every Hub mod into a hub folder of its own, builds each mod's
//! merged game folder over the base install, and links one game folder per id in an installs folder
//! (`<installs>/<id>`, and `<installs>/dt` for the base). The battle verifier (`razdor-verify`) reads
//! these folders; the owner's game folder is never touched.
//!
//! Usage: `razdor-verify-installs --hub DIR --installs DIR [--only id,id]`. The base install is
//! `RAZDOR_DT_DIR` (from `.env`). One line per mod: `<id>: ok <version>` or `<id>: failed <reason>`.
//! Exit 0 when all of them are ok, 1 when one failed, 2 on bad usage or a base install that does not load.

use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use razdor::dt::install::{load_dotenv, DtInstall, ENV_VAR};
use razdor::hub::{self, Catalog, Hub, Kind, Source};
use razdor::i18n::Lang;

const USAGE: &str = "usage: razdor-verify-installs --hub DIR --installs DIR [--only id,id]";

struct Args {
    hub: PathBuf,
    installs: PathBuf,
    only: Option<Vec<String>>,
}

fn parse(mut it: impl Iterator<Item = String>) -> Result<Args, String> {
    let (mut hub, mut installs, mut only) = (None, None, None);
    while let Some(arg) = it.next() {
        let mut value = || it.next().ok_or_else(|| format!("{arg} needs a value"));
        match arg.as_str() {
            "--hub" => hub = Some(PathBuf::from(value()?)),
            "--installs" => installs = Some(PathBuf::from(value()?)),
            "--only" => {
                let ids = value()?.split(',').map(str::trim).filter(|s| !s.is_empty()).map(String::from).collect();
                only = Some(ids);
            }
            other => return Err(format!("unknown argument: {other}")),
        }
    }
    Ok(Args {
        hub: hub.ok_or("--hub DIR is required")?,
        installs: installs.ok_or("--installs DIR is required")?,
        only,
    })
}

/// Points `<installs>/<name>` at `target`. A stale symlink is replaced; a real folder (or file) is
/// refused and left alone.
pub fn link_game(installs: &Path, name: &str, target: &Path) -> Result<(), String> {
    let link = installs.join(name);
    match std::fs::symlink_metadata(&link) {
        Ok(m) if m.file_type().is_symlink() => {
            std::fs::remove_file(&link).map_err(|e| format!("{}: {e}", link.display()))?;
        }
        Ok(_) => return Err(format!("{} is not a symlink: not replaced", link.display())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(format!("{}: {e}", link.display())),
    }
    make_link(target, &link).map_err(|e| format!("{}: {e}", link.display()))
}

#[cfg(unix)]
fn make_link(target: &Path, link: &Path) -> std::io::Result<()> {
    std::os::unix::fs::symlink(target, link)
}

#[cfg(windows)]
fn make_link(target: &Path, link: &Path) -> std::io::Result<()> {
    std::os::windows::fs::symlink_dir(target, link)
}

#[cfg(not(any(unix, windows)))]
fn make_link(_target: &Path, _link: &Path) -> std::io::Result<()> {
    Err(std::io::Error::new(std::io::ErrorKind::Unsupported, "no symlinks on this platform"))
}

/// Installs the mod when it is missing or stale (another version, or other files), builds its merged
/// game folder over the base and links it. Returns the version.
fn verify_mod(hub: &Hub, catalog: &Catalog, base: &Path, installs: &Path, id: &str) -> Result<String, String> {
    let entry = catalog.entry(id).ok_or("not in the catalog")?;
    let installed = hub.installed();
    let stale = match installed.entries.get(id) {
        None => true,
        Some(record) => record.version != entry.version || hub::update_available(&hub.local, catalog, &installed, id, "ru"),
    };
    if stale {
        hub.install(catalog, id, Lang::Ru)?;
    }
    let game = hub::prepare_mod(&hub.local, base, id)?;
    link_game(installs, id, &game)?;
    Ok(entry.version.clone())
}

fn panic_text(p: &(dyn std::any::Any + Send)) -> String {
    p.downcast_ref::<&str>()
        .map(|s| s.to_string())
        .or_else(|| p.downcast_ref::<String>().cloned())
        .unwrap_or_else(|| "panic".to_string())
}

fn main() -> ExitCode {
    let args = match parse(std::env::args().skip(1)) {
        Ok(a) => a,
        Err(e) => {
            eprintln!("{e}\n{USAGE}");
            return ExitCode::from(2);
        }
    };
    load_dotenv();
    let Some(dir) = std::env::var_os(ENV_VAR) else {
        eprintln!("{ENV_VAR} is not set: the base install is needed");
        return ExitCode::from(2);
    };
    let base = PathBuf::from(dir);
    if let Err(e) = DtInstall::load(&base) {
        eprintln!("cannot load the base install {}: {e:?}", base.display());
        return ExitCode::from(2);
    }
    if let Err(e) = std::fs::create_dir_all(&args.installs) {
        eprintln!("cannot create {}: {e}", args.installs.display());
        return ExitCode::from(2);
    }
    let hub = Hub { source: Source::from_env(), local: args.hub.clone() };
    let catalog = match hub.fetch_catalog() {
        Ok(c) => c,
        Err(e) => {
            eprintln!("the hub catalog: {e}");
            return ExitCode::from(1);
        }
    };

    let mut failed = 0usize;
    match link_game(&args.installs, "dt", &base) {
        Ok(()) => println!("dt: ok"),
        Err(e) => {
            println!("dt: failed {e}");
            failed += 1;
        }
    }
    for entry in catalog.entries.iter().filter(|e| e.kind == Kind::Mod) {
        if args.only.as_ref().is_some_and(|only| !only.contains(&entry.id)) {
            continue;
        }
        let id = entry.id.as_str();
        let result = catch_unwind(AssertUnwindSafe(|| verify_mod(&hub, &catalog, &base, &args.installs, id)));
        match result {
            Ok(Ok(version)) => println!("{id}: ok {version}"),
            Ok(Err(why)) => {
                println!("{id}: failed {why}");
                failed += 1;
            }
            Err(p) => {
                println!("{id}: failed panic: {}", panic_text(&*p));
                failed += 1;
            }
        }
    }
    if failed > 0 {
        ExitCode::from(1)
    } else {
        ExitCode::SUCCESS
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(tag: &str) -> PathBuf {
        let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
        let dir = std::env::temp_dir().join(format!("razdor-verify-installs-{tag}-{}-{nanos}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[cfg(unix)]
    #[test]
    fn link_game_replaces_a_stale_link_and_keeps_a_real_folder() {
        let root = temp("link");
        let installs = root.join("installs");
        std::fs::create_dir_all(&installs).unwrap();
        let (one, two) = (root.join("one"), root.join("two"));
        std::fs::create_dir_all(&one).unwrap();
        std::fs::create_dir_all(&two).unwrap();

        link_game(&installs, "m", &one).unwrap();
        assert_eq!(std::fs::read_link(installs.join("m")).unwrap(), one);
        link_game(&installs, "m", &two).unwrap();
        assert_eq!(std::fs::read_link(installs.join("m")).unwrap(), two);

        std::fs::create_dir_all(installs.join("real")).unwrap();
        assert!(link_game(&installs, "real", &one).is_err());
        assert!(installs.join("real").is_dir());
        assert!(!std::fs::symlink_metadata(installs.join("real")).unwrap().file_type().is_symlink());

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn parse_reads_the_flags_and_refuses_missing_ones() {
        let args = |v: &[&str]| parse(v.iter().map(|s| s.to_string()));
        let ok = args(&["--hub", "h", "--installs", "i", "--only", "a, b,"]).unwrap();
        assert_eq!(ok.hub, PathBuf::from("h"));
        assert_eq!(ok.only, Some(vec!["a".to_string(), "b".to_string()]));
        assert!(args(&["--hub", "h"]).is_err());
        assert!(args(&["--hub", "h", "--installs", "i", "--bogus"]).is_err());
    }
}
