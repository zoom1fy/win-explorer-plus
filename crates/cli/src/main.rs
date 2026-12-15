use std::process::ExitCode;

use clap::Parser;
use wxp_store::Paths;

mod cli;
mod console;
mod doctor;
mod logging;
mod os;

fn main() -> ExitCode {
    console::init();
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
    let _log_guard = logging::init(&paths)?;

    let _com = wxp_explorer::ComGuard::init_sta()?;

    match arguments.command {
        cli::Command::Doctor { json } => doctor::run(&paths, json),
    }
}
