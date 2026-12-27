use std::process::ExitCode;
use std::time::Instant;

use uuid::Uuid;
use wxp_core::{Preset, PresetError, PresetService, RestorePolicy, TabColor};
use wxp_explorer::ExplorerClient;
use wxp_store::{FilePresetStore, Paths};

use crate::cli::PresetCommand;
use crate::labels::live_labels;
use crate::restore_ui::{confirm, describe_geometry, placement_name, run_restore};

pub fn run(paths: &Paths, command: PresetCommand) -> anyhow::Result<ExitCode> {
    match command {
        PresetCommand::Save { name } => save(paths, &name),
        PresetCommand::List { json } => list(paths, json),
        PresetCommand::Show { query, json } => show(paths, &query, json),
        PresetCommand::Restore {
            query,
            dry_run,
            no_bounds,
            yes,
        } => restore(paths, &query, dry_run, no_bounds, yes),
        PresetCommand::Rename { query, new_name } => rename(paths, &query, &new_name),
        PresetCommand::Rm { query, yes } => remove(paths, &query, yes),
        PresetCommand::Alias {
            query,
            tab_index,
            alias,
            clear,
        } => set_alias(paths, &query, tab_index, alias.as_deref(), clear),
        PresetCommand::Color {
            query,
            tab_index,
            color,
            clear,
        } => set_color(paths, &query, tab_index, color.as_deref(), clear),
    }
}

fn save(paths: &Paths, name: &str) -> anyhow::Result<ExitCode> {
    let client = ExplorerClient::start()?;
    let store = FilePresetStore::new(paths.clone());
    let service = PresetService::new(&store);

    let started = Instant::now();
    let labels = live_labels(paths);
    let preset = service.save_current(&client, name, &labels)?;
    println!(
        "Saved preset \"{}\" ({}): {} window(s), {} tab(s) in {} ms",
        preset.name,
        preset.id,
        preset.windows.len(),
        preset.tab_count(),
        started.elapsed().as_millis()
    );
    Ok(ExitCode::SUCCESS)
}

fn list(paths: &Paths, json: bool) -> anyhow::Result<ExitCode> {
    let store = FilePresetStore::new(paths.clone());
    let service = PresetService::new(&store);
    let metas = service.list()?;

    if json {
        println!("{}", serde_json::to_string_pretty(&metas)?);
        return Ok(ExitCode::SUCCESS);
    }
    if metas.is_empty() {
        println!("No presets saved yet. Use `wxp preset save <name>`.");
        return Ok(ExitCode::SUCCESS);
    }

    let width = metas
        .iter()
        .map(|meta| meta.name.chars().count())
        .max()
        .unwrap_or(0);
    println!("Saved presets ({}):", metas.len());
    for meta in &metas {
        println!(
            "  {:<width$}  {} window(s), {} tab(s)  id {}  updated_at={}",
            meta.name,
            meta.windows,
            meta.tabs,
            meta.id,
            meta.updated_at,
            width = width
        );
    }
    Ok(ExitCode::SUCCESS)
}

fn show(paths: &Paths, query: &str, json: bool) -> anyhow::Result<ExitCode> {
    let store = FilePresetStore::new(paths.clone());
    let service = PresetService::new(&store);
    let Some(id) = resolve(&service, query)? else {
        return Ok(ExitCode::from(2));
    };
    let preset = service.get(id)?;

    if json {
        println!("{}", serde_json::to_string_pretty(&preset)?);
        return Ok(ExitCode::SUCCESS);
    }
    print_preset(&preset);
    Ok(ExitCode::SUCCESS)
}

fn restore(
    paths: &Paths,
    query: &str,
    dry_run: bool,
    no_bounds: bool,
    yes: bool,
) -> anyhow::Result<ExitCode> {
    let store = FilePresetStore::new(paths.clone());
    let service = PresetService::new(&store);
    let Some(id) = resolve(&service, query)? else {
        return Ok(ExitCode::from(2));
    };
    let preset = service.get(id)?;

    let client = ExplorerClient::start()?;
    let policy = RestorePolicy {
        restore_bounds: !no_bounds,
        activate_last: true,
    };
    run_restore(&client, paths, &preset.windows, &policy, dry_run, yes)
}

fn rename(paths: &Paths, query: &str, new_name: &str) -> anyhow::Result<ExitCode> {
    let store = FilePresetStore::new(paths.clone());
    let service = PresetService::new(&store);
    let Some(id) = resolve(&service, query)? else {
        return Ok(ExitCode::from(2));
    };
    let preset = service.rename(&id.to_string(), new_name)?;
    println!("Renamed preset to \"{}\" ({})", preset.name, preset.id);
    Ok(ExitCode::SUCCESS)
}

