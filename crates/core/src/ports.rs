//! Ports (traits) implemented by adapter crates.
//!
//! These are the only boundaries between the domain and the operating system.
//! Errors live here as well so the domain never has to depend on an adapter.

use thiserror::Error;
use uuid::Uuid;

use crate::domain::{
    AliasSnapshot, Environment, Location, ObservedTab, PixelRect, Placement, Preset, PresetMeta,
    SessionSnapshot, TabSlot, WindowHandle, WindowInfo,
};
use crate::settings::Settings;

/// Access to Windows 11 File Explorer windows and tabs.
pub trait Explorer {
    fn windows(&self) -> Result<Vec<WindowInfo>, ExplorerError>;

    fn tabs(&self, window: WindowHandle) -> Result<Vec<ObservedTab>, ExplorerError>;

    fn active_tab(&self, window: WindowHandle) -> Result<Option<usize>, ExplorerError>;

    /// Opens a new Explorer window at a neutral location and waits until it
    /// has a live shell browser.
    fn open_window(&self) -> Result<WindowHandle, ExplorerError>;

    /// Opens a new tab in `window` and returns its slot.
    fn open_tab(&self, window: WindowHandle) -> Result<TabSlot, ExplorerError>;

    fn navigate(&self, slot: TabSlot, to: &Location) -> Result<(), ExplorerError>;

    fn activate(&self, slot: TabSlot) -> Result<(), ExplorerError>;

    fn close(&self, slot: TabSlot) -> Result<(), ExplorerError>;

    fn set_bounds(
        &self,
        window: WindowHandle,
        rect: PixelRect,
        placement: Placement,
    ) -> Result<(), ExplorerError>;

    /// Brings a window to the foreground. Failures are not critical.
    fn focus_window(&self, window: WindowHandle) -> Result<(), ExplorerError>;

    fn environment(&self) -> Result<Environment, ExplorerError>;
}

/// Persisted, named presets.
pub trait PresetStore {
    fn list(&self) -> Result<Vec<PresetMeta>, StoreError>;
    fn load(&self, id: Uuid) -> Result<Option<Preset>, StoreError>;
    fn save(&self, preset: &Preset) -> Result<(), StoreError>;
    fn delete(&self, id: Uuid) -> Result<(), StoreError>;
}

/// Last captured session, used for crash/reboot recovery.
pub trait SessionStore {
    fn load(&self) -> Result<Option<SessionSnapshot>, StoreError>;
    fn save(&self, session: &SessionSnapshot) -> Result<(), StoreError>;
    fn clear(&self) -> Result<(), StoreError>;
}

/// Persisted live tab labels (`aliases.json`).
///
/// `save` validates the snapshot and returns a store error when it is invalid
/// or cannot be written.
pub trait AliasStore {
    fn load(&self) -> Result<Option<AliasSnapshot>, StoreError>;
    fn save(&self, snapshot: &AliasSnapshot) -> Result<(), StoreError>;
}

/// Application settings (`settings.json`).
pub trait SettingsStore {
    fn load(&self) -> Result<Settings, StoreError>;
    fn save(&self, settings: &Settings) -> Result<Settings, StoreError>;
}

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum ExplorerError {
    #[error("{op} failed (HRESULT 0x{hresult:08X})")]
    Com { op: &'static str, hresult: i32 },

    #[error("UI Automation is not available")]
    UiaUnavailable,

    #[error("UI Automation error in {op}: {message}")]
    Uia { op: &'static str, message: String },

    #[error("the window no longer exists")]
    WindowGone,

    #[error("timeout in {op} after {ms} ms")]
    Timeout { op: &'static str, ms: u64 },

    #[error("unsupported operation: {0}")]
    Unsupported(&'static str),

    #[error("path does not exist: {0}")]
    PathNotFound(String),

    #[error("no Explorer windows found")]
    NoWindows,

    #[error("the Explorer worker is not available")]
    WorkerUnavailable,

    #[error("{0}")]
    Other(String),
}

impl ExplorerError {
    pub fn com(op: &'static str, hresult: i32) -> Self {
        Self::Com { op, hresult }
    }

    pub fn uia(op: &'static str, message: impl Into<String>) -> Self {
        Self::Uia {
            op,
            message: message.into(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum StoreError {
    #[error("i/o error while {op}: {message}")]
    Io { op: &'static str, message: String },

    #[error("invalid JSON in {path}: {message}")]
    Json { path: String, message: String },

    #[error("unsupported store schema {found} (supported: {supported})")]
    SchemaTooNew { found: u32, supported: u32 },

    #[error("corrupt file {path}: {message}")]
    Corrupt { path: String, message: String },

    #[error("data directory is not writable: {path}")]
    NotWritable { path: String },

    #[error("{0}")]
    Other(String),
}

impl StoreError {
    pub fn io(op: &'static str, error: &std::io::Error) -> Self {
        Self::Io {
            op,
            message: error.to_string(),
        }
    }
}
