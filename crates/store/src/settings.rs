use wxp_core::{SETTINGS_SCHEMA, Settings, SettingsStore, StoreError};

use crate::Paths;
use crate::atomic::quarantine;
use crate::json::{read_json, write_json};

/// File-backed settings: `<data dir>/settings.json`.
#[derive(Clone, Debug)]
pub struct FileSettingsStore {
    paths: Paths,
}

impl FileSettingsStore {
    pub fn new(paths: Paths) -> Self {
        Self { paths }
    }
}

impl SettingsStore for FileSettingsStore {
    fn load(&self) -> Result<Settings, StoreError> {
        load_settings(&self.paths)
    }

    fn save(&self, settings: &Settings) -> Result<Settings, StoreError> {
        save_settings(&self.paths, settings)
    }
}

/// Loads `settings.json`, creating it with defaults on first launch.
///
/// A hand-edited file with broken JSON is moved to `corrupt/` and replaced
/// with defaults instead of blocking the application at startup.
pub fn load_settings(paths: &Paths) -> Result<Settings, StoreError> {
    let path = paths.settings_file();
    match read_json::<Settings>(&path) {
        Ok(Some(settings)) => {
            if settings.schema > SETTINGS_SCHEMA {
                return Err(StoreError::SchemaTooNew {
                    found: settings.schema,
                    supported: SETTINGS_SCHEMA,
                });
            }
            Ok(settings.sanitized())
        }
        Ok(None) => {
            let settings = Settings::default();
            write_json(&path, &settings)?;
            Ok(settings)
        }
        Err(StoreError::Json { .. }) => {
            let moved = quarantine(&path, &paths.corrupt_dir())?;
            tracing::warn!(
                path = %path.display(),
                moved = ?moved,
                "invalid settings.json moved to corrupt/; using defaults"
            );
            let settings = Settings::default();
            write_json(&path, &settings)?;
            Ok(settings)
        }
        Err(error) => Err(error),
    }
}

/// Validates, sanitizes and atomically writes `settings.json`.
pub fn save_settings(paths: &Paths, settings: &Settings) -> Result<Settings, StoreError> {
    let settings = settings.clone().sanitized();
    write_json(&paths.settings_file(), &settings)?;
    Ok(settings)
}

#[cfg(test)]
mod tests {
    use super::*;
    use wxp_core::{
        AUTOSAVE_INTERVAL_OPTIONS_MS, Hotkey, HotkeyKey, MAX_INTERVAL_MS, MAX_SNAPSHOT_LIMIT,
        MIN_POLL_INTERVAL_MS, MIN_SNAPSHOT_LIMIT, SESSION_HISTORY_LIMIT,
        normalize_autosave_interval_ms,
    };

    fn paths(dir: &tempfile::TempDir) -> Paths {
        Paths::at(dir.path())
    }

    #[test]
    fn file_store_port_loads_defaults_and_saves() {
        let dir = tempfile::tempdir().expect("tempdir");
        let store = FileSettingsStore::new(paths(&dir));
        let mut settings = store.load().expect("load");
        assert_eq!(settings, Settings::default());
        settings.autosave.history_limit = 9;
        let saved = store.save(&settings).expect("save");
        assert_eq!(saved.autosave.history_limit, 9);
        assert_eq!(store.load().expect("reload"), saved);
    }

    #[test]
    fn first_load_creates_defaults() {
        let dir = tempfile::tempdir().expect("tempdir");
        let paths = paths(&dir);

        let settings = load_settings(&paths).expect("load");
        assert_eq!(settings, Settings::default());
        assert_eq!(settings.autosave.poll_interval_ms, 30_000);
        assert_eq!(settings.autosave.debounce_ms, 500);
        assert_eq!(settings.autosave.history_limit, SESSION_HISTORY_LIMIT);
        assert!(settings.autosave.enabled);
        assert!(settings.startup.prompt_restore);
        assert!(settings.startup.start_minimized);
        assert_eq!(settings.hotkey, Hotkey::default());
        assert!(paths.settings_file().exists());
    }

    #[test]
    fn saves_and_loads_changes() {
        let dir = tempfile::tempdir().expect("tempdir");
        let paths = paths(&dir);
        let mut settings = load_settings(&paths).expect("load");
        settings.autosave.enabled = false;
        settings.autosave.poll_interval_ms = 60_000;
        settings.autosave.history_limit = 8;
        settings.startup.prompt_restore = false;
        settings.startup.start_minimized = false;
        settings.hotkey = Hotkey::new(
            true,
            true,
            false,
            false,
            HotkeyKey::parse("K").expect("key"),
        )
        .expect("hotkey");

        let saved = save_settings(&paths, &settings).expect("save");
        assert_eq!(saved, settings);
        assert_eq!(load_settings(&paths).expect("load"), settings);
    }

