<p align="center">
  <img src="assets/wallpaper.jpeg" alt="WinExplorer+" width="760">
</p>

# WinExplorer+

<p align="center">
  <img src="https://img.shields.io/badge/license-MIT-blue.svg" alt="License: MIT">
  <img src="https://img.shields.io/badge/rust-1.97.1-orange.svg" alt="Rust 1.97.1">
  <img src="https://img.shields.io/badge/platform-Windows%2011-0078D4.svg" alt="Platform: Windows 11">
  <img src="https://img.shields.io/github/v/release/zoom1fy/win-explorer-plus?label=version" alt="Version">
</p>

Sessions, presets, aliases and tab tools for Windows 11 File Explorer.

WinExplorer+ is a lightweight companion app that runs alongside the standard
`explorer.exe`. It does not inject DLLs, patch system files or require
administrator rights. It reads Explorer windows and tabs through public COM and
UI Automation APIs, then restores them on demand.

## Features

- **Tray app** — stays in the notification area, can start with Windows, and
  opens its settings window on left click.
- **Autosave** — tracks open Explorer windows and tabs in the background and
  keeps a configurable ring of recent session snapshots (5 by default).
- **Restore after reboot** — asks whether to restore the previous session when
  Windows starts, and never restores without confirmation. The setting can be
  toggled in the settings window, alongside autostart and autosave.
- **Restore progress** — a small non-activating toast in the bottom-right corner
  shows the current restore step and progress bar, then the final result, and
  hides itself automatically without stealing focus.
- **Settings window** — toggle autostart, minimized startup, autosave and the
  restore prompt; pick the autosave interval (10 s, 30 s, 60 s or 5 min) with
  the `-` / `+` stepper (or Left/Right when focused), adjust the snapshot
  history limit the same way, and record a new global hotkey (click the hotkey
  row and press the combination; `Esc` cancels). The Data folder card can open
  the data folder or copy its path to the clipboard.
- **Presets** — save an Explorer window with all its tabs as a preset and
  restore, rename or delete presets from the tray menu or the palette. With one
  window open it is saved directly; with several windows a picker lists them
  topmost first (with tab location and tab count) so you choose the one to
  capture. The CLI `wxp preset save <name>` saves the topmost non-minimized
  window.
- **Command palette** — press `Ctrl+Shift+E` (configurable in Settings) to
  search all open tabs by title or path and jump to them. Type `>` to switch to
  commands (restore/save session, save preset, open settings) and to manage
  presets. If another application already owns the chosen shortcut,
  WinExplorer+ shows a conflict notification and keeps the previous binding.
- **Tab aliases and colors** — press `F2` on a tab to give it a display alias (up
  to 20 characters) and `F3` to cycle its color. Aliases are searchable and
  persist across restarts; aliases and colors are also stored in saved sessions
  and presets and restored with them. An empty alias or `Reset alias` restores
  the folder name.
- **Tab strip overlay** — draws aliases, colors and native folder icons over the
  native Explorer tab strip without modifying Explorer. Tabs adapt to the window
  width and switch to a compact scrollable layout when there are many of them.
  Right-click a tab for the Win11-style context menu (Rename alias..., Reset
  alias when set, Color, Copy path); right-click elsewhere on the strip for New
  tab. Double-click a tab to rename its alias inline (`Enter` saves, empty alias
  or Reset alias restores the folder name, `Esc` cancels).
- **Hover tooltip** — shows the full alias or truncated tab title after hovering
  over a tab.
- **Overlay safe mode** — launch `wxp-desktop.exe --safe-mode` or set
  `WXP_SAFE_MODE=1` to disable the tab strip overlay and hover tooltip if they
  misbehave; the tray, palette, sessions and presets keep working.
- **Custom UI** — palette, settings window and confirmation dialogs are native
  Direct2D/DirectWrite windows with dark/light theme and DPI scaling.
- **Auto-update** — checks GitHub Releases and can install the latest version
  from the tray menu or settings.

## Requirements

- Windows 11 (tested on 25H2, build 26200);
- Rust 1.97.1 (pinned in `rust-toolchain.toml`);
- MSVC toolchain (Visual Studio Build Tools).

## Build and run

```powershell
cargo build --release
.\target\release\wxp-desktop.exe
```

Or run directly from Cargo:

```powershell
cargo run --release -p wxp-desktop
```

To run against isolated data, set `WXP_DATA_DIR` to a temporary directory:

```powershell
$env:WXP_DATA_DIR = "$env:TEMP\wxp-check"
.\target\release\wxp-desktop.exe
```

## Install

