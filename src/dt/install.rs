//! Locate and load the files of a Discord Times install (the player's own copy).
//!
//! Only reads. Nothing is copied or written anywhere.

use super::data::{self, ArtefactDef, Build, DrainRule, GlobalOptions, SpellDef, UnitDef};
use super::dtm::Scenario;
use super::ini::Ini;
use super::integrity;
use super::DtError;
use std::path::{Path, PathBuf};

/// Environment variable pointing to the install directory.
pub const ENV_VAR: &str = "RAZDOR_DT_DIR";
pub const UNITS_FILE: &str = "Rus_Units.ini";
pub const ARTEFACTS_FILE: &str = "Rus_Artefacts.ini";
pub const SPELLS_FILE: &str = "Rus_Spells.ini";
pub const GLOBAL_FILE: &str = "_Global.ini";
pub const EXE_FILE: &str = "DiscordTimes.exe";
/// The interface texts and the player's settings (`[Options]`).
pub const SETTINGS_FILE: &str = "Rus_DiscordTimes.ini";
pub const MAPS_DIR: &str = "Maps_Rus";
pub const MAP_EXTENSION: &str = "DTm";

/// A campaign's next-map name without its map extension: trimmed, and the trailing `.DTm` taken
/// off whatever its case (community campaigns name chapters `Name.Dtm`; the original's Windows
/// file system ignored case). Nothing else is changed, so `x.dtm.final.DTm` gives `x.dtm.final`.
pub fn map_stem(name: &str) -> &str {
    let name = name.trim();
    let Some(at) = name.len().checked_sub(MAP_EXTENSION.len() + 1) else { return name };
    let ext_is_map = at > 0 && name.is_char_boundary(at) && name[at..].starts_with('.') && name[at + 1..].eq_ignore_ascii_case(MAP_EXTENSION);
    if ext_is_map { &name[..at] } else { name }
}

/// A scenario file found in the maps folder.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MapEntry {
    /// File name without the extension.
    pub name: String,
    pub path: PathBuf,
}

impl MapEntry {
    pub fn load(&self) -> Result<Scenario, DtError> {
        Scenario::load(&self.path)
    }
}

/// The data definitions of an install plus the list of its maps (loaded on demand).
#[derive(Clone, Debug)]
pub struct DtInstall {
    pub dir: PathBuf,
    pub units: Vec<UnitDef>,
    /// `(GlobalIndex, frame)` of each unit type's engraving and bust
    /// ([`data::unit_picture_frames`]), sorted by id.
    pub unit_pictures: Vec<(u32, usize)>,
    pub artefacts: Vec<ArtefactDef>,
    pub spells: Vec<SpellDef>,
    pub options: GlobalOptions,
    /// The player's settings that change play.
    pub settings: PlayOptions,
    /// Sorted by file name.
    pub maps: Vec<MapEntry>,
    /// English names, descriptions and interface texts made by `razdor-translate`, if any
    /// (Razdor's own, not the original's: [`super::english`]).
    pub english: Option<super::english::Dictionary>,
}

fn io_err(path: &Path) -> impl FnOnce(std::io::Error) -> DtError + '_ {
    move |source| DtError::Io { path: path.to_path_buf(), source }
}

/// `dir/name`, matching the name ignoring case (the game comes from Windows). In a mod's merged
/// folder a name the folder lacks is looked up in the base install ([`overlay_fallback`]).
fn find(dir: &Path, name: &str) -> Result<PathBuf, DtError> {
    match find_here(dir, name) {
        Err(e) => match overlay_fallback(dir) {
            Some(base) => find(&base, name).map_err(|_| e),
            None => Err(e),
        },
        found => found,
    }
}

/// [`find`] in `dir` alone.
fn find_here(dir: &Path, name: &str) -> Result<PathBuf, DtError> {
    let exact = dir.join(name);
    if exact.exists() {
        return Ok(exact);
    }
    match super::dir_index::find(dir, name, |_| true).map_err(io_err(dir))? {
        Some(path) => Ok(path),
        None => Err(DtError::Io { path: exact, source: std::io::ErrorKind::NotFound.into() }),
    }
}

/// The merged folders of mods and the base installs under them (Razdor's own: a mod's merged folder
/// holds the mod's files and, where the file system allows hard links, links to the base's files;
/// where it does not (Android's app storage), the base's files are not copied and every lookup that
/// misses in the merged folder falls back to the same path in the base, `hub::mods::prepare_mod`).
static OVERLAYS: std::sync::Mutex<Vec<(PathBuf, PathBuf)>> = std::sync::Mutex::new(Vec::new());

/// Records that the mod's merged folder `merged` lies over the base install `base` (see [`OVERLAYS`]).
pub fn set_overlay(merged: &Path, base: &Path) {
    let mut all = OVERLAYS.lock().unwrap_or_else(|e| e.into_inner());
    all.retain(|(m, _)| m != merged);
    all.push((merged.to_path_buf(), base.to_path_buf()));
}

/// The folder of the base install that `dir` (a folder in a mod's merged folder) lies over: the same
/// path under the base, or None when `dir` is not in a merged folder.
pub fn overlay_fallback(dir: &Path) -> Option<PathBuf> {
    let all = OVERLAYS.lock().unwrap_or_else(|e| e.into_inner());
    all.iter().find_map(|(merged, base)| dir.strip_prefix(merged).ok().map(|rel| base.join(rel)))
}

/// The entries of the folder `dir` (the merged folder's own first, then the base's under it that the
/// merged folder lacks, names compared ignoring case): what a listing of a game folder reads.
pub fn read_dir_overlaid(dir: &Path) -> std::io::Result<Vec<std::fs::DirEntry>> {
    let fallback = overlay_fallback(dir);
    let own = match std::fs::read_dir(dir) {
        Ok(read) => read.collect::<std::io::Result<Vec<_>>>()?,
        Err(e) if fallback.is_none() => return Err(e),
        Err(_) => Vec::new(),
    };
    let Some(base) = fallback else { return Ok(own) };
    let mut seen: std::collections::HashSet<String> = own.iter().map(|e| e.file_name().to_string_lossy().to_ascii_lowercase()).collect();
    let mut out = own;
    for entry in read_dir_overlaid(&base).unwrap_or_default() {
        if seen.insert(entry.file_name().to_string_lossy().to_ascii_lowercase()) {
            out.push(entry);
        }
    }
    Ok(out)
}

/// `dir/a/b/c` from a `/`-separated relative path, matching each component ignoring case.
pub fn find_path(dir: &Path, rel: &str) -> Result<PathBuf, DtError> {
    rel.split('/').filter(|c| !c.is_empty()).try_fold(dir.to_path_buf(), |p, c| find(&p, c))
}

fn read_ini(dir: &Path, name: &str) -> Result<Ini, DtError> {
    let path = find(dir, name)?;
    let bytes = std::fs::read(&path).map_err(io_err(&path))?;
    Ok(Ini::from_cp1251(&bytes))
}

/// The player's settings in `[Options]` of [`SETTINGS_FILE`] that change play, read as the
/// original reads them at start (0x4b8974): a flag is on when its value reads 1 (loosely,
/// [`super::ini::loose_int`]); a missing file, section or key reads 0, so off. The wide row
/// is the exception: Razdor's default since its first release, it is on unless the install
/// sets `OptValue11` (to anything but 1).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PlayOptions {
    /// `OptValue9`: improved enemy AI in battle.
    pub expert_ai: bool,
    /// `OptValue10`: "impossible" difficulty, factor F = 100 instead of 120.
    pub impossible: bool,
    /// `OptValue11`: the wide front row, 6 units per row instead of 4.
    pub wide_row: bool,
}

impl Default for PlayOptions {
    fn default() -> Self {
        PlayOptions { expert_ai: false, impossible: false, wide_row: true }
    }
}

impl PlayOptions {
    pub fn from_ini(ini: &Ini) -> PlayOptions {
        let options = ini.section("Options");
        let on = |key: &str| options.is_some_and(|s| s.int(key) == 1);
        let wide_row = options.and_then(|s| s.get("OptValue11")).is_none_or(|_| on("OptValue11"));
        PlayOptions { expert_ai: on("OptValue9"), impossible: on("OptValue10"), wide_row }
    }

    pub fn read(dir: &Path) -> PlayOptions {
        read_ini(dir, SETTINGS_FILE).map(|ini| PlayOptions::from_ini(&ini)).unwrap_or_default()
    }
}

