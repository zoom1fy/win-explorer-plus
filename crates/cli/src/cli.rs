use std::path::PathBuf;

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
    /// Capture and restore Explorer sessions.
    Session {
        #[command(subcommand)]
        command: SessionCommand,
    },
}

#[derive(Debug, Subcommand)]
pub enum SessionCommand {
    /// Capture all Explorer windows and tabs into session.json.
    Capture {
        /// Also write a copy of the snapshot to this file.
        #[arg(long)]
        out: Option<PathBuf>,
    },
    /// Show a saved session.
    Show {
        /// Session file to read instead of the saved session.
        file: Option<PathBuf>,
        /// Print the raw JSON snapshot.
        #[arg(long)]
        json: bool,
    },
    /// Restore windows and tabs from a saved session.
    Restore {
        /// Session file to restore instead of the saved session.
        file: Option<PathBuf>,
        /// Print the restore plan without opening anything.
        #[arg(long)]
        dry_run: bool,
        /// Do not touch window geometry.
        #[arg(long)]
        no_bounds: bool,
        /// Do not ask for confirmation.
        #[arg(long)]
        yes: bool,
    },
}
