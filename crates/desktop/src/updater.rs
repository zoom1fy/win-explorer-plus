//! Background and on-demand update checks for the tray application.
//!
//! The automatic check runs on its own stoppable thread, waits a short initial
//! delay (10 seconds by default, configurable for tests with
//! `WXP_UPDATE_INITIAL_DELAY_MS`), then checks and downloads an available
//! update every 24 hours. Results are posted to the tray window as
//! `WM_APP_UPDATE` with a boxed [`UpdateEvent`] payload. Manual checks use the
//! same pipeline with `manual = true` so failures and up-to-date results are
//! reported to the user.

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use anyhow::{Context, Result};
use windows::Win32::Foundation::{LPARAM, WPARAM};
use windows::Win32::UI::WindowsAndMessaging::PostMessageW;
use wxp_store::Paths;
use wxp_update::{UpdateConfig, check_for_update, current_version, download_and_verify};

use crate::messages::WM_APP_UPDATE;
use crate::win;

/// Environment override for the initial auto-check delay in milliseconds.
pub const INITIAL_DELAY_ENV: &str = "WXP_UPDATE_INITIAL_DELAY_MS";
const DEFAULT_INITIAL_DELAY: Duration = Duration::from_secs(10);
const CHECK_INTERVAL: Duration = Duration::from_secs(24 * 60 * 60);

/// A downloaded and verified installer ready to launch.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReadyUpdate {
    pub version: String,
    pub installer: PathBuf,
}

/// Result of a check-and-download pass.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum UpdateOutcome {
    UpToDate { current: String },
    Ready(ReadyUpdate),
}

/// Payload sent from an update thread to the tray window.
pub struct UpdateEvent {
    pub manual: bool,
    pub result: Result<UpdateOutcome, String>,
}

impl UpdateEvent {
    /// Posts the event to the tray window, returning `false` if it could not
    /// be queued (in which case the boxed payload is reclaimed here).
    pub fn post(self, hwnd_raw: isize) -> bool {
        let raw = Box::into_raw(Box::new(self));
        // SAFETY: ownership of the boxed payload moves to the window procedure
        // via WM_APP_UPDATE and is reclaimed there; on failure we reclaim it
        // here before returning.
        let posted = unsafe {
            PostMessageW(
                Some(win::hwnd(hwnd_raw)),
                WM_APP_UPDATE,
                WPARAM(0),
                LPARAM(raw as isize),
            )
        };
        if posted.is_err() {
            // SAFETY: the message was not queued, so the allocation is still
            // ours and is freed exactly once.
            unsafe {
                drop(Box::from_raw(raw));
            }
            return false;
        }
        true
    }
}

/// Context shared with the automatic updater thread.
pub struct UpdateContext {
    pub hwnd: isize,
    pub paths: Paths,
    pub checking: Arc<AtomicBool>,
}

/// Handle to the automatic update thread. Stops and joins on drop.
pub struct UpdateHandle {
    shutdown: Arc<AtomicBool>,
    join: Option<JoinHandle<()>>,
}

impl UpdateHandle {
    /// Starts the background auto-check thread.
    pub fn start(context: UpdateContext) -> Self {
        let shutdown = Arc::new(AtomicBool::new(false));
        let thread_shutdown = Arc::clone(&shutdown);
        let join = thread::Builder::new()
            .name("wxp-update-auto".to_owned())
            .spawn(move || run_auto(context, thread_shutdown))
            .ok();
        Self { shutdown, join }
    }

    /// Signals shutdown and waits for the background thread to finish.
    pub fn stop(mut self) {
        self.shutdown.store(true, Ordering::SeqCst);
        if let Some(join) = self.join.take() {
            let _ = join.join();
        }
    }
}

impl Drop for UpdateHandle {
    fn drop(&mut self) {
        self.shutdown.store(true, Ordering::SeqCst);
        if let Some(join) = self.join.take() {
            let _ = join.join();
        }
    }
}

