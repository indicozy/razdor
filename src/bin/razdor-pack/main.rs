//! `razdor-pack`: checks content packages (`.rzpack`, or their folder) and builds the `dt:`
//! alias table from the install. Razdor's library (`razdor::pack`); no window.

use std::path::{Path, PathBuf};
use std::process::ExitCode;

use razdor::pack::{self, Files, Package};

const HELP: &str = "razdor-pack: content packages (.rzpack) for Razdor 2.0

  razdor-pack check <folder-or-.rzpack> [--json]
                             check a package against the format's rules
                             (docs/reference/rzpack-format.md): errors and warnings as
                             file:line with a hint; --json for agents and tools
                             exit status: 0 no errors, 1 errors, 2 usage or read problem
  razdor-pack play <folder-or-.rzpack> [--map <id>]
                             opens the package's map in Razdor (`razdor --pack`)
  razdor-pack pack <folder> [-o <out.rzpack>]
                             checks the folder (as check does; an error refuses it), then
                             zips it deterministically: the same folder gives the same
                             bytes and SHA-256. Writes <folder-name>.rzpack in the current
                             folder unless -o names the file; prints its size and SHA-256
  razdor-pack info <folder-or-.rzpack>
                             the manifest, the maps, the size and SHA-256 of a package
  razdor-pack schema [<name>] [--json]
                             the vocabulary of trigger files: every event (when), condition
                             (if) and action (then) with its keys, types, defaults, one sentence
                             and one example (docs/reference/rzpack-format.md's tables); a name
                             keeps its entry; --json gives it as data
  razdor-pack schema --json-schema [triggers|dialogs]
                             the JSON Schema of triggers/*.toml (default) or dialogs/*.toml,
                             generated from the same vocabulary, for editors
  razdor-pack gen-aliases [--out <path>]
                             write the dt: alias table of the install (RAZDOR_DT_DIR, or
                             the one Razdor finds) with Razdor's English names
                             (default data/pack/dt-aliases.toml)
  razdor-pack import-dtm <file.DTm> <out-dir> [--id <map-id>]
                             convert a .DTm scenario to a package folder (the header, the
                             hero and the terrain, plus the raw facts in ext.dtm and the gaps
                             in gaps.md); refuses an existing non-empty out-dir
                             (default id: the file's stem, lowercased)
  --help                     this text

Not built yet: render (pictures of a package).";

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match run(&args) {
        Ok(code) => ExitCode::from(code),
        Err(message) => {
            eprintln!("razdor-pack: {message}");
            eprintln!("(razdor-pack --help)");
            ExitCode::from(2)
        }
    }
}

/// The exit status, or a usage or read problem.
fn run(args: &[String]) -> Result<u8, String> {
    match args.first().map(String::as_str) {
        None | Some("--help" | "-h" | "help") => {
            println!("{HELP}");
            Ok(0)
        }
        Some("check") => check(&args[1..]),
        Some("play") => play(&args[1..]),
        Some("gen-aliases") => gen_aliases(&args[1..]),
        Some("import-dtm") => import_dtm(&args[1..]),
        Some("pack") => pack_cmd(&args[1..]),
        Some("info") => info_cmd(&args[1..]),
        Some("schema") => schema_cmd(&args[1..]),
        Some(other) => Err(format!("unknown command `{other}`")),
    }
}

fn check(args: &[String]) -> Result<u8, String> {
    let mut json = false;
    let mut path: Option<PathBuf> = None;
    for a in args {
        match a.as_str() {
            "--json" => json = true,
            flag if flag.starts_with('-') => return Err(format!("unknown option `{flag}` for check")),
            p if path.is_none() => path = Some(PathBuf::from(p)),
            _ => return Err("check takes one folder or .rzpack file".into()),
        }
    }
    let path = path.ok_or("check needs a folder or a .rzpack file")?;
    let files = Files::load(&path)?;
    let (package, _) = Package::parse(files);
    let report = pack::check(&package);
    if json {
        println!("{}", report.to_json());
    } else {
        print!("{}", report.to_text());
    }
    Ok(if report.has_errors() { 1 } else { 0 })
}

/// The arguments of `play`: a package and `--map <id>`.
#[derive(Default)]
struct Args {
    path: Option<PathBuf>,
    map: Option<String>,
}

fn package_args(cmd: &str, args: &[String]) -> Result<Args, String> {
    let mut out = Args::default();
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--map" => out.map = Some(it.next().ok_or("--map needs a map id")?.clone()),
            flag if flag.starts_with('-') => return Err(format!("unknown option `{flag}` for {cmd}")),
            p if out.path.is_none() => out.path = Some(PathBuf::from(p)),
            _ => return Err(format!("{cmd} takes one folder or .rzpack file")),
        }
    }
    if out.path.is_none() {
        return Err(format!("{cmd} needs a folder or a .rzpack file"));
    }
    Ok(out)
}

/// Opens the package's map in Razdor: `razdor --pack <path> --map <id>`, the binary next to this one.
fn play(args: &[String]) -> Result<u8, String> {
    let a = package_args("play", args)?;
    let path = a.path.unwrap_or_default();
    let files = Files::load(&path)?;
    let (package, _) = Package::parse(files);
    let report = pack::check(&package);
    if report.has_errors() {
        print!("{}", report.to_text());
        return Ok(1);
    }
    let exe = std::env::current_exe().map_err(|e| format!("cannot find razdor-pack: {e}"))?;
    let razdor = exe.with_file_name(if cfg!(windows) { "razdor.exe" } else { "razdor" });
    let mut cmd = if razdor.exists() {
        std::process::Command::new(razdor)
    } else {
        return Err(format!(
            "no razdor next to {} (build it: cargo build --release --bin razdor; or run cargo run --release --bin razdor -- --pack {})",
            exe.display(),
            path.display()
        ));
    };
    cmd.arg("--pack").arg(&path);
    if let Some(m) = &a.map {
        cmd.arg("--map").arg(m);
    }
    let status = cmd.status().map_err(|e| format!("cannot start razdor: {e}"))?;
    Ok(if status.success() { 0 } else { 1 })
}

/// `import-dtm <file.DTm> <out-dir> [--id <map-id>]`: a `.DTm` scenario → a package folder.
fn import_dtm(args: &[String]) -> Result<u8, String> {
    let mut id: Option<String> = None;
    let mut positional: Vec<&str> = Vec::new();
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--id" => id = Some(it.next().ok_or("--id needs an id")?.clone()),
            flag if flag.starts_with('-') => return Err(format!("unknown option `{flag}` for import-dtm")),
            p => positional.push(p),
        }
    }
    let [file, out_dir] = positional.as_slice() else {
        return Err("import-dtm takes a .DTm file and an output folder".into());
    };
    let file = PathBuf::from(file);
    let out_dir = PathBuf::from(out_dir);
    let scenario = razdor::dt::dtm::Scenario::load(&file).map_err(|e| format!("{}: {e}", file.display()))?;
    let map_id = match id {
        Some(id) => id,
        None => {
            let stem = file.file_stem().map(|s| s.to_string_lossy()).unwrap_or_default();
            let mut id = String::new();
            for ch in stem.to_lowercase().chars() {
                id.push(if ch.is_ascii_lowercase() || ch.is_ascii_digit() || ch == '-' { ch } else { '-' });
            }
            if id.is_empty() {
                return Err("the file's stem has no characters usable as a map id (use --id)".into());
            }
            id
        }
    };
    // Refuse an existing non-empty output folder.
    if out_dir.exists() {
        if !out_dir.is_dir() {
            return Err(format!("{} exists and is not a folder", out_dir.display()));
        }
        let mut entries = std::fs::read_dir(&out_dir).map_err(|e| format!("{}: {e}", out_dir.display()))?;
        if entries.next().is_some() {
            return Err(format!("{} exists and is not empty", out_dir.display()));
        }
    }
    let imported = razdor::pack::import_dtm::import(&scenario, &map_id, file.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| file.display().to_string()).as_str())?;
    for (path, bytes) in imported.files.iter() {
        let out = out_dir.join(path);
        if let Some(parent) = out.parent() {
            std::fs::create_dir_all(parent).map_err(|e| format!("cannot create {}: {e}", parent.display()))?;
        }
        std::fs::write(&out, bytes).map_err(|e| format!("cannot write {}: {e}", out.display()))?;
    }
    // Gap counts by kind, and the gaps.md path.
    let mut by_kind: std::collections::BTreeMap<&'static str, usize> = std::collections::BTreeMap::new();
    for g in &imported.gaps {
        *by_kind.entry(g.kind).or_insert(0) += 1;
    }
    let kinds = by_kind.iter().map(|(k, n)| format!("{n} {k}")).collect::<Vec<_>>().join(", ");
    println!("imported {} -> {map_id}: {} gap(s) ({kinds})", file.display(), imported.gaps.len());
    println!("gaps.md: {}", out_dir.join("gaps.md").display());
    Ok(0)
}

/// `pack <folder> [-o out]`: the package checked and zipped (`pack::archive`).
fn pack_cmd(args: &[String]) -> Result<u8, String> {
    let mut out: Option<PathBuf> = None;
    let mut folder: Option<PathBuf> = None;
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "-o" | "--out" => out = Some(PathBuf::from(it.next().ok_or("-o needs a file name")?)),
            flag if flag.starts_with('-') => return Err(format!("unknown option `{flag}` for pack")),
            p if folder.is_none() => folder = Some(PathBuf::from(p)),
            _ => return Err("pack takes one folder".into()),
        }
    }
    let folder = folder.ok_or("pack needs a package folder")?;
    let out = match out {
        Some(o) => o,
        None => {
            let name = folder.file_name().map(|n| n.to_string_lossy().trim_end_matches(".rzpack").to_string()).unwrap_or_else(|| "package".into());
            PathBuf::from(format!("{name}.rzpack"))
        }
    };
    let packed = match pack::archive::pack(&folder) {
        Ok(p) => p,
        Err(text) => {
            eprint!("{text}");
            eprintln!("razdor-pack: {} is not packed: fix the errors above", folder.display());
            return Ok(1);
        }
    };
    std::fs::write(&out, &packed.bytes).map_err(|e| format!("cannot write {}: {e}", out.display()))?;
    println!("wrote {}: {} bytes", out.display(), packed.bytes.len());
    println!("sha256 {}", packed.sha256);
    Ok(0)
}

/// `info <folder-or-.rzpack>`: the manifest, the maps and the size of a package.
fn info_cmd(args: &[String]) -> Result<u8, String> {
    let [path] = args else { return Err("info takes one folder or .rzpack file".into()) };
    let path = PathBuf::from(path);
    let files = Files::load(&path)?;
    let size = match std::fs::metadata(&path) {
        Ok(m) if m.is_file() => m.len(),
        _ => files.iter().map(|(_, b)| b.len() as u64).sum(),
    };
    let (package, _) = Package::parse(files);
    let Some(m) = package.manifest.as_ref() else {
        print!("{}", pack::check(&package).to_text());
        return Ok(1);
    };
    let ru = |key: &str| package.texts.get("ru").and_then(|t| t.get(key)).cloned().unwrap_or_else(|| key.to_string());
    println!("package {} {} (format {})", m.id, m.version, m.format);
    println!("title: {}", ru(&m.title));
    if let Some(d) = &m.description {
        println!("description: {}", ru(d));
    }
    println!("author: {}", m.author);
    println!("license: {}", m.license);
    println!("base: {}", m.base);
    println!("rules: {}", m.rules);
    println!("requires: {}", if m.requires.is_empty() { "none".into() } else { m.requires.join(", ") });
    if package.maps.is_empty() {
        println!("maps: none");
    } else {
        println!("maps:");
        for id in package.maps.keys() {
            println!("  {id}");
        }
    }
    println!("campaign: none (format 1 has none)");
    println!("size: {size} bytes");
    if path.is_file() {
        let bytes = std::fs::read(&path).map_err(|e| format!("{}: {e}", path.display()))?;
        println!("sha256: {}", razdor::update::sha256_hex(&bytes));
    }
    Ok(0)
}

/// `schema [<name>] [--json]` and `schema --json-schema [triggers|dialogs]`: the vocabulary of trigger
/// files (`pack::vocab`) as text, as data, or as a JSON Schema.
fn schema_cmd(args: &[String]) -> Result<u8, String> {
    let mut json = false;
    let mut schema: Option<pack::vocab::SchemaFile> = None;
    let mut name: Option<&str> = None;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--json" => json = true,
            "--json-schema" => {
                let which = match args.get(i + 1) {
                    Some(w) if !w.starts_with('-') => {
                        i += 1;
                        w.as_str()
                    }
                    _ => "triggers",
                };
                schema = Some(pack::vocab::SchemaFile::named(which).ok_or(format!("--json-schema takes triggers or dialogs, not {which}"))?);
            }
            flag if flag.starts_with('-') => return Err(format!("unknown option `{flag}` for schema")),
            word if name.is_none() => name = Some(word),
            _ => return Err("schema takes one name".into()),
        }
        i += 1;
    }
    if let Some(file) = schema {
        println!("{}", serde_json::to_string_pretty(&pack::vocab::json_schema(file)).map_err(|e| e.to_string())?);
    } else if json {
        println!("{}", serde_json::to_string_pretty(&pack::vocab::json(name)?).map_err(|e| e.to_string())?);
    } else {
        print!("{}", pack::vocab::text(name)?);
    }
    Ok(0)
}

fn gen_aliases(args: &[String]) -> Result<u8, String> {
    let mut out = PathBuf::from("data/pack/dt-aliases.toml");
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--out" => out = PathBuf::from(it.next().ok_or("--out needs a path")?),
            other => return Err(format!("unknown option `{other}` for gen-aliases")),
        }
    }
    razdor::dt::install::load_dotenv();
    let dir = razdor::dt::install::locate().ok_or("no Discord Times install found (set RAZDOR_DT_DIR)")?;
    let dt = razdor::dt::install::DtInstall::load(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    if dt.english.is_none() {
        return Err("the English files were not found (Razdor's copies are missing from the build)".into());
    }
    let generated = pack::aliases::generate(&dt);
    write(&out, &generated.text)?;
    let [units, items, spells] = generated.counts;
    println!(
        "wrote {}: {units} units, {items} items, {spells} spells; {} without an English name",
        out.display(),
        generated.unnamed
    );
    Ok(0)
}

fn write(path: &Path, text: &str) -> Result<(), String> {
    if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
        std::fs::create_dir_all(parent).map_err(|e| format!("cannot create {}: {e}", parent.display()))?;
    }
    std::fs::write(path, text).map_err(|e| format!("cannot write {}: {e}", path.display()))
}
