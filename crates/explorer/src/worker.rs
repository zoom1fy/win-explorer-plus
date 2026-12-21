use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

use wxp_core::{
    Environment, ExplorerError, Location, ObservedTab, PixelRect, Placement, TabSlot, WindowHandle,
    WindowInfo,
};

use crate::client::TabIndexEntry;

use crate::com::{self, ComGuard, ShellEntry};
use crate::uia::Uia;
use crate::win32;

const WINDOW_TIMEOUT: Duration = Duration::from_secs(5);
const TAB_TIMEOUT: Duration = Duration::from_secs(4);
const NAVIGATE_TIMEOUT: Duration = Duration::from_secs(4);
const POLL_INTERVAL: Duration = Duration::from_millis(20);
const NAVIGATE_RETRY_INTERVAL: Duration = Duration::from_millis(80);
/// Short-lived reuse of one `IShellWindows` pass across a snapshot/refresh
/// cycle. Mutating actions invalidate it immediately.
const SHELL_CACHE_TTL: Duration = Duration::from_millis(150);
/// After a failed UIA active-tab query, wait this long before walking the tree again.
const ACTIVE_TAB_RETRY: Duration = Duration::from_secs(2);
/// `HRESULT_FROM_WIN32(ERROR_BUSY)`: a freshly created tab is still loading its
/// start page, so `Navigate2` can transiently fail with "resource in use".
const ERROR_BUSY_HRESULT: i32 = 0x8007_00AAu32 as i32;
/// `explorer.exe /n,<path>` forces a new window at a neutral, always-existing folder.
const NEW_WINDOW_ARGUMENT: &str = r"/n,C:\Windows";

/// State that lives on the dedicated MTA worker thread.
///
/// Field order matters: `uia` holds COM interfaces and must be dropped
/// *before* `_com` calls `CoUninitialize`.
pub(crate) struct Worker {
    uia: Option<Uia>,
    /// Recently enumerated shell entries, reused by the consecutive
    /// `windows()`/`tabs()`/`tab_index_entries()` calls of one monitor poll.
    shell_entries: Option<(Instant, Vec<ShellEntry>)>,
    /// Recently read active tab per window handle, shared by
    /// `tab_index_entries()` and `active_tab()` within one monitor cycle.
    active_tabs: HashMap<isize, (Instant, Option<usize>)>,
    /// Windows whose UIA active-tab query recently failed; avoids repeating a
    /// costly tree walk on every poll for minimized/background windows.
    active_tab_failures: HashMap<isize, Instant>,
    /// Stock folder icons temporarily shown on freshly opened windows until
    /// their new Explorer process publishes its own icons.
    window_icons: Option<win32::WindowIcons>,
    _com: ComGuard,
}

impl Worker {
    pub(crate) fn new() -> Result<Self, ExplorerError> {
        let com = ComGuard::init_mta()?;
        let uia = match Uia::new() {
            Ok(uia) => Some(uia),
            Err(error) => {
                tracing::warn!(
                    %error,
                    "UI Automation is unavailable; tab actions and active tab detection will fail"
                );
                None
            }
        };
        Ok(Self {
            uia,
            shell_entries: None,
            active_tabs: HashMap::new(),
            active_tab_failures: HashMap::new(),
            window_icons: None,
            _com: com,
        })
    }

    fn ensure_shell_entries(&mut self) -> Result<(), ExplorerError> {
        if let Some((cached_at, _)) = &self.shell_entries {
            if cached_at.elapsed() < SHELL_CACHE_TTL {
                return Ok(());
            }
        }
        let previous = self.shell_entries.take().map(|(_, entries)| entries);
        let entries = com::shell_entries_reusing(previous.as_deref())?;
        self.shell_entries = Some((Instant::now(), entries));
        Ok(())
    }

    fn shell_entries(&mut self) -> Result<Vec<ShellEntry>, ExplorerError> {
        self.ensure_shell_entries()?;
        Ok(self
            .shell_entries
            .as_ref()
            .map(|(_, entries)| entries.clone())
            .unwrap_or_default())
    }

    fn shell_tab_count(&mut self, handle: isize) -> Result<usize, ExplorerError> {
        self.ensure_shell_entries()?;
        Ok(self
            .shell_entries
            .as_ref()
            .map(|(_, entries)| {
                entries
                    .iter()
                    .filter(|entry| entry.handle == handle)
                    .count()
            })
            .unwrap_or(0))
    }

    fn invalidate_shell_entries(&mut self) {
        self.shell_entries = None;
    }

    fn invalidate_active_tabs(&mut self) {
        self.active_tabs.clear();
        self.active_tab_failures.clear();
    }

