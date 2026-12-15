use std::io::{self, BufRead, Write};
use std::path::Path;
use std::process::ExitCode;
use std::time::Instant;

use anyhow::{Context, bail};
use wxp_core::{
    Explorer, Placement, RestorePlan, RestorePolicy, RestoreReport, RestoreSink, RestoreWarning,
    SessionService, SessionSnapshot, SessionSource, SessionStore, plan_restore, restore_windows,
};
use wxp_explorer::ExplorerClient;
use wxp_store::{FileSessionStore, Paths, read_json, write_json};

use crate::cli::SessionCommand;

pub fn run(paths: &Paths, command: SessionCommand) -> anyhow::Result<ExitCode> {
    match command {
        SessionCommand::Capture { out } => capture(paths, out.as_deref()),
        SessionCommand::Show { file, json } => show(paths, file.as_deref(), json),
        SessionCommand::Restore {
            file,
            dry_run,
            no_bounds,
            yes,
        } => restore(paths, file.as_deref(), dry_run, no_bounds, yes),
    }
}

fn capture(paths: &Paths, out: Option<&Path>) -> anyhow::Result<ExitCode> {
    let client = ExplorerClient::start()?;
    let store = FileSessionStore::new(paths.clone());
    let service = SessionService::new(&client, &store);

    let started = Instant::now();
    let snapshot = service.capture(SessionSource::Manual)?;
    let elapsed = started.elapsed();

    if let Some(out) = out {
        if let Some(parent) = out.parent().filter(|parent| !parent.as_os_str().is_empty()) {
            std::fs::create_dir_all(parent)
                .with_context(|| format!("create directory {}", parent.display()))?;
        }
        write_json(out, &snapshot).with_context(|| format!("write {}", out.display()))?;
        println!("Copy written to {}", out.display());
    }

    println!(
        "Captured {} window(s), {} tab(s) in {} ms",
        snapshot.windows.len(),
        snapshot.tab_count(),
        elapsed.as_millis()
    );
    println!("Saved to {}", paths.session_file().display());
    Ok(ExitCode::SUCCESS)
}

fn show(paths: &Paths, file: Option<&Path>, json: bool) -> anyhow::Result<ExitCode> {
    let Some(snapshot) = load_snapshot(paths, file)? else {
        bail!("no saved session; run `wxp session capture` first");
    };

    if json {
        println!("{}", serde_json::to_string_pretty(&snapshot)?);
        return Ok(ExitCode::SUCCESS);
    }

    print_snapshot(&snapshot);
    Ok(ExitCode::SUCCESS)
}

fn restore(
    paths: &Paths,
    file: Option<&Path>,
    dry_run: bool,
    no_bounds: bool,
    yes: bool,
) -> anyhow::Result<ExitCode> {
    let Some(snapshot) = load_snapshot(paths, file)? else {
        bail!("no saved session; run `wxp session capture` first");
    };

    let client = ExplorerClient::start()?;
    let policy = RestorePolicy {
        restore_bounds: !no_bounds,
        activate_last: true,
    };

    if dry_run {
        let environment = client.environment()?;
        let plan = plan_restore(&snapshot.windows, &environment);
        print_plan(&plan);
        return Ok(ExitCode::SUCCESS);
    }

    if !yes && !confirm(&snapshot)? {
        println!("Aborted.");
        return Ok(ExitCode::SUCCESS);
    }

    let sink = CliSink;
    let report = restore_windows(&client, &snapshot.windows, &policy, &sink)?;
    print_report(&report);

    Ok(if report.has_failures() {
        ExitCode::from(3)
    } else {
        ExitCode::SUCCESS
    })
}

fn confirm(snapshot: &SessionSnapshot) -> anyhow::Result<bool> {
    print!(
        "Restore {} window(s) and {} tab(s)? [y/N] ",
        snapshot.windows.len(),
        snapshot.tab_count()
    );
    io::stdout().flush().ok();
    let mut answer = String::new();
    io::stdin().lock().read_line(&mut answer)?;
    Ok(matches!(
        answer.trim().to_lowercase().as_str(),
        "y" | "yes" | "д" | "да"
    ))
}

fn load_snapshot(paths: &Paths, file: Option<&Path>) -> anyhow::Result<Option<SessionSnapshot>> {
    match file {
        Some(path) => {
            let snapshot: Option<SessionSnapshot> =
                read_json(path).with_context(|| format!("read {}", path.display()))?;
            if let Some(snapshot) = &snapshot {
                snapshot
                    .validate()
                    .with_context(|| format!("validate {}", path.display()))?;
            }
            Ok(snapshot)
        }
        None => {
            let store = FileSessionStore::new(paths.clone());
            let snapshot = store.load().context("load session.json")?;
            Ok(snapshot)
        }
    }
}

struct CliSink;

impl RestoreSink for CliSink {
    fn window_started(&self, window: usize, total: usize) {
        println!("Window {}/{}:", window + 1, total);
    }

    fn tab_opened(&self, window: usize, tab: usize, total: usize) {
        println!("  window {}: tab {}/{} ok", window + 1, tab + 1, total);
    }

    fn warning(&self, warning: &RestoreWarning) {
        println!("warning: {warning}");
    }
}

fn print_snapshot(snapshot: &SessionSnapshot) {
    println!(
        "Session: {} window(s), {} tab(s), schema v{}",
        snapshot.windows.len(),
        snapshot.tab_count(),
        snapshot.schema
    );
    for (window_index, window) in snapshot.windows.iter().enumerate() {
        let geometry = match (window.bounds, &window.monitor) {
            (Some(bounds), Some(monitor)) => format!(
                "{},{} {}x{} on {}",
                bounds.x,
                bounds.y,
                bounds.w,
                bounds.h,
                monitor.as_str()
            ),
            (Some(bounds), None) => {
                format!("{},{} {}x{}", bounds.x, bounds.y, bounds.w, bounds.h)
            }
            (None, _) => "no geometry".to_owned(),
        };
        println!(
            "  Window {} [{}] {} (active tab {})",
            window_index + 1,
            placement_name(window.placement),
            geometry,
            window.active_tab
        );
        for (tab_index, tab) in window.tabs.iter().enumerate() {
            let marker = if tab_index == window.active_tab {
                "*"
            } else {
                " "
            };
            let alias = tab
                .alias
                .as_deref()
                .map(|alias| format!("[{alias}] "))
                .unwrap_or_default();
            println!(
                "    {marker} {tab_index}: {alias}{}  (\"{}\")",
                tab.location.as_navigate_arg(),
                tab.title
            );
        }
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

fn placement_name(placement: Placement) -> &'static str {
    match placement {
        Placement::Normal => "normal",
        Placement::Maximized => "maximized",
        Placement::Minimized => "minimized",
    }
}
