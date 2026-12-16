#![deny(unsafe_op_in_unsafe_fn)]
//! Windows adapter: Explorer windows and tabs via COM, UI Automation and Win32.
//!
//! * [`probe`] — read-only diagnostics used by `wxp doctor` on the calling STA thread;
//! * [`ExplorerClient`] — the production [`wxp_core::Explorer`] implementation:
//!   every COM/UIA/Win32 call runs on a dedicated MTA worker thread.

mod client;
mod com;
mod probe;
mod uia;
mod win32;
mod worker;

pub use client::{ExplorerClient, TabBounds, TabIndexEntry};
pub use com::ComGuard;
pub use probe::{Probe, ProbeWindow, UiaProbe, probe};