/// The unit types and items of an install whose files are read through `bytes_of` (a file's bytes
/// by its name at the install's top, None when it is missing): the tables `DtInstall::load` builds,
/// with the build's changes applied, and nothing else read (no maps, spells or texts). `build_dir`
/// is where the drain rule's exe is read from. The inference of a refused save's mod reads a mod's
/// tables this way (`hub::save_mod`), without building its folder.
pub fn read_tables(build_dir: &Path, bytes_of: &dyn Fn(&str) -> Option<Vec<u8>>) -> Result<(Vec<UnitDef>, Vec<ArtefactDef>), DtError> {
    let need = |name: &str| bytes_of(name).ok_or_else(|| DtError::Io { path: build_dir.join(name), source: std::io::ErrorKind::NotFound.into() });
    let global = Ini::from_cp1251(&need(GLOBAL_FILE)?);
    let mut options = GlobalOptions::from_ini(&global).value;
    options.build = build(build_dir, &global);
    let mut units = data::parse_units(&Ini::from_cp1251(&need(UNITS_FILE)?)).value;
    let mut artefacts = data::parse_artefacts(&Ini::from_cp1251(&need(ARTEFACTS_FILE)?)).value;
    data::apply_build(&mut units, &mut artefacts, options.build);
    Ok((units, artefacts))
}

/// All `*.DTm` files of the maps folder, sorted by name.
pub fn list_maps(dir: &Path) -> Result<Vec<MapEntry>, DtError> {
    let maps_dir = find(dir, MAPS_DIR)?;
    let mut maps = Vec::new();
    for entry in read_dir_overlaid(&maps_dir).map_err(io_err(&maps_dir))? {
        let path = entry.path();
        let is_map = path.extension().is_some_and(|e| e.to_string_lossy().eq_ignore_ascii_case(MAP_EXTENSION));
        if is_map && path.is_file() {
            let name = path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
            maps.push(MapEntry { name, path });
        }
    }
    maps.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(maps)
}

impl DtInstall {
    /// Load the unit, artefact and spell definitions and the global options from `dir`,
    /// and list its maps. Only a missing or unreadable file fails; values the readers had to
    /// ignore or entries they skipped (common in mods) are written to the log.
    pub fn load(dir: &Path) -> Result<DtInstall, DtError> {
        fn logged<T>(file: &str, loaded: data::Loaded<T>) -> T {
            for w in &loaded.warnings {
                crate::diag!("install: {file}: {w}");
            }
            loaded.value
        }
        let global = read_ini(dir, GLOBAL_FILE)?;
        let mut options = logged(GLOBAL_FILE, GlobalOptions::from_ini(&global));
        let settings = PlayOptions::read(dir);
        if settings.impossible {
            options.difficulty_factor = 100;
        }
        options.build = build(dir, &global);
        options.drain_rule = options.build.drain_rule();
        let units_ini = read_ini(dir, UNITS_FILE)?;
        let mut units = logged(UNITS_FILE, data::parse_units(&units_ini));
        let mut artefacts = logged(ARTEFACTS_FILE, data::parse_artefacts(&read_ini(dir, ARTEFACTS_FILE)?));
        data::apply_build(&mut units, &mut artefacts, options.build);
        Ok(DtInstall {
            dir: dir.to_path_buf(),
            units,
            unit_pictures: data::unit_picture_frames(&units_ini),
            artefacts,
            spells: logged(SPELLS_FILE, data::parse_spells(&read_ini(dir, SPELLS_FILE)?)),
            options,
            settings,
            maps: list_maps(dir)?,
            english: super::english::Dictionary::load(dir),
        })
    }

    /// The translation of the data in files with prefix `prefix` (`Eng`: the English loaded
    /// with the install; another language's read now), if there is one (Razdor's own).
    pub fn dictionary(&self, prefix: &str) -> Option<std::borrow::Cow<'_, super::english::Dictionary>> {
        if prefix.eq_ignore_ascii_case(super::english::ENGLISH) {
            return self.english.as_ref().map(std::borrow::Cow::Borrowed);
        }
        super::english::Dictionary::load_prefix(&self.dir, prefix).map(std::borrow::Cow::Owned)
    }

    /// Load the install named by `RAZDOR_DT_DIR`, or the active mod's merged folder over it
    /// (`hub::active_install_dir`; [`base_dir`] is the install itself).
    pub fn from_env() -> Result<DtInstall, DtError> {
        let Some(base) = located() else {
            let own = std::env::current_exe().ok().and_then(|e| e.parent().map(Path::to_path_buf));
            set_problem(own.map(|dir| Problem::NotInstall { missing: missing(&dir), dir }));
            return Err(DtError::NoInstallDir);
        };
        *BASE.lock().unwrap_or_else(|e| e.into_inner()) = Some(base.clone());
        // The game's own folder is checked before anything is read: a missing file is damage the
        // screen repairs from the archive, never a crash (`dt::integrity`).
        if let Err(files) = guard_game_files(&base) {
            crate::diag!("install: {} lacks {} game file(s)", base.display(), files.len());
            set_problem(Some(Problem::Missing { dir: base.clone(), files: files.clone() }));
            return Err(DtError::MissingGameFiles(files));
        }
        let dir = crate::hub::active_install_dir(&base);
        let loaded = DtInstall::load(&dir);
        match &loaded {
            Ok(dt) => crate::diag!("install loaded: {} units, {} items, {} spells, {} maps", dt.units.len(), dt.artefacts.len(), dt.spells.len(), dt.maps.len()),
            Err(e) => {
                crate::diag!("install failed to load: {e}");
                set_problem(Some(Problem::Load(e.to_string())));
            }
        }
        loaded
    }

    /// Unit type by `GlobalIndex`.
    pub fn unit(&self, id: u32) -> Option<&UnitDef> {
        self.units.iter().find(|u| u.id == id)
    }

    /// The frame of `Persones.ugs` / `Icons.ugs` showing unit type `id`
    /// ([`data::unit_picture_frames`]).
    pub fn unit_picture_frame(&self, id: u32) -> Option<usize> {
        self.unit_pictures.binary_search_by_key(&id, |&(i, _)| i).ok().map(|k| self.unit_pictures[k].1)
    }

    /// Artefact by `GlobalIndex`.
    pub fn artefact(&self, id: u32) -> Option<&ArtefactDef> {
        self.artefacts.iter().find(|a| a.id == id)
    }

    /// Spell by id (its 1-based section position).
    pub fn spell(&self, id: u32) -> Option<&SpellDef> {
        self.spells.iter().find(|s| s.id == id)
    }

    /// Map entry by file name without extension.
    pub fn map(&self, name: &str) -> Option<&MapEntry> {
        self.maps.iter().find(|m| m.name == name)
    }
}

/// Why no install could be used, for the player.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Problem {
    /// The program's folder is not an install: what it lacks.
    NotInstall { dir: PathBuf, missing: Vec<String> },
    /// The install was found but a file of it failed to load.
    Load(String),
    /// The Community Update install lacks files of the community's archive (`dt::integrity`): the
    /// folder and the paths. The screen offers the repair from the archive.
    Missing { dir: PathBuf, files: Vec<String> },
}

static PROBLEM: std::sync::Mutex<Option<Problem>> = std::sync::Mutex::new(None);

/// The install's own folder, as [`DtInstall::from_env`] found it (the base a mod is laid over).
static BASE: std::sync::Mutex<Option<PathBuf>> = std::sync::Mutex::new(None);

