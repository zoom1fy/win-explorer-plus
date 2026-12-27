//! `wxp update check|install`: check GitHub releases and run the installer.

use std::process::ExitCode;

use anyhow::Context;
use serde::Serialize;
use wxp_store::Paths;
use wxp_update::{UpdateConfig, UpdateInfo};

use crate::cli::UpdateCommand;
use crate::restore_ui::confirm;

#[derive(Debug, Serialize)]
struct CheckReport {
    current: String,
    available: bool,
    latest: Option<String>,
    tag: Option<String>,
    release_url: Option<String>,
    installer: Option<String>,
    installer_url: Option<String>,
    checksums_url: Option<String>,
}

impl CheckReport {
    fn new(current: String, info: Option<&UpdateInfo>) -> Self {
        Self {
            current,
            available: info.is_some(),
            latest: info.map(|info| info.version.to_string()),
            tag: info.map(|info| info.tag.clone()),
            release_url: info.map(|info| info.release_url.clone()),
            installer: info.map(|info| info.installer_name.clone()),
            installer_url: info.map(|info| info.installer_url.clone()),
            checksums_url: info.map(|info| info.checksums_url.clone()),
        }
    }
}

pub fn run(paths: &Paths, command: UpdateCommand) -> anyhow::Result<ExitCode> {
    match command {
        UpdateCommand::Check { json } => check(json),
        UpdateCommand::Install { yes } => install(paths, yes),
    }
}

fn check(json: bool) -> anyhow::Result<ExitCode> {
    let config = UpdateConfig::from_env().context("load update configuration")?;
    let current = wxp_update::current_version()?;
    let info = wxp_update::check_for_update(&config, &current)?;

    if json {
        let report = CheckReport::new(current.to_string(), info.as_ref());
        println!("{}", serde_json::to_string_pretty(&report)?);
        return Ok(ExitCode::SUCCESS);
    }

    println!("WinExplorer+ v{current}");
    match info {
        Some(info) => {
            println!("Update available: v{}", info.version);
            println!("Release: {}", info.release_url);
            println!(
                "Installer: {} ({})",
                info.installer_name, info.installer_url
            );
        }
        None => println!("Up to date."),
    }
    Ok(ExitCode::SUCCESS)
}

fn install(paths: &Paths, yes: bool) -> anyhow::Result<ExitCode> {
    let config = UpdateConfig::from_env().context("load update configuration")?;
    let current = wxp_update::current_version()?;
    let Some(info) = wxp_update::check_for_update(&config, &current)? else {
        println!("WinExplorer+ v{current} is already up to date.");
        return Ok(ExitCode::SUCCESS);
    };

    if !yes {
        let prompt = format!(
            "Download and install WinExplorer+ v{}? [y/N] ",
            info.version
        );
        if !confirm(&prompt)? {
            println!("Cancelled.");
            return Ok(ExitCode::SUCCESS);
        }
    }

    let target_dir = paths.updates_dir();
    let installer = wxp_update::download_and_verify(&config, &info, &target_dir)?;
    println!("Downloaded and verified {}", installer.display());
    wxp_update::launch_installer(&installer)?;
    println!(
        "Started the installer for WinExplorer+ v{}. WinExplorer+ will relaunch after setup.",
        info.version
    );
    Ok(ExitCode::SUCCESS)
}
