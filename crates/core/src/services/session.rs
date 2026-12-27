use std::time::{SystemTime, UNIX_EPOCH};

use thiserror::Error;

use crate::domain::{
    DomainError, SessionSnapshot, SessionSource, TabLabels, UnixSeconds, WindowSnapshot,
    snapshot_tabs,
};
use crate::ports::{Explorer, ExplorerError, SessionStore, StoreError};

use super::restore::{RestorePolicy, RestoreReport, RestoreSink, restore_windows};

/// Errors produced by session operations.
#[derive(Debug, Error)]
pub enum SessionError {
    #[error(transparent)]
    Explorer(#[from] ExplorerError),

    #[error(transparent)]
    Store(#[from] StoreError),

    #[error(transparent)]
    Domain(#[from] DomainError),

    #[error("nothing to restore: the session contains no windows with tabs")]
    NothingToRestore,
}

/// Captures the current Explorer state into a snapshot.
///
/// Windows that disappear mid-capture are skipped with a warning; a window
/// whose active tab cannot be determined (for example a minimized one) falls
/// back to tab 0.
pub(crate) fn capture_snapshot(
    explorer: &dyn Explorer,
    source: SessionSource,
    captured_at: UnixSeconds,
    labels: &TabLabels,
) -> Result<SessionSnapshot, SessionError> {
    let windows = explorer.windows()?;
    let mut snapshots = Vec::with_capacity(windows.len());

    for window in windows {
        let observed = match explorer.tabs(window.handle) {
            Ok(tabs) => tabs,
            Err(ExplorerError::WindowGone) => {
                tracing::warn!(
                    handle = %window.handle,
                    "skipping a window that closed during capture"
                );
                continue;
            }
            Err(error) => return Err(error.into()),
        };
        if observed.is_empty() {
            tracing::warn!(handle = %window.handle, "skipping a window without tabs");
            continue;
        }
        let active = explorer
            .active_tab(window.handle)?
            .unwrap_or(0)
            .min(observed.len() - 1);
        let tabs = snapshot_tabs(observed, labels)?;
        snapshots.push(WindowSnapshot::new(tabs, active)?.with_geometry(
            Some(window.bounds),
            window.placement,
            window.monitor,
        ));
    }

    Ok(SessionSnapshot::new(source, snapshots, captured_at)?)
}

pub(crate) fn unix_now() -> UnixSeconds {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs() as UnixSeconds)
        .unwrap_or(0)
}

/// Captures and restores Explorer sessions.
pub struct SessionService<'a> {
    explorer: &'a dyn Explorer,
    store: &'a dyn SessionStore,
}

impl<'a> SessionService<'a> {
    pub fn new(explorer: &'a dyn Explorer, store: &'a dyn SessionStore) -> Self {
        Self { explorer, store }
    }

    /// Captures the current session and persists it as `session.json`.
    pub fn capture(
        &self,
        source: SessionSource,
        labels: &TabLabels,
    ) -> Result<SessionSnapshot, SessionError> {
        let snapshot = capture_snapshot(self.explorer, source, unix_now(), labels)?;
        self.store.save(&snapshot)?;
        tracing::info!(
            windows = snapshot.windows.len(),
            tabs = snapshot.tab_count(),
            "session captured"
        );
        Ok(snapshot)
    }

    /// Captures the current session without persisting it.
    ///
    /// `captured_at` is supplied by the caller so the result is deterministic
    /// in tests.
    pub fn snapshot(
        &self,
        source: SessionSource,
        captured_at: UnixSeconds,
        labels: &TabLabels,
    ) -> Result<SessionSnapshot, SessionError> {
        capture_snapshot(self.explorer, source, captured_at, labels)
    }

    /// Returns the last persisted session, if any.
    pub fn load_last(&self) -> Result<Option<SessionSnapshot>, SessionError> {
        Ok(self.store.load()?)
    }