/// The base install's folder, as [`DtInstall::from_env`] last found it (`None` before that or
/// without an install). The game may read the active mod's folder instead.
pub fn base_dir() -> Option<PathBuf> {
    BASE.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

/// The folder [`begin_load`] found (`Some(None)`: none), taken once by the next [`DtInstall::from_env`],
/// so the start locates the install once (`locate` logs and may search the folders).
static LOCATED: std::sync::Mutex<Option<Option<PathBuf>>> = std::sync::Mutex::new(None);

/// The install's folder for a load: the one [`begin_load`] found, else found now. A folder found here starts
/// its conversion (`dt::stored`; a folder that is not Razdor's is never written), on a thread of its own so the
/// first start after an update is not held (the reads stay right while it runs: plain wins, a vanished plain
/// file reads its `.lz4`).
fn located() -> Option<PathBuf> {
    let taken = LOCATED.lock().unwrap_or_else(|e| e.into_inner()).take();
    match taken {
        Some(found) => found,
        None => {
            let found = locate();
            if let Some(base) = &found {
                super::stored::compress_owned_in_background(base);
            }
            found
        }
    }
}

/// The start's first step, before the art is read: finds the install and starts the conversion of its
/// game folder (`dt::stored`). Returns whether the load will wait for that conversion: a mod is active over
/// the folder ([`crate::hub::install_waits_for_conversion`]). The caller then reads the install on a thread
/// and keeps the window drawing meanwhile (`ui::prep_line`); otherwise the load is as it always was.
pub fn begin_load() -> bool {
    let found = locate();
    let waits = match &found {
        Some(base) => {
            *BASE.lock().unwrap_or_else(|e| e.into_inner()) = Some(base.clone());
            super::stored::compress_owned_in_background(base);
            crate::hub::local_dir().is_some_and(|local| crate::hub::install_waits_for_conversion(&local, base))
        }
        None => false,
    };
    *LOCATED.lock().unwrap_or_else(|e| e.into_inner()) = Some(found);
    waits
}

fn set_problem(why: Option<Problem>) {
    if let Ok(mut p) = PROBLEM.lock() {
        *p = why;
    }
}

/// The game files of the base install `base` that the community's archive has, Razdor reads
/// (`integrity::needed_to_play`) and the folder lacks (`Err` with their paths). A changed file is
/// logged and kept; a folder that is not a Community Update build is not checked (logged). A
/// broken manifest is logged and skipped.
pub fn guard_game_files(base: &Path) -> Result<(), Vec<String>> {
    match integrity::builtin() {
        Ok(manifest) => check_game_files(base, &manifest),
        Err(why) => {
            crate::diag!("install: {why}");
            Ok(())
        }
    }
}

/// [`guard_game_files`] with a given manifest.
pub fn check_game_files(base: &Path, manifest: &integrity::Manifest) -> Result<(), Vec<String>> {
    let report = integrity::check(base, manifest, false);
    if !report.community {
        crate::diag!("install: {} is not the Community Update build: its files are not checked", base.display());
        return Ok(());
    }
    for changed in &report.changed {
        crate::diag!("install: {changed} differs from the community archive (kept)");
    }
    // Razdor's own filter (the original checks no files): a missing file Razdor never reads
    // (`integrity::needed_to_play`) is logged and does not stop the game.
    let (needed, unneeded): (Vec<String>, Vec<String>) = report.missing.into_iter().partition(|path| integrity::needed_to_play(path));
    for path in &unneeded {
        crate::diag!("install: {path} is missing, and Razdor does not read it (not required)");
    }
    if needed.is_empty() {
        Ok(())
    } else {
        Err(needed)
    }
}

/// Why the last [`DtInstall::from_env`] found no install or could not load it.
pub fn problem() -> Option<Problem> {
    PROBLEM.lock().ok().and_then(|p| p.clone())
}

/// A Discord Times install: a folder holding the maps folder and the unit list.
pub fn is_install(dir: &Path) -> bool {
    dir.join(MAPS_DIR).is_dir() && dir.join(UNITS_FILE).is_file()
}

/// What an install needs and `dir` lacks, for the log.
pub fn why_not_install(dir: &Path) -> String {
    if !dir.is_dir() {
        return "no such folder".into();
    }
    format!("missing {}", missing(dir).join(", "))
}

/// The folder and file of an install that `dir` lacks.
pub fn missing(dir: &Path) -> Vec<String> {
    let mut missing = Vec::new();
    if !dir.join(MAPS_DIR).is_dir() {
        missing.push(format!("{MAPS_DIR}/"));
    }
    if !dir.join(UNITS_FILE).is_file() {
        missing.push(UNITS_FILE.to_string());
    }
    missing
}

/// The install's check ([`is_install`]) on the relative paths of an archive's listing, `/`
/// separated, with the archive's top folder already dropped: the maps folder holds something
/// and the unit list is there. Case-insensitive (the game comes from Windows).
pub fn listing_is_install<S: AsRef<str>>(paths: &[S]) -> bool {
    let maps = paths.iter().any(|p| p.as_ref().split_once('/').is_some_and(|(dir, rest)| dir.eq_ignore_ascii_case(MAPS_DIR) && !rest.is_empty()));
    maps && paths.iter().any(|p| p.as_ref().eq_ignore_ascii_case(UNITS_FILE))
}

/// Whether a relative path of an archive is one of the install's: inside the maps folder, or one
/// of the data files the loader reads (`Rus_*.ini`, `_Global.ini`). Case-insensitive. An archive
/// without the whole install but with some of these is a patch for it.
pub fn is_install_path(rel: &str) -> bool {
    let first = rel.split('/').next().unwrap_or_default();
    first.eq_ignore_ascii_case(MAPS_DIR)
        || [UNITS_FILE, ARTEFACTS_FILE, SPELLS_FILE, GLOBAL_FILE, SETTINGS_FILE].iter().any(|f| rel.eq_ignore_ascii_case(f))
}

/// Where Razdor remembers the install folder: `$RAZDOR_CONFIG_DIR`, else the platform's
/// config folder (`$XDG_CONFIG_HOME` or `~/.config` on Linux, `%APPDATA%` on Windows) +
/// `razdor`; the file `install` holds the path.
pub fn config_file() -> Option<PathBuf> {
    let dir = std::env::var_os("RAZDOR_CONFIG_DIR")
        .map(PathBuf::from)
        .or_else(crate::platform::config_dir)?;
    Some(dir.join("install"))
}

/// Folders searched for an install when none is set or remembered ([`crate::platform::install_roots`]).
pub fn search_roots() -> Vec<PathBuf> {
    crate::platform::install_roots()
}

/// The folder holding the running program, when it is an install: Razdor put into the game
/// folder next to `DiscordTimes.exe` plays that copy.
pub fn exe_dir() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let dir = exe.canonicalize().unwrap_or(exe).parent()?.to_path_buf();
    is_install(&dir).then_some(dir)
}

/// Remembers `dir` in the config file `config` (for the next start's lookup).
fn remember(config: Option<&Path>, dir: &Path) {
    if let Some(c) = config {
        let _ = c.parent().map(std::fs::create_dir_all);
        let _ = std::fs::write(c, dir.to_string_lossy().as_bytes());
    }
}

/// Set once a download of the game into Razdor's own folder has failed, was cancelled or was not
/// offered: from then on a player's own copy of the game may be used (see [`pick_install`]).
static PLAYER_COPY_ALLOWED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Lets a player's own copy of the game be used on the desktop (the download did not give a game).
pub fn allow_player_copy() {
    PLAYER_COPY_ALLOWED.store(true, std::sync::atomic::Ordering::SeqCst);
}

/// Whether [`allow_player_copy`] was called in this process.
pub fn player_copy_allowed() -> bool {
    PLAYER_COPY_ALLOWED.load(std::sync::atomic::Ordering::SeqCst)
}

/// The desktop's choice of install, as pure logic: `env` (`RAZDOR_DT_DIR`) when it is an install
/// (else `player()`, the old lookup); else `own` (Razdor's unpack folder) when it is an install, even
/// with files missing (the screen repairs or re-downloads it); else, only once `allowed`, `player()`;
/// else none. Razdor's own folder is downloaded into, so a player's copy is never used before the
/// download has been tried.
fn pick_install(
    env: Option<PathBuf>,
    own: Option<PathBuf>,
    allowed: bool,
    install: &dyn Fn(&Path) -> bool,
    usable: &dyn Fn(&Path) -> bool,
    player: &dyn Fn() -> Option<PathBuf>,
) -> Option<PathBuf> {
    if let Some(dir) = env {
        return if install(dir.as_path()) { Some(dir) } else { player() };
    }
    if let Some(dir) = own.filter(|d| usable(d.as_path())) {
        return Some(dir);
    }
    if !allowed {
        return None;
    }
    player()
}

/// The desktop lookup: [`pick_install`] with the real folders. A folder picked by `RAZDOR_DT_DIR` is
/// remembered as before.
fn desktop_lookup() -> Option<PathBuf> {
    let env = std::env::var_os(ENV_VAR).filter(|v| !v.is_empty()).map(PathBuf::from);
    let own = crate::platform::unpack_dir();
    let picked = pick_install(env.clone(), own, player_copy_allowed(), &is_install, &is_install, &|| locate_player(exe_dir()));
    if let (Some(env), Some(dir)) = (&env, &picked) {
        if env == dir {
            remember(config_file().as_deref(), dir);
        }
    }
    picked
}

/// The old lookup (phones, and the desktop's player copy): [`locate_with`] with the real environment,
/// config file and search folders.
fn locate_player(exe: Option<PathBuf>) -> Option<PathBuf> {
    locate_with(std::env::var_os(ENV_VAR), exe, config_file().as_deref(), &search_roots())
}

/// The install folder: `RAZDOR_DT_DIR` when set (also from a `.env` file, see
/// [`load_dotenv`]), else the program's own folder when it is an install, else the remembered
/// one, else the first install found under `roots` (3 levels deep, hidden folders skipped).
/// A folder found by the variable or the search is remembered in `config` for next time.
pub fn locate_with(
    env: Option<std::ffi::OsString>,
    exe: Option<PathBuf>,
    config: Option<&Path>,
    roots: &[PathBuf],
) -> Option<PathBuf> {
    if let Some(dir) = env.map(PathBuf::from) {
        if is_install(&dir) {
            remember(config, &dir);
            return Some(dir);
        }
        crate::diag!("install: {ENV_VAR}={} is not an install ({})", dir.display(), why_not_install(&dir));
    }
    if let Some(dir) = exe {
        return Some(dir);
    }
    let saved = config.and_then(|c| std::fs::read_to_string(c).ok()).map(|t| PathBuf::from(t.trim()));
    if let Some(dir) = saved {
        if is_install(&dir) {
            return Some(dir);
        }
        crate::diag!("install: the remembered {} is not an install ({})", dir.display(), why_not_install(&dir));
    }
    fn search(dir: &Path, depth: u32) -> Option<PathBuf> {
        if is_install(dir) {
            return Some(dir.to_path_buf());
        }
        if depth == 0 {
            return None;
        }
        let mut subdirs: Vec<PathBuf> = std::fs::read_dir(dir)
            .ok()?
            .flatten()
            .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
            .filter(|e| !e.file_name().to_string_lossy().starts_with('.'))
            .map(|e| e.path())
            .collect();
        subdirs.sort();
        subdirs.iter().find_map(|d| search(d, depth - 1))
    }
    let found = roots.iter().find_map(|r| search(r, 3))?;
    remember(config, &found);
    Some(found)
}

