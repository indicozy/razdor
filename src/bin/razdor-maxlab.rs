//! `razdor-maxlab`: the «Максимум» lab (`rules::battle::lab`, `docs/flows/battle-ai.md` §8). Analysis
//! only. Prints one JSON row per line on stdout; a battle that cannot be analysed prints one
//! `{"battle": id, "error": reason}` row and the run goes on. The install is `RAZDOR_DT_DIR` (from
//! `.env`).
//!
//! Usage:
//! - `razdor-maxlab fallback [--nodes N] <battle file>...`: the recorded «Максимум» decisions of the
//!   records with «Максимум» on the enemy side (N positions per search, default 600). Other records
//!   print nothing (counted on stderr).
//! - `razdor-maxlab h2h --a CONFIG --b CONFIG <battle file>...`: each battle played to its end, two
//!   games (both orientations). CONFIG is `orig`, `origplain` (the original AI with the plain
//!   roles, `experience::role_plain`) or `max:<nodes>`.
//! - `razdor-maxlab roles <battle file>...`: one row per battle with the role changes of the plain
//!   roles, per team: `player` and `enemy` as [melee to shooter, melee to mage, shooter to mage].
//!
//! Each battle file is what `GET /v1/battles/{id}` returns (the metadata, then the record, framed).
//! Exit 0 when the run went through; exit 2 on a usage error or when the install cannot be loaded.

use std::process::ExitCode;
use std::sync::Arc;

use razdor::dt::install::{load_dotenv, DtInstall, ENV_VAR};
use razdor::rules::battle::lab::{self, Config, DEFAULT_NODES};
use razdor::rules::content::Content;
use serde_json::json;

const USAGE: &str = "usage: razdor-maxlab fallback [--nodes N] <battle file>...\n       razdor-maxlab h2h --a CONFIG --b CONFIG <battle file>...\n       razdor-maxlab choices <battle file>...\n       razdor-maxlab roles <battle file>...";

fn usage() -> ExitCode {
    eprintln!("{USAGE}");
    ExitCode::from(2)
}

/// The option `name` with its value (a string), removed from `args`.
fn take_option(args: &mut Vec<String>, name: &str) -> Option<Option<String>> {
    let at = args.iter().position(|a| a == name)?;
    args.remove(at);
    if at < args.len() {
        Some(Some(args.remove(at)))
    } else {
        Some(None)
    }
}

fn main() -> ExitCode {
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    if args.is_empty() {
        return usage();
    }
    let mode = args.remove(0);
    let (nodes, a, b) = match mode.as_str() {
        "fallback" => {
            let nodes = match take_option(&mut args, "--nodes") {
                None => DEFAULT_NODES,
                Some(Some(n)) => match n.parse::<u64>() {
                    Ok(n) if n > 0 => n,
                    _ => return usage(),
                },
                Some(None) => return usage(),
            };
            (nodes, None, None)
        }
        "h2h" => {
            let mut parse = |name: &str| match take_option(&mut args, name) {
                Some(Some(c)) => Config::parse(&c).ok(),
                _ => None,
            };
            let (Some(a), Some(b)) = (parse("--a"), parse("--b")) else { return usage() };
            (0, Some(a), Some(b))
        }
        "choices" | "roles" => (0, None, None),
        _ => return usage(),
    };
    if args.is_empty() || args.iter().any(|a| a.starts_with("--")) {
        return usage();
    }
    load_dotenv();
    let Some(dir) = std::env::var_os(ENV_VAR) else {
        eprintln!("{ENV_VAR} is not set: the lab needs the install");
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
    let mut skipped = 0usize;
    let choices = mode == "choices";
    let roles = mode == "roles";
    for path in &args {
        let name = std::path::Path::new(path).file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
        let bytes = match std::fs::read(path) {
            Ok(b) => b,
            Err(e) => {
                println!("{}", json!({"battle": name, "error": format!("cannot read the battle: {e}")}));
                continue;
            }
        };
        if choices {
            match lab::choices(&bytes, &content) {
                Ok(rows) => rows.iter().for_each(|r| println!("{r}")),
                Err(reason) => println!("{}", json!({"battle": name, "error": reason})),
            }
            continue;
        }
        if roles {
            match lab::roles(&bytes, &content) {
                Ok(rows) => rows.iter().for_each(|r| println!("{r}")),
                Err(reason) => println!("{}", json!({"battle": name, "error": reason})),
            }
            continue;
        }
        match (a, b) {
            (Some(a), Some(b)) => match lab::head_to_head(&bytes, &content, a, b) {
                Ok(rows) => rows.iter().for_each(|r| println!("{r}")),
                Err(reason) => println!("{}", json!({"battle": name, "error": reason})),
            },
            _ => match lab::fallback(&bytes, &content, nodes) {
                Ok(Some(rows)) => rows.iter().for_each(|r| println!("{r}")),
                Ok(None) => skipped += 1,
                Err(reason) => println!("{}", json!({"battle": name, "error": reason})),
            },
        }
    }
    if skipped > 0 {
        eprintln!("{skipped} battles without «Максимум» on the enemy side: no rows");
    }
    ExitCode::SUCCESS
}