Releases provide a per-user installer (`WinExplorerPlus-<version>-x64-setup.exe`)
and a portable zip (`WinExplorerPlus-<version>-x64-portable.zip`). The installer
needs no admin rights, adds a Start menu shortcut and uninstaller, and on
uninstall offers to delete `%APPDATA%\WinExplorerPlus`. The portable zip is
unpacked and run directly; delete its folder to remove it. Data lives in
`%APPDATA%\WinExplorerPlus` unless `WXP_DATA_DIR` is set.

## Build and release

The version comes from `[workspace.package] version` in `Cargo.toml`; bump it,
run `cargo check --workspace` to update `Cargo.lock`, commit and push a
`v<version>` tag. `.github/workflows/release.yml` runs checks and publishes the
GitHub release.

```powershell
pwsh -File scripts/build-release.ps1                 # installer + portable zip
pwsh -File scripts/build-release.ps1 -SkipInstaller  # portable zip only
```

Local packaging requires Inno Setup 6. Signed releases use repository secrets
`WINDOWS_CERTIFICATE` (base64 PFX) and `WINDOWS_CERTIFICATE_PASSWORD`; without
them artifacts are unsigned. Output goes to `dist/`.

## Hotkeys

| Context | Key | Action |
|---|---|---|
| Global | `Ctrl+Shift+E` (default, configurable) | Open/close the palette |
| Palette | `Enter` | Switch to tab, run command or restore preset |
| Palette | `F2` | Rename selected tab alias or preset |
| Palette | `F3` | Cycle selected tab color |
| Palette | `Del` | Delete selected preset |
| Palette | `Ctrl+Del` | Close selected tab |
| Palette | `Esc` | Close palette or cancel editing |
| Window picker | `↑` `↓` / `Home` `End` / `PgUp` `PgDn` | Choose the Explorer window to save |
| Window picker | `Enter` / `Esc` / `Tab` | Save / cancel / switch focus (list, Cancel, Save) |
| Overlay | Click / middle click | Switch to tab / close tab |
| Overlay | `+` / wheel / `‹ ›` | Open tab / scroll compact tabs |
| Overlay | Right-click tab / strip | Tab context menu (rename, color, copy path, …) / New tab |
| Overlay | Double-click tab | Rename alias inline (`Enter` save, `Esc` cancel) |
| Overlay | Drag empty area / double click empty | Move Explorer window / maximize or restore |

Right-click the tray icon for the main menu; left-click it to open settings.

## Data

Everything is stored under `%APPDATA%\WinExplorerPlus`:

- `session.json` — latest autosaved session;
- `sessions/` — last five session snapshots;
- `presets/<uuid>.json` — named presets;
- `aliases.json` — live tab aliases and colors;
- `settings.json` — autosave, startup and global hotkey settings;
- `logs/` — application logs.

## Developer CLI

The `wxp` binary is a development and diagnostics tool; the desktop app does not
depend on it at runtime. It is useful for headless checks, scripting and
reproducing bugs:

```powershell
wxp doctor [--json]
wxp session capture|show|history|restore
wxp preset save|list|show|restore|rename|rm|alias|color
```

Run `wxp <command> --help` for details. `wxp preset save <name>` captures the
topmost non-minimized Explorer window (the desktop app shows a picker when
several windows are open).

## Tests

```powershell
cargo test --workspace
cargo test -p wxp-explorer --features integration --test session_roundtrip -- --ignored --nocapture
```

The integration test creates and closes its own temporary Explorer window and
does not touch other windows.

## Project layout

```
assets/
  icon.ico                  multi-size executable, tray and window icon
  logo.png                  transparent logo source
  logo-with-background.png  logo on white background
  wallpaper.jpeg            README banner
crates/
  core/       domain model, ports and services (no Windows, no I/O)
  logging/    shared tracing setup
  store/      JSON storage, atomic writes and settings
  explorer/   COM, UI Automation and Win32 adapter
  update/     auto-update adapter: WinHTTP, release parsing, SHA-256, installer launch
  cli/        wxp developer/diagnostics CLI
  desktop/    wxp-desktop tray app, palette, settings, dialogs and overlay
installer/
  wxp.iss     Inno Setup 6 per-user installer script
scripts/
  build-release.ps1  release build, portable zip, installer and checksums
  sign.ps1           signtool code signing and verification
docs/
  architecture.md  architecture and boundaries
  roadmap.md       phases and implementation plan
  metrics.md       measurements and live-check notes
  research.md      Windows Explorer research
```

## Current limitations

- The tab strip overlay is a prototype: it has no accessibility layer yet, and
  multi-monitor/high-DPI setups have not been live tested.
- Native hover/scroll over the covered part of Explorer's tab strip is not
  available.
- Windows 11 only.

## Documentation

- [Architecture](docs/architecture.md)
- [Roadmap](docs/roadmap.md)
- [Metrics](docs/metrics.md)
- [Research](docs/research.md)
- [ADR-0001](docs/adr/0001-architecture.md)

## License

MIT.