/// The install Razdor plays: on a desktop [`desktop_lookup`] (Razdor's own complete folder first, a
/// player's copy only after the download was tried), on phones the old lookup ([`locate_player`]).
pub fn locate() -> Option<PathBuf> {
    let exe = exe_dir();
    if exe.is_none() {
        if let Some(dir) = std::env::current_exe().ok().and_then(|e| e.parent().map(Path::to_path_buf)) {
            crate::diag!("install: the program's folder {} is not an install ({})", dir.display(), why_not_install(&dir));
        }
    }
    let found = if cfg!(any(target_os = "android", target_os = "ios")) { locate_player(exe) } else { desktop_lookup() };
    match &found {
        Some(dir) => crate::diag!("install: {}", dir.display()),
        None => crate::diag!("install: none found (set {ENV_VAR}, or put Razdor into the game folder)"),
    }
    found
}

/// Sets the variables of a `.env` file (`KEY=value` lines, `#` comments, optional quotes,
/// an optional `export `) that are not set already. Read from the current folder, then the
/// program's folder; the first file to set a variable wins. Call before anything reads them.
pub fn load_dotenv() {
    let mut files = vec![PathBuf::from(".env")];
    if let Some(dir) = std::env::current_exe().ok().and_then(|e| e.parent().map(Path::to_path_buf)) {
        files.push(dir.join(".env"));
    }
    for file in files {
        let Ok(text) = std::fs::read_to_string(&file) else { continue };
        crate::diag!(".env: {}", file.canonicalize().unwrap_or(file.clone()).display());
        for (key, value) in parse_dotenv(&text) {
            if std::env::var_os(&key).is_none() {
                crate::diag!("  {}", logged_env(&key, &value));
                std::env::set_var(key, value);
            } else {
                crate::diag!("  {key} already set, the file's value is not used");
            }
        }
    }
}

/// How a `.env` variable is written to the log: Razdor's own settings with their value, any
/// other key (a bot token, an API key the same file holds for other tools) by name only, so
/// a log a player shares never carries a secret.
fn logged_env(key: &str, value: &str) -> String {
    let secret = ["TOKEN", "KEY", "SECRET", "PASSWORD", "PASS"].iter().any(|w| key.to_ascii_uppercase().contains(w));
    if key.starts_with("RAZDOR_") && !secret {
        format!("{key}={value:?}")
    } else {
        format!("{key} set (value not logged)")
    }
}

/// The `KEY=value` pairs of a `.env` file's text.
pub fn parse_dotenv(text: &str) -> Vec<(String, String)> {
    text.lines()
        .filter_map(|line| {
            let line = line.trim();
            let line = line.strip_prefix("export ").unwrap_or(line);
            if line.starts_with('#') {
                return None;
            }
            let (key, value) = line.split_once('=')?;
            let key = key.trim();
            let value = value.trim();
            let value = [('"', '"'), ('\'', '\'')]
                .iter()
                .find_map(|&(a, b)| value.strip_prefix(a).and_then(|v| v.strip_suffix(b)))
                .unwrap_or(value);
            (!key.is_empty()).then(|| (key.to_string(), value.to_string()))
        })
        .collect()
}

/// Virtual address of the drain block the exe runs (0x484466): the Community 1.2 patch
/// jumps from here to its own drain (c2851a), and the original's block starts with an IMUL.
const DRAIN_VA: u64 = 0x0048_4466;
/// The first byte of a JMP rel32, the Community patch's jump at [`DRAIN_VA`].
const JMP_REL32: u8 = 0xE9;
/// A section the Community Update beta 1.2.1's exe carries and no other build's does.
const BETA_SECTIONS: [&[u8]; 2] = [b".f73", b".avg"];
/// The offsets of a PE file's headers: `coff` (the COFF header), `opt` (the optional header)
/// and `table` (the section table). `None` when `exe` is too short or is not a PE file.
fn pe_headers(exe: &[u8]) -> Option<(usize, usize, usize)> {
    let u16_at = |o: usize| Some(u16::from_le_bytes(exe.get(o..o + 2)?.try_into().ok()?));
    let u32_at = |o: usize| Some(u32::from_le_bytes(exe.get(o..o + 4)?.try_into().ok()?));
    if exe.get(0..2)? != b"MZ" {
        return None;
    }
    let pe = u32_at(0x3C)? as usize;
    if exe.get(pe..pe + 4)? != b"PE\0\0" {
        return None;
    }
    let coff = pe + 4;
    let opt_size = u16_at(coff + 16)? as usize;
    let opt = coff + 20;
    Some((coff, opt, opt + opt_size))
}

/// The file offset of virtual address `va` in a PE image, through its section table; `None`
/// when `exe` is not a PE file or `va` is not backed by file bytes.
pub fn pe_file_offset(exe: &[u8], va: u64) -> Option<usize> {
    let u16_at = |o: usize| Some(u16::from_le_bytes(exe.get(o..o + 2)?.try_into().ok()?));
    let u32_at = |o: usize| Some(u32::from_le_bytes(exe.get(o..o + 4)?.try_into().ok()?));
    let (coff, opt, table) = pe_headers(exe)?;
    let sections = u16_at(coff + 2)? as usize;
    let image_base = match u16_at(opt)? {
        0x10B => u64::from(u32_at(opt + 28)?),
        0x20B => u64::from_le_bytes(exe.get(opt + 24..opt + 32)?.try_into().ok()?),
        _ => return None,
    };
    let rva = va.checked_sub(image_base)?;
    for n in 0..sections {
        let s = table + n * 40;
        let virtual_size = u64::from(u32_at(s + 8)?);
        let virtual_address = u64::from(u32_at(s + 12)?);
        let raw_size = u64::from(u32_at(s + 16)?);
        let raw_pointer = u64::from(u32_at(s + 20)?);
        let Some(within) = rva.checked_sub(virtual_address) else { continue };
        if within < virtual_size && within < raw_size {
            return Some((raw_pointer + within) as usize);
        }
    }
    None
}

/// Which drain the exe runs, from its bytes: `E9` (the Community patch's jump) at the drain
/// block means Community, anything else the original's block. `None` when the bytes are not
/// a PE file with that address in it.
pub fn drain_rule_of_exe(exe: &[u8]) -> Option<DrainRule> {
    let at = pe_file_offset(exe, DRAIN_VA)?;
    let first = *exe.get(at)?;
    Some(if first == JMP_REL32 { DrainRule::Community } else { DrainRule::Old })
}

/// Whether `exe` is the Community Update beta 1.2.1: its section table carries a `.f73` or an
/// `.avg` section, which no other build's exe has. `false` when the bytes are not a PE file.
pub fn is_beta_exe(exe: &[u8]) -> bool {
    let Some((coff, _, table)) = pe_headers(exe) else { return false };
    let sections = exe.get(coff + 2..coff + 4).map_or(0, |b| u16::from_le_bytes([b[0], b[1]])) as usize;
    (0..sections).any(|n| {
        // The 8-byte name, padded with zeros; it ends at its first NUL.
        let s = table + n * 40;
        let name = exe.get(s..s + 8).map_or(&[][..], |n| {
            let end = n.iter().position(|&c| c == 0).unwrap_or(n.len());
            &n[..end]
        });
        BETA_SECTIONS.contains(&name)
    })
}

/// The battle rules of the install in `dir` (see [`Build`]): the build its exe is, by the
/// drain block (see [`drain_rule`]), and the beta 1.2.1 by a section it carries.
pub fn build(dir: &Path, global: &Ini) -> Build {
    let exe = read_exe(dir);
    let rule = exe.as_deref().and_then(drain_rule_of_exe).unwrap_or_else(|| drain_rule_of_ini(global));
    let b = match rule {
        DrainRule::Community => Build::Community12,
        DrainRule::Old => Build::OlderCommunity,
    };
    if exe.as_deref().is_some_and(is_beta_exe) { Build::CommunityBeta121 } else { b }
}

/// The drain rule of the install in `dir`: from its `DiscordTimes.exe` when there is one
/// (the exe's own code), else from `_Global.ini`: Community when it has `MinSpellLife`, the
/// original's rule otherwise.
pub fn drain_rule(dir: &Path, global: &Ini) -> DrainRule {
    if let Some(rule) = read_exe(dir).as_deref().and_then(drain_rule_of_exe) {
        return rule;
    }
    drain_rule_of_ini(global)
}

/// The install's `DiscordTimes.exe`, when there is a readable one.
fn read_exe(dir: &Path) -> Option<Vec<u8>> {
    std::fs::read(find(dir, EXE_FILE).ok()?).ok()
}

/// The drain the ini alone gives: Community when it has `MinSpellLife`, the original's otherwise.
fn drain_rule_of_ini(global: &Ini) -> DrainRule {
    let has_floor = global.section("GlobalOptions").is_some_and(|s| s.get("MinSpellLife").is_some());
    if has_floor { DrainRule::Community } else { DrainRule::Old }
}

