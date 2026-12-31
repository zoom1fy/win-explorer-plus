# AGENTS.md

## What this is

Windows 11 companion for File Explorer: saved sessions, named presets and tabs.
Rust workspace, no injection into `explorer.exe`, no admin rights.

## Commands

```powershell
cargo run -p wxp-cli -- doctor        # environment smoke test
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
cargo fmt --all
cargo build --workspace --release

# live integration test (creates and closes its own scratch Explorer window)
cargo test -p wxp-explorer --features integration --test session_roundtrip -- --ignored --nocapture
```

All of them must be green before a change is considered done.

## Layout and boundaries

```
crates/core       domain + ports + services   (no Windows, no I/O, no UI)
crates/logging    shared tracing init         (file + stderr)
crates/store      JSON persistence            (implements PresetStore/SessionStore, aliases.json)
crates/explorer   COM + UI Automation + Win32 (implements Explorer)
crates/update     auto-update adapter: release API, WinHTTP, SHA-256, installer launch
crates/cli        `wxp` binary, composition root
crates/desktop    `wxp-desktop` tray app, palette, alias tooltip, tab-strip overlay
installer/        Inno Setup 6 installer script
scripts/          release packaging + code-signing PowerShell scripts
```

The version is defined once in `[workspace.package] version` in `Cargo.toml`
and embedded into the binaries/Win32 resources (`FileVersion`/`ProductVersion`),
shown in settings and the tray menu, and used for release artifact names.
Releases are built by `.github/workflows/release.yml` on `v*` tags. After
bumping the version, run `cargo check --workspace` and commit the updated
`Cargo.lock` (the release workflow checks it with `--locked`).

Dependencies point only inwards: adapters → core. Never import an adapter from
`core`, never let `windows` types into `core`.

## Rules

Read and follow `.opencode/skills/rust-best-practices/SKILL.md`.
Architecture: `docs/architecture.md`. Plan: `docs/roadmap.md`.

Key non-negotiables:

* no `unwrap`/`expect` in library code;
* `unsafe` only in `wxp-explorer` / platform glue, always with `// SAFETY:`;
* no `tokio`, no global mutable state, no `utils.rs`;
* UIA calls only on the dedicated MTA worker (phase 1+), `IShellWindows` for reads;
* integration tests create and close their own Explorer window.

## Current phase

Phase 0 (foundation), phase 1 (sessions), phase 2 (presets, aliases, history),
phase 3 (`wxp-desktop`: tray, autostart, autosave, settings, post-reboot restore
prompt, shared `wxp-logging`), phase 4 (native Win32 + Direct2D/DirectWrite
command palette, configurable global hotkey (default `Ctrl+Shift+E`), shared tab cache, `>` command
mode) and phase 5 (live tab aliases and colors in the palette, `aliases.json`
schema 2, LCS reconciliation, native hover tooltip, interactive tab-strip
overlay prototype with adaptive tabs, overflow scroll and animations) are
complete. The overlay's Win11-style custom context menu and inline alias editing
are implemented; remaining overlay polish (accessibility, high-DPI/multi-monitor
verification) is deferred to phase 6. Next: phase 6 — polish and remaining
roadmap items (see `docs/roadmap.md`).

The desktop app is a Windows-subsystem binary (`crates/desktop`); its pure logic
(autosave tracker, startup prompt condition, autostart command line, settings
sanitizing, palette query filtering, alias reconciliation, overlay layout,
hit-testing and hover info) is unit-tested, while Win32 windows (settings,
palette, alias tooltip, tab overlay) are verified live with `WXP_DATA_DIR`
pointing to a temporary directory.
