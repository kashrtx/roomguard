//! Known-good copies of security settings, outside the editable data folder.

use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, Instant};

use serde::de::DeserializeOwned;

use crate::util;

const PROTECTED_FILES: [&str; 5] = [
    "config.json", "panel-pc1550.json", "panel-pc1832.json", "panel-vista20p.json", "faces.json",
];

static IO: Mutex<()> = Mutex::new(());
static NOTICES: Mutex<Notices> = Mutex::new(Notices { pending: Vec::new(), recent: Vec::new() });

struct Notices {
    pending: Vec<String>,
    recent: Vec<(String, Instant)>,
}

pub fn lock() -> MutexGuard<'static, ()> {
    IO.lock().unwrap_or_else(|error| error.into_inner())
}

fn label(path: &Path) -> Option<&'static str> {
    match path.file_name()?.to_str()? {
        "config.json" => Some("RoomGuard settings"),
        "panel-pc1550.json" => Some("PC1550 panel state"),
        "panel-pc1832.json" => Some("PC1832 panel state"),
        "panel-vista20p.json" => Some("VISTA panel state"),
        "faces.json" => Some("Enrolled faces"),
        _ => None,
    }
}

fn directory(data: &Path) -> Option<PathBuf> {
    let data = std::path::absolute(data).ok()?;
    let location = if std::env::var_os("ROOMGUARD_DATA_DIR").is_some() {
        data.parent()?.to_path_buf()
    } else {
        dirs::data_local_dir().or_else(|| data.parent().map(Path::to_path_buf))?
    };
    let id = util::sha256_hex(data.as_os_str().as_encoded_bytes());
    Some(location.join(format!(".roomguard-recovery-{}", &id[..24])))
}

pub fn is_protected(path: &Path) -> bool {
    label(path).is_some() && path.parent() == Some(util::data_dir().as_path())
}

fn copy_path(path: &Path) -> Option<PathBuf> {
    if !is_protected(path) {
        return None;
    }
    Some(directory(path.parent()?)?.join(path.file_name()?))
}

fn record(path: &Path, message: &str) {
    let subject = label(path).unwrap_or("RoomGuard saved data");
    let notice = format!("{subject} · {message}");
    if let Ok(mut notices) = NOTICES.lock() {
        let now = Instant::now();
        notices.recent.retain(|(_, at)| now.saturating_duration_since(*at) < Duration::from_secs(60));
        if !notices.recent.iter().any(|(text, _)| text == &notice) {
            util::log(&notice);
            notices.recent.push((notice.clone(), now));
            notices.pending.push(notice);
        }
    }
}

pub fn take_notices() -> Vec<String> {
    NOTICES.lock().map(|mut notices| std::mem::take(&mut notices.pending)).unwrap_or_default()
}

fn write_copy(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let dir = path.parent().ok_or_else(|| io::Error::other("missing recovery directory"))?;
    if !dir.exists() {
        if let Some(parent) = dir.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let mut builder = std::fs::DirBuilder::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            builder.mode(0o700);
        }
        match builder.create(dir) {
            Err(error) if error.kind() != io::ErrorKind::AlreadyExists => return Err(error),
            _ => {}
        }
    }
    util::write_atomic(path, bytes)
}

fn matches(path: &Path, expected: &[u8]) -> bool {
    let Ok(metadata) = std::fs::metadata(path) else {
        return false;
    };
    if !metadata.is_file() || metadata.len() != expected.len() as u64 {
        return false;
    }
    let Ok(file) = std::fs::File::open(path) else {
        return false;
    };
    let mut actual = Vec::with_capacity(expected.len());
    file.take(expected.len() as u64 + 1).read_to_end(&mut actual).is_ok() && actual == expected
}

fn restore_from<T: DeserializeOwned>(primary: &Path, trusted: &Path) -> Option<T> {
    let bytes = match std::fs::read(trusted) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return None,
        Err(_) => {
            record(primary, "recovery copy could not be read");
            return None;
        }
    };
    let value = match serde_json::from_slice::<T>(&bytes) {
        Ok(value) => value,
        Err(_) => {
            record(primary, "recovery copy is damaged");
            return None;
        }
    };
    if !matches(primary, &bytes) {
        let restored = util::write_atomic(primary, &bytes).is_ok();
        record(primary, if restored {
            "file changed or went missing; restored the last saved copy"
        } else {
            "file changed or went missing; using the recovery copy in memory"
        });
    }
    Some(value)
}

pub fn restore<T: DeserializeOwned>(path: &Path) -> Option<T> {
    restore_from(path, &copy_path(path)?)
}

/// Adopt an existing file only on the first load with recovery support.
pub fn seed(path: &Path, bytes: &[u8]) {
    if let Some(copy) = copy_path(path) {
        if matches!(copy.try_exists(), Ok(false)) && write_copy(&copy, bytes).is_err() {
            record(path, "could not create a recovery copy");
        }
    }
}

pub fn save(path: &Path, bytes: &[u8]) -> bool {
    let Some(copy) = copy_path(path) else {
        return true;
    };
    if let Ok(old) = std::fs::read(&copy) {
        if !matches(path, &old) {
            record(path, "file changed or went missing; replacing it with RoomGuard's saved state");
        }
    }
    // Commit to the trusted copy first. A crash before the other rename can
    // recover the new state instead of accidentally rolling back armed state.
    if write_copy(&copy, bytes).is_err() {
        record(path, "could not save the recovery copy; previous state retained");
        return false;
    }
    true
}

/// Runs on the saver thread so a busy or failing disk can't stall the keypad.
pub fn audit(data: &Path) {
    let _guard = lock();
    for name in PROTECTED_FILES {
        restore::<serde::de::IgnoredAny>(&data.join(name));
    }
}

pub fn erase(data: &Path) {
    if let Some(path) = directory(data) {
        match std::fs::remove_dir_all(path) {
            Err(error) if error.kind() != io::ErrorKind::NotFound => {
                util::log(&format!("could not remove RoomGuard recovery data: {error}"));
            }
            _ => {}
        }
    }
    let _ = take_notices();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn trusted_copy_recovers_missing_and_valid_but_replaced_json() {
        let root = std::env::temp_dir().join(format!("roomguard-integrity-{}", util::random_token(14)));
        let primary = root.join("data").join("panel-vista20p.json");
        let trusted = root.join("local").join("panel-vista20p.json");
        let state = br#"{"armed":true,"code":"salted hash"}"#;
        util::write_atomic(&trusted, state).unwrap();
        util::write_atomic(&primary, br#"{"armed":false}"#).unwrap();
        for remove in [false, true] {
            if remove {
                std::fs::remove_file(&primary).unwrap();
            }
            let restored = restore_from::<serde_json::Value>(&primary, &trusted).unwrap();
            assert_eq!(restored["armed"], true);
            assert_eq!(std::fs::read(&primary).unwrap(), state);
        }
        std::fs::remove_dir_all(root).unwrap();
    }
}
