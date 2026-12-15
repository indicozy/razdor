//! Case-insensitive lookups in a folder without a `read_dir` scan each time. The listing of a folder
//! is kept while the folder is unchanged, so a name is looked up in memory.

use std::collections::HashMap;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant, SystemTime};

/// A listing is reused for this long at most: some file systems do not update a folder's mtime.
const MAX_AGE: Duration = Duration::from_secs(5);

/// The mtime must be this old when the folder is listed, else two changes within one tick could
/// leave the same mtime after a listing.
const SETTLED: Duration = Duration::from_secs(2);

/// One folder's entries: the mtime and the time of its listing, and the paths by lowercase name in
/// `read_dir` order.
struct Listing {
    mtime: SystemTime,
    listed: Instant,
    names: HashMap<String, Vec<PathBuf>>,
}

static CACHE: Mutex<Option<HashMap<PathBuf, Listing>>> = Mutex::new(None);

/// The folders listed, for the tests: each listing adds its folder.
#[cfg(test)]
static LISTED: Mutex<Vec<PathBuf>> = Mutex::new(Vec::new());

/// The first entry of `dir` named `name` (ignoring case) that `ok` accepts. A missing folder is an
/// error. When every cached match fails `ok`, the folder is listed again once.
pub fn find(dir: &Path, name: &str, ok: impl Fn(&Path) -> bool) -> io::Result<Option<PathBuf>> {
    let key = name.to_ascii_lowercase();
    let mtime = std::fs::metadata(dir)?.modified().ok();
    if let Some(cached) = cached_matches(dir, mtime, &key) {
        if let Some(path) = cached.iter().find(|p| ok(p.as_path())) {
            return Ok(Some(path.clone()));
        }
        if cached.is_empty() {
            return Ok(None);
        }
    }
    let listed = list(dir, mtime, &key)?;
    Ok(listed.iter().find(|p| ok(p.as_path())).cloned())
}

/// The cached paths named `key` in `dir`, when the listing is still good for this mtime.
fn cached_matches(dir: &Path, mtime: Option<SystemTime>, key: &str) -> Option<Vec<PathBuf>> {
    let mtime = mtime?;
    let cache = CACHE.lock().unwrap_or_else(|e| e.into_inner());
    let listing = cache.as_ref()?.get(dir)?;
    let fresh = listing.mtime == mtime && listing.listed.elapsed() < MAX_AGE;
    fresh.then(|| listing.names.get(key).cloned().unwrap_or_default())
}

/// Lists `dir` from the disk (no lock held) and keeps the listing if its mtime is settled.
fn list(dir: &Path, mtime: Option<SystemTime>, key: &str) -> io::Result<Vec<PathBuf>> {
    #[cfg(test)]
    LISTED.lock().unwrap_or_else(|e| e.into_inner()).push(dir.to_path_buf());
    let listed = Instant::now();
    let mut names: HashMap<String, Vec<PathBuf>> = HashMap::new();
    for entry in std::fs::read_dir(dir)? {
        let entry = entry?;
        let name = entry.file_name().to_string_lossy().to_ascii_lowercase();
        names.entry(name).or_default().push(entry.path());
    }
    let settled = mtime.filter(|m| SystemTime::now().duration_since(*m).is_ok_and(|age| age >= SETTLED));
    let matches = names.get(key).cloned().unwrap_or_default();
    if let Some(mtime) = settled {
        let mut cache = CACHE.lock().unwrap_or_else(|e| e.into_inner());
        cache.get_or_insert_with(HashMap::new).insert(dir.to_path_buf(), Listing { mtime, listed, names });
    }
    Ok(matches)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A fresh folder for a test, its mtime set to a minute ago (so its listing is settled).
    fn folder(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("razdor-dir-index-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        settle(&dir);
        dir
    }

    fn settle(dir: &Path) {
        let old = SystemTime::now() - Duration::from_secs(60);
        std::fs::File::open(dir).unwrap().set_modified(old).unwrap();
    }

    fn listed_count(dir: &Path) -> usize {
        LISTED.lock().unwrap().iter().filter(|d| d.as_path() == dir).count()
    }

    fn any(_: &Path) -> bool {
        true
    }

    #[test]
    fn case_insensitive_hit() {
        let dir = folder("case");
        std::fs::write(dir.join("Data.DT"), b"x").unwrap();
        let found = find(&dir, "data.dt", |p| p.is_file()).unwrap();
        assert_eq!(found, Some(dir.join("Data.DT")));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn file_added_after_listing_is_found() {
        let dir = folder("added");
        assert_eq!(find(&dir, "new.ugs", any).unwrap(), None);
        std::fs::write(dir.join("new.ugs"), b"x").unwrap();
        let found = find(&dir, "NEW.ugs", any).unwrap();
        assert_eq!(found, Some(dir.join("new.ugs")));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn file_renamed_to_lz4_is_found() {
        let dir = folder("renamed");
        std::fs::write(dir.join("pic.dds"), b"x").unwrap();
        settle(&dir);
        assert_eq!(find(&dir, "pic.dds.lz4", |p| p.is_file()).unwrap(), None);
        std::fs::rename(dir.join("pic.dds"), dir.join("pic.dds.lz4")).unwrap();
        let found = find(&dir, "pic.dds.lz4", |p| p.is_file()).unwrap();
        assert_eq!(found, Some(dir.join("pic.dds.lz4")));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn missing_folder_is_an_error() {
        let dir = std::env::temp_dir().join(format!("razdor-dir-index-missing-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        assert!(find(&dir, "a", any).is_err());
    }

    #[test]
    fn repeated_lookups_list_once() {
        let dir = folder("repeat");
        std::fs::write(dir.join("Map.lev"), b"x").unwrap();
        settle(&dir);
        for _ in 0..3 {
            assert_eq!(find(&dir, "map.lev", any).unwrap(), Some(dir.join("Map.lev")));
        }
        assert_eq!(find(&dir, "absent.lev", any).unwrap(), None);
        assert_eq!(find(&dir, "absent.lev", any).unwrap(), None);
        assert_eq!(listed_count(&dir), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
