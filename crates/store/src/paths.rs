use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use directories::BaseDirs;
use tracing::debug;
use wxp_core::StoreError;

/// Directory name inside the roaming profile.
pub const APP_DIR: &str = "WinExplorerPlus";

/// Overrides the data directory. Useful for portable mode and tests.
pub const DATA_DIR_ENV: &str = "WXP_DATA_DIR";

/// All file-system locations used by the application.
#[derive(Clone, Debug)]
pub struct Paths {
    root: PathBuf,
}

impl Paths {
    /// Resolves `%APPDATA%\WinExplorerPlus` (or `WXP_DATA_DIR` when set).
    pub fn discover() -> Result<Self, StoreError> {
        if let Some(root) = std::env::var_os(DATA_DIR_ENV) {
            return Ok(Self::at(root));
        }
        let base = BaseDirs::new().ok_or_else(|| {
            StoreError::Other("cannot determine the user profile directory".to_owned())
        })?;
        Ok(Self::at(base.data_dir().join(APP_DIR)))
    }

    pub fn at(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn settings_file(&self) -> PathBuf {
        self.root.join("settings.json")
    }

    pub fn session_file(&self) -> PathBuf {
        self.root.join("session.json")
    }

    pub fn aliases_file(&self) -> PathBuf {
        self.root.join("aliases.json")
    }

    pub fn presets_dir(&self) -> PathBuf {
        self.root.join("presets")
    }

    pub fn sessions_dir(&self) -> PathBuf {
        self.root.join("sessions")
    }

    pub fn logs_dir(&self) -> PathBuf {
        self.root.join("logs")
    }

    pub fn corrupt_dir(&self) -> PathBuf {
        self.root.join("corrupt")
    }

    /// Downloads and verified update installers.
    pub fn updates_dir(&self) -> PathBuf {
        self.root.join("updates")
    }

    /// Creates every directory the application needs. Idempotent.
    pub fn ensure(&self) -> Result<(), StoreError> {
        for dir in [
            self.root.clone(),
            self.presets_dir(),
            self.sessions_dir(),
            self.logs_dir(),
            self.corrupt_dir(),
            self.updates_dir(),
        ] {
            fs::create_dir_all(&dir).map_err(|error| StoreError::io("create directory", &error))?;
        }
        debug!(root = %self.root.display(), "data directories are ready");
        Ok(())
    }

    /// Checks that the data directory is actually writable.
    pub fn probe_writable(&self) -> Result<Duration, StoreError> {
        self.ensure()?;
        let probe = self
            .root
            .join(format!(".write-probe-{}", std::process::id()));
        let started = Instant::now();
        fs::write(&probe, b"wxp").map_err(|_| StoreError::NotWritable {
            path: self.root.display().to_string(),
        })?;
        let elapsed = started.elapsed();
        let _ = fs::remove_file(&probe);
        Ok(elapsed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_paths_from_root() {
        let paths = Paths::at(r"C:\data");
        assert_eq!(paths.session_file(), PathBuf::from(r"C:\data\session.json"));
        assert_eq!(paths.aliases_file(), PathBuf::from(r"C:\data\aliases.json"));
        assert_eq!(paths.presets_dir(), PathBuf::from(r"C:\data\presets"));
        assert_eq!(paths.corrupt_dir(), PathBuf::from(r"C:\data\corrupt"));
        assert_eq!(paths.updates_dir(), PathBuf::from(r"C:\data\updates"));
    }

    #[test]
    fn ensure_and_probe() {
        let dir = tempfile::tempdir().expect("tempdir");
        let paths = Paths::at(dir.path());
        paths.ensure().expect("ensure");
        paths.probe_writable().expect("writable");
        assert!(paths.presets_dir().is_dir());
        assert!(paths.logs_dir().is_dir());
        assert!(paths.corrupt_dir().is_dir());
        assert!(paths.updates_dir().is_dir());
    }
}
