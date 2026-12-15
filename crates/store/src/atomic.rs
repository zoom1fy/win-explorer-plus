use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use tracing::warn;
use wxp_core::StoreError;

const BACKUP_EXTENSION: &str = "bak";
const TEMP_EXTENSION: &str = "tmp";

/// Writes `bytes` to `path` atomically.
///
/// The data is written to `<name>.tmp`, flushed to disk, and then renamed over
/// the destination. The previous file is copied to `<name>.bak` first (best
/// effort: a failed backup does not abort the write).
pub fn write_atomic(path: &Path, bytes: &[u8]) -> Result<(), StoreError> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|error| StoreError::io("create directory", &error))?;
    }

    let temp = sibling(path, TEMP_EXTENSION);
    {
        let mut file = OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .open(&temp)
            .map_err(|error| StoreError::io("open temporary file", &error))?;
        file.write_all(bytes)
            .map_err(|error| StoreError::io("write temporary file", &error))?;
        file.sync_all()
            .map_err(|error| StoreError::io("flush temporary file", &error))?;
    }

    if path.exists() {
        let backup = sibling(path, BACKUP_EXTENSION);
        if let Err(error) = fs::copy(path, &backup) {
            warn!(
                path = %path.display(),
                backup = %backup.display(),
                %error,
                "could not create a backup, continuing"
            );
        }
    }

    if let Err(error) = fs::rename(&temp, path) {
        let _ = fs::remove_file(&temp);
        return Err(StoreError::io("replace destination file", &error));
    }
    Ok(())
}

/// Reads a file, returning `None` when it does not exist.
pub fn read_optional(path: &Path) -> Result<Option<Vec<u8>>, StoreError> {
    match fs::read(path) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(StoreError::io("read file", &error)),
    }
}

/// Reads `path`, falling back to its `.bak` sibling.
pub fn read_with_backup(path: &Path) -> Result<Option<Vec<u8>>, StoreError> {
    if let Some(bytes) = read_optional(path)? {
        return Ok(Some(bytes));
    }
    let backup = sibling(path, BACKUP_EXTENSION);
    if let Some(bytes) = read_optional(&backup)? {
        warn!(path = %path.display(), "using backup file");
        return Ok(Some(bytes));
    }
    Ok(None)
}

/// Moves a file that failed to parse into `corrupt_dir`.
///
/// Returns the new path, or `None` when the source does not exist.
pub fn quarantine(path: &Path, corrupt_dir: &Path) -> Result<Option<PathBuf>, StoreError> {
    if !path.exists() {
        return Ok(None);
    }
    fs::create_dir_all(corrupt_dir)
        .map_err(|error| StoreError::io("create corrupt directory", &error))?;

    let name = path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("unknown");
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs())
        .unwrap_or(0);
    let destination = corrupt_dir.join(format!("{name}.{stamp}.corrupt"));

    fs::rename(path, &destination).map_err(|error| StoreError::io("quarantine file", &error))?;
    warn!(from = %path.display(), to = %destination.display(), "file moved to corrupt/");
    Ok(Some(destination))
}

fn sibling(path: &Path, extension: &str) -> PathBuf {
    let name = path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("file");
    path.with_file_name(format!("{name}.{extension}"))
}

/// Removes `path` and its `.bak` sibling, ignoring files that do not exist.
pub(crate) fn remove_file_and_backup(path: &Path, op: &'static str) -> Result<(), StoreError> {
    for candidate in [path.to_path_buf(), sibling(path, BACKUP_EXTENSION)] {
        match fs::remove_file(&candidate) {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(StoreError::io(op, &error)),
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writes_and_replaces_with_backup() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("session.json");

        write_atomic(&path, b"first").expect("first write");
        assert_eq!(fs::read(&path).expect("read"), b"first");

        write_atomic(&path, b"second").expect("second write");
        assert_eq!(fs::read(&path).expect("read"), b"second");
        assert_eq!(
            fs::read(dir.path().join("session.json.bak")).expect("backup"),
            b"first"
        );
        assert!(!dir.path().join("session.json.tmp").exists());
    }

    #[test]
    fn read_falls_back_to_backup() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("session.json");
        write_atomic(&path, b"old").expect("first write");
        write_atomic(&path, b"new").expect("second write");
        fs::remove_file(&path).expect("remove");

        let bytes = read_with_backup(&path).expect("read").expect("some");
        assert_eq!(bytes, b"old");
    }

    #[test]
    fn missing_file_is_none() {
        let dir = tempfile::tempdir().expect("tempdir");
        assert!(
            read_optional(&dir.path().join("nothing.json"))
                .expect("read")
                .is_none()
        );
    }

    #[test]
    fn quarantines_into_corrupt_dir() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("broken.json");
        fs::write(&path, b"{").expect("write");
        let corrupt = dir.path().join("corrupt");

        let moved = quarantine(&path, &corrupt)
            .expect("quarantine")
            .expect("moved");
        assert!(moved.starts_with(&corrupt));
        assert!(!path.exists());
    }
}
