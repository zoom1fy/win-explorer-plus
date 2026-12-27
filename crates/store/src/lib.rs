#![forbid(unsafe_code)]
//! Persistence for WinExplorer+.
//!
//! Layout (under `%APPDATA%\WinExplorerPlus` unless `WXP_DATA_DIR` is set):
//!
//! ```text
//! settings.json
//! session.json
//! aliases.json  aliases of live tabs (reconciled by window and location)
//! sessions/     history of auto snapshots
//! presets/      one <uuid>.json per preset
//! logs/         wxp.log.YYYY-MM-DD
//! corrupt/      files that failed to parse
//! updates/      downloaded and verified update installers
//! ```
//!
//! Every write goes through [`atomic::write_atomic`]: a temporary file, an
//! `fsync`, then an atomic replace. The previous version is kept as `.bak`.

pub mod aliases;
pub mod atomic;
pub mod json;
pub mod paths;
pub mod presets;
pub mod session;
pub mod settings;

pub use aliases::FileAliasStore;
pub use atomic::{quarantine, read_optional, read_with_backup, write_atomic};
pub use json::{read_json, write_json};
pub use paths::Paths;
pub use presets::FilePresetStore;
pub use session::{FileSessionStore, SESSION_HISTORY_LIMIT, SessionHistoryEntry};
pub use settings::{
    AUTOSAVE_INTERVAL_OPTIONS_MS, AutosaveSettings, MAX_INTERVAL_MS, MAX_SNAPSHOT_LIMIT,
    MIN_POLL_INTERVAL_MS, MIN_SNAPSHOT_LIMIT, SETTINGS_SCHEMA, Settings, StartupSettings,
    load_settings, normalize_autosave_interval_ms, save_settings,
};
