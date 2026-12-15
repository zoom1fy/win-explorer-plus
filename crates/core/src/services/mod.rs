//! Application services.
//!
//! These orchestrate the ports (`Explorer`, `PresetStore`, `SessionStore`) and
//! contain no operating-system code:
//!
//! * [`SessionService`] — capture and restore a full session;
//! * [`plan_restore`] — pure restore planning (geometry, clamping, validation);
//! * [`restore_windows`] — shared restore routine used by sessions and, in
//!   phase 2, presets.

mod restore;
mod session;

#[cfg(test)]
mod test_support;

pub use restore::{
    PlannedWindow, RestoreFailure, RestorePlan, RestorePolicy, RestoreReport, RestoreSink,
    RestoreStage, RestoreWarning, plan_restore, restore_windows,
};
pub use session::{SessionError, SessionService};
