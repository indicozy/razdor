//! `razdor-verify`: replays battles with the engine on the install of each battle's game and prints
//! one JSON line per battle (`{"file": ..., "verdict": "ok" | "suspicious" | "unverified", "reason": ...}`).
//! A battle is the file `GET /v1/battles/{id}` returns (the metadata, then the record, framed). The
//! install of a game is `<installs>/<game>` (a game folder or a link to one, made by
//! `razdor-verify-installs`); the base game (`dt`) falls back to `RAZDOR_DT_DIR` (from `.env`). A game
//! with no install is `unverified`. Design: `docs/superpowers/specs/2026-11-22-analytics-design.md`.
//!
//! Usage: `razdor-verify [--installs DIR] <battle file>...`. Exit 0 with a line per file; exit 2 on a
//! bad command line.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Arc;

use razdor::dt::install::{load_dotenv, set_overlay, DtInstall, ENV_VAR};
use razdor::rules::content::Content;
use razdor::rules::recording::header::install_hash;
use razdor::telemetry::verify::{verify, Verdict};

/// One game's loaded install: its content and its hash (`install_hash`), or why it cannot be used.
type Loaded = Result<(Arc<Content>, u64), String>;

fn main() -> ExitCode {
    let mut installs: Option<PathBuf> = None;
    let mut files = Vec::new();
    let mut args = std::env::args_os().skip(1);
    while let Some(a) = args.next() {
        if a == "--installs" {
            let Some(dir) = args.next() else {
                eprintln!("--installs needs a folder");
                return ExitCode::from(2);
            };
            installs = Some(PathBuf::from(dir));
        } else {
            files.push(PathBuf::from(a));
        }
    }
    if files.is_empty() {
        eprintln!("usage: razdor-verify [--installs DIR] <battle file>...");
        return ExitCode::from(2);
    }
    load_dotenv();
    let base = std::env::var_os(ENV_VAR).map(PathBuf::from);
    let mut cache: HashMap<String, Loaded> = HashMap::new();
    for file in &files {
        let verdict = match std::fs::read(file) {
            Err(e) => Verdict::Suspicious(format!("cannot read the battle: {e}")),
            Ok(bytes) => match game_of(&bytes) {
                None => Verdict::Suspicious("not a battle, or its metadata names no game".into()),
                Some(game) => {
                    let loaded = cache.entry(game.clone()).or_insert_with(|| load(&game, installs.as_deref(), base.as_deref()));
                    match loaded {
                        Ok((content, hash)) => verify(&bytes, content.clone(), *hash),
                        Err(why) => Verdict::Unverified(why.clone()),
                    }
                }
            },
        };
        let mut line = verdict.to_json();
        line["file"] = serde_json::Value::String(file.display().to_string());
        println!("{line}");
    }
    ExitCode::SUCCESS
}

/// The battle's game id from its metadata; `None` when the file is not a battle (`verify` says why).
fn game_of(bytes: &[u8]) -> Option<String> {
    let (meta, _) = razdor_wire::frame::decode::<serde_json::Value>(bytes).ok()?;
    meta.get("game")?.as_str().map(str::to_string)
}

/// The install of `game`: `<installs>/<game>`, or the base install for `dt`.
fn load(game: &str, installs: Option<&Path>, base: Option<&Path>) -> Loaded {
    if game.is_empty() || game.contains(['/', '\\']) || game.contains("..") {
        return Err(format!("the game id {game:?} is not a folder name"));
    }
    let dir = match installs.map(|d| d.join(game)).filter(|d| d.is_dir()) {
        Some(d) => d,
        None if game == "dt" => base.ok_or(format!("{ENV_VAR} is not set: no install of the base game on the verifier"))?.to_path_buf(),
        None => return Err(format!("no install of the game {game} on the verifier")),
    };
    // A mod's merged folder on another file system than the base has no links to the base's files
    // (`hub::mods::prepare_mod`): its lookups fall back to the base, as in the game.
    if game != "dt" {
        if let Some(base) = base {
            set_overlay(&dir, base);
        }
    }
    let dt = DtInstall::load(&dir).map_err(|e| format!("the install of {game} does not load: {e:?}"))?;
    let hash = install_hash(&dir).map_err(|e| format!("the install of {game}: {e}"))?;
    Ok((Arc::new(Content::from_dt(&dt)), hash))
}
