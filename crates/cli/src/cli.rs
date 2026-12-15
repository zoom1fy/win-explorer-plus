use clap::{Parser, Subcommand};

/// Sessions, presets and tabs for Windows 11 File Explorer.
#[derive(Debug, Parser)]
#[command(name = "wxp", version, about, long_about = None)]
pub struct Cli {
    #[command(subcommand)]
    pub command: Command,
}

#[derive(Debug, Subcommand)]
pub enum Command {
    /// Check the environment and the Explorer integration.
    Doctor {
        /// Print a machine-readable JSON report.
        #[arg(long)]
        json: bool,
    },
}