    fn uia(&mut self) -> Result<&mut Uia, ExplorerError> {
        self.uia.as_mut().ok_or(ExplorerError::UiaUnavailable)
    }

    pub(crate) fn windows(&mut self) -> Result<Vec<WindowInfo>, ExplorerError> {
        let started = Instant::now();
        let entries = self.shell_entries()?;
        let with_browsers: HashSet<isize> = entries.iter().map(|entry| entry.handle).collect();
        self.active_tabs
            .retain(|handle, _| with_browsers.contains(handle));
        self.active_tab_failures
            .retain(|handle, _| with_browsers.contains(handle));
        let mut windows = Vec::new();

        for handle in win32::enum_explorer_windows() {
            if !with_browsers.contains(&handle) {
                continue;
            }
            let Some(window) = WindowHandle::new(handle) else {
                continue;
            };
            let placement = win32::placement(handle);
            let bounds = match placement {
                Placement::Minimized => {
                    win32::normal_bounds(handle).or_else(|| win32::window_rect(handle))
                }
                _ => win32::window_rect(handle).or_else(|| win32::normal_bounds(handle)),
            };
            let Some(bounds) = bounds else {
                continue;
            };
            windows.push(WindowInfo {
                handle: window,
                bounds,
                placement,
                monitor: win32::monitor_id_for_window(handle),
                title: win32::window_title(handle),
            });
        }

        tracing::debug!(
            windows = windows.len(),
            elapsed_ms = started.elapsed().as_millis() as u64,
            "enumerated Explorer windows"
        );
        Ok(windows)
    }

    pub(crate) fn tabs(&mut self, window: WindowHandle) -> Result<Vec<ObservedTab>, ExplorerError> {
        let started = Instant::now();
        if !win32::is_window(window.get()) {
            return Err(ExplorerError::WindowGone);
        }
        let entries = self.shell_entries()?;
        let mut tabs = Vec::new();
        for (index, entry) in entries
            .into_iter()
            .filter(|entry| entry.handle == window.get())
            .enumerate()
        {
            let Some(location) = entry.location else {
                tracing::warn!(window = %window, index, "skipping a tab with an unsupported location");
                continue;
            };
            tabs.push(ObservedTab {
                slot: TabSlot {
                    window,
                    index: index as u32,
                },
                location,
                title: entry.name,
            });
        }
        tracing::debug!(
            window = %window,
            tabs = tabs.len(),
            elapsed_ms = started.elapsed().as_millis() as u64,
            "read window tabs"
        );
        Ok(tabs)
    }

    pub(crate) fn tab_index_entries(&mut self) -> Result<Vec<TabIndexEntry>, ExplorerError> {
        let started = Instant::now();
        let entries = self.shell_entries()?;
        let mut result = Vec::new();
        for handle in win32::enum_explorer_windows() {
            let Some(window) = WindowHandle::new(handle) else {
                continue;
            };
            let has_tabs = entries.iter().any(|entry| entry.handle == handle);
            if !has_tabs {
                continue;
            }
            let active = match self.cached_active_tab(window) {
                Ok(active) => active,
                Err(error) => {
                    tracing::debug!(window = %window, %error, "active tab unavailable");
                    None
                }
            };
            let mut ordinal = 0u32;
            for entry in entries.iter().filter(|entry| entry.handle == handle) {
                let index = ordinal;
                ordinal = ordinal.saturating_add(1);
                let Some(location) = entry.location.clone() else {
                    tracing::warn!(window = %window, index, "skipping a tab with an unsupported location");
                    continue;
                };
                result.push(TabIndexEntry {
                    window,
                    index,
                    title: entry.name.clone(),
                    location,
                    active: active == Some(index as usize),
                });
            }
        }
        tracing::debug!(
            tabs = result.len(),
            elapsed_ms = started.elapsed().as_millis() as u64,
            "read tab index"
        );
        Ok(result)
    }

    pub(crate) fn tab_bounds(
        &mut self,
        window: WindowHandle,
    ) -> Result<Vec<(u32, PixelRect)>, ExplorerError> {
        let started = Instant::now();
        if !win32::is_window(window.get()) {
            return Err(ExplorerError::WindowGone);
        }
        let bounds = self.uia()?.tab_bounds(window.get())?;
        tracing::debug!(
            window = %window,
            tabs = bounds.len(),
            elapsed_ms = started.elapsed().as_millis() as u64,
            "read tab bounds"
        );
        Ok(bounds)
    }

    pub(crate) fn tab_view_rect(
        &mut self,
        window: WindowHandle,
    ) -> Result<PixelRect, ExplorerError> {
        let started = Instant::now();
        if !win32::is_window(window.get()) {
            return Err(ExplorerError::WindowGone);
        }
        let rect = self.uia()?.tab_view_rect(window.get())?;
        tracing::debug!(
            window = %window,
            w = rect.w,
            h = rect.h,
            elapsed_ms = started.elapsed().as_millis() as u64,
            "read tab view rect"
        );
        Ok(rect)
    }

