use std::process::ExitCode;

use clap::Parser;
use wxp_store::Paths;

mod cli;
mod doctor;
mod os;
mod platform;
mod preset;
mod restore_ui;
mod session;

const LOG_FILTER: &str = "wxp=info,wxp_core=info,wxp_store=info,wxp_explorer=info";

fn main() -> ExitCode {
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
    let _log_guard = wxp_logging::init(&paths, "wxp.log", LOG_FILTER)?;

    match arguments.command {
        cli::Command::Doctor { json } => {
            // Diagnostics run on the main thread with an STA.
            let _com = wxp_explorer::ComGuard::init_sta()?;
            doctor::run(&paths, json)
        }
        cli::Command::Session { command } => session::run(&paths, command),
        cli::Command::Preset { command } => preset::run(&paths, command),
    }
}
