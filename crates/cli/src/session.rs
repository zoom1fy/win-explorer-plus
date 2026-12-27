use std::path::Path;
use std::process::ExitCode;
use std::time::Instant;

use anyhow::{Context, bail};
use wxp_core::{RestorePolicy, SessionService, SessionSnapshot, SessionSource, SessionStore};
use wxp_explorer::ExplorerClient;
use wxp_store::{FileSessionStore, Paths, read_json, write_json};

use crate::cli::SessionCommand;
use crate::labels::live_labels;
use crate::restore_ui::{describe_geometry, placement_name, run_restore};

pub fn run(paths: &Paths, command: SessionCommand) -> anyhow::Result<ExitCode> {
    match command {
        SessionCommand::Capture { out } => capture(paths, out.as_deref()),
        SessionCommand::Show { file, json } => show(paths, file.as_deref(), json),
        SessionCommand::History { json } => history(paths, json),
        SessionCommand::Restore {
            file,
            dry_run,
            no_bounds,
            yes,
        } => restore(paths, file.as_deref(), dry_run, no_bounds, yes),
    }
}

fn session_store(paths: &Paths) -> FileSessionStore {
    let limit = match wxp_store::load_settings(paths) {
        Ok(settings) => settings.autosave.history_limit,
        Err(error) => {
            tracing::warn!(%error, "cannot load settings; using the default snapshot limit");
            wxp_store::SESSION_HISTORY_LIMIT
        }
    };
    FileSessionStore::with_history_limit(paths.clone(), limit)
}

fn capture(paths: &Paths, out: Option<&Path>) -> anyhow::Result<ExitCode> {
    let client = ExplorerClient::start()?;
    let store = session_store(paths);
    let service = SessionService::new(&client, &store);

    let started = Instant::now();
    let labels = live_labels(paths);
    let snapshot = service.capture(SessionSource::Manual, &labels)?;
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

fn history(paths: &Paths, json: bool) -> anyhow::Result<ExitCode> {
    let store = session_store(paths);
    let entries = store.history()?;

    if json {
        println!("{}", serde_json::to_string_pretty(&entries)?);
        return Ok(ExitCode::SUCCESS);
    }
    if entries.is_empty() {
        println!("Session history is empty.");
        return Ok(ExitCode::SUCCESS);
    }

    println!("Session history (newest first):");
    for (index, entry) in entries.iter().enumerate() {
        println!(
            "  {:>2}. captured_at={}  {} window(s), {} tab(s)  {}",
            index + 1,
            entry.captured_at,
            entry.windows,
            entry.tabs,
            entry.file.display()
        );
    }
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
    run_restore(&client, paths, &snapshot.windows, &policy, dry_run, yes)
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
            let store = session_store(paths);
            let snapshot = store.load().context("load session.json")?;
            Ok(snapshot)
        }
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
        println!(
            "  Window {} [{}] {} (active tab {})",
            window_index + 1,
            placement_name(window.placement),
            describe_geometry(window.bounds, window.monitor.as_ref()),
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
            let color = tab
                .color
                .map(|color| format!("  color={}", color.as_str()))
                .unwrap_or_default();
            println!(
                "    {marker} {tab_index}: {alias}{}  (\"{}\"){color}",
                tab.location.as_navigate_arg(),
                tab.title
            );
        }
    }
}