    fn cached_active_tab(&mut self, window: WindowHandle) -> Result<Option<usize>, ExplorerError> {
        if !win32::is_window(window.get()) {
            return Err(ExplorerError::WindowGone);
        }
        let handle = window.get();
        let tab_count = self.shell_tab_count(handle)?;
        if tab_count <= 1 {
            // A single tab is always active; avoid an expensive UIA round-trip.
            return Ok((tab_count == 1).then_some(0));
        }
        if win32::is_minimized(handle) {
            // Minimized windows may not expose their XAML tab strip; reuse the
            // last known active tab instead of walking UIA on every poll.
            return Ok(self
                .active_tabs
                .get(&handle)
                .and_then(|(_, active)| *active));
        }
        if let Some((cached_at, active)) = self.active_tabs.get(&handle) {
            if cached_at.elapsed() < SHELL_CACHE_TTL {
                return Ok(*active);
            }
        }
        if self
            .active_tab_failures
            .get(&handle)
            .is_some_and(|failed_at| failed_at.elapsed() < ACTIVE_TAB_RETRY)
        {
            return Ok(self
                .active_tabs
                .get(&handle)
                .and_then(|(_, active)| *active));
        }
        let started = Instant::now();
        let Some(uia) = self.uia.as_mut() else {
            return Ok(None);
        };
        match uia.active_tab(handle) {
            Ok(active) => {
                self.active_tab_failures.remove(&handle);
                self.active_tabs.insert(handle, (Instant::now(), active));
                tracing::debug!(
                    window = %window,
                    active = ?active,
                    elapsed_ms = started.elapsed().as_millis() as u64,
                    "read active tab"
                );
                Ok(active)
            }
            Err(error) => {
                // Minimized windows may not expose their XAML tab strip.
                // The active tab is a hint, never a reason to fail a capture;
                // back off so the next poll skips the expensive tree walk.
                self.active_tab_failures.insert(handle, Instant::now());
                self.active_tabs.remove(&handle);
                tracing::debug!(
                    window = %window,
                    %error,
                    "active tab is unavailable; using None"
                );
                Ok(None)
            }
        }
    }

    pub(crate) fn active_tab(
        &mut self,
        window: WindowHandle,
    ) -> Result<Option<usize>, ExplorerError> {
        self.cached_active_tab(window)
    }

    fn apply_temporary_folder_icon(&mut self, handle: isize) {
        if self.window_icons.is_none() {
            self.window_icons = win32::WindowIcons::load_folder();
            if self.window_icons.is_none() {
                tracing::debug!("stock folder icon unavailable; temporary window icon is skipped");
            }
        }
        if let Some(icons) = &self.window_icons {
            icons.apply_to(handle);
        }
    }

    pub(crate) fn open_window(&mut self) -> Result<WindowHandle, ExplorerError> {
        let started = Instant::now();
        self.invalidate_active_tabs();
        let before: HashSet<isize> = win32::enum_explorer_windows().into_iter().collect();
        std::process::Command::new("explorer.exe")
            .arg(NEW_WINDOW_ARGUMENT)
            .spawn()
            .map_err(|error| {
                ExplorerError::Other(format!("failed to launch explorer.exe: {error}"))
            })?;

        let deadline = Instant::now() + WINDOW_TIMEOUT;
        let mut icon_applied = HashSet::new();
        loop {
            let candidates: Vec<isize> = win32::enum_explorer_windows()
                .into_iter()
                .filter(|handle| !before.contains(handle))
                .collect();
            for handle in candidates {
                if icon_applied.insert(handle) {
                    self.apply_temporary_folder_icon(handle);
                }
                if self.tab_count(handle)? > 0 {
                    let window = WindowHandle::new(handle).ok_or_else(|| {
                        ExplorerError::Other("Explorer returned a null window handle".to_owned())
                    })?;
                    self.invalidate_shell_entries();
                    tracing::debug!(
                        window = %window,
                        elapsed_ms = started.elapsed().as_millis() as u64,
                        "opened Explorer window"
                    );
                    return Ok(window);
                }
            }
            if Instant::now() >= deadline {
                return Err(ExplorerError::Timeout {
                    op: "open_window",
                    ms: WINDOW_TIMEOUT.as_millis() as u64,
                });
            }
            std::thread::sleep(POLL_INTERVAL);
        }
    }

