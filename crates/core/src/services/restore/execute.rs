//! Restore execution: applies a plan through the `Explorer` port.

use std::time::Instant;

use crate::domain::{TabSlot, WindowSnapshot};
use crate::ports::Explorer;
use crate::services::session::SessionError;

use super::{
    RestoreFailure, RestorePolicy, RestoreReport, RestoreSink, RestoreStage, plan_restore,
};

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
