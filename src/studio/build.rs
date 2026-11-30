//! One rebuild of the package, as a pure function of its inputs so it can run on the studio's
//! worker thread: the folder read from disk with the open documents' text (and the painted
//! terrains) over it, parsed, checked, and the shown map compiled on the install and walked for its
//! unreached story cells (`pack::reach`). Nothing here touches the window or the workspace.
//!
//! A rebuild has two stages. The fast stage ([`run_fast`]) reads and parses the package, compiles the
//! shown map and reads the shown map's table spans and the stale documents; the window shows it as
//! soon as it is ready. The slow stage ([`check_stage`], [`unreached_stage`]) runs the rules and the
//! story walk, and only its problems and unreached cells wait for it.

use std::collections::HashMap;
use std::ops::Range;
use std::path::PathBuf;
use std::sync::Arc;

use crate::dt::install::DtInstall;
use crate::pack::check;
use crate::pack::compile::{self, Compiled};
use crate::pack::diag::Report;
use crate::pack::files::Files;
use crate::pack::load::{line_of, Package};
use crate::pack::reach::{self, Site};
use crate::pack::terrain::{self, Palette};
use crate::studio::edit::{self, Locator};
use crate::studio::Stale;
use toml_edit::Document;

/// What one rebuild reads.
pub struct Job {
    /// The package folder.
    pub root: PathBuf,
    /// Files to put over the disk: the open text documents, and the painted terrains.
    pub overlays: Vec<(String, Vec<u8>)>,
    /// The map to compile and to walk (`None`: none is shown).
    pub map: Option<String>,
    /// The language of the texts the compile uses.
    pub lang: String,
    /// The game's install (`None` when there is none: no map is compiled).
    pub install: Option<Arc<DtInstall>>,
}

/// The fast stage of a rebuild: what the window shows at once.
pub struct Fast {
    /// The package as read, the overlays over the disk.
    pub package: Arc<Package>,
    /// The map the compile is of.
    pub map: Option<String>,
    /// The compile of the map: its scenario, or the report of why it did not compile.
    pub compiled: Option<Result<Compiled, Report>>,
    /// The open TOML documents that do not parse, as of the job's texts.
    pub stale: Vec<Stale>,
    /// The byte ranges of the shown map's tables (`edit::spans` of its `map.toml`), when a map is shown.
    pub spans: Option<MapSpans>,
}

/// The table spans of one map's `map.toml`, as of one rebuild's text.
pub struct MapSpans {
    /// The map the spans are of.
    pub map: String,
    pub spans: Vec<(Locator, Range<usize>)>,
    /// The text the spans were read from, when it parses (`None` otherwise, and the spans are
    /// empty). The window hands it to the workspace, which keeps the spans with their text.
    pub text: Option<String>,
}

/// The slow stage of a rebuild: the checks' problems and the story cells the hero cannot reach.
pub struct Slow {
    /// The map the unreached cells are of.
    pub map: Option<String>,
    /// The checks' diagnostics (the parse problems first).
    pub report: Report,
    /// The story cells the hero's start cannot reach on foot, when the map's story reads.
    pub unreached: Option<Vec<Site>>,
}

/// What one whole rebuild made: both stages.
pub struct Built {
    pub fast: Fast,
    pub slow: Slow,
}

/// Runs a whole rebuild (both stages). An error only when the folder cannot be read at all.
pub fn run(job: Job) -> Result<Built, String> {
    let fast = run_fast(job)?;
    let slow = run_slow(&fast.package, fast.map.as_deref());
    Ok(Built { fast, slow })
}

/// The fast stage: the folder with the overlays over it, parsed, the shown map compiled, its spans
/// and the stale documents. An error only when the folder cannot be read at all.
pub fn run_fast(job: Job) -> Result<Fast, String> {
    let (stale, parsed) = parse_overlays(&job.overlays);
    let mut files = Files::load(&job.root)?;
    for (path, bytes) in job.overlays {
        files.overlay(&path, bytes)?;
    }
    let (package, _) = Package::parse(files);
    let compiled = match (&job.map, &job.install) {
        (Some(map), Some(install)) => Some(compile::compile_drawn(&package, install, &job.lang, map).map(|mut c| {
            compile::keep_object_text(&package, &mut c, map);
            c
        })),
        _ => None,
    };
    let spans = job.map.as_ref().map(|map| map_spans(&package, map, &parsed));
    Ok(Fast { package: Arc::new(package), map: job.map, compiled, stale, spans })
}

