use serde::{Deserialize, Serialize};
use wxp_core::StoreError;

use crate::Paths;
use crate::atomic::quarantine;
use crate::json::{read_json, write_json};
use crate::session::SESSION_HISTORY_LIMIT;

/// Version of the settings format.
pub const SETTINGS_SCHEMA: u32 = 1;

/// Preset choices for the autosave poll interval: 10 s, 30 s, 60 s and 5 min.
pub const AUTOSAVE_INTERVAL_OPTIONS_MS: [u64; 4] = [10_000, 30_000, 60_000, 300_000];
/// Fastest allowed autosave poll interval (10 seconds).
pub const MIN_POLL_INTERVAL_MS: u64 = AUTOSAVE_INTERVAL_OPTIONS_MS[0];
/// Upper bound for configurable intervals (five minutes).
pub const MAX_INTERVAL_MS: u64 = AUTOSAVE_INTERVAL_OPTIONS_MS[3];
/// Snaps an arbitrary poll interval to the nearest preset choice.
pub fn normalize_autosave_interval_ms(value: u64) -> u64 {
    AUTOSAVE_INTERVAL_OPTIONS_MS
        .iter()
        .copied()
        .min_by_key(|option| option.abs_diff(value))
        .unwrap_or(MIN_POLL_INTERVAL_MS)
}
/// Minimum number of session snapshots kept in `sessions/`.
pub const MIN_SNAPSHOT_LIMIT: usize = 1;
/// Maximum number of session snapshots kept in `sessions/`.
pub const MAX_SNAPSHOT_LIMIT: usize = 20;

/// Application settings stored in `<data dir>/settings.json`.
///
/// Unknown fields are ignored and missing fields fall back to defaults, so the
/// file stays forward/backward compatible.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub schema: u32,
    pub autosave: AutosaveSettings,
    pub startup: StartupSettings,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            schema: SETTINGS_SCHEMA,
            autosave: AutosaveSettings::default(),
            startup: StartupSettings::default(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct AutosaveSettings {
    /// Capture Explorer windows in the background and keep `session.json` fresh.
    pub enabled: bool,
    /// How often the monitor polls Explorer (milliseconds).
    pub poll_interval_ms: u64,
    /// How long the window set must stay unchanged before saving (milliseconds).
    pub debounce_ms: u64,
    /// How many recent snapshots are kept in `sessions/`.
    pub history_limit: usize,
}

impl Default for AutosaveSettings {
    fn default() -> Self {
        Self {
            enabled: true,
            poll_interval_ms: 30_000,
            debounce_ms: 500,
            history_limit: SESSION_HISTORY_LIMIT,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct StartupSettings {
    /// After a reboot, ask before restoring the session saved in the previous boot.
    pub prompt_restore: bool,
    /// Start in the tray without opening the settings window.
    pub start_minimized: bool,
}

impl Default for StartupSettings {
    fn default() -> Self {
        Self {
            prompt_restore: true,
            start_minimized: true,
        }
    }
}

impl Settings {
    /// Clamps hand-edited values to sane bounds.
    pub fn sanitized(self) -> Self {
        Self {
            schema: SETTINGS_SCHEMA,
            autosave: AutosaveSettings {
                enabled: self.autosave.enabled,
                poll_interval_ms: normalize_autosave_interval_ms(self.autosave.poll_interval_ms),
                debounce_ms: self.autosave.debounce_ms.min(MAX_INTERVAL_MS),
                history_limit: self
                    .autosave
                    .history_limit
                    .clamp(MIN_SNAPSHOT_LIMIT, MAX_SNAPSHOT_LIMIT),
            },
            startup: self.startup,
        }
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

    fn paths(dir: &tempfile::TempDir) -> Paths {
        Paths::at(dir.path())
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
    }

    #[test]
    fn legacy_settings_are_rewritten_with_current_schema_on_save() {
        let dir = tempfile::tempdir().expect("tempdir");
        let paths = paths(&dir);
        let legacy = br#"{ "autosave": { "enabled": false } }"#;
        std::fs::write(paths.settings_file(), legacy).expect("write");

        let settings = load_settings(&paths).expect("load");
        assert_eq!(std::fs::read(paths.settings_file()).expect("read"), legacy);

        save_settings(&paths, &settings).expect("save");
        let written = std::fs::read_to_string(paths.settings_file()).expect("read");
        assert!(written.contains(&format!("\"schema\": {SETTINGS_SCHEMA}")));
        assert!(written.contains("\"prompt_restore\": true"));
    }

    #[test]
    fn rejects_newer_schema_without_rewriting() {
        let dir = tempfile::tempdir().expect("tempdir");
        let paths = paths(&dir);
        let newer = br#"{ "schema": 2, "autosave": { "enabled": false } }"#;
        std::fs::write(paths.settings_file(), newer).expect("write");

        let error = load_settings(&paths).expect_err("newer schema");
        assert!(matches!(
            error,
            StoreError::SchemaTooNew {
                found: 2,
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
