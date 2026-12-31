//! Restore planning and execution.
//!
//! Planning ([`plan_restore`]) is a pure function over snapshots and the
//! monitor environment; execution ([`restore_windows`]) applies the plan
//! through the `Explorer` port and collects partial failures into a report.

use std::fmt;
use std::time::Duration;

use crate::domain::{Location, MonitorId, PixelRect, Placement, WindowHandle};

mod execute;
mod plan;

pub use execute::restore_windows;
pub use plan::plan_restore;

/// Options controlling how a snapshot is restored.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RestorePolicy {
    /// Apply saved window geometry (bounds and placement).
    pub restore_bounds: bool,
    /// Bring the last restored window to the foreground when done.
    pub activate_last: bool,
}

impl Default for RestorePolicy {
    fn default() -> Self {
        Self {
            restore_bounds: true,
            activate_last: true,
        }
    }
}

/// Pure result of planning a restore: what will be opened, where and in which order.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RestorePlan {
    pub windows: Vec<PlannedWindow>,
    pub warnings: Vec<RestoreWarning>,
}

/// One window to open.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PlannedWindow {
    pub bounds: Option<PixelRect>,
    pub placement: Placement,
    pub monitor: Option<MonitorId>,
    pub tabs: Vec<Location>,
    pub active_tab: usize,
}

/// A non-fatal adjustment made while planning.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RestoreWarning {
    EmptyWindow {
        window_index: usize,
    },
    NoMonitors {
        window_index: usize,
    },
    MonitorFallback {
        window_index: usize,
        requested: MonitorId,
        used: MonitorId,
    },
    BoundsClamped {
        window_index: usize,
        from: PixelRect,
        to: PixelRect,
    },
    ActiveTabAdjusted {
        window_index: usize,
        requested: usize,
        used: usize,
    },
    MinimizedRestored {
        window_index: usize,
    },
}

impl fmt::Display for RestoreWarning {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::EmptyWindow { window_index } => {
                write!(
                    f,
                    "window #{}: skipped because it has no tabs",
                    window_index + 1
                )
            }
            Self::NoMonitors { window_index } => write!(
                f,
                "window #{}: monitor information is unavailable, bounds kept as is",
                window_index + 1
            ),
            Self::MonitorFallback {
                window_index,
                requested,
                used,
            } => write!(
                f,
                "window #{}: monitor {} was not found, using {}",
                window_index + 1,
                requested.as_str(),
                used.as_str()
            ),
            Self::BoundsClamped {
                window_index,
                from,
                to,
            } => write!(
                f,
                "window #{}: bounds clamped to the work area ({from:?} -> {to:?})",
                window_index + 1
            ),
            Self::ActiveTabAdjusted {
                window_index,
                requested,
                used,
            } => write!(
                f,
                "window #{}: active tab {requested} adjusted to {used}",
                window_index + 1
            ),
            Self::MinimizedRestored { window_index } => write!(
                f,
                "window #{}: minimized state will be restored as normal",
                window_index + 1
            ),
        }
    }
}

/// Stage of a restore operation that failed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RestoreStage {
    OpenWindow,
    SetBounds,
    OpenTab,
    Navigate,
    Activate,
    Focus,
}

impl fmt::Display for RestoreStage {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::OpenWindow => "open_window",
            Self::SetBounds => "set_bounds",
            Self::OpenTab => "open_tab",
            Self::Navigate => "navigate",
            Self::Activate => "activate",
            Self::Focus => "focus",
        })
    }
}

/// One failed step. A failure never aborts the whole restore.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RestoreFailure {
    pub window_index: usize,
    pub tab_index: Option<usize>,
    pub location: Option<String>,
    pub stage: RestoreStage,
    pub error: String,
}

/// Result of a restore run.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RestoreReport {
    pub windows_ok: usize,
    pub windows_failed: usize,
    pub tabs_ok: usize,
    pub tabs_failed: usize,
    pub failures: Vec<RestoreFailure>,
    pub warnings: Vec<RestoreWarning>,
    pub elapsed: Duration,
}

impl RestoreReport {
    pub fn has_failures(&self) -> bool {
        !self.failures.is_empty()
    }
}

/// Progress callbacks. Every method is optional.
pub trait RestoreSink {
    fn window_started(&self, _window: usize, _total: usize) {}
    /// Called as soon as a new Explorer window exists (before bounds and tabs
    /// are applied), so live UI can attach to it without waiting for the end.
    fn window_opened(&self, _window: usize, _handle: WindowHandle) {}
    fn tab_opened(&self, _window: usize, _tab: usize, _total: usize) {}
    fn warning(&self, _warning: &RestoreWarning) {}
    fn finished(&self, _report: &RestoreReport) {}
}

#[cfg(test)]
mod tests;