/// Starts a manual check thread. The caller must have set `checking` to `true`
/// before calling and is responsible for clearing it if spawning fails.
pub fn spawn_manual_check(hwnd: isize, paths: Paths, checking: Arc<AtomicBool>) -> Result<()> {
    thread::Builder::new()
        .name("wxp-update-check".to_owned())
        .spawn(move || {
            let event = run_check(&paths, true);
            if !event.post(hwnd) {
                checking.store(false, Ordering::SeqCst);
            }
        })
        .context("spawn the update check thread")?;
    Ok(())
}

fn run_auto(context: UpdateContext, shutdown: Arc<AtomicBool>) {
    let mut first = true;
    loop {
        let delay = if first {
            initial_delay_from_env()
        } else {
            CHECK_INTERVAL
        };
        first = false;
        if !sleep_interruptible(delay, &shutdown) {
            return;
        }
        if context
            .checking
            .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
            .is_err()
        {
            continue;
        }
        let event = run_check(&context.paths, false);
        if !event.post(context.hwnd) {
            context.checking.store(false, Ordering::SeqCst);
            if shutdown.load(Ordering::SeqCst) {
                return;
            }
        }
    }
}

fn run_check(paths: &Paths, manual: bool) -> UpdateEvent {
    let result = check_and_download(paths).map_err(|error| format!("{error:#}"));
    UpdateEvent { manual, result }
}

fn check_and_download(paths: &Paths) -> Result<UpdateOutcome> {
    let config = UpdateConfig::from_env().context("load update configuration")?;
    let current = current_version()?;
    let Some(info) = check_for_update(&config, &current)? else {
        return Ok(UpdateOutcome::UpToDate {
            current: current.to_string(),
        });
    };
    let installer = download_and_verify(&config, &info, &paths.updates_dir())?;
    Ok(UpdateOutcome::Ready(ReadyUpdate {
        version: info.version.to_string(),
        installer,
    }))
}

fn initial_delay_from_env() -> Duration {
    let raw = std::env::var(INITIAL_DELAY_ENV).ok();
    parse_initial_delay(raw.as_deref())
}

fn parse_initial_delay(raw: Option<&str>) -> Duration {
    match raw.and_then(|value| value.trim().parse::<u64>().ok()) {
        Some(millis) => Duration::from_millis(millis),
        None => DEFAULT_INITIAL_DELAY,
    }
}

/// Sleeps for `duration`, waking every 100 ms to check `shutdown`.
/// Returns `false` when shutdown was requested.
fn sleep_interruptible(duration: Duration, shutdown: &AtomicBool) -> bool {
    const SLICE: Duration = Duration::from_millis(100);
    let mut slept = Duration::ZERO;
    while slept < duration {
        if shutdown.load(Ordering::SeqCst) {
            return false;
        }
        let step = SLICE.min(duration - slept);
        thread::sleep(step);
        slept += step;
    }
    !shutdown.load(Ordering::SeqCst)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_initial_delay_overrides_with_a_safe_default() {
        assert_eq!(parse_initial_delay(None), Duration::from_secs(10));
        assert_eq!(parse_initial_delay(Some("")), Duration::from_secs(10));
        assert_eq!(parse_initial_delay(Some("abc")), Duration::from_secs(10));
        assert_eq!(parse_initial_delay(Some("-5")), Duration::from_secs(10));
        assert_eq!(parse_initial_delay(Some("0")), Duration::ZERO);
        assert_eq!(
            parse_initial_delay(Some(" 250 ")),
            Duration::from_millis(250)
        );
    }

    #[test]
    fn interruptible_sleep_stops_when_shutdown_is_set() {
        let shutdown = AtomicBool::new(true);
        let started = std::time::Instant::now();
        assert!(!sleep_interruptible(Duration::from_secs(5), &shutdown));
        assert!(started.elapsed() < Duration::from_secs(1));

        let shutdown = AtomicBool::new(false);
        assert!(sleep_interruptible(Duration::from_millis(1), &shutdown));
    }
}
