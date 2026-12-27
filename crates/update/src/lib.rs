#![deny(unsafe_op_in_unsafe_fn)]
//! Auto-update support shared by `wxp` and `wxp-desktop`.
//!
//! The crate is a platform adapter: it checks the configured release API,
//! selects the exact installer and `SHA256SUMS.txt` assets, downloads and
//! verifies the installer through WinHTTP, and launches it silently.
//!
//! Pure logic (version parsing and comparison, release JSON parsing and asset
//! selection, checksum parsing, URL parsing and environment configuration) is
//! kept independent of the network and the OS so it can be unit-tested with
//! table-driven tests. Only [`http`](self) contains `unsafe` WinHTTP calls.
//!
//! Environment overrides (used by tests and local mock servers):
//!
//! * `WXP_UPDATE_API_URL` — release API URL (GitHub "latest release" shape);
//! * `WXP_UPDATE_ALLOW_HTTP=1` — explicitly allow plain HTTP downloads;
//! * `WXP_UPDATE_DISABLE=1` — disables desktop background checks.

mod checksum;
mod config;
mod http;
mod installer;
mod relaunch;
mod release;
mod url;
mod version;

pub use config::{
    ALLOW_HTTP_ENV, API_URL_ENV, DEFAULT_API_URL, DISABLE_ENV, UpdateConfig, updates_disabled,
};
pub use installer::{
    MAX_INSTALLER_BYTES, SILENT_INSTALL_ARGS, download_and_verify, launch_installer,
};
pub use relaunch::{FINISH_UPDATE_FLAG, finish_update_helper};
pub use release::{UpdateInfo, check_for_update, parse_latest_release};
pub use version::{Version, current_version};
