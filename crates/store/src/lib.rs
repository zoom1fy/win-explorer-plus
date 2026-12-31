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
pub use session::{FileSessionStore, SessionHistoryEntry};
pub use settings::{FileSettingsStore, load_settings, save_settings};
pub use wxp_core::SESSION_HISTORY_LIMIT;