    pub(crate) fn open_tab(&mut self, window: WindowHandle) -> Result<TabSlot, ExplorerError> {
        let started = Instant::now();
        if !win32::is_window(window.get()) {
            return Err(ExplorerError::WindowGone);
        }
        let before = self.tab_count(window.get())?;
        self.invalidate_active_tabs();
        self.uia()?.add_tab(window.get())?;

        let deadline = Instant::now() + TAB_TIMEOUT;
        loop {
            if self.tab_count(window.get())? > before {
                let slot = TabSlot {
                    window,
                    index: before as u32,
                };
                self.invalidate_shell_entries();
                tracing::debug!(
                    window = %window,
                    index = slot.index,
                    elapsed_ms = started.elapsed().as_millis() as u64,
                    "opened tab"
                );
                return Ok(slot);
            }
            if Instant::now() >= deadline {
                return Err(ExplorerError::Timeout {
                    op: "open_tab",
                    ms: TAB_TIMEOUT.as_millis() as u64,
                });
            }
            std::thread::sleep(POLL_INTERVAL);
        }
    }

    pub(crate) fn navigate(
        &mut self,
        slot: TabSlot,
        location: &Location,
    ) -> Result<(), ExplorerError> {
        if !win32::is_window(slot.window.get()) {
            return Err(ExplorerError::WindowGone);
        }
        if let Location::Path(path) = location {
            if !path.exists() {
                return Err(ExplorerError::PathNotFound(path.display().to_string()));
            }
        }

        let started = Instant::now();
        self.invalidate_active_tabs();
        loop {
            match com::navigate_tab(slot.window.get(), slot.index, location) {
                Ok(()) => {
                    self.invalidate_shell_entries();
                    return Ok(());
                }
                Err(ExplorerError::Com { hresult, .. })
                    if hresult == ERROR_BUSY_HRESULT && started.elapsed() < NAVIGATE_TIMEOUT =>
                {
                    tracing::debug!(
                        window = %slot.window,
                        index = slot.index,
                        "tab is busy, retrying navigation"
                    );
                    std::thread::sleep(NAVIGATE_RETRY_INTERVAL);
                }
                Err(error) => return Err(error),
            }
        }
    }

    pub(crate) fn activate(&mut self, slot: TabSlot) -> Result<(), ExplorerError> {
        if !win32::is_window(slot.window.get()) {
            return Err(ExplorerError::WindowGone);
        }
        // Minimized Explorer windows do not expose their XAML tab strip to UIA.
        if win32::is_minimized(slot.window.get()) {
            win32::restore_without_activation(slot.window.get());
            std::thread::sleep(Duration::from_millis(80));
        }
        self.invalidate_active_tabs();
        self.uia()?.select_tab(slot.window.get(), slot.index)
    }

    pub(crate) fn close(&mut self, slot: TabSlot) -> Result<(), ExplorerError> {
        if !win32::is_window(slot.window.get()) {
            return Err(ExplorerError::WindowGone);
        }
        // Restore without activation so the palette keeps focus while the tab closes.
        if win32::is_minimized(slot.window.get()) {
            win32::restore_without_activation(slot.window.get());
            std::thread::sleep(Duration::from_millis(80));
        }
        self.invalidate_active_tabs();
        self.uia()?.close_tab(slot.window.get(), slot.index)?;
        self.invalidate_shell_entries();
        Ok(())
    }

    pub(crate) fn set_bounds(
        &mut self,
        window: WindowHandle,
        rect: PixelRect,
        placement: Placement,
    ) -> Result<(), ExplorerError> {
        if !win32::is_window(window.get()) {
            return Err(ExplorerError::WindowGone);
        }
        win32::set_bounds(window.get(), rect, placement)
    }

    pub(crate) fn close_window(&mut self, window: WindowHandle) -> Result<(), ExplorerError> {
        if !win32::is_window(window.get()) {
            return Err(ExplorerError::WindowGone);
        }
        self.invalidate_active_tabs();
        self.uia()?.close_window(window.get())?;
        self.invalidate_shell_entries();
        Ok(())
    }

    pub(crate) fn focus_window(&mut self, window: WindowHandle) -> Result<(), ExplorerError> {
        win32::focus(window.get())
    }

    pub(crate) fn environment(&mut self) -> Result<Environment, ExplorerError> {
        let started = Instant::now();
        let environment = win32::environment();
        tracing::debug!(
            monitors = environment.monitors.len(),
            elapsed_ms = started.elapsed().as_millis() as u64,
            "queried monitors"
        );
        Ok(environment)
    }

    fn tab_count(&self, handle: isize) -> Result<usize, ExplorerError> {
        Ok(com::shell_handles()?
            .into_iter()
            .filter(|shell_handle| *shell_handle == handle)
            .count())
    }
}
