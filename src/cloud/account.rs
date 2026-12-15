//! The account key (`docs/superpowers/specs/2026-11-22-cloud-saves-design.md`, Account): a random
//! secret the game keeps in its cloud folder (0600 on unix) and sends with every keyed request. It is
//! never the analytics install id. The recovery phrase is the same key written so a player can type
//! it: 52 base-31 digits (31^52 > 2^256) and one check digit, in the link code's alphabet.

use std::fs::OpenOptions;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use razdor_wire::ids::AccountKey;
use razdor_wire::limits::LINK_ALPHABET;
use sha2::{Digest, Sha256};

/// The key file's name in the cloud folder.
pub const KEY_FILE: &str = "account.key";

/// Counts the key files stored or removed by this process (any thread), so a cache of "is there a key"
/// can tell that its answer is out of date (see [`key_changes`]).
static KEY_CHANGES: AtomicU64 = AtomicU64::new(0);

/// How many times the account key was stored or removed by this process.
pub fn key_changes() -> u64 {
    KEY_CHANGES.load(Ordering::SeqCst)
}
/// The file of an account creation not yet answered (see [`pending_key`]).
pub const PENDING_FILE: &str = "pending.key";
/// Bytes of a key: 256 random bits (the server takes at least 128).
pub const KEY_BYTES: usize = 32;
/// Base-31 digits of a key (31^52 > 2^256).
const DATA_DIGITS: usize = 52;
/// Characters of a phrase: the digits and the check digit.
pub const PHRASE_CHARS: usize = DATA_DIGITS + 1;

/// A new random key, as lowercase hex (64 digits).
pub fn new_key() -> Result<String, String> {
    let mut raw = [0u8; KEY_BYTES];
    getrandom::fill(&mut raw).map_err(|e| format!("random: {e}"))?;
    Ok(hex(&raw))
}

/// The device file's name in the cloud folder.
pub const DEVICE_FILE: &str = "device.id";

/// This device's id: 16 random bytes as 32 lowercase hex, made once and kept in the cloud folder. A
/// missing or bad file gets a new id (the account sees a new device, and the old device's rows stay
/// as they are: they are never deleted by this one).
pub fn device_id(cloud_dir: &Path) -> Result<String, String> {
    let path = cloud_dir.join(DEVICE_FILE);
    if let Ok(text) = std::fs::read_to_string(&path) {
        let id = text.trim();
        if id.len() == 32 && id.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)) {
            return Ok(id.to_string());
        }
    }
    let mut raw = [0u8; 16];
    getrandom::fill(&mut raw).map_err(|e| format!("random: {e}"))?;
    let id = hex(&raw);
    std::fs::create_dir_all(cloud_dir).map_err(|e| e.to_string())?;
    std::fs::write(&path, &id).map_err(|e| e.to_string())?;
    Ok(id)
}

/// The key file's path in `cloud_dir`.
pub fn key_path(cloud_dir: &Path) -> PathBuf {
    cloud_dir.join(KEY_FILE)
}

/// The stored key, if there is one and it is well formed.
pub fn load_key(cloud_dir: &Path) -> Option<String> {
    let text = std::fs::read_to_string(key_path(cloud_dir)).ok()?;
    let key = text.trim().to_string();
    AccountKey::parse(&key).ok()?;
    Some(key)
}

/// Writes the key: a temporary file created 0600 on unix, then renamed over the key file.
pub fn store_key(cloud_dir: &Path, key: &str) -> std::io::Result<()> {
    write_key_file(cloud_dir, KEY_FILE, key)?;
    KEY_CHANGES.fetch_add(1, Ordering::SeqCst);
    Ok(())
}

/// Writes `key` to `name` in `cloud_dir` the same way as [`store_key`].
fn write_key_file(cloud_dir: &Path, name: &str, key: &str) -> std::io::Result<()> {
    AccountKey::parse(key).map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e.to_string()))?;
    std::fs::create_dir_all(cloud_dir)?;
    let tmp = cloud_dir.join(format!("{name}.tmp"));
    let _ = std::fs::remove_file(&tmp);
    {
        let mut file = open_private(&tmp)?;
        file.write_all(key.as_bytes())?;
        file.sync_all()?;
    }
    std::fs::rename(&tmp, cloud_dir.join(name))
}

/// The key of an account creation that has not been answered yet (`pending.key`). It is made once,
/// stored before the request is sent, and reused by every retry: the server answers a known key with
/// the same account, so a retry that follows a lost answer does not make a second account.
pub fn pending_key(cloud_dir: &Path) -> Result<String, String> {
    if let Ok(text) = std::fs::read_to_string(cloud_dir.join(PENDING_FILE)) {
        let key = text.trim().to_string();
        if AccountKey::parse(&key).is_ok() {
            return Ok(key);
        }
    }
    let key = new_key()?;
    write_key_file(cloud_dir, PENDING_FILE, &key).map_err(|e| format!("the pending key file: {e}"))?;
    Ok(key)
}