fn remove(paths: &Paths, query: &str, yes: bool) -> anyhow::Result<ExitCode> {
    let store = FilePresetStore::new(paths.clone());
    let service = PresetService::new(&store);
    let Some(id) = resolve(&service, query)? else {
        return Ok(ExitCode::from(2));
    };
    let preset = service.get(id)?;

    if !yes {
        let prompt = format!(
            "Delete preset \"{}\" ({} window(s), {} tab(s))? [y/N] ",
            preset.name,
            preset.windows.len(),
            preset.tab_count()
        );
        if !confirm(&prompt)? {
            println!("Aborted.");
            return Ok(ExitCode::SUCCESS);
        }
    }

    let removed = service.delete(&id.to_string())?;
    println!("Deleted preset \"{}\" ({})", removed.name, removed.id);
    Ok(ExitCode::SUCCESS)
}

fn set_alias(
    paths: &Paths,
    query: &str,
    tab_index: usize,
    alias: Option<&str>,
    clear: bool,
) -> anyhow::Result<ExitCode> {
    let store = FilePresetStore::new(paths.clone());
    let service = PresetService::new(&store);
    let Some(id) = resolve(&service, query)? else {
        return Ok(ExitCode::from(2));
    };
    let value = match alias {
        _ if clear => None,
        Some("-") | None => None,
        Some(text) => Some(text),
    };
    let preset = service.set_alias(&id.to_string(), tab_index, value)?;

    match preset
        .windows
        .iter()
        .flat_map(|window| window.tabs.iter())
        .nth(tab_index)
        .and_then(|tab| tab.alias.as_deref())
    {
        Some(applied) => println!(
            "Preset \"{}\": tab {} alias set to \"{applied}\"",
            preset.name, tab_index
        ),
        None => println!(
            "Preset \"{}\": tab {} alias cleared",
            preset.name, tab_index
        ),
    }
    Ok(ExitCode::SUCCESS)
}

fn set_color(
    paths: &Paths,
    query: &str,
    tab_index: usize,
    color: Option<&str>,
    clear: bool,
) -> anyhow::Result<ExitCode> {
    let store = FilePresetStore::new(paths.clone());
    let service = PresetService::new(&store);
    let Some(id) = resolve(&service, query)? else {
        return Ok(ExitCode::from(2));
    };
    let value = if clear {
        None
    } else {
        match color {
            None | Some("-") => None,
            Some(name) => match TabColor::parse(name) {
                Some(color) => Some(color),
                None => {
                    eprintln!(
                        "unknown tab color \"{name}\" (use red, orange, yellow, green, teal, blue, purple, gray or -)"
                    );
                    return Ok(ExitCode::from(2));
                }
            },
        }
    };
    let preset = service.set_color(&id.to_string(), tab_index, value)?;
    match preset
        .windows
        .iter()
        .flat_map(|window| window.tabs.iter())
        .nth(tab_index)
        .and_then(|tab| tab.color)
    {
        Some(applied) => println!(
            "Preset \"{}\": tab {} color set to {}",
            preset.name,
            tab_index,
            applied.as_str()
        ),
        None => println!(
            "Preset \"{}\": tab {} color cleared",
            preset.name, tab_index
        ),
    }
    Ok(ExitCode::SUCCESS)
}

/// Resolves `<name | id | id-prefix>`; returns `Ok(None)` after printing
/// candidates when the reference is ambiguous (the command exits with code 2).
fn resolve(service: &PresetService<'_>, query: &str) -> anyhow::Result<Option<Uuid>> {
    match service.resolve(query) {
        Ok(id) => Ok(Some(id)),
        Err(PresetError::Ambiguous { query, matches }) => {
            eprintln!("preset reference \"{query}\" is ambiguous:");
            for meta in &matches {
                eprintln!(
                    "  {}  {}  ({} window(s), {} tab(s))",
                    meta.id, meta.name, meta.windows, meta.tabs
                );
            }
            Ok(None)
        }
        Err(error) => Err(error.into()),
    }
}

fn print_preset(preset: &Preset) {
    println!(
        "Preset \"{}\" — {} window(s), {} tab(s), schema v{}, id {}",
        preset.name,
        preset.windows.len(),
        preset.tab_count(),
        preset.schema,
        preset.id
    );
    println!(
        "  created_at={} updated_at={}",
        preset.created_at, preset.updated_at
    );

    let mut index = 0usize;
    for (window_index, window) in preset.windows.iter().enumerate() {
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
            let mut labels = tab
                .alias
                .as_deref()
                .map(|alias| format!("  alias=\"{alias}\""))
                .unwrap_or_default();
            if let Some(color) = tab.color {
                labels.push_str(&format!("  color={}", color.as_str()));
            }
            println!(
                "    [{index}] {marker} {}  (\"{}\"){labels}",
                tab.location.as_navigate_arg(),
                tab.title
            );
            index += 1;
        }
    }
}
