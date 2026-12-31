#![forbid(unsafe_code)]
//! Domain model, ports and application services for WinExplorer+.
//!
//! This crate is platform independent on purpose: it must not depend on the
//! `windows` crate, perform I/O or know anything about UI toolkits. Everything
//! that touches the operating system lives in adapter crates (`wxp-explorer`,
//! `wxp-store`).

pub mod domain;
pub mod ports;
pub mod services;
pub mod settings;

pub use domain::{
    ALIAS_SCHEMA_VERSION, AliasSnapshot, DomainError, Environment, LabeledTab, Location,
    LocationKind, MAX_ALIAS_CHARS, MAX_LABEL_CHARS, MonitorId, MonitorInfo, ObservedTab, PixelRect,
    Placement, Preset, PresetMeta, SCHEMA_VERSION, SessionSnapshot, SessionSource, TabAliasRecord,
    TabColor, TabLabel, TabLabels, TabSlot, TabSnapshot, UnixSeconds, WindowHandle, WindowInfo,
    WindowSnapshot, reconcile, reconcile_live_labels, reconcile_locations, snapshot_tabs,
    validate_alias,
};
pub use ports::{
    AliasStore, Explorer, ExplorerError, PresetStore, SessionStore, SettingsStore, StoreError,
};
pub use services::{
    AutosaveDecision, AutosaveTracker, LabelError, LabelService, PlannedWindow, PresetError,
    PresetService, RestoreFailure, RestorePlan, RestorePolicy, RestoreReport, RestoreSink,
    RestoreStage, RestoreWarning, SessionError, SessionService, plan_restore, restore_windows,
};
pub use settings::{
    AUTOSAVE_INTERVAL_OPTIONS_MS, AutosaveSettings, Hotkey, HotkeyKey, MAX_INTERVAL_MS,
    MAX_SNAPSHOT_LIMIT, MIN_POLL_INTERVAL_MS, MIN_SNAPSHOT_LIMIT, SESSION_HISTORY_LIMIT,
    SETTINGS_SCHEMA, Settings, StartupSettings, normalize_autosave_interval_ms,
};