#[cfg(test)]
mod tests {

    #[test]
    fn map_stem_strips_the_extension_whatever_its_case() {
        for name in ["a.DTm", "a.dtm", "a.Dtm", "a.DTM", "a.dTm", "a.DTm ", " a.DTm"] {
            assert_eq!(map_stem(name), "a", "{name:?}");
        }
        assert_eq!(map_stem("a"), "a");
        assert_eq!(map_stem("x.dtm.final.DTm"), "x.dtm.final");
        assert_eq!(map_stem("x.dtm.final"), "x.dtm.final");
        assert_eq!(map_stem("DTm"), "DTm");
        assert_eq!(map_stem(".DTm"), ".DTm", "no stem, so nothing to strip");
        assert_eq!(map_stem("Обучающий2.DTm"), "Обучающий2");
        assert_eq!(map_stem("Карта.тест"), "Карта.тест");
    }

    fn fake_install(dir: &Path) {
        std::fs::create_dir_all(dir.join(MAPS_DIR)).unwrap();
        std::fs::write(dir.join(UNITS_FILE), b"").unwrap();
    }

    fn pick_path(s: &str) -> PathBuf {
        PathBuf::from(s)
    }
    fn yes_path(_: &Path) -> bool {
        true
    }
    fn no_path(_: &Path) -> bool {
        false
    }
    fn player_copy() -> Option<PathBuf> {
        Some(pick_path("/player"))
    }
    fn no_player() -> Option<PathBuf> {
        None
    }

    #[test]
    fn the_env_install_wins_over_own_and_player() {
        let env_ok = |d: &Path| d == Path::new("/env");
        for allowed in [false, true] {
            let picked = pick_install(Some(pick_path("/env")), Some(pick_path("/own")), allowed, &env_ok, &yes_path, &player_copy);
            assert_eq!(picked, Some(pick_path("/env")), "allowed {allowed}");
        }
    }

    #[test]
    fn a_complete_own_folder_is_used_before_the_player_copy() {
        let own_ok = |d: &Path| d == Path::new("/own");
        for allowed in [false, true] {
            let picked = pick_install(None, Some(pick_path("/own")), allowed, &yes_path, &own_ok, &player_copy);
            assert_eq!(picked, Some(pick_path("/own")), "allowed {allowed}");
        }
    }

    #[test]
    fn a_broken_own_folder_is_still_used() {
        // An install with files missing: the screen repairs or re-downloads it, the player's copy is not tried.
        let own_install = |d: &Path| d == Path::new("/own");
        let picked = pick_install(None, Some(pick_path("/own")), false, &own_install, &own_install, &player_copy);
        assert_eq!(picked, Some(pick_path("/own")));
    }

    #[test]
    fn no_player_copy_before_the_download_fails() {
        // Own folder absent or broken, and the download not tried yet: nothing is picked.
        assert_eq!(pick_install(None, Some(pick_path("/own")), false, &yes_path, &no_path, &player_copy), None);
        assert_eq!(pick_install(None, None, false, &yes_path, &no_path, &player_copy), None);
    }

    #[test]
    fn the_player_copy_is_the_fallback_after_the_download_failed() {
        assert_eq!(pick_install(None, None, true, &yes_path, &no_path, &player_copy), Some(pick_path("/player")));
        assert_eq!(pick_install(None, Some(pick_path("/own")), true, &yes_path, &no_path, &player_copy), Some(pick_path("/player")));
        assert_eq!(pick_install(None, None, true, &yes_path, &no_path, &no_player), None);
    }

    #[test]
    fn a_broken_env_folder_keeps_the_old_lookup() {
        let picked = pick_install(Some(pick_path("/broken")), Some(pick_path("/own")), false, &no_path, &yes_path, &player_copy);
        assert_eq!(picked, Some(pick_path("/player")));
        assert_eq!(pick_install(Some(pick_path("/broken")), None, true, &no_path, &no_path, &no_player), None);
    }

