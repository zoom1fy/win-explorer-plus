//! Application services.
//!
//! These orchestrate the ports (`Explorer`, `PresetStore`, `SessionStore`) and
//! contain no operating-system code:
//!
//! * [`SessionService`] — capture and restore a full session;
//! * [`PresetService`] — named presets: save/list/resolve/rename/delete/alias/restore;
//! * [`LabelService`] — load/merge/persist live aliases and colors;
//! * [`plan_restore`] — pure restore planning (geometry, clamping, validation);
//! * [`restore_windows`] — shared restore routine used by sessions and presets.

mod autosave;
mod labels;
mod preset;
mod restore;
mod session;

#[cfg(test)]
mod test_support;

pub use autosave::{AutosaveDecision, AutosaveTracker};
pub use labels::{LabelError, LabelService};
pub use preset::{PresetError, PresetService};
pub use restore::{
    PlannedWindow, RestoreFailure, RestorePlan, RestorePolicy, RestoreReport, RestoreSink,
    RestoreStage, RestoreWarning, plan_restore, restore_windows,
};
pub use session::{SessionError, SessionService};
