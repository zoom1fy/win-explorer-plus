use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::Serialize;
use wxp_core::{
    DomainError, SCHEMA_VERSION, SessionSnapshot, SessionStore, StoreError, UnixSeconds,
};

use crate::Paths;
use crate::atomic::{read_optional, remove_file_and_backup};
use crate::json::{read_json, write_json};

/// Default number of recent snapshots kept in `<data dir>/sessions`.
pub const SESSION_HISTORY_LIMIT: usize = 5;

static HISTORY_SEQUENCE: AtomicU64 = AtomicU64::new(0);

/// One entry of the session history ring.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct SessionHistoryEntry {
    pub file: PathBuf,
    pub captured_at: UnixSeconds,
    pub windows: usize,
    pub tabs: usize,
}

/// File-backed session store: `<data dir>/session.json` plus a ring of the
/// last `history_limit` snapshots under `<data dir>/sessions/`.
#[derive(Clone, Debug)]
pub struct FileSessionStore {
    paths: Paths,
    history_limit: usize,
}

impl FileSessionStore {
    /// Uses the default [`SESSION_HISTORY_LIMIT`] snapshots.
    pub fn new(paths: Paths) -> Self {
        Self {
            paths,
            history_limit: SESSION_HISTORY_LIMIT,
        }
    }

    /// Keeps at most `history_limit` recent snapshots in `sessions/`.
    pub fn with_history_limit(paths: Paths, history_limit: usize) -> Self {
        Self {
            paths,
            history_limit: history_limit.max(1),
        }
    }

    /// Snapshots recorded in `<data dir>/sessions`, newest first.
    pub fn history(&self) -> Result<Vec<SessionHistoryEntry>, StoreError> {
        let mut files = history_files(&self.paths.sessions_dir())?;
        files.reverse();

        let mut entries = Vec::with_capacity(files.len());
        for file in files {
            let Some(bytes) = read_optional(&file)? else {
                continue;
            };
            let snapshot: SessionSnapshot = match serde_json::from_slice(&bytes) {
                Ok(snapshot) => snapshot,
                Err(error) => {
                    tracing::warn!(
                        path = %file.display(),
                        %error,
                        "skipping an unreadable session history entry"
                    );
                    continue;
                }
            };
            if snapshot.validate().is_err() {
                tracing::warn!(path = %file.display(), "skipping an invalid session history entry");
                continue;
            }
            entries.push(SessionHistoryEntry {
                file,
                captured_at: snapshot.captured_at,
                windows: snapshot.windows.len(),
                tabs: snapshot.tab_count(),
            });
        }
        Ok(entries)
    }

    fn record_history(&self, session: &SessionSnapshot) -> Result<(), StoreError> {
        let directory = self.paths.sessions_dir();
        let sequence = HISTORY_SEQUENCE.fetch_add(1, Ordering::Relaxed);
        let file = directory.join(format!("{:013}-{:06}.json", now_millis(), sequence));
        write_json(&file, session)?;
        self.prune_history(&directory)
    }

    fn prune_history(&self, directory: &Path) -> Result<(), StoreError> {
        let mut files = history_files(directory)?;
        let excess = files.len().saturating_sub(self.history_limit);
        for path in files.drain(..excess) {
            remove_file_and_backup(&path, "prune session history")?;
        }
        Ok(())
    }
}

impl SessionStore for FileSessionStore {
    fn load(&self) -> Result<Option<SessionSnapshot>, StoreError> {
        let path = self.paths.session_file();
        let mut snapshot = match read_json::<SessionSnapshot>(&path)? {
            Some(snapshot) => snapshot,
            None => return Ok(None),
        };
        match snapshot.validate() {
            Ok(()) => {
                snapshot.schema = SCHEMA_VERSION;
                Ok(Some(snapshot))
            }
            Err(DomainError::SchemaTooNew { found, supported }) => {
                Err(StoreError::SchemaTooNew { found, supported })
            }
            Err(error) => Err(StoreError::Corrupt {
                path: path.display().to_string(),
                message: error.to_string(),
            }),
        }
    }

    fn save(&self, session: &SessionSnapshot) -> Result<(), StoreError> {
        let path = self.paths.session_file();
        session.validate().map_err(|error| StoreError::Corrupt {
            path: path.display().to_string(),
            message: error.to_string(),
        })?;
        let mut normalized = session.clone();
        normalized.schema = SCHEMA_VERSION;
        write_json(&path, &normalized)?;
        self.record_history(&normalized)
    }

    fn clear(&self) -> Result<(), StoreError> {
        remove_file_and_backup(&self.paths.session_file(), "remove session")
    }
}

fn now_millis() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis())
        .unwrap_or(0)
}

/// History files sorted oldest first (file names start with a millisecond stamp).
fn history_files(directory: &Path) -> Result<Vec<PathBuf>, StoreError> {
    let reader = match fs::read_dir(directory) {
        Ok(reader) => reader,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(StoreError::io("read session history", &error)),
    };

    let mut files = Vec::new();
    for entry in reader {
        let entry = entry.map_err(|error| StoreError::io("read session history", &error))?;
        let path = entry.path();
        if path.is_file() && path.extension().and_then(|ext| ext.to_str()) == Some("json") {
            files.push(path);
        }
    }
    files.sort();
    Ok(files)
}

#[cfg(test)]
mod tests {
    use super::*;
    use wxp_core::{Location, Placement, SessionSource, TabSnapshot, WindowSnapshot};

