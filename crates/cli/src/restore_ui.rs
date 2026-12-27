use std::collections::HashMap;
use std::io::{self, BufRead, Write};
use std::process::ExitCode;
use std::sync::Mutex;

use wxp_core::{
    Explorer, MonitorId, PixelRect, Placement, RestorePlan, RestorePolicy, RestoreReport,
    RestoreSink, RestoreWarning, WindowHandle, WindowSnapshot, plan_restore, restore_windows,
};
use wxp_explorer::ExplorerClient;
use wxp_store::Paths;

use crate::labels::persist_restored_labels;

/// Shared restore flow for sessions and presets.
///
/// With `dry_run` only the plan is printed; otherwise the user is asked for
/// confirmation (unless `yes`) and progress is reported through [`CliSink`].
pub fn run_restore(
    client: &ExplorerClient,
    paths: &Paths,
    windows: &[WindowSnapshot],
    policy: &RestorePolicy,
    dry_run: bool,
    yes: bool,
) -> anyhow::Result<ExitCode> {
    if dry_run {
        let environment = client.environment()?;
        let plan = plan_restore(windows, &environment);
        print_plan(&plan);
        return Ok(ExitCode::SUCCESS);
    }

    if !yes {
        let tabs: usize = windows.iter().map(|window| window.tabs.len()).sum();
        let prompt = format!(
            "Restore {} window(s) and {} tab(s)? [y/N] ",
            windows.len(),
            tabs
        );
        if !confirm(&prompt)? {
            println!("Aborted.");
            return Ok(ExitCode::SUCCESS);
        }
    }

    let sink = CliSink::default();
    let report = restore_windows(client, windows, policy, &sink)?;
    let opened = sink
        .opened
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .clone();
    persist_restored_labels(paths, windows, &opened);
    print_report(&report);
    Ok(if report.has_failures() {
        ExitCode::from(3)
    } else {
        ExitCode::SUCCESS
    })
}

/// Asks a yes/no question on stdin; `y`, `yes`, `д`, `да` (any case) mean yes.
pub fn confirm(prompt: &str) -> anyhow::Result<bool> {
    print!("{prompt}");
    io::stdout().flush().ok();
    let mut answer = String::new();
    io::stdin().lock().read_line(&mut answer)?;
    Ok(matches!(
        answer.trim().to_lowercase().as_str(),
        "y" | "yes" | "д" | "да"
    ))
}

pub fn describe_geometry(bounds: Option<PixelRect>, monitor: Option<&MonitorId>) -> String {
    match (bounds, monitor) {
        (Some(bounds), Some(monitor)) => format!(
            "{},{} {}x{} on {}",
            bounds.x,
            bounds.y,
            bounds.w,
            bounds.h,
            monitor.as_str()
        ),
        (Some(bounds), None) => format!("{},{} {}x{}", bounds.x, bounds.y, bounds.w, bounds.h),
        (None, _) => "no geometry".to_owned(),
    }
}

pub fn placement_name(placement: Placement) -> &'static str {
    match placement {
        Placement::Normal => "normal",
        Placement::Maximized => "maximized",
        Placement::Minimized => "minimized",
    }
}

#[derive(Default)]
struct CliSink {
    opened: Mutex<HashMap<usize, WindowHandle>>,
}

impl RestoreSink for CliSink {
    fn window_started(&self, window: usize, total: usize) {
        println!("Window {}/{}:", window + 1, total);
    }

    fn window_opened(&self, window: usize, handle: WindowHandle) {
        self.opened
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .insert(window, handle);
    }

    fn tab_opened(&self, window: usize, tab: usize, total: usize) {
        println!("  window {}: tab {}/{} ok", window + 1, tab + 1, total);
    }

    fn warning(&self, warning: &RestoreWarning) {
        println!("warning: {warning}");
    }
}

fn print_plan(plan: &RestorePlan) {
    for warning in &plan.warnings {
        println!("warning: {warning}");
    }
    if plan.windows.is_empty() {
        println!("Plan is empty: nothing would be opened.");
        return;
    }
    for (window_index, window) in plan.windows.iter().enumerate() {
        let geometry = window
            .bounds
            .map(|bounds| format!("{},{} {}x{}", bounds.x, bounds.y, bounds.w, bounds.h))
            .unwrap_or_else(|| "default position".to_owned());
        let monitor = window
            .monitor
            .as_ref()
            .map(|monitor| monitor.as_str())
            .unwrap_or("?");
        println!(
            "Window {}: {} {} (monitor {monitor})",
            window_index + 1,
            placement_name(window.placement),
            geometry
        );
        for (tab_index, location) in window.tabs.iter().enumerate() {
            let marker = if tab_index == window.active_tab {
                "*"
            } else {
                " "
            };
            println!("  {marker} {tab_index}: {}", location.as_navigate_arg());
        }
    }
}

fn print_report(report: &RestoreReport) {
    println!();
    println!(
        "Restored {} window(s), {} tab(s) in {} ms",
        report.windows_ok,
        report.tabs_ok,
        report.elapsed.as_millis()
    );
    if report.windows_failed > 0 || report.tabs_failed > 0 {
        println!(
            "Failed: {} window(s), {} tab(s)",
            report.windows_failed, report.tabs_failed
        );
    }
    for failure in &report.failures {
        let tab = failure
            .tab_index
            .map(|index| format!(" tab {index}"))
            .unwrap_or_default();
        let location = failure
            .location
            .as_deref()
            .map(|location| format!(" ({location})"))
            .unwrap_or_default();
        println!(
            "  ! window {}{tab}{location}: {} — {}",
            failure.window_index + 1,
            failure.stage,
            failure.error
        );
    }
}