    #[test]
    fn missing_fields_fall_back_to_defaults() {
        let dir = tempfile::tempdir().expect("tempdir");
        let paths = paths(&dir);
        std::fs::write(
            paths.settings_file(),
            br#"{ "future_flag": true, "autosave": { "enabled": false, "future_option": 1 } }"#,
        )
        .expect("write");

        let settings = load_settings(&paths).expect("load");
        assert_eq!(settings.schema, SETTINGS_SCHEMA);
        assert!(!settings.autosave.enabled);
        assert_eq!(settings.autosave.poll_interval_ms, 30_000);
        assert_eq!(settings.autosave.debounce_ms, 500);
        assert_eq!(settings.autosave.history_limit, SESSION_HISTORY_LIMIT);
        assert!(settings.startup.prompt_restore);
        assert!(settings.startup.start_minimized);
        assert_eq!(settings.hotkey, Hotkey::default());
    }

    #[test]
    fn schema_one_settings_migrate_to_schema_two_with_the_default_hotkey() {
        let dir = tempfile::tempdir().expect("tempdir");
        let paths = paths(&dir);
        let legacy = br#"{ "schema": 1, "autosave": { "enabled": false } }"#;
        std::fs::write(paths.settings_file(), legacy).expect("write");

        let settings = load_settings(&paths).expect("load");
        assert!(!settings.autosave.enabled);
        assert_eq!(settings.hotkey, Hotkey::default());
        assert_eq!(std::fs::read(paths.settings_file()).expect("read"), legacy);

        save_settings(&paths, &settings).expect("save");
        let written = std::fs::read_to_string(paths.settings_file()).expect("read");
        assert!(written.contains(&format!("\"schema\": {SETTINGS_SCHEMA}")));
        assert!(written.contains("\"prompt_restore\": true"));
        assert!(written.contains("\"hotkey\""));
        assert!(written.contains("\"key\": \"E\""));
    }

    #[test]
    fn invalid_hotkey_falls_back_to_default() {
        let dir = tempfile::tempdir().expect("tempdir");
        let paths = paths(&dir);
        std::fs::write(
            paths.settings_file(),
            br#"{ "schema": 2, "hotkey": { "ctrl": false, "alt": false, "shift": false, "win": false, "key": "Bogus" } }"#,
        )
        .expect("write");

        let settings = load_settings(&paths).expect("load");
        assert_eq!(settings.hotkey, Hotkey::default());
    }

    #[test]
    fn rejects_newer_schema_without_rewriting() {
        let dir = tempfile::tempdir().expect("tempdir");
        let paths = paths(&dir);
        let newer = br#"{ "schema": 3, "autosave": { "enabled": false } }"#;
        std::fs::write(paths.settings_file(), newer).expect("write");

        let error = load_settings(&paths).expect_err("newer schema");
        assert!(matches!(
            error,
            StoreError::SchemaTooNew {
                found: 3,
                supported
            } if supported == SETTINGS_SCHEMA
        ));
        assert_eq!(std::fs::read(paths.settings_file()).expect("read"), newer);
        assert!(!paths.corrupt_dir().exists());
    }

    #[test]
    fn sanitizes_unreasonable_intervals() {
        let mut settings = Settings::default();
        settings.autosave.poll_interval_ms = 1;
        settings.autosave.debounce_ms = 999_999;
        settings.autosave.history_limit = 999;

        let saved =
            save_settings(&paths(&tempfile::tempdir().expect("tempdir")), &settings).expect("save");
        assert_eq!(saved.autosave.poll_interval_ms, MIN_POLL_INTERVAL_MS);
        assert_eq!(saved.autosave.debounce_ms, MAX_INTERVAL_MS);
        assert_eq!(saved.autosave.history_limit, MAX_SNAPSHOT_LIMIT);

        settings.autosave.history_limit = 0;
        settings.autosave.poll_interval_ms = 999_999;
        let saved =
            save_settings(&paths(&tempfile::tempdir().expect("tempdir")), &settings).expect("save");
        assert_eq!(saved.autosave.history_limit, MIN_SNAPSHOT_LIMIT);
        assert_eq!(saved.autosave.poll_interval_ms, MAX_INTERVAL_MS);
    }

    #[test]
    fn normalizes_poll_interval_to_the_preset_choices() {
        for option in AUTOSAVE_INTERVAL_OPTIONS_MS {
            assert_eq!(normalize_autosave_interval_ms(option), option);
        }
        assert_eq!(normalize_autosave_interval_ms(0), 10_000);
        assert_eq!(normalize_autosave_interval_ms(1_000), 10_000);
        assert_eq!(normalize_autosave_interval_ms(25_000), 30_000);
        assert_eq!(normalize_autosave_interval_ms(90_000), 60_000);
        assert_eq!(normalize_autosave_interval_ms(1_000_000), 300_000);
    }

    #[test]
    fn corrupt_json_is_quarantined_and_defaults_are_written() {
        let dir = tempfile::tempdir().expect("tempdir");
        let paths = paths(&dir);
        std::fs::write(paths.settings_file(), b"{ not json").expect("write");

        let settings = load_settings(&paths).expect("load");
        assert_eq!(settings, Settings::default());
        assert_eq!(
            std::fs::read_dir(paths.corrupt_dir())
                .expect("corrupt dir")
                .count(),
            1
        );
        assert!(paths.settings_file().exists());
    }
}
