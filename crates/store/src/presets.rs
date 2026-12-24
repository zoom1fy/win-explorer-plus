use std::fs;
use std::path::{Path, PathBuf};

use uuid::Uuid;
use wxp_core::{DomainError, Preset, PresetMeta, PresetStore, SCHEMA_VERSION, StoreError};

use crate::Paths;
use crate::atomic::{quarantine, read_optional, remove_file_and_backup};
use crate::json::write_json;

/// File-backed preset store: one `<uuid>.json` per preset in `<data dir>/presets`.
///
/// The directory itself is the source of truth (there is no index file).
/// Files that fail to parse or validate are moved to `corrupt/`; a corrupt
/// preset never breaks `list()`.
#[derive(Clone, Debug)]
pub struct FilePresetStore {
    paths: Paths,
}

impl FilePresetStore {
    pub fn new(paths: Paths) -> Self {
        Self { paths }
    }

    fn preset_path(&self, id: Uuid) -> PathBuf {
        self.paths.presets_dir().join(format!("{id}.json"))
    }

    fn quarantine_invalid(&self, path: &Path, message: &str) -> Result<(), StoreError> {
        let moved = quarantine(path, &self.paths.corrupt_dir())?;
        tracing::warn!(
            path = %path.display(),
            moved = ?moved,
            %message,
            "invalid preset moved to corrupt/"
        );
        Ok(())
    }
}

enum PresetRead {
    Missing,
    Valid(Preset),
    SchemaTooNew { found: u32, supported: u32 },
    Invalid { message: String },
}

fn read_preset(path: &Path) -> Result<PresetRead, StoreError> {
    let Some(bytes) = read_optional(path)? else {
        return Ok(PresetRead::Missing);
    };
    let mut preset = match serde_json::from_slice::<Preset>(&bytes) {
        Ok(preset) => preset,
        Err(error) => {
            return Ok(PresetRead::Invalid {
                message: error.to_string(),
            });
        }
    };
    match preset.validate() {
        Ok(()) => {
            preset.schema = SCHEMA_VERSION;
            Ok(PresetRead::Valid(preset))
        }
        Err(DomainError::SchemaTooNew { found, supported }) => {
            Ok(PresetRead::SchemaTooNew { found, supported })
        }
        Err(error) => Ok(PresetRead::Invalid {
            message: error.to_string(),
        }),
    }
}

impl PresetStore for FilePresetStore {
    fn list(&self) -> Result<Vec<PresetMeta>, StoreError> {
        let directory = self.paths.presets_dir();
        let reader = match fs::read_dir(&directory) {
            Ok(reader) => reader,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(error) => return Err(StoreError::io("read presets directory", &error)),
        };

        let mut metas = Vec::new();
        for entry in reader {
            let entry = entry.map_err(|error| StoreError::io("read presets directory", &error))?;
            let path = entry.path();
            if !path.is_file() || path.extension().and_then(|ext| ext.to_str()) != Some("json") {
                continue;
            }
            match read_preset(&path)? {
                PresetRead::Valid(preset) => metas.push(preset.meta()),
                PresetRead::Missing => {}
                PresetRead::SchemaTooNew { found, supported } => {
                    return Err(StoreError::SchemaTooNew { found, supported });
                }
                PresetRead::Invalid { message } => {
                    self.quarantine_invalid(&path, &message)?;
                }
            }
        }

        metas.sort_by(|left, right| {
            left.name
                .to_lowercase()
                .cmp(&right.name.to_lowercase())
                .then_with(|| left.id.cmp(&right.id))
        });
        Ok(metas)
    }

    fn load(&self, id: Uuid) -> Result<Option<Preset>, StoreError> {
        let path = self.preset_path(id);
        match read_preset(&path)? {
            PresetRead::Valid(preset) => Ok(Some(preset)),
            PresetRead::Missing => Ok(None),
            PresetRead::SchemaTooNew { found, supported } => {
                Err(StoreError::SchemaTooNew { found, supported })
            }
            PresetRead::Invalid { message } => {
                self.quarantine_invalid(&path, &message)?;
                Err(StoreError::Corrupt {
                    path: path.display().to_string(),
                    message,
                })
            }
        }
    }

