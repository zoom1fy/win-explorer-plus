use std::process::ExitCode;

use clap::Parser;
use wxp_store::Paths;

mod cli;
mod doctor;
mod labels;
mod os;
mod platform;
mod preset;
mod restore_ui;
mod session;
mod update;

const LOG_FILTER: &str = "wxp=info,wxp_core=info,wxp_store=info,wxp_explorer=info";

fn main() -> ExitCode {
    if let Some(result) = wxp_update::finish_update_helper(std::env::args_os().skip(1)) {
        return match result {
            Ok(()) => ExitCode::SUCCESS,
            Err(error) => {
                eprintln!("wxp: could not relaunch after updating: {error:#}");
                ExitCode::from(1)
            }
        };
    }
    platform::init();
    match run() {
        Ok(code) => code,
        Err(error) => {
            eprintln!("wxp: {error:#}");
            ExitCode::from(1)
        }
    }
}

fn run() -> anyhow::Result<ExitCode> {
    let arguments = cli::Cli::parse();

    let paths = Paths::discover()?;
    paths.ensure()?;
    wxp_logging::init(&paths, "wxp.log", LOG_FILTER)?;

    match arguments.command {
        cli::Command::Doctor { json } => {
            // Diagnostics run on the main thread with an STA.
            let _com = wxp_explorer::ComGuard::init_sta()?;
            doctor::run(&paths, json)
        }
        cli::Command::Session { command } => session::run(&paths, command),
        cli::Command::Preset { command } => preset::run(&paths, command),
        cli::Command::Update { command } => update::run(&paths, command),
    }
}
