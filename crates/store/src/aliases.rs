use wxp_core::{ALIAS_SCHEMA_VERSION, AliasSnapshot, AliasStore, DomainError, StoreError};

use crate::Paths;
use crate::json::{read_json, write_json};

/// File-backed live aliases: `<data dir>/aliases.json`.
///
/// The file stores the alias of every live tab in the form
/// `{ window, index, location, alias }`; the desktop app re-applies the records
/// to the current tabs with location reconciliation when it starts.
#[derive(Clone, Debug)]
pub struct FileAliasStore {
    paths: Paths,
}

impl FileAliasStore {
    pub fn new(paths: Paths) -> Self {
        Self { paths }
    }

    pub fn load(&self) -> Result<Option<AliasSnapshot>, StoreError> {
        let path = self.paths.aliases_file();
        let mut snapshot = match read_json::<AliasSnapshot>(&path)? {
            Some(snapshot) => snapshot,
            None => return Ok(None),
        };
        match snapshot.validate() {
            Ok(()) => {
                snapshot.schema = ALIAS_SCHEMA_VERSION;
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

    pub fn save(&self, snapshot: &AliasSnapshot) -> Result<(), StoreError> {
        let path = self.paths.aliases_file();
        snapshot.validate().map_err(|error| StoreError::Corrupt {
            path: path.display().to_string(),
            message: error.to_string(),
        })?;
        let mut normalized = snapshot.clone();
        normalized.schema = ALIAS_SCHEMA_VERSION;
        write_json(&path, &normalized)
    }
}

impl AliasStore for FileAliasStore {
    fn load(&self) -> Result<Option<AliasSnapshot>, StoreError> {
        Self::load(self)
    }

    fn save(&self, snapshot: &AliasSnapshot) -> Result<(), StoreError> {
        Self::save(self, snapshot)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use wxp_core::{ALIAS_SCHEMA_VERSION, Location, TabAliasRecord, WindowHandle};

    fn store() -> (tempfile::TempDir, FileAliasStore) {
        let dir = tempfile::tempdir().expect("tempdir");
        let store = FileAliasStore::new(Paths::at(dir.path()));
        (dir, store)
    }

    fn snapshot() -> AliasSnapshot {
        let record = TabAliasRecord::new(
            WindowHandle::new(0x20).expect("handle"),
            1,
            Location::parse(r"C:\Windows").expect("location"),
            Some("System"),
            Some(wxp_core::TabColor::Blue),
        )
        .expect("record");
        AliasSnapshot::new(vec![record]).expect("snapshot")
    }

    #[test]
    fn saves_and_loads() {
        let (_dir, store) = store();
        let snapshot = snapshot();
        store.save(&snapshot).expect("save");
        assert_eq!(store.load().expect("load"), Some(snapshot));
    }

    #[test]
    fn missing_file_is_none() {
        let (_dir, store) = store();
        assert!(store.load().expect("load").is_none());
    }

    #[test]
    fn loads_and_migrates_schema_v1_aliases() {
        let (dir, store) = store();
        let legacy = r#"{
            "schema": 1,
            "aliases": [{
                "window": 4096,
                "index": 0,
                "location": { "kind": "path", "value": "C:\\Windows" },
                "alias": "System"
            }]
        }"#;
        fs::write(dir.path().join("aliases.json"), legacy).expect("write");

        let loaded = store.load().expect("load").expect("some");
        assert_eq!(loaded.schema, ALIAS_SCHEMA_VERSION);
        assert_eq!(loaded.aliases.len(), 1);
        assert_eq!(loaded.aliases[0].alias.as_deref(), Some("System"));
        assert_eq!(loaded.aliases[0].color, None);

        store.save(&loaded).expect("save");
        let written = fs::read_to_string(dir.path().join("aliases.json")).expect("read");
        let value: serde_json::Value = serde_json::from_str(&written).expect("json");
        assert_eq!(value["schema"], ALIAS_SCHEMA_VERSION);
    }

    #[test]
    fn reports_corrupt_content_and_newer_schema() {
        let (dir, store) = store();
        write_json(
            &dir.path().join("aliases.json"),
            &AliasSnapshot {
                schema: ALIAS_SCHEMA_VERSION + 1,
                aliases: Vec::new(),
            },
        )
        .expect("write");
        assert!(matches!(
            store.load().expect_err("newer schema"),
            StoreError::SchemaTooNew { .. }
        ));

        fs::write(dir.path().join("aliases.json"), b"{ broken").expect("write");
        assert!(matches!(
            store.load().expect_err("invalid json"),
            StoreError::Json { .. }
        ));

        let mut invalid = snapshot();
        invalid.aliases[0].alias = Some("  ".to_owned());
        store.save(&invalid).expect_err("empty alias must not save");
    }
}
