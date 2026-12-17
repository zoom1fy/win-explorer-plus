use std::fmt;
use std::time::{Duration, Instant};

use crate::domain::{
    Environment, Location, MonitorId, PixelRect, Placement, TabSlot, WindowHandle, WindowSnapshot,
};
use crate::ports::Explorer;

use super::session::SessionError;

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

/// Computes what to open, where and in which order. Pure and deterministic.
///
/// * windows without tabs are dropped with a warning;
/// * bounds are clamped to the saved monitor (or the primary one if the saved
///   monitor is gone);
/// * `Minimized` is restored as `Normal`;
/// * `Maximized` without bounds uses the target monitor's work area;
/// * an out-of-range active tab is clamped to the last tab.
pub fn plan_restore(windows: &[WindowSnapshot], environment: &Environment) -> RestorePlan {
    let mut warnings = Vec::new();
    let mut planned = Vec::with_capacity(windows.len());

    for (window_index, window) in windows.iter().enumerate() {
        if window.tabs.is_empty() {
            warnings.push(RestoreWarning::EmptyWindow { window_index });
            continue;
        }

        let placement = match window.placement {
            Placement::Minimized => {
                warnings.push(RestoreWarning::MinimizedRestored { window_index });
                Placement::Normal
            }
            other => other,
        };

        let (bounds, monitor) =
            plan_geometry(window_index, window, environment, placement, &mut warnings);

        let tabs: Vec<Location> = window.tabs.iter().map(|tab| tab.location.clone()).collect();
        let active_tab = if window.active_tab < tabs.len() {
            window.active_tab
        } else {
            let used = tabs.len() - 1;
            warnings.push(RestoreWarning::ActiveTabAdjusted {
                window_index,
                requested: window.active_tab,
                used,
            });
            used
        };

        planned.push(PlannedWindow {
            bounds,
            placement,
            monitor,
            tabs,
            active_tab,
        });
    }

    RestorePlan {
        windows: planned,
        warnings,
    }
}

fn plan_geometry(
    window_index: usize,
    window: &WindowSnapshot,
    environment: &Environment,
    placement: Placement,
    warnings: &mut Vec<RestoreWarning>,
) -> (Option<PixelRect>, Option<MonitorId>) {
    let bounds = window.bounds;

    if environment.monitors.is_empty() {
        if bounds.is_some() {
            warnings.push(RestoreWarning::NoMonitors { window_index });
        }
        return (bounds, window.monitor.clone());
    }

    let saved_monitor = window.monitor.as_ref().and_then(|id| environment.find(id));
    let chosen = saved_monitor
        .or_else(|| bounds.and_then(|rect| environment.monitor_for(rect)))
        .or_else(|| environment.primary());

    let Some(chosen) = chosen else {
        warnings.push(RestoreWarning::NoMonitors { window_index });
        return (bounds, window.monitor.clone());
    };

    if let Some(requested) = &window.monitor {
        if saved_monitor.is_none() {
            warnings.push(RestoreWarning::MonitorFallback {
                window_index,
                requested: requested.clone(),
                used: chosen.id.clone(),
            });
        }
    }

    let planned_bounds = match bounds {
        Some(rect) => {
            let clamped = rect.clamp_to(chosen.work_area);
            if clamped != rect {
                warnings.push(RestoreWarning::BoundsClamped {
                    window_index,
                    from: rect,
                    to: clamped,
                });
            }
            Some(clamped)
        }
        None if placement == Placement::Maximized => Some(chosen.work_area),
        None => None,
    };

    (planned_bounds, Some(chosen.id.clone()))
}