    fn save(&self, preset: &Preset) -> Result<(), StoreError> {
        let path = self.preset_path(preset.id);
        preset.validate().map_err(|error| StoreError::Corrupt {
            path: path.display().to_string(),
            message: error.to_string(),
        })?;
        let mut normalized = preset.clone();
        normalized.schema = SCHEMA_VERSION;
        write_json(&path, &normalized)
    }

    fn delete(&self, id: Uuid) -> Result<(), StoreError> {
        remove_file_and_backup(&self.preset_path(id), "remove preset")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use wxp_core::{Location, TabSnapshot, WindowSnapshot};

    fn preset(name: &str, id: u128) -> Preset {
        let tab = TabSnapshot::new(Location::parse(r"C:\Windows").expect("location"), "Windows");
        let window = WindowSnapshot::new(vec![tab], 0).expect("window");
        Preset::new(name, vec![window], Uuid::from_u128(id), 100).expect("preset")
    }

    fn store() -> (tempfile::TempDir, FilePresetStore) {
        let dir = tempfile::tempdir().expect("tempdir");
        let store = FilePresetStore::new(Paths::at(dir.path()));
        (dir, store)
    }

    #[test]
    fn saves_loads_and_lists_sorted() {
        let (_dir, store) = store();
        let beta = preset("Beta", 2);
        let alpha = preset("alpha", 1);
        let gamma = preset("Gamma", 3);
        for item in [&beta, &alpha, &gamma] {
            store.save(item).expect("save");
        }

        let names: Vec<String> = store
            .list()
            .expect("list")
            .into_iter()
            .map(|meta| meta.name)
            .collect();
        assert_eq!(names, vec!["alpha", "Beta", "Gamma"]);
        assert_eq!(store.load(alpha.id).expect("load"), Some(alpha));
        assert_eq!(store.list().expect("list")[0].tabs, 1);
    }

    #[test]
    fn missing_directory_is_empty() {
        let (_dir, store) = store();
        assert!(store.list().expect("list").is_empty());
        assert_eq!(store.load(Uuid::from_u128(1)).expect("load"), None);
    }

    #[test]
    fn saving_same_id_overwrites() {
        let (_dir, store) = store();
        store.save(&preset("Before", 1)).expect("first save");
        let updated = {
            let tab = TabSnapshot::new(Location::parse(r"C:\Users").expect("location"), "Users");
            let window = WindowSnapshot::new(vec![tab], 0).expect("window");
            Preset::new("After", vec![window], Uuid::from_u128(1), 200).expect("preset")
        };
        store.save(&updated).expect("second save");

        let listed = store.list().expect("list");
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].name, "After");
        assert_eq!(store.load(updated.id).expect("load"), Some(updated));
    }

    #[test]
    fn delete_removes_preset_backup_and_is_idempotent() {
        let (dir, store) = store();
        let item = preset("Work", 1);
        store.save(&item).expect("save");
        store.save(&item).expect("save again creates .bak");
        let backup = dir
            .path()
            .join("presets")
            .join(format!("{}.json.bak", item.id));
        assert!(backup.exists());

        store.delete(item.id).expect("delete");
        assert!(!backup.exists());
        assert_eq!(store.load(item.id).expect("load"), None);
        assert!(store.list().expect("list").is_empty());
        store.delete(item.id).expect("second delete is ok");
    }

    #[test]
    fn list_quarantines_corrupt_files_and_continues() {
        let (dir, store) = store();
        let valid = preset("Valid", 1);
        store.save(&valid).expect("save");
        let broken = dir
            .path()
            .join("presets")
            .join(format!("{}.json", Uuid::from_u128(2)));
        fs::write(&broken, b"{ not json").expect("write broken");

        let listed = store.list().expect("list");
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].name, "Valid");
        assert!(!broken.exists());
        assert_eq!(
            fs::read_dir(dir.path().join("corrupt"))
                .expect("corrupt dir")
                .count(),
            1
        );
    }

    #[test]
    fn list_quarantines_presets_with_invalid_content() {
        let (dir, store) = store();
        let mut invalid = preset("Broken", 2);
        invalid.windows.clear();
        let path = dir
            .path()
            .join("presets")
            .join(format!("{}.json", invalid.id));
        write_json(&path, &invalid).expect("write invalid");

        assert!(store.list().expect("list").is_empty());
        assert!(!path.exists());
        assert_eq!(
            fs::read_dir(dir.path().join("corrupt"))
                .expect("corrupt dir")
                .count(),
            1
        );
    }

    #[test]
    fn loads_and_migrates_a_legacy_preset() {
        let (dir, store) = store();
        let id = Uuid::from_u128(7);
        let path = dir.path().join("presets").join(format!("{id}.json"));
        fs::create_dir_all(path.parent().expect("parent")).expect("mkdir");
        let legacy = format!(
            r#"{{
                "id": "{id}",
                "name": "Legacy",
                "created_at": 10,
                "updated_at": 20,
                "windows": [{{
                    "tabs": [{{
                        "location": {{ "kind": "path", "value": "C:\\Windows" }}
                    }}]
                }}]
            }}"#
        );
        fs::write(&path, legacy).expect("write");

        let loaded = store.load(id).expect("load").expect("some");
        assert_eq!(loaded.schema, SCHEMA_VERSION);
        assert_eq!(loaded.name, "Legacy");
        let window = &loaded.windows[0];
        assert_eq!(window.bounds, None);
        assert_eq!(window.placement, wxp_core::Placement::Normal);
        assert_eq!(window.active_tab, 0);
        assert_eq!(window.tabs[0].title, "");
        assert_eq!(window.tabs[0].alias, None);
        assert_eq!(store.list().expect("list").len(), 1);

        store.save(&loaded).expect("save");
        let written = fs::read_to_string(&path).expect("read");
        assert!(written.contains(&format!("\"schema\": {SCHEMA_VERSION}")));
    }

    #[test]
    fn reports_newer_schema_without_quarantining() {
        let (dir, store) = store();
        let mut newer = preset("Future", 9);
        newer.schema = SCHEMA_VERSION + 1;
        let path = dir
            .path()
            .join("presets")
            .join(format!("{}.json", newer.id));
        write_json(&path, &newer).expect("write");

        let error = store.load(newer.id).expect_err("newer schema");
        assert!(matches!(
            error,
            StoreError::SchemaTooNew { found, supported }
                if found == SCHEMA_VERSION + 1 && supported == SCHEMA_VERSION
        ));
        assert!(path.exists());
        assert!(!dir.path().join("corrupt").exists());

        let error = store.list().expect_err("newer schema in list");
        assert!(matches!(error, StoreError::SchemaTooNew { .. }));
        assert!(path.exists());
    }

    #[test]
    fn load_reports_and_quarantines_corrupt_preset() {
        let (dir, store) = store();
        let id = Uuid::from_u128(5);
        let path = dir.path().join("presets").join(format!("{id}.json"));
        fs::create_dir_all(path.parent().expect("parent")).expect("mkdir");
        fs::write(&path, b"garbage").expect("write");

        let error = store.load(id).expect_err("must fail");
        assert!(matches!(error, StoreError::Corrupt { .. }));
        assert!(!path.exists());
    }

    #[test]
    fn list_ignores_backups_and_other_files() {
        let (dir, store) = store();
        let item = preset("Work", 1);
        store.save(&item).expect("save");
        store.save(&item).expect("overwrite creates .bak");
        fs::write(dir.path().join("presets").join("notes.txt"), b"hello").expect("write");

        let listed = store.list().expect("list");
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].id, item.id);
    }

    #[test]
    fn save_rejects_invalid_preset() {
        let (_dir, store) = store();
        let mut invalid = preset("Work", 1);
        invalid.name = "   ".to_owned();
        let error = store.save(&invalid).expect_err("must fail");
        assert!(matches!(error, StoreError::Corrupt { .. }));
    }
}