    #[test]
    fn the_install_is_found_remembered_and_reused() {
        let tmp = std::env::temp_dir().join(format!("razdor-locate-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        let game = tmp.join("home/Games/Discord Times Community Update");
        fake_install(&game);
        let config = tmp.join("config/razdor/install");
        let roots = vec![tmp.join("home/Games"), tmp.join("home")];
        assert!(!is_install(&tmp));
        // Nothing set or remembered: the search finds it and remembers it.
        assert_eq!(locate_with(None, None, Some(&config), &roots), Some(game.clone()));
        assert_eq!(std::fs::read_to_string(&config).unwrap(), game.to_string_lossy());
        // Next time, without searching (no roots), the remembered folder.
        assert_eq!(locate_with(None, None, Some(&config), &[]), Some(game.clone()));
        // The variable wins and is remembered.
        let other = tmp.join("elsewhere/DT");
        fake_install(&other);
        assert_eq!(locate_with(Some(other.clone().into()), None, Some(&config), &[]), Some(other.clone()));
        assert_eq!(locate_with(None, None, Some(&config), &[]), Some(other.clone()));
        // The program's own folder beats the remembered one, and is not remembered.
        assert_eq!(locate_with(None, Some(game.clone()), Some(&config), &[]), Some(game.clone()));
        assert_eq!(locate_with(None, None, Some(&config), &[]), Some(other));
        // A variable pointing at no install is ignored; nothing anywhere gives None.
        let empty = tmp.join("nothing");
        std::fs::create_dir_all(&empty).unwrap();
        assert_eq!(locate_with(Some(empty.clone().into()), None, None, std::slice::from_ref(&empty)), None);
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn only_razdor_settings_are_logged_with_their_value() {
        assert_eq!(logged_env("RAZDOR_DT_DIR", "/games/dt"), "RAZDOR_DT_DIR=\"/games/dt\"");
        assert_eq!(logged_env("DISCORD_BOT_TOKEN", "abc"), "DISCORD_BOT_TOKEN set (value not logged)");
        assert_eq!(logged_env("OPENAI_API_KEY", "sk"), "OPENAI_API_KEY set (value not logged)");
        assert_eq!(logged_env("RAZDOR_UPDATE_TOKEN", "x"), "RAZDOR_UPDATE_TOKEN set (value not logged)");
    }

    #[test]
    fn dotenv_lines() {
        let text = "# install\nexport RAZDOR_DT_DIR=\"/home/a/Games/Discord Times\"\n\nA = 'b'\nC=d=e\nnot a pair\n=x\n";
        let pairs = parse_dotenv(text);
        let want = [("RAZDOR_DT_DIR", "/home/a/Games/Discord Times"), ("A", "b"), ("C", "d=e")];
        assert_eq!(pairs, want.map(|(k, v)| (k.to_string(), v.to_string())));
    }
    use super::*;
    use crate::dt::dtm::{Archetype, BuildingType, GameDate};

    #[test]
    fn play_options_read_as_the_original() {
        // 0x4b8974: on when the value reads 1, loosely; anything else, or nothing, is off.
        let ini = Ini::parse("[Options]\nOptValue9=1\nOptValue10= 1 \nOptValue11=1x\n");
        assert_eq!(PlayOptions::from_ini(&ini), PlayOptions { expert_ai: true, impossible: true, wide_row: true });
        let ini = Ini::parse("[Options]\nOptValue9=01\nOptValue10=2\nOptValue11=on\n");
        assert_eq!(PlayOptions::from_ini(&ini), PlayOptions { expert_ai: true, impossible: false, wide_row: false });
        assert_eq!(PlayOptions::from_ini(&Ini::default()), PlayOptions::default());
        // Razdor's wide row default: with no OptValue11 the row is wide.
        assert_eq!(PlayOptions::default(), PlayOptions { expert_ai: false, impossible: false, wide_row: true });
        assert!(PlayOptions::from_ini(&Ini::parse("[Options]\nOptValue9=1\n")).wide_row);
        assert!(!PlayOptions::from_ini(&Ini::parse("[Options]\nOptValue11=0\n")).wide_row);
    }

    #[test]
    fn missing_dir_is_an_io_error() {
        let err = DtInstall::load(Path::new("/nonexistent/razdor-dt")).unwrap_err();
        assert!(matches!(err, DtError::Io { .. }), "{err}");
    }

    #[test]
    fn a_missing_data_file_is_an_error_not_a_panic() {
        let dir = std::env::temp_dir().join(format!("razdor-install-missing-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join(MAPS_DIR)).unwrap();
        for f in [GLOBAL_FILE, ARTEFACTS_FILE, SPELLS_FILE] {
            std::fs::write(dir.join(f), b"").unwrap();
        }
        // Units.ini is gone (a quarantined file): the install does not load, and the error names it.
        let err = DtInstall::load(&dir).unwrap_err();
        assert!(matches!(&err, DtError::Io { path, .. } if path.ends_with(UNITS_FILE)), "{err}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A Community Update folder for the guard's tests: the files of `GUARD_FILES` except `omit`,
    /// and the manifest of all of them. Ten files, so a folder without two still counts as the
    /// community's.
    const GUARD_FILES: &[(&str, &[u8])] = &[
        ("DiscordTimes.exe", b"MZ community exe"),
        ("_Global.ini", b"[Global]\r\n"),
        ("Rus_Units.ini", b"[Units]\r\n"),
        ("Maps_Rus/a.DTm", b"map a"),
        ("Graphics/knight.lit", b"picture"),
        ("Graphics/knight2.lit", b"picture 2"),
        ("Graphics/knight3.lit", b"picture 3"),
        ("Дополнительные файлы/Блокноты с ID/Армия.txt", b"unit ids"),
        ("Help/Документация.doc", b"help"),
        ("License.txt", b"license"),
        ("Sounds/help.ico", b"icon copy"),
    ];

    fn guard_folder(name: &str, omit: &[&str]) -> (PathBuf, integrity::Manifest) {
        let dir = std::env::temp_dir().join(format!("razdor-guard-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        for (path, bytes) in GUARD_FILES {
            if omit.contains(path) {
                continue;
            }
            let p = dir.join(path);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(&p, bytes).unwrap();
        }
        let manifest = integrity::Manifest {
            archive: integrity::ArchiveInfo { name: "game.zip".into(), size: 0, sha256: "0".repeat(64), top: "Discord Times Community Update".into() },
            files: GUARD_FILES
                .iter()
                .map(|(path, bytes)| integrity::FileEntry { path: path.to_string(), size: bytes.len() as u64, sha256: crate::update::sha256_hex(bytes) })
                .collect(),
        };
        (dir, manifest)
    }

    #[test]
    fn a_community_folder_without_the_notepads_and_the_exe_still_plays() {
        let notepad = "Дополнительные файлы/Блокноты с ID/Армия.txt";
        let (dir, m) = guard_folder("no-notepads", &[notepad, "DiscordTimes.exe"]);
        let report = integrity::check(&dir, &m, false);
        assert!(report.community, "still the community's folder by its sizes: {report:?}");
        assert!(check_game_files(&dir, &m).is_ok(), "nothing Razdor reads is missing");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_community_folder_without_a_nested_icon_still_plays() {
        let (dir, m) = guard_folder("no-nested-icon", &["Sounds/help.ico"]);
        assert!(integrity::check(&dir, &m, false).community, "still the community's folder by its sizes");
        assert!(check_game_files(&dir, &m).is_ok(), "a nested icon is never read by the game");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_missing_needed_file_is_the_only_one_listed() {
        let notepad = "Дополнительные файлы/Блокноты с ID/Армия.txt";
        let (dir, m) = guard_folder("needed", &["Graphics/knight2.lit", notepad, "DiscordTimes.exe"]);
        assert_eq!(check_game_files(&dir, &m), Err(vec!["Graphics/knight2.lit".to_string()]));
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn install() -> Option<DtInstall> {
        let dir = std::env::var_os(ENV_VAR)?;
        let mut dt = DtInstall::load(Path::new(&dir)).expect("install loads");
        // The shipped maps only: translated copies made by razdor-translate are left out.
        dt.maps.retain(|m| !crate::translate::job::is_translated_file(&m.name));
        Some(dt)
    }

    #[test]
    fn real_data_definitions() {
        let Some(dt) = install() else { return };
        assert_eq!(dt.units.len(), 102);
        assert_eq!(dt.artefacts.len(), 167);
        // 34 `[Spell]` sections, the last being the empty editor template.
        assert_eq!(dt.spells.len(), 33);
        assert!(dt.spells.iter().enumerate().all(|(i, s)| s.id == i as u32 + 1));
        assert!(dt.spells.iter().all(|s| s.school.is_some() && s.target.is_some()));
        let ids: Vec<u32> = dt.units.iter().map(|u| u.id).collect();
        assert_eq!(ids, (1..=102).collect::<Vec<_>>());
        // Hero classes (mechanics.md 7).
        let knight = dt.unit(1).unwrap();
        assert_eq!((knight.hits, knight.attack_blow, knight.defence_blow, knight.defence_shot), (80, 45, 15, 10));
        assert_eq!((knight.initiative, knight.manevres, knight.cost, knight.level_multiplier), (9, 1, 280, 150));
        let mage = dt.unit(2).unwrap();
        assert_eq!((mage.hits, mage.magic_power, mage.manevres), (50, 25, 2));
        assert_eq!(mage.magic, Some(data::MagicSchool::Elemental));
        assert_eq!(mage.magic_direction, Some(data::MagicDirection::ToEnemy));
        let ranger = dt.unit(3).unwrap();
        assert_eq!((ranger.hits, ranger.attack_shot, ranger.regen, ranger.manevres), (65, 30, 5, 2));
        // Every upgrade target resolves to a unit.
        let ups: Vec<_> = dt.units.iter().flat_map(|u| &u.upgrades).collect();
        assert_eq!(ups.len(), 40 + 12 + 4);
        assert!(ups.iter().all(|u| u.target.is_some()), "unresolved upgrade");
        // Vanilla data uses only vanilla bonuses.
        assert!(dt.units.iter().filter_map(|u| u.bonus.as_ref()).all(|b| b.vanilla_index().is_some()));
        assert_eq!(dt.units.iter().filter(|u| u.bonus.is_some()).count(), 59);
        assert_eq!(dt.units.iter().filter(|u| u.nature == data::Nature::Undead).count(), 23);
        assert!(dt.units.iter().all(|u| u.extra.is_empty()), "unknown unit keys");
        // Artefacts.
        let aids: Vec<u32> = dt.artefacts.iter().map(|a| a.id).collect();
        assert!(aids.windows(2).all(|w| w[0] < w[1]));
        assert_eq!(dt.artefacts.iter().filter(|a| a.kind == data::ArtefactType::Potion).count(), 8);
        assert_eq!(dt.artefacts.iter().filter(|a| a.kind == data::ArtefactType::Item).count(), 27);
        assert!(dt.artefacts.iter().all(|a| a.extra.is_empty()), "unknown artefact keys");
        // Commented-out lines are keys like any other to the reader (`//Effect1`); they never
        // match.
        assert!(dt.spells.iter().flat_map(|s| s.extra.keys()).all(|k| k.starts_with("//")), "unknown spell keys");
        // Global options match the documented vanilla values; only the misspelled key is extra.
        let o = &dt.options;
        let d = GlobalOptions::default();
        // The player's settings turn on "impossible difficulty" (OptValue10=1): F = 100.
        assert_eq!(o.difficulty_factor, 100);
        let same = GlobalOptions { ai_targets: d.ai_targets.clone(), army_generation: vec![], extra: d.extra.clone(), difficulty_factor: d.difficulty_factor, drain_rule: d.drain_rule, ..o.clone() };
        assert_eq!(same, d);
        assert_eq!(o.extra.keys().collect::<Vec<_>>(), ["MixHealingTarget"]);
        assert_eq!(o.ai_targets.min_attack_army, Some([1, 1, 100, 50, 50]));
        assert_eq!(o.ai_targets.min_healing, None);
        assert_eq!(o.army_generation.len(), 8);
    }

    #[test]
    fn real_maps_offer_the_classes_with_a_start_cell() {
        let Some(dt) = install() else { return };
        // Of the shipped maps only Устье Трейна leaves a class without a start cell: its
        // archmage, though that preset still names a start building and a troop. The original
        // greys his portrait and opens the window on the knight (checked live under Wine).
        let mut short: Vec<(String, [bool; 3])> = Vec::new();
        for m in &dt.maps {
            let h = m.load().expect("map loads").header;
            assert!(h.first_offered_class().is_some(), "{}: no class offered", m.name);
            if h.offered_classes() != [true; 3] {
                short.push((m.name.clone(), h.offered_classes()));
            }
        }
        assert_eq!(short.len(), 1, "{short:?}");
        assert!(short[0].0.starts_with("Устье"), "{short:?}");
        assert_eq!(short[0].1, [true, false, true]);
    }

    #[test]
    fn real_maps_parse_and_roundtrip() {
        let Some(dt) = install() else { return };
        assert_eq!(dt.maps.len(), 15);
        for m in &dt.maps {
            let bytes = std::fs::read(&m.path).unwrap();
            let payload = crate::dt::container::decode(&bytes).unwrap_or_else(|e| panic!("{}: {e}", m.name)).payload;
            let s = Scenario::parse_payload(&payload).unwrap_or_else(|e| panic!("{}: {e}", m.name));
            assert!(s.to_payload() == payload, "{}: payload does not roundtrip", m.name);
            assert_eq!(s.terrain.len(), (s.width() * s.height()) as usize);
            assert!(s.terrain.iter().all(|c| *c < 16), "{}", m.name);
            assert!(s.armies.iter().enumerate().all(|(i, a)| a.id as usize == i + 1), "{}", m.name);
            assert!(s.points.iter().enumerate().all(|(i, p)| p.id as usize == i + 1), "{}", m.name);
            assert!(s.buildings.iter().all(|b| b.building_type().is_some()), "{}", m.name);
            assert!(s.events.iter().all(|e| e.kind().is_some()), "{}", m.name);
            for a in &s.armies {
                assert!(a.troops().all(|t| dt.unit(t.unit as u32).is_some()), "{}", m.name);
            }
        }
    }

    #[test]
    fn real_map_spot_checks() {
        let Some(dt) = install() else { return };
        let load = |prefix: &str| {
            let m = dt.maps.iter().find(|m| m.name.starts_with(prefix)).expect("map present");
            m.load().unwrap()
        };
        // The reference map of the gameplay video.
        let rk3 = load("РК3");
        assert_eq!((rk3.width(), rk3.height()), (200, 200));
        assert_eq!(rk3.header.start_date(), GameDate { year: 1204, month: 5, day: 20, hour: 9, minute: 0 });
        assert_eq!((rk3.buildings.len(), rk3.armies.len(), rk3.points.len(), rk3.events.len()), (147, 26, 23, 63));
        assert_eq!(rk3.objects.len(), 15783);
        assert_eq!(rk3.named_characters.iter().map(|n| n.unit).collect::<Vec<_>>(), [74, 72, 42, 39, 15, 11, 70]);
        assert_eq!((rk3.header.victory_event, rk3.header.defeat_event, rk3.header.scenario_kind), (32, 35, 2));
        assert_eq!(rk3.header.relations, [[3, 2, 1, -2], [2, 3, 1, -2], [1, 1, 3, 1], [-2, -2, 1, 3]]);
        assert_eq!(rk3.header.carry_over, [1; 7]);
        assert_eq!((rk3.header.hero(Archetype::Knight).x, rk3.header.hero(Archetype::Knight).y), (9, 198));
        assert!(rk3.scenario_picture.is_none());
        let count = |t: BuildingType| rk3.buildings.iter().filter(|b| b.building_type() == Some(t)).count();
        assert_eq!((count(BuildingType::Village), count(BuildingType::StoneBridge), count(BuildingType::Castle)), (39, 31, 22));
        assert_eq!((count(BuildingType::Ruins), count(BuildingType::Town), count(BuildingType::Market)), (18, 2, 2));
        let b1 = &rk3.buildings[0];
        assert_eq!(b1.building_type(), Some(BuildingType::Castle));
        assert_eq!((b1.x, b1.y, b1.size_x, b1.size_y, b1.gold_per_day, b1.gold_max), (52, 15, 4, 4, 55, 325));
        assert_eq!((b1.owner(), b1.faction, b1.garrison_extra_defence, b1.relations), (Some(7), 3, 11, [1, 1, 3, 1]));
        assert_eq!(b1.garrison.iter().filter(|t| !t.is_empty()).count(), 5);
        let b2 = &rk3.buildings[1];
        assert_eq!((b2.building_type(), b2.mana_per_day, b2.mana_max, b2.owner()), (Some(BuildingType::Village), 75, 180, None));
        let a1 = &rk3.armies[0];
        assert_eq!((a1.x, a1.y, a1.model, a1.home_building, a1.leader_unit), (62, 145, 7, 60, 72));
        assert_eq!((a1.gold_income, a1.aggression, a1.patrol_radius, a1.named_character), (1200, -20, 10, 2));
        assert_eq!((a1.tactical_cost_1, a1.tactical_cost_2, a1.unknown_80), (7102, 9174, 144));
        let e1 = &rk3.events[0];
        assert_eq!((e1.kind, e1.start_time, e1.repeat, e1.duration, e1.once), (1, 624_354_300, 1440, 1440, 1));
        assert_eq!(e1.results.light_lanterns, [1, 0, 0, 0]);
        let terrain_count = |c: u8| rk3.terrain.iter().filter(|t| **t == c).count();
        assert_eq!((terrain_count(6), terrain_count(4), terrain_count(0)), (21938, 1923, 2674));

        let rk1 = load("РК1");
        assert_eq!((rk1.width(), rk1.buildings.len(), rk1.armies.len(), rk1.points.len(), rk1.events.len()), (50, 12, 15, 24, 54));
        assert_eq!(rk1.header.start_time, 624_296_700);
        assert_eq!(rk1.scenario_picture.as_ref().map(Vec::len), Some(59152));
        assert!(rk1.scenario_picture.as_ref().unwrap().starts_with(b"LIT\0"));

        // All maps: sizes, section counts and embedded pictures.
        let stats: Vec<(u32, usize, usize, usize, usize, usize)> = dt
            .maps
            .iter()
            .map(|m| {
                let s = m.load().unwrap();
                (s.width(), s.buildings.len(), s.armies.len(), s.points.len(), s.events.len(), s.objects.len())
            })
            .collect();
        assert_eq!(stats.iter().map(|s| s.1).sum::<usize>(), 1082);
        assert_eq!(stats.iter().map(|s| s.2).sum::<usize>(), 403);
        assert_eq!(stats.iter().filter(|s| s.0 == 200).count(), 6);
        assert_eq!(stats.iter().map(|s| s.4).sum::<usize>(), 1300);
        let pictures: usize = dt.maps.iter().map(|m| m.load().unwrap().events.iter().filter(|e| e.custom_picture.is_some()).count()).sum();
        assert_eq!(pictures, 1);
    }

    /// РК6's «Карта окрестностей» (event 6) has the only event picture of the shipped maps:
    /// a 128 × 128 map drawn as ARGB4444 (0x4d1693). Read so, it is a mostly opaque green and
    /// brown map; read as RGB565 it was orange noise (a player's report).
    #[test]
    fn rk6_the_neighbourhood_map_decodes_as_argb4444() {
        let Some(dt) = install() else { return };
        let Some(m) = dt.maps.iter().find(|m| m.name.starts_with("РК6")) else { return };
        let s = m.load().unwrap();
        let (id, e) = s.events.iter().enumerate().find(|(_, e)| e.custom_picture.is_some()).unwrap();
        assert_eq!(id + 1, 6);
        assert!(e.title.starts_with("Карта окрестностей"), "{}", e.title);
        let (w, h, rgba) = crate::dt::dtm::event_picture_rgba(e.custom_picture.as_ref().unwrap()).unwrap();
        assert_eq!((w, h, rgba.len()), (128, 128, 128 * 128 * 4));
        let px: Vec<&[u8]> = rgba.chunks_exact(4).collect();
        let opaque = px.iter().filter(|p| p[3] >= 230).count();
        assert!(opaque * 10 >= px.len() * 9, "mostly opaque: {opaque}");
        // A map of land: green above red on average, and neighbours alike (no noise).
        let mean = |c: usize| px.iter().map(|p| p[c] as f64).sum::<f64>() / px.len() as f64;
        assert!(mean(1) > mean(0), "green {} red {}", mean(1), mean(0));
        let jump: f64 = px.windows(2).map(|q| (q[0][1] as f64 - q[1][1] as f64).abs()).sum::<f64>() / px.len() as f64;
        // ARGB4444 gives 21.9 (a map with roads and marks), RGB565 59.6.
        assert!(jump < 35.0, "smooth: {jump}");
    }

    /// A tiny PE32 file: one section at VA 0x84000 (so the drain block at 0x484466 is at file
    /// offset 0x866), with `byte` there. `raw` is the section's raw size.
    ///
    /// The file offset of the section table: PE at 0x40, the COFF header at 0x44 (20 bytes),
    /// then the optional header of `0xE0` bytes.
    const SECTION_TABLE: usize = 0x44 + 20 + 0xE0;

    fn synthetic_exe(byte: u8, raw: u32) -> Vec<u8> {
        named_exe(byte, raw, b".text\0\0\0")
    }

    /// [`synthetic_exe`] with the section's 8-byte name as the beta exe spells it.
    fn named_exe(byte: u8, raw: u32, section: &[u8; 8]) -> Vec<u8> {
        let mut e = vec![0u8; 0x1400];
        e[0..2].copy_from_slice(b"MZ");
        e[0x3C..0x40].copy_from_slice(&0x40u32.to_le_bytes());
        e[0x40..0x44].copy_from_slice(b"PE\0\0");
        e[0x46..0x48].copy_from_slice(&1u16.to_le_bytes()); // NumberOfSections
        e[0x54..0x56].copy_from_slice(&0xE0u16.to_le_bytes()); // SizeOfOptionalHeader
        e[0x58..0x5A].copy_from_slice(&0x10Bu16.to_le_bytes()); // PE32
        e[0x74..0x78].copy_from_slice(&0x0040_0000u32.to_le_bytes()); // ImageBase
        let s = SECTION_TABLE;
        e[s..s + 8].copy_from_slice(section); // Name
        e[s + 8..s + 12].copy_from_slice(&0x1000u32.to_le_bytes()); // VirtualSize
        e[s + 12..s + 16].copy_from_slice(&0x84000u32.to_le_bytes()); // VirtualAddress
        e[s + 16..s + 20].copy_from_slice(&raw.to_le_bytes()); // SizeOfRawData
        e[s + 20..s + 24].copy_from_slice(&0x400u32.to_le_bytes()); // PointerToRawData
        e[0x866] = byte;
        e
    }

    #[test]
    fn the_drain_block_is_found_through_the_section_table() {
        use super::super::data::DrainRule::{Community, Old};
        assert_eq!(pe_file_offset(&synthetic_exe(0, 0x1000), DRAIN_VA), Some(0x866));
        assert_eq!(drain_rule_of_exe(&synthetic_exe(JMP_REL32, 0x1000)), Some(Community));
        assert_eq!(drain_rule_of_exe(&synthetic_exe(0x69, 0x1000)), Some(Old), "the original's IMUL");
        assert_eq!(drain_rule_of_exe(&synthetic_exe(0x90, 0x1000)), Some(Old), "anything but E9");
        assert_eq!(drain_rule_of_exe(&synthetic_exe(JMP_REL32, 0x100)), None, "past the raw data");
        assert_eq!(drain_rule_of_exe(b"MZ not a pe"), None);
        let mut other = synthetic_exe(JMP_REL32, 0x1000);
        other[0x74..0x78].copy_from_slice(&0x0010_0000u32.to_le_bytes());
        assert_eq!(drain_rule_of_exe(&other), None, "the address below the image base");
    }

    #[test]
    fn the_drain_rule_falls_back_to_the_floor_key_without_an_exe() {
        use super::super::data::DrainRule::{Community, Old};
        let dir = std::env::temp_dir().join(format!("razdor-drain-rule-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let with_floor = Ini::parse("[GlobalOptions]\nMinSpellLife=15\n");
        let without = Ini::parse("[GlobalOptions]\nDecSpellLife=2\n");
        assert_eq!(drain_rule(&dir, &with_floor), Community);
        assert_eq!(drain_rule(&dir, &without), Old);
        // An exe decides when it is there, whatever the ini says.
        std::fs::write(dir.join(EXE_FILE), synthetic_exe(0x69, 0x1000)).unwrap();
        assert_eq!(drain_rule(&dir, &with_floor), Old);
        std::fs::write(dir.join(EXE_FILE), synthetic_exe(JMP_REL32, 0x1000)).unwrap();
        assert_eq!(drain_rule(&dir, &without), Community);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_build_follows_the_drain_block() {
        use super::super::data::Build::{Community12, CommunityBeta121, OlderCommunity};
        let dir = std::env::temp_dir().join(format!("razdor-build-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let with_floor = Ini::parse("[GlobalOptions]\nMinSpellLife=15\n");
        let without = Ini::parse("[GlobalOptions]\nDecSpellLife=2\n");
        assert_eq!(build(&dir, &with_floor), Community12);
        assert_eq!(build(&dir, &without), OlderCommunity);
        // The exe decides: the original's IMUL at the drain block is the older build.
        std::fs::write(dir.join(EXE_FILE), synthetic_exe(0x69, 0x1000)).unwrap();
        assert_eq!(build(&dir, &with_floor), OlderCommunity);
        std::fs::write(dir.join(EXE_FILE), synthetic_exe(JMP_REL32, 0x1000)).unwrap();
        assert_eq!(build(&dir, &without), Community12);
        // The beta's own section decides on top of the drain block: E9 + `.f73` or `.avg`.
        std::fs::write(dir.join(EXE_FILE), named_exe(JMP_REL32, 0x1000, b".f73\0\0\0\0")).unwrap();
        assert_eq!(build(&dir, &with_floor), CommunityBeta121);
        std::fs::write(dir.join(EXE_FILE), named_exe(JMP_REL32, 0x1000, b".avg\0\0\0\0")).unwrap();
        assert_eq!(build(&dir, &without), CommunityBeta121);
        assert_eq!(OlderCommunity.drain_rule(), DrainRule::Old);
        assert_eq!(Community12.drain_rule(), DrainRule::Community);
        assert_eq!(CommunityBeta121.drain_rule(), DrainRule::Community);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_beta_exe_is_the_one_with_a_f73_or_avg_section() {
        assert!(is_beta_exe(&named_exe(JMP_REL32, 0x1000, b".f73\0\0\0\0")));
        assert!(is_beta_exe(&named_exe(0x69, 0x1000, b".avg\0\0\0\0")));
        assert!(!is_beta_exe(&synthetic_exe(JMP_REL32, 0x1000)), "a plain .text");
        assert!(!is_beta_exe(&named_exe(JMP_REL32, 0x1000, b".f7\0\0\0\0\0")), "no other name");
        // Not a PE file, and nothing at all: false, not a panic.
        assert!(!is_beta_exe(b""));
        assert!(!is_beta_exe(b"MZ not a pe"));
        assert!(!is_beta_exe(&[0x55, 0xAA, 0x13, 0x37, 0x99, 0x01, 0xFE]));
        // The name sits in the section table, which may be past the file's end: still false.
        let mut short = named_exe(JMP_REL32, 0x1000, b".f73\0\0\0\0");
        short.truncate(0x60);
        assert!(!is_beta_exe(&short), "the table is past the end");
    }

    #[test]
    fn the_real_community_exe_runs_the_community_drain() {
        let Some(dir) = super::locate() else { return };
        let Ok(exe) = std::fs::read(dir.join(EXE_FILE)) else { return };
        // The Community 1.2 exe jumps from the block; an exe without the patch does not.
        assert_eq!(drain_rule_of_exe(&exe), Some(super::DrainRule::Community));
    }
}

/// The Community Update Evolution Mod's install (`RAZDOR_EVO_DIR`); skipped without it. Numbers
/// only: its texts and maps are the player's, read at runtime and never asserted.
#[cfg(test)]
pub(crate) mod evolution_mod {
    use super::*;

    /// The mod's install, its translated copies left out; `None` without `RAZDOR_EVO_DIR`.
    pub(crate) fn evo_install() -> Option<DtInstall> {
        let dir = std::env::var_os("RAZDOR_EVO_DIR")?;
        let mut dt = DtInstall::load(Path::new(&dir)).expect("mod install loads");
        dt.maps.retain(|m| !crate::translate::job::is_translated_file(&m.name));
        Some(dt)
    }

    #[test]
    fn evo_install_runs_the_older_build() {
        let Some(dt) = evo_install() else { return };
        assert_eq!(dt.options.build, Build::OlderCommunity);
        assert_eq!(dt.options.drain_rule, DrainRule::Old);
        // The older token table has none of these; its per-type fields are not read.
        let lacking = [data::Bonus::Assault, data::Bonus::EternalGift, data::Bonus::FateGift, data::Bonus::Flying, data::Bonus::NoHeal, data::Bonus::PreventiveStrike];
        assert!(dt.units.iter().all(|u| u.bonus.as_ref().is_none_or(|b| !lacking.contains(b))));
        assert!(dt.units.iter().all(|u| u.evasion.is_none() && u.mana_drain.is_none() && u.min_magic_power.is_none()));
    }

    #[test]
    fn evo_data_definitions() {
        let Some(dt) = evo_install() else { return };
        let dir = dt.dir.clone();
        // Every file loads with no value ignored and no entry skipped.
        let parsed = [
            ("units", data::parse_units(&read_ini(&dir, UNITS_FILE).unwrap()).warnings),
            ("items", data::parse_artefacts(&read_ini(&dir, ARTEFACTS_FILE).unwrap()).warnings),
            ("spells", data::parse_spells(&read_ini(&dir, SPELLS_FILE).unwrap()).warnings),
            ("globals", GlobalOptions::from_ini(&read_ini(&dir, GLOBAL_FILE).unwrap()).warnings),
        ];
        for (file, warnings) in &parsed {
            assert!(warnings.is_empty(), "{file}: {warnings:?}");
        }
        // Counts: 161 unit types, 192 items; spells are the 40 sections before the empty
        // editor template (the template is the 41st `[Заклинание]`, its id unused).
        assert_eq!(dt.units.len(), 161);
        assert_eq!(dt.artefacts.len(), 192);
        assert_eq!(dt.spells.len(), 40);
        assert!(dt.spells.iter().enumerate().all(|(i, s)| s.id == i as u32 + 1));
        assert!(dt.units.iter().enumerate().all(|(i, u)| u.id == i as u32 + 1));
        // No unit, item or spell names a missing id.
        let units: std::collections::HashSet<u32> = dt.units.iter().map(|u| u.id).collect();
        assert!(dt.units.iter().flat_map(|u| &u.upgrades).all(|u| u.target.is_some_and(|t| units.contains(&t))), "unresolved upgrade");
        assert!(dt.options.army_generation.iter().flat_map(|(_, ids)| ids).all(|id| units.contains(id)), "army names a missing unit");
        assert!(dt.units.iter().all(|u| u.bonus.as_ref().is_none_or(|b| b.vanilla_index().is_some())), "community bonus");
        assert!(dt.artefacts.iter().all(|a| a.bonus.as_ref().is_none_or(|b| b.vanilla_index().is_some())), "community bonus");
        assert_eq!(dt.options.army_generation.len(), 8);
        assert_eq!(dt.options.extra.keys().collect::<Vec<_>>(), ["MixHealingTarget"]);
    }
}
