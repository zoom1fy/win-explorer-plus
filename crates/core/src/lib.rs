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

pub use domain::{
    ALIAS_SCHEMA_VERSION, AliasSnapshot, DomainError, Environment, Location, LocationKind,
    MAX_ALIAS_CHARS, MAX_LABEL_CHARS, MonitorId, MonitorInfo, ObservedTab, PixelRect, Placement,
    Preset, PresetMeta, SCHEMA_VERSION, SessionSnapshot, SessionSource, TabAliasRecord, TabColor,
    TabLabel, TabLabels, TabSlot, TabSnapshot, UnixSeconds, WindowHandle, WindowInfo,
    WindowSnapshot, reconcile, reconcile_locations, snapshot_tabs, validate_alias,
};
pub use ports::{Explorer, ExplorerError, PresetStore, SessionStore, StoreError};
pub use services::{
    AutosaveDecision, AutosaveTracker, PlannedWindow, PresetError, PresetService, RestoreFailure,
    RestorePlan, RestorePolicy, RestoreReport, RestoreSink, RestoreStage, RestoreWarning,
    SessionError, SessionService, plan_restore, restore_windows,
};
