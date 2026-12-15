#![deny(unsafe_op_in_unsafe_fn)]
//! Windows adapter: Explorer windows and tabs via COM, UI Automation and Win32.
//!
//! Phase 0 exposes only diagnostics ([`probe`]); the full [`wxp_core::Explorer`]
//! implementation lands in phase 1 on top of the same primitives.

mod com;
mod probe;
mod win32;

pub use com::ComGuard;
pub use probe::{Probe, ProbeWindow, UiaProbe, probe};
