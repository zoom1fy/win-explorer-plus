//! Application settings model.
//!
//! The settings live in `wxp-core` because they describe application policy
//! shared by every adapter (autosave, startup prompt, snapshot retention and,
//! later, alias rules and language). Persistence belongs to `wxp-store`; this
//! module is pure data with validation and clamping, testable without I/O.

use serde::{Deserialize, Serialize};

/// Version of the persisted settings format.
pub const SETTINGS_SCHEMA: u32 = 1;

/// Preset choices for the autosave poll interval: 10 s, 30 s, 60 s and 5 min.
pub const AUTOSAVE_INTERVAL_OPTIONS_MS: [u64; 4] = [10_000, 30_000, 60_000, 300_000];
/// Fastest allowed autosave poll interval (10 seconds).
pub const MIN_POLL_INTERVAL_MS: u64 = AUTOSAVE_INTERVAL_OPTIONS_MS[0];
/// Upper bound for configurable intervals (five minutes).
pub const MAX_INTERVAL_MS: u64 = AUTOSAVE_INTERVAL_OPTIONS_MS[3];
/// Default number of recent snapshots kept in `<data dir>/sessions`.
pub const SESSION_HISTORY_LIMIT: usize = 5;
/// Minimum number of session snapshots kept in `sessions/`.
pub const MIN_SNAPSHOT_LIMIT: usize = 1;
/// Maximum number of session snapshots kept in `sessions/`.
pub const MAX_SNAPSHOT_LIMIT: usize = 20;

/// Snaps an arbitrary poll interval to the nearest preset choice.
pub fn normalize_autosave_interval_ms(value: u64) -> u64 {
    AUTOSAVE_INTERVAL_OPTIONS_MS
        .iter()
        .copied()
        .min_by_key(|option| option.abs_diff(value))
        .unwrap_or(MIN_POLL_INTERVAL_MS)
}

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

#[cfg(test)]
mod tests {
    use super::*;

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
    fn sanitized_clamps_values_and_restores_the_current_schema() {
        let settings = Settings {
            schema: 0,
            autosave: AutosaveSettings {
                enabled: false,
                poll_interval_ms: 1,
                debounce_ms: 999_999,
                history_limit: 999,
            },
            startup: StartupSettings {
                prompt_restore: false,
                start_minimized: false,
            },
        };
        let sanitized = settings.sanitized();
        assert_eq!(sanitized.schema, SETTINGS_SCHEMA);
        assert!(!sanitized.autosave.enabled);
        assert_eq!(sanitized.autosave.poll_interval_ms, MIN_POLL_INTERVAL_MS);
        assert_eq!(sanitized.autosave.debounce_ms, MAX_INTERVAL_MS);
        assert_eq!(sanitized.autosave.history_limit, MAX_SNAPSHOT_LIMIT);
        assert!(!sanitized.startup.prompt_restore);
        assert!(!sanitized.startup.start_minimized);
    }
}