/// Removes the pending key once the account's key is kept. A missing file is not an error.
pub fn forget_pending(cloud_dir: &Path) -> std::io::Result<()> {
    match std::fs::remove_file(cloud_dir.join(PENDING_FILE)) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}

/// Removes the key (the account is gone, or this device left it). A missing file is not an error.
pub fn forget_key(cloud_dir: &Path) -> std::io::Result<()> {
    match std::fs::remove_file(key_path(cloud_dir)) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
        _ => {
            KEY_CHANGES.fetch_add(1, Ordering::SeqCst);
            Ok(())
        }
    }
}

#[cfg(unix)]
pub(crate) fn open_private(path: &Path) -> std::io::Result<std::fs::File> {
    use std::os::unix::fs::OpenOptionsExt;
    OpenOptions::new().write(true).create_new(true).mode(0o600).open(path)
}

#[cfg(not(unix))]
pub(crate) fn open_private(path: &Path) -> std::io::Result<std::fs::File> {
    OpenOptions::new().write(true).create_new(true).open(path)
}

/// The recovery phrase of a 32-byte key (64 hex digits): 53 characters in groups of four, the last
/// one the check digit.
pub fn phrase(key: &str) -> Result<String, String> {
    let raw = unhex(key).filter(|b| b.len() == KEY_BYTES).ok_or("the key is not 32 bytes")?;
    let mut n = raw.clone();
    let mut digits = Vec::with_capacity(DATA_DIGITS + 1);
    for _ in 0..DATA_DIGITS {
        digits.push(div_small(&mut n, 31));
    }
    if n.iter().any(|&b| b != 0) {
        return Err("the key is too big for the phrase".into());
    }
    digits.reverse();
    digits.push(check_digit(&raw));
    let chars: Vec<char> = digits.iter().map(|&d| LINK_ALPHABET.as_bytes()[d as usize] as char).collect();
    Ok(chars.chunks(4).map(|c| c.iter().collect::<String>()).collect::<Vec<_>>().join("-"))
}

/// The key a recovery phrase gives back. Spaces, dashes and case do not matter; a typo is refused
/// by the check digit.
pub fn key_from_phrase(text: &str) -> Result<String, String> {
    let chars: Vec<char> = text
        .chars()
        .filter(|c| !c.is_whitespace() && *c != '-')
        .map(|c| c.to_ascii_uppercase())
        .collect();
    if chars.len() != PHRASE_CHARS {
        return Err(format!("the phrase has {} characters, {PHRASE_CHARS} expected", chars.len()));
    }
    let mut values = Vec::with_capacity(PHRASE_CHARS);
    for c in &chars {
        let i = LINK_ALPHABET.find(*c).ok_or_else(|| format!("'{c}' is not in a phrase"))?;
        values.push(i as u8);
    }
    let (data, check) = values.split_at(DATA_DIGITS);
    let mut n = vec![0u8; KEY_BYTES + 1];
    for &d in data {
        if mul_add(&mut n, 31, d) {
            return Err("the phrase is out of range".into());
        }
    }
    if n[0] != 0 {
        return Err("the phrase is out of range".into());
    }
    let raw = &n[1..];
    if check_digit(raw) != check[0] {
        return Err("the phrase has a typo (its check digit does not match)".into());
    }
    let key = hex(raw);
    AccountKey::parse(&key).map_err(|e| e.to_string())?;
    Ok(key)
}

/// The check digit: the first byte of the key's SHA-256, modulo 31.
fn check_digit(raw: &[u8]) -> u8 {
    Sha256::digest(raw)[0] % 31
}

/// Divides a big-endian number by `d` in place; returns the remainder.
fn div_small(n: &mut [u8], d: u32) -> u8 {
    let mut rem = 0u32;
    for b in n.iter_mut() {
        let cur = rem * 256 + u32::from(*b);
        *b = (cur / d) as u8;
        rem = cur % d;
    }
    rem as u8
}