    /// Restores a snapshot through the shared restore routine.
    pub fn restore(
        &self,
        snapshot: &SessionSnapshot,
        policy: &RestorePolicy,
        sink: &dyn RestoreSink,
    ) -> Result<RestoreReport, SessionError> {
        restore_windows(self.explorer, &snapshot.windows, policy, sink)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::{PixelRect, Placement, TabLabels, TabSnapshot};
    use crate::services::test_support::{
        FakeExplorer, MemoryStore, RecordingSink, loc, primary_only,
    };

    fn bounds() -> PixelRect {
        PixelRect::new(10, 20, 800, 600).expect("rect")
    }

    #[test]
    fn snapshot_builds_windows_tabs_and_active_tab() {
        let explorer = FakeExplorer::new(primary_only()).with_window(
            0x100,
            &[r"C:\Windows", r"C:\Users"],
            Some(1),
            bounds(),
        );
        let store = MemoryStore::default();
        let service = SessionService::new(&explorer, &store);

        let snapshot = service
            .snapshot(SessionSource::Manual, 42, &TabLabels::default())
            .expect("snapshot");

        assert_eq!(snapshot.captured_at, 42);
        assert_eq!(snapshot.source, SessionSource::Manual);
        assert_eq!(snapshot.windows.len(), 1);

        let window = &snapshot.windows[0];
        assert_eq!(window.active_tab, 1);
        assert_eq!(window.tabs.len(), 2);
        assert_eq!(window.tabs[0].location, loc(r"C:\Windows"));
        assert_eq!(window.tabs[1].title, "tab 1");
        assert_eq!(window.bounds, Some(bounds()));
        assert_eq!(window.placement, Placement::Normal);
    }

    #[test]
    fn capture_saves_the_snapshot() {
        let explorer = FakeExplorer::new(primary_only()).with_window(
            0x100,
            &[r"C:\Windows"],
            Some(0),
            bounds(),
        );
        let store = MemoryStore::default();
        let service = SessionService::new(&explorer, &store);

        let snapshot = service
            .capture(SessionSource::Manual, &TabLabels::default())
            .expect("capture");

        assert_eq!(store.saved(), Some(snapshot));
    }

    #[test]
    fn snapshot_skips_windows_without_tabs() {
        let explorer = FakeExplorer::new(primary_only())
            .with_window(0x100, &[], Some(0), bounds())
            .with_window(0x110, &[r"C:\Windows"], Some(0), bounds());
        let store = MemoryStore::default();
        let service = SessionService::new(&explorer, &store);

        let snapshot = service
            .snapshot(SessionSource::Manual, 0, &TabLabels::default())
            .expect("snapshot");
        assert_eq!(snapshot.windows.len(), 1);
        assert_eq!(snapshot.windows[0].tabs[0].location, loc(r"C:\Windows"));
    }

    #[test]
    fn snapshot_skips_windows_that_close_mid_capture() {
        let explorer = FakeExplorer::new(primary_only())
            .with_vanished_window(0x100, bounds())
            .with_window(0x110, &[r"C:\Windows"], Some(0), bounds());
        let store = MemoryStore::default();
        let service = SessionService::new(&explorer, &store);

        let snapshot = service
            .snapshot(SessionSource::Manual, 0, &TabLabels::default())
            .expect("snapshot");
        assert_eq!(snapshot.windows.len(), 1);
        assert_eq!(snapshot.windows[0].tabs[0].location, loc(r"C:\Windows"));
    }

    #[test]
    fn snapshot_clamps_active_tab() {
        let explorer = FakeExplorer::new(primary_only()).with_window(
            0x100,
            &[r"C:\Windows", r"C:\Users"],
            Some(9),
            bounds(),
        );
        let store = MemoryStore::default();
        let service = SessionService::new(&explorer, &store);

        let snapshot = service
            .snapshot(SessionSource::Manual, 0, &TabLabels::default())
            .expect("snapshot");
        assert_eq!(snapshot.windows[0].active_tab, 1);
    }

    #[test]
    fn snapshot_defaults_active_tab_when_selection_is_unknown() {
        let explorer = FakeExplorer::new(primary_only()).with_window(
            0x100,
            &[r"C:\Windows", r"C:\Users"],
            None,
            bounds(),
        );
        let store = MemoryStore::default();
        let service = SessionService::new(&explorer, &store);

        let snapshot = service
            .snapshot(SessionSource::Manual, 0, &TabLabels::default())
            .expect("snapshot");
        assert_eq!(snapshot.windows[0].active_tab, 0);
    }

    #[test]
    fn capture_surfaces_store_errors() {
        let explorer = FakeExplorer::new(primary_only());
        let mut store = MemoryStore::default();
        store.fail_save = true;
        let service = SessionService::new(&explorer, &store);

        let error = service
            .capture(SessionSource::Auto, &TabLabels::default())
            .expect_err("must fail");
        assert!(matches!(error, SessionError::Store(_)));
    }

    #[test]
    fn restore_uses_the_shared_routine() {
        let explorer = FakeExplorer::new(primary_only()).with_window(
            0x100,
            &[r"C:\Windows"],
            Some(0),
            bounds(),
        );
        let store = MemoryStore::default();
        let service = SessionService::new(&explorer, &store);

        let window = WindowSnapshot::new(vec![TabSnapshot::new(loc(r"C:\Windows"), "Windows")], 0)
            .expect("window");
        let snapshot = SessionSnapshot::new(SessionSource::Manual, vec![window], 0).expect("snap");

        let report = service
            .restore(
                &snapshot,
                &RestorePolicy::default(),
                &RecordingSink::default(),
            )
            .expect("restore");
        assert_eq!(report.windows_ok, 1);
        assert_eq!(report.tabs_ok, 1);
        assert!(explorer.calls().contains(&"focus 0x1000".to_owned()));
    }
}