/// Restores windows from `windows`, reporting partial failures instead of
/// aborting on the first error.
///
/// This is the single restore routine shared by sessions and (in phase 2)
/// presets.
pub fn restore_windows(
    explorer: &dyn Explorer,
    windows: &[WindowSnapshot],
    policy: &RestorePolicy,
    sink: &dyn RestoreSink,
) -> Result<RestoreReport, SessionError> {
    let started = Instant::now();
    let environment = explorer.environment()?;
    let plan = plan_restore(windows, &environment);

    for warning in &plan.warnings {
        tracing::debug!(%warning, "restore warning");
        sink.warning(warning);
    }

    if plan.windows.is_empty() {
        return Err(SessionError::NothingToRestore);
    }

    let mut report = RestoreReport {
        warnings: plan.warnings,
        ..RestoreReport::default()
    };
    let total_windows = plan.windows.len();
    let mut last_active: Option<TabSlot> = None;

    for (window_index, planned) in plan.windows.iter().enumerate() {
        sink.window_started(window_index, total_windows);

        let handle = match explorer.open_window() {
            Ok(handle) => handle,
            Err(error) => {
                report.windows_failed += 1;
                report.tabs_failed += planned.tabs.len();
                report.failures.push(RestoreFailure {
                    window_index,
                    tab_index: None,
                    location: None,
                    stage: RestoreStage::OpenWindow,
                    error: error.to_string(),
                });
                continue;
            }
        };
        report.windows_ok += 1;
        sink.window_opened(window_index, handle);

        if policy.restore_bounds {
            if let Some(bounds) = planned.bounds {
                if let Err(error) = explorer.set_bounds(handle, bounds, planned.placement) {
                    report.failures.push(RestoreFailure {
                        window_index,
                        tab_index: None,
                        location: None,
                        stage: RestoreStage::SetBounds,
                        error: error.to_string(),
                    });
                }
            }
        }

        let total_tabs = planned.tabs.len();
        for (tab_index, location) in planned.tabs.iter().enumerate() {
            let slot = if tab_index == 0 {
                TabSlot {
                    window: handle,
                    index: 0,
                }
            } else {
                match explorer.open_tab(handle) {
                    Ok(slot) => slot,
                    Err(error) => {
                        report.tabs_failed += 1;
                        report.failures.push(RestoreFailure {
                            window_index,
                            tab_index: Some(tab_index),
                            location: Some(location.as_navigate_arg().into_owned()),
                            stage: RestoreStage::OpenTab,
                            error: error.to_string(),
                        });
                        continue;
                    }
                }
            };

            match explorer.navigate(slot, location) {
                Ok(()) => {
                    report.tabs_ok += 1;
                    sink.tab_opened(window_index, tab_index, total_tabs);
                }
                Err(error) => {
                    report.tabs_failed += 1;
                    report.failures.push(RestoreFailure {
                        window_index,
                        tab_index: Some(tab_index),
                        location: Some(location.as_navigate_arg().into_owned()),
                        stage: RestoreStage::Navigate,
                        error: error.to_string(),
                    });
                }
            }
        }

        let active_slot = TabSlot {
            window: handle,
            index: planned.active_tab as u32,
        };
        if let Err(error) = explorer.activate(active_slot) {
            report.failures.push(RestoreFailure {
                window_index,
                tab_index: Some(planned.active_tab),
                location: None,
                stage: RestoreStage::Activate,
                error: error.to_string(),
            });
        }
        last_active = Some(active_slot);
    }

    if policy.activate_last {
        if let Some(slot) = last_active {
            if let Err(error) = explorer.focus_window(slot.window) {
                report.failures.push(RestoreFailure {
                    window_index: total_windows - 1,
                    tab_index: None,
                    location: None,
                    stage: RestoreStage::Focus,
                    error: error.to_string(),
                });
            }
        }
    }

    report.elapsed = started.elapsed();
    sink.finished(&report);
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::{TabSnapshot, WindowSnapshot};
    use crate::services::test_support::{FakeExplorer, RecordingSink, loc, monitor, primary_only};

    fn window(tabs: &[&str], active: usize, bounds: Option<PixelRect>) -> WindowSnapshot {
        let tabs = tabs
            .iter()
            .map(|path| TabSnapshot::new(loc(path), "title"))
            .collect();
        let snapshot = WindowSnapshot::new(tabs, active).expect("window");
        match bounds {
            Some(bounds) => snapshot.with_geometry(Some(bounds), Placement::Normal, None),
            None => snapshot,
        }
    }

    fn empty_window(bounds: Option<PixelRect>) -> WindowSnapshot {
        WindowSnapshot {
            bounds,
            placement: Placement::Normal,
            monitor: None,
            active_tab: 0,
            tabs: Vec::new(),
        }
    }

    fn rect(x: i32, y: i32, w: i32, h: i32) -> PixelRect {
        PixelRect::new(x, y, w, h).expect("rect")
    }

    #[test]
    fn skips_windows_without_tabs() {
        let windows = vec![empty_window(None), window(&[r"C:\Windows"], 0, None)];
        let plan = plan_restore(&windows, &primary_only());
        assert_eq!(plan.windows.len(), 1);
        assert_eq!(
            plan.warnings,
            vec![RestoreWarning::EmptyWindow { window_index: 0 }]
        );
    }

    #[test]
    fn clamps_bounds_to_saved_monitor() {
        let env = Environment {
            monitors: vec![
                monitor("A", rect(0, 0, 1920, 1080), true),
                monitor("B", rect(1920, 0, 1920, 1080), false),
            ],
        };
        let mut w = window(&[r"C:\Windows"], 0, Some(rect(1800, 100, 800, 600)));
        w.monitor = Some(MonitorId::new("B"));
        let plan = plan_restore(&[w], &env);
        assert_eq!(plan.windows[0].bounds, Some(rect(1920, 100, 800, 600)));
        assert_eq!(plan.windows[0].monitor, Some(MonitorId::new("B")));
    }

    #[test]
    fn falls_back_to_primary_when_saved_monitor_is_missing() {
        let mut w = window(&[r"C:\Windows"], 0, Some(rect(100, 100, 800, 600)));
        w.monitor = Some(MonitorId::new("GONE"));
        let plan = plan_restore(&[w], &primary_only());
        assert_eq!(plan.windows[0].monitor, Some(MonitorId::new("PRIMARY")));
        assert_eq!(
            plan.warnings,
            vec![RestoreWarning::MonitorFallback {
                window_index: 0,
                requested: MonitorId::new("GONE"),
                used: MonitorId::new("PRIMARY"),
            }]
        );
    }

    #[test]
    fn normalizes_minimized_and_clamps_active_tab() {
        let mut w = window(&[r"C:\Windows", r"C:\Users"], 0, Some(rect(0, 0, 800, 600)));
        w.placement = Placement::Minimized;
        w.active_tab = 9;
        let plan = plan_restore(&[w], &primary_only());
        assert_eq!(plan.windows[0].placement, Placement::Normal);
        assert_eq!(plan.windows[0].active_tab, 1);
        assert!(
            plan.warnings
                .contains(&RestoreWarning::MinimizedRestored { window_index: 0 })
        );
        assert!(plan.warnings.contains(&RestoreWarning::ActiveTabAdjusted {
            window_index: 0,
            requested: 9,
            used: 1,
        }));
    }

    #[test]
    fn keeps_bounds_when_monitor_information_is_missing() {
        let env = Environment::default();
        let bounds = rect(10, 20, 800, 600);
        let plan = plan_restore(&[window(&[r"C:\Windows"], 0, Some(bounds))], &env);
        assert_eq!(plan.windows[0].bounds, Some(bounds));
        assert_eq!(
            plan.warnings,
            vec![RestoreWarning::NoMonitors { window_index: 0 }]
        );
    }

    #[test]
    fn maximized_without_bounds_uses_work_area() {
        let mut w = window(&[r"C:\Windows"], 0, None);
        w.placement = Placement::Maximized;
        let plan = plan_restore(&[w], &primary_only());
        let env = primary_only();
        assert_eq!(plan.windows[0].bounds, Some(env.monitors[0].work_area));
        assert_eq!(plan.windows[0].placement, Placement::Maximized);
    }

    #[test]
    fn restores_windows_in_order_and_reports_progress() {
        let env = primary_only();
        let bounds = rect(10, 10, 800, 600);
        let windows = vec![
            window(&[r"C:\Windows", r"C:\Users"], 1, Some(bounds)),
            window(&[r"C:\Windows"], 0, None),
        ];
        let explorer = FakeExplorer::new(env);
        let sink = RecordingSink::default();
        let report = restore_windows(&explorer, &windows, &RestorePolicy::default(), &sink)
            .expect("restore");

        assert_eq!(report.windows_ok, 2);
        assert_eq!(report.windows_failed, 0);
        assert_eq!(report.tabs_ok, 3);
        assert_eq!(report.tabs_failed, 0);
        assert!(!report.has_failures());

        let calls = explorer.calls();
        let expected = [
            "open_window -> 0x1000",
            "set_bounds 0x1000 PixelRect { x: 10, y: 10, w: 800, h: 600 } Normal",
            "navigate 0x1000:0 C:\\Windows",
            "open_tab 0x1000",
            "navigate 0x1000:1 C:\\Users",
            "activate 0x1000:1",
            "open_window -> 0x1010",
            "navigate 0x1010:0 C:\\Windows",
            "activate 0x1010:0",
            "focus 0x1010",
        ];
        assert_eq!(calls, expected);

        let events = sink.events();
        assert!(events.contains(&"window_started 0/2".to_owned()));
        assert!(events.contains(&"window_opened 0/0x1000".to_owned()));
        assert!(events.contains(&"window_opened 1/0x1010".to_owned()));
        assert!(events.contains(&"tab_opened 0/0/2".to_owned()));
        assert!(events.contains(&"finished".to_owned()));
    }

    #[test]
    fn skips_bounds_when_policy_disables_them() {
        let windows = vec![window(&[r"C:\Windows"], 0, Some(rect(10, 10, 800, 600)))];
        let explorer = FakeExplorer::new(primary_only());
        let policy = RestorePolicy {
            restore_bounds: false,
            activate_last: false,
        };
        restore_windows(&explorer, &windows, &policy, &RecordingSink::default()).expect("restore");
        let calls = explorer.calls();
        assert!(!calls.iter().any(|call| call.starts_with("set_bounds")));
        assert!(!calls.iter().any(|call| call.starts_with("focus")));
    }

    #[test]
    fn records_partial_failures_and_continues() {
        let env = primary_only();
        let windows = vec![
            window(&[r"C:\Windows", r"C:\Users"], 0, Some(rect(0, 0, 800, 600))),
            window(&[r"C:\Missing", r"C:\Windows"], 0, None),
        ];
        let explorer = FakeExplorer::new(env)
            .with_open_window_failures(1)
            .with_failed_location(r"C:\Missing");
        let report = restore_windows(
            &explorer,
            &windows,
            &RestorePolicy::default(),
            &RecordingSink::default(),
        )
        .expect("restore");

        assert_eq!(report.windows_ok, 1);
        assert_eq!(report.windows_failed, 1);
        assert_eq!(report.tabs_ok, 1);
        assert_eq!(report.tabs_failed, 3);
        assert_eq!(report.failures.len(), 2);
        assert_eq!(report.failures[0].stage, RestoreStage::OpenWindow);
        assert_eq!(report.failures[1].stage, RestoreStage::Navigate);
        assert_eq!(report.failures[1].location.as_deref(), Some(r"C:\Missing"));
    }

    #[test]
    fn errors_when_nothing_to_restore() {
        let explorer = FakeExplorer::new(primary_only());
        let error = restore_windows(
            &explorer,
            &[empty_window(None)],
            &RestorePolicy::default(),
            &RecordingSink::default(),
        )
        .expect_err("must fail");
        assert!(matches!(error, SessionError::NothingToRestore));
    }
}