    fn snapshot_with(captured_at: UnixSeconds, tabs: usize) -> SessionSnapshot {
        let tabs = (0..tabs)
            .map(|_| TabSnapshot::new(Location::parse(r"C:\Windows").expect("location"), "Windows"))
            .collect();
        let window = WindowSnapshot::new(tabs, 0).expect("window");
        SessionSnapshot::new(SessionSource::Manual, vec![window], captured_at).expect("snapshot")
    }

    fn snapshot() -> SessionSnapshot {
        snapshot_with(42, 1)
    }

    fn store() -> (tempfile::TempDir, FileSessionStore) {
        let dir = tempfile::tempdir().expect("tempdir");
        let store = FileSessionStore::new(Paths::at(dir.path()));
        (dir, store)
    }

    #[test]
    fn saves_and_loads() {
        let (_dir, store) = store();
        let snapshot = snapshot();

        store.save(&snapshot).expect("save");
        let loaded = store.load().expect("load").expect("some");
        assert_eq!(loaded, snapshot);
    }

    #[test]
    fn missing_file_is_none() {
        let (_dir, store) = store();
        assert!(store.load().expect("load").is_none());
    }

    #[test]
    fn loads_and_migrates_a_legacy_snapshot() {
        let (dir, store) = store();
        let legacy = r#"{
            "captured_at": 42,
            "windows": [{
                "tabs": [{
                    "location": { "kind": "path", "value": "C:\\Windows" }
                }]
            }]
        }"#;
        fs::write(dir.path().join("session.json"), legacy).expect("write");

        let loaded = store.load().expect("load").expect("some");
        assert_eq!(loaded.schema, SCHEMA_VERSION);
        assert_eq!(loaded.source, SessionSource::Manual);
        let window = &loaded.windows[0];
        assert_eq!(window.bounds, None);
        assert_eq!(window.placement, Placement::Normal);
        assert_eq!(window.monitor, None);
        assert_eq!(window.active_tab, 0);
        assert_eq!(window.tabs[0].title, "");
        assert_eq!(window.tabs[0].alias, None);

        store.save(&loaded).expect("save");
        let written = fs::read_to_string(dir.path().join("session.json")).expect("read");
        assert!(written.contains(&format!("\"schema\": {SCHEMA_VERSION}")));
    }

    #[test]
    fn clear_removes_the_file_and_backup() {
        let (_dir, store) = store();
        let snapshot = snapshot();
        store.save(&snapshot).expect("first save");
        store.save(&snapshot).expect("second save creates .bak");
        store.clear().expect("clear");
        assert!(store.load().expect("load").is_none());
        store.clear().expect("clear is idempotent");
    }

    #[test]
    fn reports_corrupt_content() {
        let (dir, store) = store();
        let mut invalid = snapshot();
        invalid.windows[0].active_tab = 5;
        write_json(&dir.path().join("session.json"), &invalid).expect("write");

        let error = store.load().expect_err("must fail");
        assert!(matches!(error, StoreError::Corrupt { .. }));
    }

    #[test]
    fn reports_invalid_json() {
        let (dir, store) = store();
        fs::write(dir.path().join("session.json"), b"{ broken").expect("write");

        let error = store.load().expect_err("must fail");
        assert!(matches!(error, StoreError::Json { .. }));
    }

    #[test]
    fn reports_newer_schema() {
        let (dir, store) = store();
        let mut newer = snapshot();
        newer.schema = 99;
        write_json(&dir.path().join("session.json"), &newer).expect("write");

        let error = store.load().expect_err("must fail");
        assert!(matches!(error, StoreError::SchemaTooNew { found: 99, .. }));
    }

    #[test]
    fn records_history_and_keeps_the_last_five() {
        let (_dir, store) = store();
        for captured_at in 1..=7 {
            store
                .save(&snapshot_with(captured_at, captured_at as usize))
                .expect("save");
        }

        let history = store.history().expect("history");
        let stamps: Vec<i64> = history.iter().map(|entry| entry.captured_at).collect();
        assert_eq!(stamps, vec![7, 6, 5, 4, 3]);
        assert_eq!(history[0].tabs, 7);
        assert_eq!(history[0].windows, 1);
        assert!(history.iter().all(|entry| entry.file.exists()));
    }

    #[test]
    fn respects_a_custom_history_limit() {
        let dir = tempfile::tempdir().expect("tempdir");
        let store = FileSessionStore::with_history_limit(Paths::at(dir.path()), 2);
        for captured_at in 1..=5 {
            store
                .save(&snapshot_with(captured_at, captured_at as usize))
                .expect("save");
        }

        let history = store.history().expect("history");
        let stamps: Vec<i64> = history.iter().map(|entry| entry.captured_at).collect();
        assert_eq!(stamps, vec![5, 4]);
        assert_eq!(
            fs::read_dir(dir.path().join("sessions"))
                .expect("dir")
                .count(),
            2
        );
    }

    #[test]
    fn history_is_empty_without_saves() {
        let (_dir, store) = store();
        assert!(store.history().expect("history").is_empty());
    }

    #[test]
    fn history_skips_unreadable_entries() {
        let (dir, store) = store();
        store.save(&snapshot()).expect("save");
        fs::write(
            dir.path()
                .join("sessions")
                .join("0000000000001-000000.json"),
            b"broken",
        )
        .expect("write broken");

        let history = store.history().expect("history");
        assert_eq!(history.len(), 1);
        assert_eq!(history[0].captured_at, 42);
    }
}
