//! `razdor-decisions`: analyses the player's hand decisions in battles (`telemetry::decisions`):
//! for each decision, the original AI's and «Максимум»'s choice in the same position, whether the
//! player's act agrees with each, and each position's rollout score. Prints one JSON row per
//! decision, battle after battle. A battle that cannot be analysed prints one
//! `{"battle": id, "error": reason}` row and the run goes on. Analysis only: nothing is changed.
//! The install is `RAZDOR_DT_DIR` (from `.env`).
//!
//! Usage: `razdor-decisions [--nodes N] <battle file>...` (N positions per decision, default 20000).
//! Each file is what `GET /v1/battles/{id}` returns (the metadata, then the record, framed).
//! Exit 0 when the run went through; exit 2 on a usage error or when the install cannot be loaded.

use std::process::ExitCode;
use std::sync::Arc;

use razdor::dt::install::{load_dotenv, DtInstall, ENV_VAR};
use razdor::rules::content::Content;
use razdor::telemetry::decisions::{budget, decisions};
use serde_json::json;

const DEFAULT_NODES: u64 = 20_000;

fn main() -> ExitCode {
    let mut args = std::env::args_os().skip(1).peekable();
    let mut nodes = DEFAULT_NODES;
    if args.peek().is_some_and(|a| a == "--nodes") {
        args.next();
        let Some(n) = args.next().and_then(|n| n.to_str().and_then(|n| n.parse::<u64>().ok())) else {
            eprintln!("usage: razdor-decisions [--nodes N] <battle file>...");
            return ExitCode::from(2);
        };
        nodes = n;
    }
    let files: Vec<_> = args.collect();
    if files.is_empty() {
        eprintln!("usage: razdor-decisions [--nodes N] <battle file>...");
        return ExitCode::from(2);
    }
    load_dotenv();
    let Some(dir) = std::env::var_os(ENV_VAR) else {
        eprintln!("{ENV_VAR} is not set: the analysis needs the install");
        return ExitCode::from(2);
    };
    let dt = match DtInstall::load(std::path::Path::new(&dir)) {
        Ok(dt) => dt,
        Err(e) => {
            eprintln!("cannot load the install: {e:?}");
            return ExitCode::from(2);
        }
    };
    let content = Arc::new(Content::from_dt(&dt));
    let budget = budget(nodes);
    for path in &files {
        let name = std::path::Path::new(path).file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
        let bytes = match std::fs::read(path) {
            Ok(b) => b,
            Err(e) => {
                println!("{}", json!({"battle": name, "error": format!("cannot read the battle: {e}")}));
                continue;
            }
        };
        match decisions(&bytes, content.clone(), budget) {
            Ok(rows) => {
                for row in rows {
                    println!("{row}");
                }
            }
            Err(reason) => println!("{}", json!({"battle": name, "error": reason})),
        }
    }
    ExitCode::SUCCESS
}
