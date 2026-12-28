use super::*;
use crate::domain::{Environment, TabSnapshot, WindowSnapshot};
use crate::services::session::SessionError;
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
    let report =
        restore_windows(&explorer, &windows, &RestorePolicy::default(), &sink).expect("restore");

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
