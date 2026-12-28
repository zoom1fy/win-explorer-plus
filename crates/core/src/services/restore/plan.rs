//! Pure restore planning: geometry, clamping and validation.

use crate::domain::{Environment, Location, MonitorId, PixelRect, Placement, WindowSnapshot};

use super::{PlannedWindow, RestorePlan, RestoreWarning};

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
