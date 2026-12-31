use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use windows::Win32::Foundation::{LPARAM, WPARAM};
use windows::Win32::UI::WindowsAndMessaging::PostMessageW;
use wxp_core::{
    AutosaveDecision, AutosaveTracker, MAX_INTERVAL_MS, MIN_POLL_INTERVAL_MS, SessionService,
    SessionSnapshot, SessionSource, SessionStore, Settings,
};
use wxp_explorer::ExplorerClient;
use wxp_store::{FileSessionStore, Paths};

use crate::messages::WM_APP_PALETTE_REFRESH;
use crate::status::set_status;
use crate::tab_index::{TabIndex, refresh_index};
use crate::win;

/// State shared with the autosave monitor thread.
pub struct MonitorContext {
    pub hwnd: isize,
    pub client: Arc<ExplorerClient>,
    pub paths: Paths,
    pub settings: Settings,
    pub last_session: Option<SessionSnapshot>,
    pub autosave_enabled: Arc<AtomicBool>,
    pub autosave_interval_ms: Arc<AtomicU64>,
    pub session_history_limit: Arc<AtomicUsize>,
    pub busy: Arc<AtomicBool>,
    pub resync: Arc<AtomicBool>,
    pub status: Arc<Mutex<String>>,
    pub tab_index: TabIndex,
    pub palette_open: Arc<AtomicBool>,
    pub overlay_active: Arc<AtomicBool>,
    pub palette_hwnd: isize,
}

/// Handle to the autosave monitor thread. Dropping it stops and joins the thread.
pub struct MonitorHandle {
    shutdown: Arc<AtomicBool>,
    join: Option<JoinHandle<()>>,
}

impl MonitorHandle {
    pub fn start(context: MonitorContext) -> Self {
        let shutdown = Arc::new(AtomicBool::new(false));
        let thread_shutdown = Arc::clone(&shutdown);
        let join = thread::Builder::new()
            .name("wxp-autosave".to_owned())
            .spawn(move || run(context, thread_shutdown))
            .ok();
        Self { shutdown, join }
    }

    pub fn stop(mut self) {
        self.shutdown.store(true, Ordering::SeqCst);
        if let Some(join) = self.join.take() {
            let _ = join.join();
        }
    }
}

impl Drop for MonitorHandle {
    fn drop(&mut self) {
        self.shutdown.store(true, Ordering::SeqCst);
        if let Some(join) = self.join.take() {
            let _ = join.join();
        }
    }
}

fn run(context: MonitorContext, shutdown: Arc<AtomicBool>) {
    let debounce = Duration::from_millis(context.settings.autosave.debounce_ms);
    let store = FileSessionStore::new(context.paths.clone());
    let service = SessionService::new(context.client.as_ref(), &store);
    let mut tracker = AutosaveTracker::new(debounce, context.last_session.as_ref());

    // Pre-warm the palette cache so the first open already has tabs to show.
    let _ = refresh_index(context.client.as_ref(), &context.tab_index);

    loop {
        let poll_ms = context
            .autosave_interval_ms
            .load(Ordering::SeqCst)
            .clamp(MIN_POLL_INTERVAL_MS, MAX_INTERVAL_MS);
        let poll_interval = Duration::from_millis(poll_ms);
        if !sleep_interruptible(poll_interval, &shutdown) {
            return;
        }
        if context.resync.swap(false, Ordering::SeqCst) {
            let saved = store.load().ok().flatten();
            tracker = AutosaveTracker::new(debounce, saved.as_ref());
        }
        if context.busy.load(Ordering::SeqCst) {
            continue;
        }

        // Keep the shared tab cache fresh while the palette is open or the
        // interactive tab overlay is active. A closed palette without overlay
        // refreshes on open instead.
        let palette_open = context.palette_open.load(Ordering::SeqCst);
        let overlay_active = context.overlay_active.load(Ordering::SeqCst);
        if (palette_open || overlay_active)
            && refresh_index(context.client.as_ref(), &context.tab_index).is_ok()
            && palette_open
            && context.palette_hwnd != 0
        {
            // SAFETY: posts to our own palette window; ignored if it is gone.
            let _ = unsafe {
                PostMessageW(
                    Some(win::hwnd(context.palette_hwnd)),
                    WM_APP_PALETTE_REFRESH,
                    WPARAM(0),
                    LPARAM(0),
                )
            };
        }
        if !context.autosave_enabled.load(Ordering::SeqCst) {
            continue;
        }

        let labels = context
            .tab_index
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .labels();
        let snapshot = match service.snapshot(SessionSource::Auto, unix_now(), &labels) {
            Ok(snapshot) => snapshot,
            Err(error) => {
                tracing::debug!(%error, "autosave: could not capture the session");
                continue;
            }
        };

        let tooltip = if snapshot.windows.is_empty() {
            "WinExplorer+ — no Explorer windows".to_owned()
        } else {
            format!(
                "WinExplorer+ — {} window(s), {} tab(s)",
                snapshot.windows.len(),
                snapshot.tab_count()
            )
        };
        set_status(&context.status, context.hwnd, &tooltip);

        if tracker.observe(&snapshot, Instant::now()) == AutosaveDecision::Save {
            let history_limit = context.session_history_limit.load(Ordering::SeqCst);
            let store = FileSessionStore::with_history_limit(context.paths.clone(), history_limit);
            match store.save(&snapshot) {
                Ok(()) => tracing::info!(
                    windows = snapshot.windows.len(),
                    tabs = snapshot.tab_count(),
                    "autosaved session"
                ),
                Err(error) => tracing::warn!(%error, "autosave failed"),
            }
        }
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

fn unix_now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs() as i64)
        .unwrap_or(0)
}
