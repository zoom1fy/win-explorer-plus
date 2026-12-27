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
    /// Save, list and restore named presets.
    Preset {
        #[command(subcommand)]
        command: PresetCommand,
    },
    /// Check for and install WinExplorer+ updates.
    Update {
        #[command(subcommand)]
        command: UpdateCommand,
    },
}

#[derive(Debug, Subcommand)]
pub enum UpdateCommand {
    /// Check the release API for a newer version.
    Check {
        /// Print a machine-readable JSON report.
        #[arg(long)]
        json: bool,
    },
    /// Download, verify and launch the installer for an available update.
    Install {
        /// Do not ask for confirmation.
        #[arg(long)]
        yes: bool,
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
    /// List the recent session snapshots (newest first).
    History {
        /// Print the entries as JSON.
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

#[derive(Debug, Subcommand)]
pub enum PresetCommand {
    /// Capture the topmost non-minimized Explorer window and its tabs as a named preset.
    Save {
        /// Preset name (unique, case-insensitive, up to 120 characters).
        name: String,
    },
    /// List saved presets.
    List {
        /// Print the list as JSON.
        #[arg(long)]
        json: bool,
    },
    /// Show a preset by name, full id or id prefix.
    Show {
        /// Preset name, id or id prefix (at least 4 hex characters).
        query: String,
        /// Print the raw JSON preset.
        #[arg(long)]
        json: bool,
    },
    /// Restore a preset.
    Restore {
        /// Preset name, id or id prefix.
        query: String,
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
    /// Rename a preset, keeping its id.
    Rename {
        /// Preset name, id or id prefix.
        query: String,
        /// New unique name.
        new_name: String,
    },
    /// Delete a preset.
    Rm {
        /// Preset name, id or id prefix.
        query: String,
        /// Do not ask for confirmation.
        #[arg(long)]
        yes: bool,
    },
    /// Set or clear a tab alias inside a preset.
    Alias {
        /// Preset name, id or id prefix.
        query: String,
        /// Zero-based tab index across the preset (windows in order, tabs in order).
        tab_index: usize,
        /// New alias; `-` clears it.
        #[arg(required_unless_present = "clear", conflicts_with = "clear")]
        alias: Option<String>,
        /// Clear the alias instead of setting one.
        #[arg(long)]
        clear: bool,
    },
    /// Set or clear a tab color inside a preset.
    Color {
        /// Preset name, id or id prefix.
        query: String,
        /// Zero-based tab index across the preset (windows in order, tabs in order).
        tab_index: usize,
        /// Color name (red, orange, yellow, green, teal, blue, purple, gray); `-` clears it.
        #[arg(required_unless_present = "clear", conflicts_with = "clear")]
        color: Option<String>,
        /// Clear the color instead of setting one.
        #[arg(long)]
        clear: bool,
    },
}
