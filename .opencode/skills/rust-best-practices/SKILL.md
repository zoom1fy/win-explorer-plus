---
name: rust-best-practices
description: Engineering rules for Rust in this repository (WinExplorer+): layered architecture, error handling, newtypes, unsafe isolation, meaningful tests, performance. Load before writing, reviewing or refactoring any Rust code here.
---

# Rust best practices for WinExplorer+

Use this skill whenever you write, review or refactor Rust code in this
repository. The rules below are a condensed, project-specific subset of the
[Microsoft Rust Guidelines](https://microsoft.github.io/rust-guidelines/) and the
[Rust API Guidelines](https://rust-lang.github.io/api-guidelines/checklist.html).

## 1. Architecture boundaries (non-negotiable)

```
cli ──► store ──► core ◄── explorer
```

* `crates/core` — domain, ports, services. **No** `windows` crate, no filesystem,
  no UI, no threads, no `std::process`.
* `crates/store` — filesystem only. Implements `PresetStore` / `SessionStore`.
* `crates/explorer` — COM, UI Automation, Win32 only. Implements `Explorer`.
* `crates/cli` — composition root. The only place that constructs adapters.

Rules:

* Core never imports an adapter crate. If core needs something from the OS, add
  a method to a port, not a dependency.
* Platform types (`HWND`, `HRESULT`, `VARIANT`) never cross into core. Use
  newtypes (`WindowHandle`) and plain error data (`i32` HRESULT).
* No `utils.rs`, `helpers.rs`, `common.rs`. Name modules after responsibility.
* A module that needs a `// TODO` is not finished; either implement it or leave
  it out.

## 2. API design

* **Newtypes over primitives.** `WindowHandle`, `TabSlot`, `MonitorId`,
  `PixelRect` — not `isize`, `u32`, `String`, `(i32, i32, i32, i32)`.
* **Enums over stringly-typed modes.** Add `Raw(String)` only as an explicit
  forward-compatibility escape hatch, never as a general dumping ground.
* **Validate at construction.** If an invariant matters (`tabs` non-empty,
  `active_tab < len`), enforce it in `new()`/`validate()`, not in callers.
* **Minimal public surface.** `pub(crate)` by default; re-export deliberately
  from `lib.rs`. No `pub` fields for mutable state.
* **Object-safe ports.** Services take `&dyn Port`; adapters stay swappable and
  tests use fakes.
* **Pure planning.** Geometry, clamping and restore planning are free functions
  over plain data. They must be testable without Windows.

## 3. Errors

* Libraries (`core`, `store`, `explorer`): one canonical error type per crate,
  built with `thiserror`, with context fields (`op`, `path`, `hwnd`, `hresult`).
* Application (`cli`): `anyhow::Result` at the top level only. Do not mix two
  application error crates.
* **No `unwrap` / `expect`** in library code. `?` plus context. In tests they
  are allowed (`clippy.toml`).
* Do not expose internal `ErrorKind` enums directly; expose `is_xxx()` helpers.
* `Display` must say *what* failed and *where*, not just echo the source error.
* Never swallow an error silently. Either return it, log it with `tracing`, or
  record it in a report (`RestoreReport`).

## 4. Concurrency

* No `tokio`/async unless there is real I/O concurrency. Everything here is
  blocking Win32/COM work on dedicated threads.
* One owner per mutable resource:
  * UIA — one MTA worker thread, commands through `mpsc`;
  * file writes — one writer, named mutex;
  * UI — main STA thread.
* Prefer message passing over shared `Mutex` state. If a lock is unavoidable,
  never hold it across a COM/UI call.
* Every wait has a timeout (`wait_for`), never `sleep` as synchronization.
* A panic in a worker must not take down the process silently: catch at the
  thread boundary, report, restart the worker.

## 5. Unsafe

* `#![forbid(unsafe_code)]` in `core` and `store`.
* `unsafe` lives only in `explorer` (and platform glue in `cli`), in the
  smallest possible block.
* Every `unsafe` block gets a `// SAFETY:` comment that names the invariant
  being relied on (valid handle, initialized COM, live buffer).
* No `unsafe fn` without `#![deny(unsafe_op_in_unsafe_fn)]`.
* Wrap raw handles immediately; do not pass `*mut c_void` through safe code.

## 6. Tests

* Test **behavior and invariants**, not restated constants. A test that mirrors
  the implementation is noise (Microsoft: M-TAUTOLOGICAL-TESTS).
* Table-driven tests for parsers, clamps and planners.
* Every bug fix gets a regression test.
* Unit tests never touch the user's desktop. Integration tests that need
  Explorer must:
  * create their own window (`explorer.exe /n,C:\Windows`);
  * operate only on that `HWND`;
  * close it at the end and verify it is gone;
  * be marked `#[ignore]` or behind a feature.
* Fakes: `FakeExplorer` (in-memory) and `MemoryStore` for core tests.
* `cargo test --workspace` must pass before every commit.

## 7. Performance

* Measure before optimizing. `wxp doctor` and `tracing` spans are the source of
  truth, not guesses.
* Never call `FindAll(Descendants)` on an Explorer window (~2 s). Find `TabView`
  once, cache it per `HWND`, query inside it (1–17 ms).
* Read state with `IShellWindows` (2–20 ms), use UIA only for actions.
* Avoid allocations in hot paths; reuse buffers for UTF-16 conversion.
* No polling faster than 300 ms without a measured reason. Prefer event hooks.
* Do not add a dependency for something that is 30 lines of safe code.

## 8. Documentation

* Every module starts with `//!` explaining its responsibility and boundaries.
* Every public item has `///` docs; state invariants, panics and error cases.
* Public examples compile (`cargo test --doc`).
* When a decision is non-obvious, write an ADR in `docs/adr/`, not a comment.

## 9. Code shape

* Functions do one thing; if a function needs a section comment, split it.
* Keep modules under ~400 lines; split by responsibility, not by type count.
* Prefer early returns and `let ... else` over deep nesting.
* No boolean parameters that change behavior; use enums.
* No `clone()` to satisfy the borrow checker without a comment explaining why.

## 10. Before every commit

```powershell
cargo fmt --all
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
cargo run -p wxp-cli -- doctor
```

All four must be green. The doctor run is the smoke test for the Windows
integration.

## References

Local copies of the upstream guidelines (kept for exact wording):

* `references/microsoft-checklist.md` — Microsoft Rust guideline index
* `references/microsoft-canonical-errors.md` — canonical error structs
* `references/microsoft-apps-errors.md` — application-level error handling
* `references/microsoft-design-for-ai.md` — docs, strong types, testability
* `references/microsoft-tautological-tests.md` — meaningful tests
* `references/microsoft-rust-shaped.md` — idiomatic Rust, not ported C#
* `references/rust-api-checklist.md` — Rust API Guidelines checklist
* `references/rust-api-naming.md` — naming conventions