/// The slow stage: the checks, and the unreached story cells of the shown map.
pub fn run_slow(package: &Package, map: Option<&str>) -> Slow {
    Slow { map: map.map(str::to_string), report: check_stage(package), unreached: map.and_then(|m| unreached_stage(package, m)) }
}

/// The slow stage's first part: the checks.
pub fn check_stage(package: &Package) -> Report {
    check::check(package)
}

/// The slow stage's second part: the story cells of `map` the hero's start cannot reach on foot.
pub fn unreached_stage(package: &Package, map: &str) -> Option<Vec<Site>> {
    unreached_of(package, map)
}

/// The table spans of `map`'s `map.toml` as the package has it (the overlays over the disk). The
/// text is parsed once per rebuild: a map that is an overlay reuses its parse from `parsed`.
fn map_spans(package: &Package, map: &str, parsed: &Parsed) -> MapSpans {
    let file = format!("maps/{map}/map.toml");
    let text = package.files.get(&file).and_then(|bytes| std::str::from_utf8(bytes).ok());
    let spans = match (text, parsed.get(&file)) {
        (Some(text), Some(Some(doc))) => Some((edit::spans_in(&file, doc), text)),
        (Some(_), Some(None)) => None,
        (Some(text), None) => edit::spans(&file, text).ok().map(|spans| (spans, text)),
        (None, _) => None,
    };
    match spans {
        Some((spans, text)) => MapSpans { map: map.to_string(), spans, text: Some(text.to_string()) },
        None => MapSpans { map: map.to_string(), spans: Vec::new(), text: None },
    }
}

/// The open TOML documents of a rebuild, each parsed once: the parse of a text that parses (`Some`), or
/// `None` for one that does not (its stale entry says why).
/// The parse keeps its spans (a `DocumentMut` has none: the table spans read from one are empty).
type Parsed = HashMap<String, Option<Document<String>>>;

/// The open TOML documents among the overlays whose text does not parse, with the parser's line and
/// message, and the parses of all of them (see [`Parsed`]).
fn parse_overlays(overlays: &[(String, Vec<u8>)]) -> (Vec<Stale>, Parsed) {
    let mut stale = Vec::new();
    let mut parsed = Parsed::new();
    for (path, bytes) in overlays.iter().filter(|(path, _)| path.ends_with(".toml")) {
        let Some(text) = std::str::from_utf8(bytes).ok() else {
            parsed.insert(path.clone(), None);
            continue;
        };
        match Document::parse(text.to_string()) {
            Ok(doc) => {
                parsed.insert(path.clone(), Some(doc));
            }
            Err(err) => {
                let line = err.span().map_or(1, |s| line_of(text, s.start));
                stale.push(Stale { path: path.clone(), line, message: err.message().to_string() });
                parsed.insert(path.clone(), None);
            }
        }
    }
    (stale, parsed)
}

/// The open TOML documents among the overlays whose text does not parse, with the parser's line and
/// message.
pub fn stale_of(overlays: &[(String, Vec<u8>)]) -> Vec<Stale> {
    parse_overlays(overlays).0
}

/// The story cells of `map` the hero's start cannot reach on foot (`pack::reach`), or `None` when
/// the map's story or its terrain does not read.
fn unreached_of(package: &Package, map: &str) -> Option<Vec<Site>> {
    let spec = package.maps.get(map)?.spec.as_ref()?;
    let palette = Palette::with_overrides(&spec.terrain_palette).ok()?;
    let png = package.files.get(&format!("maps/{map}/terrain.png"))?;
    let t = terrain::decode(png, &palette).ok()?;
    let story = reach::story(&package.files, map).ok()?;
    let foot = reach::foot_map(&package.files, map, t.width as i32, t.height as i32, &t.cells).ok()?;
    Some(reach::unreached(&foot, story.hero, &story).into_iter().cloned().collect())
}
