use std::fs;

use wxp_core::{DomainError, SessionSnapshot, SessionStore, StoreError};

use crate::Paths;
use crate::json::{read_json, write_json};

/// File-backed session store: `<data dir>/session.json`.
#[derive(Clone, Debug)]
pub struct FileSessionStore {
    paths: Paths,
}

impl FileSessionStore {
    pub fn new(paths: Paths) -> Self {
        Self { paths }
    }
}

impl SessionStore for FileSessionStore {
    fn load(&self) -> Result<Option<SessionSnapshot>, StoreError> {
        let path = self.paths.session_file();
        let Some(snapshot) = read_json::<SessionSnapshot>(&path)? else {
            return Ok(None);
        };
        match snapshot.validate() {
            Ok(()) => Ok(Some(snapshot)),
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
        write_json(&path, session)
    }

    fn clear(&self) -> Result<(), StoreError> {
        let path = self.paths.session_file();
        match fs::remove_file(&path) {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(error) => Err(StoreError::io("remove session", &error)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use wxp_core::{Location, SessionSource, TabSnapshot, WindowSnapshot};

    fn snapshot() -> SessionSnapshot {
        let tab = TabSnapshot::new(Location::parse(r"C:\Windows").expect("location"), "Windows");
        let window = WindowSnapshot::new(vec![tab], 0).expect("window");
        SessionSnapshot::new(SessionSource::Manual, vec![window], 42).expect("snapshot")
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
    fn clear_removes_the_file() {
        let (_dir, store) = store();
        store.save(&snapshot()).expect("save");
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
}