/// `n = n * m + a` on a big-endian number; true when the result does not fit.
fn mul_add(n: &mut [u8], m: u32, a: u8) -> bool {
    let mut carry = u32::from(a);
    for b in n.iter_mut().rev() {
        let cur = u32::from(*b) * m + carry;
        *b = (cur & 0xff) as u8;
        carry = cur >> 8;
    }
    carry != 0
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn unhex(s: &str) -> Option<Vec<u8>> {
    if !s.len().is_multiple_of(2) || !s.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    (0..s.len()).step_by(2).map(|i| u8::from_str_radix(&s[i..i + 2], 16).ok()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("razdor-cloud-account-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    #[test]
    fn phrase_round_trips_fixed_and_random_keys() {
        let fixed = [
            "00".repeat(32),
            "ff".repeat(32),
            "0123456789abcdef".repeat(4),
            "80".to_string() + &"00".repeat(31),
        ];
        for key in fixed.iter() {
            let p = phrase(key).expect("encodes");
            assert_eq!(p.chars().filter(|c| *c != '-').count(), PHRASE_CHARS);
            assert_eq!(&key_from_phrase(&p).expect("decodes"), key);
        }
        for _ in 0..50 {
            let key = new_key().expect("random");
            let p = phrase(&key).expect("encodes");
            assert_eq!(key_from_phrase(&p).expect("decodes"), key);
            // Spaces, lower case and missing dashes are read the same.
            let loose = p.replace('-', " ").to_lowercase();
            assert_eq!(key_from_phrase(&loose).expect("decodes loosely"), key);
        }
    }

    #[test]
    fn phrase_refuses_a_typo_a_short_phrase_and_a_foreign_character() {
        // A fixed key: the check digit detects this typo for every one of the 31 possible digits
        // only by chance, so the test uses a key whose result is known.
        let key = "0123456789abcdef".repeat(4);
        let p = phrase(&key).expect("encodes");
        let mut chars: Vec<char> = p.chars().collect();
        let i = chars.iter().position(|c| *c != '-').expect("a digit");
        chars[i] = if chars[i] == '2' { '3' } else { '2' };
        let bad: String = chars.into_iter().collect();
        assert!(key_from_phrase(&bad).is_err(), "a one-character typo must not decode to another key");
        assert!(key_from_phrase(&p[..p.len() - 3]).is_err());
        assert!(key_from_phrase(&p.replace(p.chars().next().expect("a char"), "0")).is_err());
    }

    #[test]
    fn phrase_needs_a_full_key() {
        assert!(phrase("abcd").is_err());
        assert!(phrase(&"zz".repeat(32)).is_err());
    }

    #[test]
    fn storing_and_forgetting_the_key_count_as_key_changes() {
        let dir = temp("changes");
        let key = new_key().expect("random");
        let before = key_changes();
        store_key(&dir, &key).expect("stores");
        assert!(key_changes() > before, "a store is counted");
        let before = key_changes();
        forget_key(&dir).expect("forgets");
        assert!(key_changes() > before, "a removal is counted");
        let before = key_changes();
        assert!(store_key(&dir, "not a key").is_err());
        assert_eq!(key_changes(), before, "a failed store is not counted");
    }

    #[test]
    fn key_file_round_trips_and_is_private() {
        let dir = temp("file");
        assert_eq!(load_key(&dir), None);
        let key = new_key().expect("random");
        store_key(&dir, &key).expect("stores");
        assert_eq!(load_key(&dir).as_deref(), Some(key.as_str()));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(key_path(&dir)).expect("meta").permissions().mode() & 0o777;
            assert_eq!(mode, 0o600);
        }
        forget_key(&dir).expect("forgets");
        assert_eq!(load_key(&dir), None);
        forget_key(&dir).expect("a missing key is not an error");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_garbled_key_file_is_no_key() {
        let dir = temp("garbled");
        std::fs::create_dir_all(&dir).expect("dir");
        std::fs::write(key_path(&dir), "not a key").expect("write");
        assert_eq!(load_key(&dir), None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_pending_key_is_made_once_and_kept_until_forgotten() {
        let dir = temp("pending");
        let first = pending_key(&dir).expect("made");
        assert_eq!(pending_key(&dir).expect("reused"), first, "a retry reuses the same key");
        assert_eq!(load_key(&dir), None, "the account key is not kept yet");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(dir.join(PENDING_FILE)).expect("meta").permissions().mode() & 0o777;
            assert_eq!(mode, 0o600);
        }
        forget_pending(&dir).expect("forgets");
        forget_pending(&dir).expect("a missing pending key is not an error");
        assert_ne!(pending_key(&dir).expect("a new one"), first, "after the answer a new creation has its own key");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_garbled_pending_file_is_replaced() {
        let dir = temp("pending-garbled");
        std::fs::create_dir_all(&dir).expect("dir");
        std::fs::write(dir.join(PENDING_FILE), "not a key").expect("write");
        let key = pending_key(&dir).expect("made");
        assert!(AccountKey::parse(&key).is_ok());
        assert_eq!(std::fs::read_to_string(dir.join(PENDING_FILE)).expect("read"), key);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
