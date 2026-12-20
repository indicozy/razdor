//! `razdor-battle-samples`: builds one shard of the battle sample dataset (`telemetry::samples`):
//! the `.npy` arrays, `battles.jsonl` (one row per input battle) and `schema.json`, into `--out/--shard`.
//! Each input is a battle file as `GET /v1/battles/{id}` returns it (the metadata, then the record,
//! framed). A battle that cannot be sampled gives a row with its reason and the run goes on.
//! Prints one summary line per 100 files and a final funnel (statuses with counts) to stderr.
//! It never prints install ids or anything from the game. Nothing is changed in the install.
//!
//! Usage: `razdor-battle-samples --install DIR --out DIR --shard NAME [--list FILE] [FILE...]`.
//! `--list` reads one battle file path per line, and the paths are added after the positional ones.
//! Exit 0 when the shard was written; exit 2 on a usage error or when the install cannot be loaded;
//! exit 1 when the shard cannot be written.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Arc;

use razdor::dt::install::DtInstall;
use razdor::rules::content::Content;
use razdor::telemetry::samples::{write_shard, Run};
use serde_json::json;

const USAGE: &str = "usage: razdor-battle-samples --install DIR --out DIR --shard NAME [--list FILE] [FILE...]";

/// The parsed command line.
#[derive(Default)]
struct Args {
    install: Option<PathBuf>,
    out: Option<PathBuf>,
    shard: Option<String>,
    list: Option<PathBuf>,
    files: Vec<PathBuf>,
}

fn parse(argv: impl Iterator<Item = std::ffi::OsString>) -> Result<Args, String> {
    let mut args = Args::default();
    let mut argv = argv.peekable();
    while let Some(arg) = argv.next() {
        let flag = arg.to_str().unwrap_or("");
        match flag {
            "--install" | "--out" | "--shard" | "--list" => {
                let value = argv.next().ok_or_else(|| format!("{flag} needs a value"))?;
                match flag {
                    "--install" => args.install = Some(PathBuf::from(value)),
                    "--out" => args.out = Some(PathBuf::from(value)),
                    "--shard" => {
                        args.shard = Some(value.into_string().map_err(|_| "--shard is not UTF-8".to_string())?)
                    }
                    _ => args.list = Some(PathBuf::from(value)),
                }
            }
            _ if flag.starts_with("--") => return Err(format!("unknown option {flag}")),
            _ => args.files.push(PathBuf::from(arg)),
        }
    }
    if args.install.is_none() || args.out.is_none() || args.shard.is_none() {
        return Err("--install, --out and --shard are required".into());
    }
    Ok(args)
}

/// The battle files: the positional ones, then the `--list` ones (one path per line, blank lines skipped).
fn inputs(args: &Args) -> Result<Vec<PathBuf>, String> {
    let mut files = args.files.clone();
    if let Some(list) = &args.list {
        let text = std::fs::read_to_string(list).map_err(|e| format!("cannot read the list: {e}"))?;
        files.extend(text.lines().map(str::trim).filter(|l| !l.is_empty()).map(PathBuf::from));
    }
    Ok(files)
}

fn stem(path: &Path) -> String {
    path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default()
}

fn main() -> ExitCode {
    let args = match parse(std::env::args_os().skip(1)) {
        Ok(a) => a,
        Err(e) => {
            eprintln!("{e}\n{USAGE}");
            return ExitCode::from(2);
        }
    };
    let files = match inputs(&args) {
        Ok(f) => f,
        Err(e) => {
            eprintln!("{e}");
            return ExitCode::from(2);
        }
    };
    let install = args.install.clone().unwrap_or_default();
    let dt = match DtInstall::load(&install) {
        Ok(dt) => dt,
        Err(e) => {
            eprintln!("cannot load the install: {e:?}");
            return ExitCode::from(2);
        }
    };
    let content = Arc::new(Content::from_dt(&dt));
    let mut run = Run::default();
    let total = files.len();
    for (i, path) in files.iter().enumerate() {
        let name = stem(path);
        match std::fs::read(path) {
            Ok(bytes) => run.add(&name, &bytes, content.clone()),
            Err(e) => run.rows.push(json!({"file": name, "status": format!("cannot read the battle: {e}")})),
        }
        if (i + 1) % 100 == 0 || i + 1 == total {
            eprintln!("{}/{} files: {} positions", i + 1, total, run.data.rows);
        }
    }
    // The funnel: how many battles ended in each status.
    let mut funnel: BTreeMap<String, usize> = BTreeMap::new();
    for row in &run.rows {
        let status = row.get("status").and_then(|s| s.as_str()).unwrap_or("").to_string();
        *funnel.entry(status).or_insert(0) += 1;
    }
    let out = args.out.clone().unwrap_or_default();
    let shard = args.shard.clone().unwrap_or_default();
    if let Err(e) = write_shard(&out.join(&shard), &run) {
        eprintln!("cannot write the shard: {e}");
        return ExitCode::from(1);
    }
    eprintln!("funnel ({} battles, {} positions):", run.rows.len(), run.data.rows);
    for (status, n) in &funnel {
        eprintln!("  {n:>6}  {status}");
    }
    ExitCode::SUCCESS
}
