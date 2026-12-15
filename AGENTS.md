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
crates/store      JSON persistence            (implements PresetStore/SessionStore)
crates/explorer   COM + UI Automation + Win32 (implements Explorer)
crates/cli        `wxp` binary, composition root
```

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
prompt, shared `wxp-logging`) and phase 4 (native Win32 + Direct2D/DirectWrite
command palette, global `Ctrl+Alt+Space` hotkey, shared tab cache, `>` command
mode) are complete.
Next: phase 5 — aliases and overlay (see `docs/roadmap.md`).

The desktop app is a Windows-subsystem binary (`crates/desktop`); its pure logic
(autosave tracker, startup prompt condition, autostart command line, settings
sanitizing, palette query filtering) is unit-tested, while Win32 windows
(settings, palette) are verified live with `WXP_DATA_DIR` pointing to a temporary
directory.
