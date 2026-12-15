#![cfg(feature = "integration")]
// Test harness: helper functions use `expect` outside `#[test]` functions,
// where clippy's `allow-expect-in-tests` does not apply.
#![allow(clippy::expect_used, clippy::unwrap_used)]
//! Live integration test for the Explorer adapter and the shared restore routine.
//!
//! It creates its own scratch window, captures it, closes it, restores it and
//! verifies the result. Pre-existing windows are never modified or closed.
//!
//! Run with:
//!
//! ```powershell
//! cargo test -p wxp-explorer --features integration --test session_roundtrip -- --ignored --nocapture
//! ```

use std::thread::sleep;
use std::time::{Duration, Instant};

use wxp_core::{
    Explorer, Location, RestorePolicy, RestoreReport, RestoreSink, TabSlot, TabSnapshot,
    WindowHandle, WindowSnapshot, restore_windows,
};
use wxp_explorer::ExplorerClient;

const HOME_CLSID: &str = "::{F874310E-B6B7-47DC-BC84-B9E6B38F5903}";

/// Closes the scratch window through UI Automation when dropped, even if an
/// assertion fails. (`WM_CLOSE` is not enough: on Windows 11 it closes the
/// active tab of a tabbed Explorer window instead of the window itself.)
struct ScratchWindow<'a> {
    handle: WindowHandle,
    client: &'a ExplorerClient,
}

impl<'a> ScratchWindow<'a> {
    fn new(client: &'a ExplorerClient, handle: WindowHandle) -> Self {
        Self { handle, client }
    }
}

impl Drop for ScratchWindow<'_> {
    fn drop(&mut self) {
        let _ = self.client.close_window(self.handle);
    }
}

struct NoopSink;

impl RestoreSink for NoopSink {}

fn loc(path: &str) -> Location {
    Location::parse(path).expect("valid location")
}

fn wait_until<T>(timeout: Duration, mut probe: impl FnMut() -> Option<T>) -> Option<T> {
    let deadline = Instant::now() + timeout;
    loop {
        if let Some(value) = probe() {
            return Some(value);
        }
        if Instant::now() >= deadline {
            return None;
        }
        sleep(Duration::from_millis(25));
    }
}

fn locations(client: &ExplorerClient, handle: WindowHandle) -> Vec<Location> {
    client
        .tabs(handle)
        .map(|tabs| tabs.into_iter().map(|tab| tab.location).collect())
        .unwrap_or_default()
}

/// `None` means the query itself failed; callers retry instead of assuming
/// that the window is gone.
fn window_exists(client: &ExplorerClient, handle: WindowHandle) -> Option<bool> {
    client
        .windows()
        .ok()
        .map(|windows| windows.iter().any(|window| window.handle == handle))
}

#[test]
#[ignore = "spawns real Explorer windows; run with --features integration -- --ignored"]
fn captures_and_restores_a_scratch_window() {
    let client = ExplorerClient::start().expect("start the Explorer worker");

    // --- 1. Create a scratch window with three tabs -------------------------
    let guard = ScratchWindow::new(
        &client,
        client.open_window().expect("open a scratch window"),
    );
    let scratch = guard.handle;

    let second = client.open_tab(scratch).expect("open the second tab");
    client
        .navigate(second, &loc(r"C:\Users"))
        .expect("navigate the second tab");
    let third = client.open_tab(scratch).expect("open the third tab");
    client
        .navigate(third, &loc(HOME_CLSID))
        .expect("navigate the third tab to Home");

    let expected = vec![loc(r"C:\Windows"), loc(r"C:\Users"), loc(HOME_CLSID)];
    let loaded = wait_until(Duration::from_secs(10), || {
        (locations(&client, scratch) == expected).then_some(())
    });
    assert!(
        loaded.is_some(),
        "scratch tabs did not load: {:?}",
        locations(&client, scratch)
    );

    client
        .activate(TabSlot {
            window: scratch,
            index: 1,
        })
        .expect("activate the second tab");
    let active = wait_until(Duration::from_secs(5), || {
        (client.active_tab(scratch).ok().flatten() == Some(1)).then_some(())
    });
    assert!(active.is_some(), "active tab was not switched to 1");

    // --- 2. Capture the scratch window --------------------------------------
    let info = client
        .windows()
        .expect("enumerate windows")
        .into_iter()
        .find(|window| window.handle == scratch)
        .expect("scratch window info");
    let observed = client.tabs(scratch).expect("read scratch tabs");
    let window_snapshot = WindowSnapshot::new(
        observed
            .iter()
            .map(|tab| TabSnapshot::new(tab.location.clone(), tab.title.clone()))
            .collect(),
        client.active_tab(scratch).expect("active tab").unwrap_or(0),
    )
    .expect("build window snapshot")
    .with_geometry(Some(info.bounds), info.placement, info.monitor.clone());
    assert_eq!(window_snapshot.tabs.len(), 3);
    assert_eq!(window_snapshot.active_tab, 1);

    // --- 3. Close the scratch window ----------------------------------------
    drop(guard);
    let closed = wait_until(Duration::from_secs(10), || {
        (window_exists(&client, scratch) == Some(false)).then_some(())
    });
    assert!(closed.is_some(), "scratch window did not close");

    // --- 4. Restore it -------------------------------------------------------
    let before: Vec<WindowHandle> = client
        .windows()
        .expect("enumerate windows before restore")
        .into_iter()
        .map(|window| window.handle)
        .collect();

    let report: RestoreReport = restore_windows(
        &client,
        std::slice::from_ref(&window_snapshot),
        &RestorePolicy::default(),
        &NoopSink,
    )
    .expect("restore the scratch window");

    // Take ownership of every window created by the restore *before* asserting,
    // so a failed assertion still closes them on unwind.
    let created: Vec<WindowHandle> = client
        .windows()
        .expect("enumerate windows after restore")
        .into_iter()
        .map(|window| window.handle)
        .filter(|handle| !before.contains(handle))
        .collect();
    let restored = *created.first().expect("the restored window did not appear");
    let restored_guard = ScratchWindow::new(&client, restored);

    assert_eq!(report.windows_ok, 1, "unexpected report: {report:?}");
    assert_eq!(report.windows_failed, 0, "unexpected report: {report:?}");
    assert_eq!(report.tabs_ok, 3, "unexpected report: {report:?}");
    assert!(!report.has_failures(), "unexpected report: {report:?}");
    assert_eq!(created.len(), 1, "unexpected extra windows: {created:?}");

    let restored_loaded = wait_until(Duration::from_secs(20), || {
        (locations(&client, restored) == expected).then_some(())
    });
    assert!(
        restored_loaded.is_some(),
        "restored tabs mismatch: {:?}",
        locations(&client, restored)
    );

    let active = wait_until(Duration::from_secs(5), || {
        (client.active_tab(restored).ok().flatten() == Some(1)).then_some(())
    });
    assert!(active.is_some(), "restored active tab is not 1");

    let restored_info = wait_until(Duration::from_secs(5), || {
        client
            .windows()
            .ok()?
            .into_iter()
            .find(|window| window.handle == restored)
            .filter(|window| window.placement == info.placement)
    })
    .expect("the restored window did not settle");
    assert_eq!(restored_info.bounds, info.bounds, "restored bounds differ");

    // --- 5. Clean up ---------------------------------------------------------
    drop(restored_guard);
    let closed = wait_until(Duration::from_secs(10), || {
        (window_exists(&client, restored) == Some(false)).then_some(())
    });
    assert!(closed.is_some(), "restored window did not close");
}
