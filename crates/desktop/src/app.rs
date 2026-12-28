use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use uuid::Uuid;

use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, SYSTEMTIME, WPARAM};
use windows::Win32::System::SystemInformation::GetTickCount64;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetKeyState, MOD_CONTROL, MOD_NOREPEAT, MOD_SHIFT, RegisterHotKey, UnregisterHotKey, VK_BACK,
    VK_CONTROL, VK_DELETE, VK_DOWN, VK_END, VK_ESCAPE, VK_F2, VK_F3, VK_HOME, VK_NEXT, VK_PRIOR,
    VK_RETURN, VK_SHIFT, VK_UP,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, DefWindowProcW, DestroyMenu, DestroyWindow, GWLP_USERDATA,
    GetCursorPos, GetWindowLongPtrW, MENU_ITEM_FLAGS, MF_GRAYED, MF_POPUP, MF_SEPARATOR, MF_STRING,
    PostMessageW, PostQuitMessage, SW_RESTORE, SW_SHOW, SetForegroundWindow, ShowWindow,
    TPM_NONOTIFY, TPM_RETURNCMD, TPM_RIGHTBUTTON, TrackPopupMenuEx, WM_CLOSE, WM_CONTEXTMENU,
    WM_DESTROY, WM_HOTKEY, WM_LBUTTONUP, WM_NULL, WM_RBUTTONUP,
};
use windows::core::PCWSTR;
use wxp_core::{
    Explorer, ExplorerError, PresetError, PresetMeta, PresetService, PresetStore, RestorePolicy,
    RestoreReport, RestoreSink, RestoreWarning, SessionService, SessionSnapshot, SessionSource,
    SessionStore, Settings, TabColor, TabSlot, WindowHandle, WindowSnapshot, restore_windows,
    validate_alias,
};
use wxp_explorer::ExplorerClient;
use wxp_store::{FileAliasStore, FilePresetStore, FileSessionStore, Paths};

use crate::alias_tooltip::AliasTooltipHandle;
use crate::autostart;
use crate::clipboard;
use crate::message_dialog;
use crate::messages::{
    WM_APP_NOTIFY, WM_APP_PALETTE_REFRESH, WM_APP_PROMPT_RESTORE, WM_APP_RESTORE_PROGRESS,
    WM_APP_SAVE_PRESET_CANDIDATES, WM_APP_STATUS, WM_APP_TRAY, WM_APP_UPDATE,
};
use crate::monitor::{MonitorContext, MonitorHandle};
use crate::palette::Palette;
use crate::restore_progress::{RestoreProgressEvent, RestoreProgressWindow, progress_fraction};
use crate::settings_window::{SettingsAction, SettingsKeyAction, SettingsWindow};
use crate::status::set_status;
use crate::tab_index::{
    CommandEntry, PaletteCommand, PaletteData, PaletteItem, TabCache, TabIndex,
    apply_snapshot_labels, persist_aliases, refresh_index, remove_tab, set_tab_alias,
    set_tab_color,
};
use crate::tab_overlay::{OverlayHoverRegistry, TabOverlayHandle};
use crate::tray::Tray;
use crate::updater::{
    ReadyUpdate, UpdateContext, UpdateEvent, UpdateHandle, UpdateOutcome, spawn_manual_check,
};
use crate::win;
use crate::window_picker::{WindowCandidate, collect_candidates, pick};

const MENU_PALETTE: usize = 1006;
const MENU_RESTORE_LAST: usize = 1001;
const MENU_SAVE_SESSION: usize = 1002;
const MENU_SAVE_PRESET: usize = 1003;
const MENU_SETTINGS: usize = 1004;
const MENU_EXIT: usize = 1005;
const MENU_CHECK_UPDATES: usize = 1007;
const MENU_INSTALL_UPDATE: usize = 1008;
const MENU_PRESET_BASE: usize = 2000;
const MENU_PRESET_ACTIONS: usize = 3;
const MENU_PRESET_RESTORE: usize = 0;
const MENU_PRESET_RENAME: usize = 1;
const MENU_PRESET_DELETE: usize = 2;
const HOTKEY_ID: i32 = 1;

const APP_TITLE: &str = "WinExplorer+";

/// Data sent from a worker thread to the tray window to show a notification.
struct NotifyPayload {
    title: String,
    text: String,
    warning: bool,
}

impl NotifyPayload {
    fn post(self, hwnd_raw: isize) {
        let raw = Box::into_raw(Box::new(self));
        // SAFETY: ownership of the boxed payload moves to the window procedure via
        // WM_APP_NOTIFY and is reclaimed there; on failure we reclaim it here.
        let posted = unsafe {
            PostMessageW(
                Some(win::hwnd(hwnd_raw)),
                WM_APP_NOTIFY,
                WPARAM(0),
                LPARAM(raw as isize),
            )
        };
        if posted.is_err() {
            // SAFETY: the message was not queued, so the allocation is still ours.
            unsafe {
                drop(Box::from_raw(raw));
            }
        }
    }
}

fn notify(hwnd_raw: isize, title: &str, text: &str, warning: bool) {
    NotifyPayload {
        title: title.to_owned(),
        text: text.to_owned(),
        warning,
    }
    .post(hwnd_raw);
}

/// Releases the busy flag when an action thread finishes (including on unwind).
struct BusyGuard(Arc<AtomicBool>);

impl Drop for BusyGuard {
    fn drop(&mut self) {
        self.0.store(false, Ordering::SeqCst);
    }
}

/// Candidate window list sent from the gather thread back to the tray window.
///
/// The busy guard travels with the payload so the flag stays set while the
/// modal picker is open and is released if the user cancels or gathering
/// fails.
struct SavePresetCandidates {
    result: Result<Vec<WindowCandidate>, ExplorerError>,
    guard: BusyGuard,
}

impl SavePresetCandidates {
    fn post(self, hwnd_raw: isize) {
        let raw = Box::into_raw(Box::new(self));
        // SAFETY: ownership of the boxed payload moves to the window procedure
        // via WM_APP_SAVE_PRESET_CANDIDATES and is reclaimed there; on failure
        // it is reclaimed here (dropping the guard releases the busy flag).
        let posted = unsafe {
            PostMessageW(
                Some(win::hwnd(hwnd_raw)),
                WM_APP_SAVE_PRESET_CANDIDATES,
                WPARAM(0),
                LPARAM(raw as isize),
            )
        };
        if posted.is_err() {
            // SAFETY: the message was not queued, so the allocation is still ours.
            unsafe {
                drop(Box::from_raw(raw));
            }
        }
    }
}

/// Reports restore progress into the shared tray status string and refreshes
/// the tab cache after every step so the tab overlay attaches to a restored
/// window immediately instead of waiting for the end of the restore.
struct DesktopSink {
    status: Arc<Mutex<String>>,
    hwnd: isize,
    client: Arc<ExplorerClient>,
    tab_index: TabIndex,
    paths: Paths,
    windows: Vec<WindowSnapshot>,
    opened: Mutex<HashMap<usize, WindowHandle>>,
    label: String,
    total_tabs: usize,
    completed_tabs: AtomicUsize,
}

impl DesktopSink {
    fn refresh_cache(&self) {
        if let Err(error) = refresh_index(self.client.as_ref(), &self.tab_index) {
            tracing::debug!(%error, "restore: tab index refresh failed");
        }
    }

    fn apply_labels_for(&self, window: usize) {
        let Some(handle) = self
            .opened
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .get(&window)
            .copied()
        else {
            return;
        };
        let Some(snapshot) = self.windows.get(window) else {
            return;
        };
        apply_snapshot_labels(&self.tab_index, handle, &snapshot.tabs);
    }

    fn apply_all_labels(&self) {
        let opened = self
            .opened
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone();
        for (window, handle) in opened {
            if let Some(snapshot) = self.windows.get(window) {
                apply_snapshot_labels(&self.tab_index, handle, &snapshot.tabs);
            }
        }
    }

    fn post_progress(&self, detail: String, completed: usize) {
        RestoreProgressEvent::Update {
            title: format!("Restoring {}", self.label),
            detail,
            progress: progress_fraction(completed, self.total_tabs),
        }
        .post(self.hwnd);
    }
}

impl RestoreSink for DesktopSink {
    fn window_started(&self, window: usize, total: usize) {
        set_status(
            &self.status,
            self.hwnd,
            &format!("Restoring: window {}/{}", window + 1, total),
        );
        let completed = self.completed_tabs.load(Ordering::Relaxed);
        self.post_progress(format!("Window {}/{}", window + 1, total), completed);
    }

    fn window_opened(&self, window: usize, handle: WindowHandle) {
        self.opened
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .insert(window, handle);
        self.refresh_cache();
        self.apply_labels_for(window);
    }

    fn tab_opened(&self, window: usize, tab: usize, total: usize) {
        set_status(
            &self.status,
            self.hwnd,
            &format!(
                "Restoring: window {} — tab {}/{}",
                window + 1,
                tab + 1,
                total
            ),
        );
        let completed = self
            .completed_tabs
            .fetch_add(1, Ordering::Relaxed)
            .saturating_add(1);
        self.post_progress(
            format!("Window {} — tab {}/{}", window + 1, tab + 1, total),
            completed,
        );
        self.refresh_cache();
        self.apply_labels_for(window);
    }

    fn warning(&self, warning: &RestoreWarning) {
        tracing::warn!(%warning, "restore warning");
    }

    fn finished(&self, _report: &RestoreReport) {
        self.refresh_cache();
        self.apply_all_labels();
        persist_aliases(&self.paths, &self.tab_index);
    }
}

/// Computes whether the startup prompt should be shown.
///
/// Prompts only when the saved session is non-empty, prompting is enabled, and
/// the snapshot was captured before the current boot (i.e. it survived a reboot).
pub(crate) fn should_prompt_restore(
    session: Option<&SessionSnapshot>,
    settings: &Settings,
    now_unix: i64,
    uptime_secs: u64,
) -> bool {
    let Some(session) = session else {
        return false;
    };
    if !settings.startup.prompt_restore || session.windows.is_empty() {
        return false;
    }
    let uptime = i64::try_from(uptime_secs).unwrap_or(i64::MAX);
    let boot_time = now_unix.saturating_sub(uptime);
    session.captured_at < boot_time
}

/// All application state, owned by `main` on the heap for the lifetime of the
/// tray window; window procedures reach it through `GWLP_USERDATA`.
pub struct App {
    hwnd: HWND,
    pub(crate) paths: Paths,
    pub(crate) settings: Settings,
    client: Arc<ExplorerClient>,
    busy: Arc<AtomicBool>,
    autosave_enabled: Arc<AtomicBool>,
    autosave_interval_ms: Arc<AtomicU64>,
    session_history_limit: Arc<AtomicUsize>,
    resync: Arc<AtomicBool>,
    status: Arc<Mutex<String>>,
    show_settings_message: u32,
    tray: Tray,
    settings_window: Option<SettingsWindow>,
    restore_progress: Option<RestoreProgressWindow>,
    restore_progress_unavailable: bool,
    monitor: Option<MonitorHandle>,
    alias_tooltip: Option<AliasTooltipHandle>,
    tab_overlay: Option<TabOverlayHandle>,
    palette: Option<Palette>,
    tab_index: TabIndex,
    palette_open: Arc<AtomicBool>,
    overlay_active: Arc<AtomicBool>,
    hotkey_registered: bool,
    safe_mode: bool,
    ready_update: Option<ReadyUpdate>,
    update_checking: Arc<AtomicBool>,
    updater: Option<UpdateHandle>,
}

impl App {
    pub fn new(
        hwnd: HWND,
        paths: Paths,
        settings: Settings,
        show_settings_message: u32,
        safe_mode: bool,
    ) -> anyhow::Result<Self> {
        let client = Arc::new(ExplorerClient::start()?);
        let tray = Tray::new(hwnd)?;
        let busy = Arc::new(AtomicBool::new(false));
        let autosave_enabled = Arc::new(AtomicBool::new(settings.autosave.enabled));
        let autosave_interval_ms = Arc::new(AtomicU64::new(settings.autosave.poll_interval_ms));
        let session_history_limit = Arc::new(AtomicUsize::new(settings.autosave.history_limit));
        let resync = Arc::new(AtomicBool::new(false));
        let status = Arc::new(Mutex::new(APP_TITLE.to_owned()));

        Ok(Self {
            hwnd,
            paths,
            settings,
            client,
            busy,
            autosave_enabled,
            autosave_interval_ms,
            session_history_limit,
            resync,
            status,
            show_settings_message,
            tray,
            settings_window: None,
            restore_progress: None,
            restore_progress_unavailable: false,
            monitor: None,
            alias_tooltip: None,
            tab_overlay: None,
            palette: None,
            tab_index: Arc::new(Mutex::new(TabCache::default())),
            palette_open: Arc::new(AtomicBool::new(false)),
            overlay_active: Arc::new(AtomicBool::new(false)),
            hotkey_registered: false,
            safe_mode,
            ready_update: None,
            update_checking: Arc::new(AtomicBool::new(false)),
            updater: None,
        })
    }

    /// Second-stage initialization once `App` lives at its final heap address:
    /// creates the hidden palette window, registers the global hotkey and
    /// starts the background monitor (which also feeds the palette tab cache).
    pub fn start(&mut self, app_ptr: *mut App) {
        match Palette::create(app_ptr) {
            Ok(palette) => self.palette = Some(palette),
            Err(error) => {
                tracing::warn!(%error, "failed to create the palette window");
                self.tray
                    .notify(APP_TITLE, &format!("Palette is unavailable: {error}"), true);
            }
        }

        // SAFETY: registers the global hotkey on our own tray window; released in `shutdown`.
        match unsafe {
            RegisterHotKey(
                Some(self.hwnd),
                HOTKEY_ID,
                MOD_CONTROL | MOD_SHIFT | MOD_NOREPEAT,
                u32::from(b'E'),
            )
        } {
            Ok(()) => self.hotkey_registered = true,
            Err(error) => {
                tracing::warn!(%error, "failed to register Ctrl+Shift+E");
                self.tray.notify(
                    APP_TITLE,
                    "Ctrl+Shift+E is already in use by another application.",
                    true,
                );
            }
        }

        let pending_aliases = match FileAliasStore::new(self.paths.clone()).load() {
            Ok(Some(snapshot)) => snapshot.aliases,
            Ok(None) => Vec::new(),
            Err(error) => {
                tracing::warn!(%error, "cannot load aliases.json");
                Vec::new()
            }
        };
        self.tab_index
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .set_pending_aliases(pending_aliases);

        let last_session = FileSessionStore::new(self.paths.clone())
            .load()
            .map_err(|error| tracing::warn!(%error, "cannot load session.json"))
            .ok()
            .flatten();
        let palette_hwnd = self
            .palette
            .as_ref()
            .map(|palette| win::raw(palette.hwnd()))
            .unwrap_or(0);
        self.monitor = Some(MonitorHandle::start(MonitorContext {
            hwnd: self.hwnd_raw(),
            client: Arc::clone(&self.client),
            paths: self.paths.clone(),
            settings: self.settings.clone(),
            last_session,
            autosave_enabled: Arc::clone(&self.autosave_enabled),
            autosave_interval_ms: Arc::clone(&self.autosave_interval_ms),
            session_history_limit: Arc::clone(&self.session_history_limit),
            busy: Arc::clone(&self.busy),
            resync: Arc::clone(&self.resync),
            status: Arc::clone(&self.status),
            tab_index: Arc::clone(&self.tab_index),
            palette_open: Arc::clone(&self.palette_open),
            overlay_active: Arc::clone(&self.overlay_active),
            palette_hwnd,
        }));
        if wxp_update::updates_disabled() {
            tracing::info!(
                "background update checks are disabled via {}",
                wxp_update::DISABLE_ENV
            );
        } else {
            self.updater = Some(UpdateHandle::start(UpdateContext {
                hwnd: self.hwnd_raw(),
                paths: self.paths.clone(),
                checking: Arc::clone(&self.update_checking),
            }));
        }
        if self.safe_mode {
            tracing::warn!("safe mode enabled: tab overlay and hover tooltip are disabled");
            self.overlay_active.store(false, Ordering::SeqCst);
        } else {
            let overlay_hover: OverlayHoverRegistry =
                Arc::new(Mutex::new(std::collections::HashMap::new()));
            self.alias_tooltip = Some(AliasTooltipHandle::start(
                Arc::clone(&self.client),
                Arc::clone(&self.tab_index),
                Arc::clone(&self.palette_open),
                Arc::clone(&overlay_hover),
            ));
            self.tab_overlay = Some(TabOverlayHandle::start(
                Arc::clone(&self.client),
                Arc::clone(&self.tab_index),
                self.paths.clone(),
                Arc::clone(&self.overlay_active),
                overlay_hover,
            ));
        }
    }

    /// Stops background threads and removes the tray icon; called on WM_CLOSE
    /// while the window still exists.
    pub fn shutdown(&mut self) {
        if self.hotkey_registered {
            // SAFETY: releases the hotkey registered in `start`.
            unsafe {
                let _ = UnregisterHotKey(Some(self.hwnd), HOTKEY_ID);
            }
            self.hotkey_registered = false;
        }
        self.hide_palette();
        self.close_restore_progress();
        if let Some(overlay) = self.tab_overlay.take() {
            overlay.stop();
        }
        if let Some(tooltip) = self.alias_tooltip.take() {
            tooltip.stop();
        }
        if let Some(updater) = self.updater.take() {
            updater.stop();
        }
        if let Some(monitor) = self.monitor.take() {
            monitor.stop();
        }
        if let Some(palette) = self.palette.take() {
            palette.destroy();
        }
        self.tray.remove();
    }

    /// Applies the status string stored by worker threads to the tray tooltip.
    pub fn refresh_tooltip(&mut self) {
        let text = self
            .status
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone();
        self.tray.set_tooltip(&text);
    }

    fn hwnd_raw(&self) -> isize {
        win::raw(self.hwnd)
    }

    fn try_busy(&self) -> Option<BusyGuard> {
        self.busy
            .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
            .ok()
            .map(|_| BusyGuard(Arc::clone(&self.busy)))
    }

    fn busy_notification(&self) {
        self.tray
            .notify(APP_TITLE, "Another operation is still in progress.", true);
    }

    // ----- tray menu -------------------------------------------------------

    fn show_menu(&mut self) {
        // SAFETY: menu handles are created, used and destroyed within this function;
        // every string buffer passed to AppendMenuW outlives the call.
        unsafe {
            let Ok(menu) = CreatePopupMenu() else {
                return;
            };
            let has_session = FileSessionStore::new(self.paths.clone())
                .load()
                .ok()
                .flatten()
                .is_some_and(|session| !session.windows.is_empty());
            let presets = FilePresetStore::new(self.paths.clone())
                .list()
                .unwrap_or_default();
            let busy = self.busy.load(Ordering::SeqCst);
            let enabled = |available: bool| {
                if available && !busy {
                    MF_STRING
                } else {
                    MF_STRING | MF_GRAYED
                }
            };

            append_item(
                menu,
                MF_STRING,
                MENU_PALETTE,
                "Open palette  (Ctrl+Shift+E)",
            );
            append_item(menu, MF_SEPARATOR, 0, "");
            append_item(
                menu,
                enabled(has_session),
                MENU_RESTORE_LAST,
                "Restore last session",
            );
            append_item(
                menu,
                enabled(true),
                MENU_SAVE_SESSION,
                "Save current session",
            );
            append_item(
                menu,
                enabled(true),
                MENU_SAVE_PRESET,
                "Save current window as preset",
            );
            append_item(menu, MF_SEPARATOR, 0, "");
            append_item(menu, MF_STRING | MF_GRAYED, 0, "Presets:");
            if presets.is_empty() {
                append_item(menu, MF_STRING | MF_GRAYED, 0, "  (none)");
            } else {
                for (index, meta) in presets.iter().enumerate() {
                    let Ok(submenu) = CreatePopupMenu() else {
                        continue;
                    };
                    let base = MENU_PRESET_BASE + index * MENU_PRESET_ACTIONS;
                    append_item(
                        submenu,
                        enabled(true),
                        base + MENU_PRESET_RESTORE,
                        "Restore",
                    );
                    append_item(submenu, enabled(true), base + MENU_PRESET_RENAME, "Rename…");
                    append_item(submenu, enabled(true), base + MENU_PRESET_DELETE, "Delete…");
                    let label = format!("  {}  ({})", meta.name, preset_brief(meta));
                    append_item(menu, MF_POPUP, submenu.0 as usize, &label);
                }
            }
            append_item(menu, MF_SEPARATOR, 0, "");
            let update_flags = if self.update_checking.load(Ordering::SeqCst) {
                MF_STRING | MF_GRAYED
            } else {
                MF_STRING
            };
            append_item(menu, update_flags, MENU_CHECK_UPDATES, "Check for updates");
            if let Some(ready) = &self.ready_update {
                let label = format!("Install update v{}", ready.version);
                append_item(menu, MF_STRING, MENU_INSTALL_UPDATE, &label);
            }
            append_item(menu, MF_SEPARATOR, 0, "");
            append_item(menu, MF_STRING, MENU_SETTINGS, "Settings…");
            append_item(menu, MF_STRING, MENU_EXIT, "Exit");
            append_item(menu, MF_SEPARATOR, 0, "");
            let footer = match &self.ready_update {
                Some(ready) => format!(
                    "WinExplorer+ v{} — update v{} available",
                    env!("CARGO_PKG_VERSION"),
                    ready.version
                ),
                None => format!("WinExplorer+ v{}", env!("CARGO_PKG_VERSION")),
            };
            append_item(menu, MF_STRING | MF_GRAYED, 0, &footer);

            let mut point = POINT::default();
            let _ = GetCursorPos(&mut point);
            let _ = SetForegroundWindow(self.hwnd);
            let flags = (TPM_RIGHTBUTTON | TPM_RETURNCMD | TPM_NONOTIFY).0;
            let command = TrackPopupMenuEx(menu, flags, point.x, point.y, self.hwnd, None);
            let _ = DestroyMenu(menu);
            // Required by TrackPopupMenuEx documentation to dismiss the menu cleanly.
            let _ = PostMessageW(Some(self.hwnd), WM_NULL, WPARAM(0), LPARAM(0));

            let command_id = command.0 as usize;
            if command_id != 0 {
                self.handle_command(command_id);
            }
        }
    }

    fn handle_command(&mut self, command: usize) {
        match command {
            MENU_PALETTE => self.open_palette(),
            MENU_RESTORE_LAST => self.restore_last_session(),
            MENU_SAVE_SESSION => self.start_save_session(),
            MENU_SAVE_PRESET => self.start_save_preset(),
            MENU_CHECK_UPDATES => self.start_update_check(),
            MENU_INSTALL_UPDATE => self.install_ready_update(),
            MENU_SETTINGS => self.open_settings(),
            MENU_EXIT => {
                // SAFETY: posting WM_CLOSE to our own tray window; handled by tray_wnd_proc.
                let _ = unsafe { PostMessageW(Some(self.hwnd), WM_CLOSE, WPARAM(0), LPARAM(0)) };
            }
            id if id >= MENU_PRESET_BASE => {
                let offset = id - MENU_PRESET_BASE;
                let index = offset / MENU_PRESET_ACTIONS;
                match offset % MENU_PRESET_ACTIONS {
                    MENU_PRESET_RESTORE => self.restore_preset(index),
                    MENU_PRESET_RENAME => self.rename_preset_at(index),
                    MENU_PRESET_DELETE => self.delete_preset_at(index),
                    _ => {}
                }
            }
            _ => {}
        }
    }

    fn restore_last_session(&mut self) {
        match FileSessionStore::new(self.paths.clone()).load() {
            Ok(Some(session)) if !session.windows.is_empty() => {
                self.start_restore(session.windows, "Session");
            }
            Ok(_) => self.tray.notify(APP_TITLE, "No saved session yet.", false),
            Err(error) => {
                tracing::warn!(%error, "failed to load session.json");
                self.tray.notify(
                    APP_TITLE,
                    &format!("Could not load the session: {error}"),
                    true,
                );
            }
        }
    }

    fn preset_meta_at(&self, index: usize) -> Option<PresetMeta> {
        let store = FilePresetStore::new(self.paths.clone());
        let metas = match store.list() {
            Ok(metas) => metas,
            Err(error) => {
                tracing::warn!(%error, "failed to list presets");
                self.tray
                    .notify(APP_TITLE, &format!("Could not list presets: {error}"), true);
                return None;
            }
        };
        let meta = metas.get(index).cloned();
        if meta.is_none() {
            self.tray
                .notify(APP_TITLE, "The preset no longer exists.", true);
        }
        meta
    }

    fn restore_preset(&mut self, index: usize) {
        let Some(meta) = self.preset_meta_at(index) else {
            return;
        };
        let store = FilePresetStore::new(self.paths.clone());
        match store.load(meta.id) {
            Ok(Some(preset)) => {
                self.start_restore(preset.windows, &format!("Preset \"{}\"", meta.name));
            }
            Ok(None) => self
                .tray
                .notify(APP_TITLE, "The preset no longer exists.", true),
            Err(error) => {
                tracing::warn!(%error, preset = %meta.name, "failed to load a preset");
                self.tray.notify(
                    APP_TITLE,
                    &format!("Could not load the preset: {error}"),
                    true,
                );
            }
        }
    }

    fn rename_preset_at(&mut self, index: usize) {
        let Some(meta) = self.preset_meta_at(index) else {
            return;
        };
        self.open_preset_rename(meta.id, &meta.name);
    }

    fn delete_preset_at(&mut self, index: usize) {
        let Some(meta) = self.preset_meta_at(index) else {
            return;
        };
        self.delete_preset(meta.id, &meta.name);
    }

    pub(crate) fn open_preset_rename(&mut self, id: Uuid, current_name: &str) {
        if self.palette.is_none() {
            self.tray
                .notify(APP_TITLE, "The palette is unavailable.", true);
            return;
        }
        let data = self.palette_data();
        if let Some(palette) = self.palette.as_mut() {
            palette.open(data);
            palette.begin_preset_rename(id, current_name);
        }
        self.palette_open.store(true, Ordering::SeqCst);
    }

    pub(crate) fn palette_commit_preset_rename(&mut self) {
        let Some((id, raw_name)) = self
            .palette
            .as_ref()
            .and_then(|palette| palette.preset_rename_request())
        else {
            return;
        };
        if raw_name.is_empty() {
            self.tray
                .notify(APP_TITLE, "Preset name cannot be empty.", true);
            return;
        }
        let store = FilePresetStore::new(self.paths.clone());
        let service = PresetService::new(&store);
        match service.rename(&id.to_string(), &raw_name) {
            Ok(preset) => {
                self.hide_palette();
                self.tray.notify(
                    APP_TITLE,
                    &format!("Preset renamed to \"{}\"", preset.name),
                    false,
                );
            }
            Err(PresetError::NameTaken(name)) => {
                self.tray.notify(
                    APP_TITLE,
                    &format!("A preset named \"{name}\" already exists."),
                    true,
                );
            }
            Err(error) => {
                tracing::warn!(%error, preset = %id, "failed to rename preset");
                self.tray.notify(
                    APP_TITLE,
                    &format!("Could not rename the preset: {error}"),
                    true,
                );
            }
        }
    }

    fn delete_preset(&mut self, id: Uuid, name: &str) {
        if !self.confirm_delete_preset(name) {
            return;
        }
        let store = FilePresetStore::new(self.paths.clone());
        let service = PresetService::new(&store);
        match service.delete(&id.to_string()) {
            Ok(meta) => {
                self.refresh_palette_data();
                self.tray.notify(
                    APP_TITLE,
                    &format!("Preset deleted: \"{}\"", meta.name),
                    false,
                );
            }
            Err(error) => {
                tracing::warn!(%error, preset = %name, "failed to delete preset");
                self.tray.notify(
                    APP_TITLE,
                    &format!("Could not delete the preset: {error}"),
                    true,
                );
            }
        }
    }

    fn confirm_delete_preset(&self, name: &str) -> bool {
        message_dialog::destructive_confirm(
            Some(self.hwnd),
            "Delete preset?",
            &format!("Preset \"{name}\" will be permanently removed. This cannot be undone."),
            "Delete",
            "Cancel",
        )
    }

    // ----- background actions ----------------------------------------------

    fn start_restore(&mut self, windows: Vec<WindowSnapshot>, label: &str) {
        let Some(guard) = self.try_busy() else {
            self.busy_notification();
            return;
        };
        let total_tabs: usize = windows.iter().map(WindowSnapshot::tab_count).sum();
        self.show_restore_progress(&format!("Restoring {label}"), "Preparing…", 0.0);
        let client = Arc::clone(&self.client);
        let status = Arc::clone(&self.status);
        let tab_index = Arc::clone(&self.tab_index);
        let paths = self.paths.clone();
        let hwnd = self.hwnd_raw();
        let label = label.to_owned();
        let policy = RestorePolicy::default();

        thread::spawn(move || {
            let _guard = guard;
            set_status(&status, hwnd, "Restoring…");
            let sink = DesktopSink {
                status: Arc::clone(&status),
                hwnd,
                client: Arc::clone(&client),
                tab_index,
                paths,
                windows: windows.clone(),
                opened: Mutex::new(HashMap::new()),
                label: label.clone(),
                total_tabs,
                completed_tabs: AtomicUsize::new(0),
            };
            let result = restore_windows(client.as_ref(), &windows, &policy, &sink);
            let (title, text, warning) = match result {
                Ok(report) if !report.has_failures() => (
                    "Restore complete",
                    format!(
                        "{label}: restored {} window(s), {} tab(s)",
                        report.windows_ok, report.tabs_ok
                    ),
                    false,
                ),
                Ok(report) => {
                    for failure in &report.failures {
                        tracing::warn!(
                            window = failure.window_index + 1,
                            tab = ?failure.tab_index,
                            stage = %failure.stage,
                            error = %failure.error,
                            "restore failure"
                        );
                    }
                    (
                        "Restore finished with issues",
                        format!(
                            "{label}: restored {} window(s), {} tab(s) with {} issue(s)",
                            report.windows_ok,
                            report.tabs_ok,
                            report.failures.len()
                        ),
                        true,
                    )
                }
                Err(error) => (
                    "Restore failed",
                    format!("{label}: restore failed: {error}"),
                    true,
                ),
            };
            RestoreProgressEvent::Finished {
                title: title.to_owned(),
                detail: text.clone(),
                warning,
            }
            .post(hwnd);
            notify(hwnd, APP_TITLE, &text, warning);
            set_status(&status, hwnd, &text);
        });
    }

    fn start_save_session(&mut self) {
        let Some(guard) = self.try_busy() else {
            self.busy_notification();
            return;
        };
        let client = Arc::clone(&self.client);
        let paths = self.paths.clone();
        let status = Arc::clone(&self.status);
        let resync = Arc::clone(&self.resync);
        let tab_index = Arc::clone(&self.tab_index);
        let history_limit = self.settings.autosave.history_limit;
        let hwnd = self.hwnd_raw();

        set_status(&status, hwnd, "Saving session…");
        thread::spawn(move || {
            let _guard = guard;
            let store = FileSessionStore::with_history_limit(paths, history_limit);
            let service = SessionService::new(client.as_ref(), &store);
            let labels = tab_index
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .labels();
            let (text, warning) = match service.capture(SessionSource::Manual, &labels) {
                Ok(snapshot) => {
                    resync.store(true, Ordering::SeqCst);
                    (
                        format!(
                            "Session saved: {} window(s), {} tab(s)",
                            snapshot.windows.len(),
                            snapshot.tab_count()
                        ),
                        false,
                    )
                }
                Err(error) => (format!("Could not save the session: {error}"), true),
            };
            notify(hwnd, APP_TITLE, &text, warning);
            set_status(&status, hwnd, &text);
        });
    }

    fn start_save_preset(&mut self) {
        let Some(guard) = self.try_busy() else {
            self.busy_notification();
            return;
        };
        let client = Arc::clone(&self.client);
        let hwnd = self.hwnd_raw();

        thread::spawn(move || {
            let result = collect_candidates(client.as_ref());
            SavePresetCandidates { result, guard }.post(hwnd);
        });
    }

    fn finish_save_preset_gather(&mut self, payload: SavePresetCandidates) {
        let SavePresetCandidates { result, guard } = payload;
        let candidates = match result {
            Ok(candidates) => candidates,
            Err(error) => {
                tracing::warn!(%error, "failed to list Explorer windows for preset save");
                self.tray.notify(
                    APP_TITLE,
                    &format!("Could not save the preset: {error}"),
                    true,
                );
                return;
            }
        };

        match candidates.as_slice() {
            [] => {
                let error = PresetError::NoWindows;
                self.tray.notify(
                    APP_TITLE,
                    &format!("Could not save the preset: {error}"),
                    true,
                );
            }
            [single] => self.save_preset_window(single.handle(), guard),
            many => {
                if let Some(handle) = pick(Some(self.hwnd), many) {
                    self.save_preset_window(handle, guard);
                }
            }
        }
    }

    fn save_preset_window(&self, handle: WindowHandle, guard: BusyGuard) {
        let client = Arc::clone(&self.client);
        let paths = self.paths.clone();
        let tab_index = Arc::clone(&self.tab_index);
        let hwnd = self.hwnd_raw();

        thread::spawn(move || {
            let _guard = guard;
            let store = FilePresetStore::new(paths);
            let service = PresetService::new(&store);
            let labels = tab_index
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .labels();
            let base = auto_preset_name();
            let mut saved = None;
            let mut failure = None;
            for attempt in 1..=10 {
                let name = if attempt == 1 {
                    base.clone()
                } else {
                    format!("{base} ({attempt})")
                };
                match service.save_window(client.as_ref(), &name, handle, &labels) {
                    Ok(preset) => {
                        saved = Some(preset);
                        break;
                    }
                    Err(PresetError::NameTaken(_)) => continue,
                    Err(error) => {
                        failure = Some(error.to_string());
                        break;
                    }
                }
            }
            let (text, warning) = match (saved, failure) {
                (Some(preset), _) => (
                    format!(
                        "Preset saved: \"{}\" ({} tab(s) in one window)",
                        preset.name,
                        preset.tab_count()
                    ),
                    false,
                ),
                (None, Some(error)) => (format!("Could not save the preset: {error}"), true),
                (None, None) => (
                    "Could not save the preset: the name is already in use.".to_owned(),
                    true,
                ),
            };
            notify(hwnd, APP_TITLE, &text, warning);
        });
    }

    // ----- command palette -------------------------------------------------

    fn palette_data(&self) -> PaletteData {
        let tabs = self
            .tab_index
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .entries()
            .to_vec();

        let mut commands = Vec::new();
        let has_session = FileSessionStore::new(self.paths.clone())
            .load()
            .ok()
            .flatten()
            .is_some_and(|session| !session.windows.is_empty());
        if has_session {
            commands.push(CommandEntry {
                label: "Restore last session".to_owned(),
                action: PaletteCommand::RestoreLast,
            });
        }
        commands.push(CommandEntry {
            label: "Save current session".to_owned(),
            action: PaletteCommand::SaveSession,
        });
        commands.push(CommandEntry {
            label: "Save current window as preset".to_owned(),
            action: PaletteCommand::SavePreset,
        });
        let presets = FilePresetStore::new(self.paths.clone())
            .list()
            .unwrap_or_default();
        for meta in &presets {
            commands.push(CommandEntry {
                label: format!("Preset: {} ({})", meta.name, preset_brief(meta)),
                action: PaletteCommand::RestorePreset {
                    id: meta.id,
                    name: meta.name.clone(),
                },
            });
        }
        commands.push(CommandEntry {
            label: "Open settings".to_owned(),
            action: PaletteCommand::OpenSettings,
        });

        PaletteData { tabs, commands }
    }

    pub(crate) fn open_palette(&mut self) {
        if self.palette.is_none() {
            self.tray
                .notify(APP_TITLE, "The palette is unavailable.", true);
            return;
        }
        let started = Instant::now();
        let data = self.palette_data();
        if let Some(palette) = self.palette.as_mut() {
            palette.open(data);
        }
        self.palette_open.store(true, Ordering::SeqCst);
        self.spawn_index_refresh(Duration::ZERO);
        tracing::debug!(
            elapsed_ms = started.elapsed().as_millis() as u64,
            "palette opened"
        );
    }

    pub(crate) fn hide_palette(&mut self) {
        let was_open = self
            .palette
            .as_ref()
            .is_some_and(|palette| palette.is_open());
        if let Some(palette) = self.palette.as_mut() {
            palette.hide();
        }
        self.palette_open.store(false, Ordering::SeqCst);
        if was_open {
            self.persist_aliases();
        }
    }

    /// Writes the current live aliases/colors to `aliases.json`.
    fn persist_aliases(&self) {
        persist_aliases(&self.paths, &self.tab_index);
    }

    pub(crate) fn toggle_palette(&mut self) {
        let is_open = self
            .palette
            .as_ref()
            .is_some_and(|palette| palette.is_open());
        if is_open {
            self.hide_palette();
        } else {
            self.open_palette();
        }
    }

    fn spawn_index_refresh(&self, delay: Duration) {
        let Some(palette) = self.palette.as_ref() else {
            return;
        };
        let client = Arc::clone(&self.client);
        let index = Arc::clone(&self.tab_index);
        let hwnd_raw = win::raw(palette.hwnd());
        thread::spawn(move || {
            if !delay.is_zero() {
                thread::sleep(delay);
            }
            match refresh_index(client.as_ref(), &index) {
                Ok(()) => {
                    // SAFETY: posts to our own palette window; ignored if it was destroyed.
                    let _ = unsafe {
                        PostMessageW(
                            Some(win::hwnd(hwnd_raw)),
                            WM_APP_PALETTE_REFRESH,
                            WPARAM(0),
                            LPARAM(0),
                        )
                    };
                }
                Err(error) => tracing::debug!(%error, "palette: tab index refresh failed"),
            }
        });
    }

    pub(crate) fn refresh_palette_data(&mut self) {
        if !self
            .palette
            .as_ref()
            .is_some_and(|palette| palette.is_open())
        {
            return;
        }
        let tabs = self
            .tab_index
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .entries()
            .to_vec();
        if let Some(palette) = self.palette.as_mut() {
            palette.set_tabs(tabs);
        }
    }

    pub(crate) fn palette_render(&mut self) {
        if let Some(palette) = self.palette.as_mut() {
            palette.render();
        }
    }

    pub(crate) fn palette_set_active(&mut self) {
        if let Some(palette) = self.palette.as_mut() {
            palette.set_active();
        }
    }

    pub(crate) fn palette_is_activating(&self) -> bool {
        self.palette
            .as_ref()
            .is_some_and(|palette| palette.is_activating())
    }

    /// Returns `true` when the palette had focus and just lost it.
    pub(crate) fn palette_deactivate(&mut self) -> bool {
        self.palette
            .as_mut()
            .is_some_and(|palette| palette.deactivate())
    }

    pub(crate) fn palette_input_char(&mut self, ch: char) {
        if let Some(palette) = self.palette.as_mut() {
            palette.push_char(ch);
        }
    }

    pub(crate) fn palette_toggle_caret(&mut self) {
        if let Some(palette) = self.palette.as_mut() {
            palette.toggle_caret();
        }
    }

    pub(crate) fn palette_click(&mut self, x: i32, y: i32) {
        if self
            .palette
            .as_ref()
            .is_some_and(|palette| palette.is_editing())
        {
            return;
        }
        let Some(row) = self
            .palette
            .as_ref()
            .and_then(|palette| palette.row_at(x, y))
        else {
            return;
        };
        if let Some(palette) = self.palette.as_mut() {
            palette.select_row(row);
        }
        self.palette_activate_selected();
    }

    pub(crate) fn palette_wheel(&mut self, delta: i32) {
        if let Some(palette) = self.palette.as_mut() {
            if palette.is_editing() {
                return;
            }
            palette.move_selection(if delta > 0 { -3 } else { 3 });
        }
    }

    pub(crate) fn palette_key(&mut self, vk: u32) {
        // Inline alias/preset editing intercepts keys so Ctrl+Del etc. cannot
        // act on the list while the search field holds an editable value.
        let editing = self
            .palette
            .as_ref()
            .is_some_and(|palette| palette.is_editing());
        if editing {
            let editing_preset = self
                .palette
                .as_ref()
                .is_some_and(|palette| palette.is_editing_preset());
            if vk == u32::from(VK_ESCAPE.0) {
                if editing_preset {
                    if let Some(palette) = self.palette.as_mut() {
                        palette.cancel_preset_rename();
                    }
                } else if let Some(palette) = self.palette.as_mut() {
                    palette.cancel_alias_edit();
                }
            } else if vk == u32::from(VK_RETURN.0) {
                if editing_preset {
                    self.palette_commit_preset_rename();
                } else {
                    self.palette_commit_alias_edit();
                }
            } else if vk == u32::from(VK_BACK.0) {
                if let Some(palette) = self.palette.as_mut() {
                    palette.backspace();
                }
            }
            return;
        }

        // SAFETY: GetKeyState reads the calling thread's keyboard state; high bit = pressed.
        let ctrl = unsafe { GetKeyState(i32::from(VK_CONTROL.0)) } < 0;

        enum KeyAction {
            None,
            Hide,
            Activate,
            CloseSelected,
            DeletePreset,
            Rename,
            CycleColor,
            Move(isize),
            First,
            Last,
            Backspace,
        }

        let action = {
            let Some(palette) = self.palette.as_mut() else {
                return;
            };
            if !palette.is_open() {
                return;
            }
            match vk {
                v if v == u32::from(VK_ESCAPE.0) => KeyAction::Hide,
                v if v == u32::from(VK_RETURN.0) => KeyAction::Activate,
                v if v == u32::from(VK_UP.0) => KeyAction::Move(-1),
                v if v == u32::from(VK_DOWN.0) => KeyAction::Move(1),
                v if v == u32::from(VK_PRIOR.0) => KeyAction::Move(-(palette.page_size() as isize)),
                v if v == u32::from(VK_NEXT.0) => KeyAction::Move(palette.page_size() as isize),
                v if v == u32::from(VK_HOME.0) => KeyAction::First,
                v if v == u32::from(VK_END.0) => KeyAction::Last,
                v if v == u32::from(VK_BACK.0) => KeyAction::Backspace,
                v if v == u32::from(VK_F2.0) => KeyAction::Rename,
                v if v == u32::from(VK_F3.0) => KeyAction::CycleColor,
                v if v == u32::from(VK_DELETE.0) && ctrl => KeyAction::CloseSelected,
                v if v == u32::from(VK_DELETE.0) => KeyAction::DeletePreset,
                _ => KeyAction::None,
            }
        };

        match action {
            KeyAction::None => {}
            KeyAction::Hide => self.hide_palette(),
            KeyAction::Activate => self.palette_activate_selected(),
            KeyAction::CloseSelected => self.palette_close_selected(),
            KeyAction::DeletePreset => self.palette_delete_selected_preset(),
            KeyAction::Rename => {
                if let Some((id, name)) = self.selected_preset() {
                    if let Some(palette) = self.palette.as_mut() {
                        palette.begin_preset_rename(id, &name);
                    }
                } else if let Some(palette) = self.palette.as_mut() {
                    palette.begin_alias_edit();
                }
            }
            KeyAction::CycleColor => self.palette_cycle_color(),
            KeyAction::Move(delta) => {
                if let Some(palette) = self.palette.as_mut() {
                    palette.move_selection(delta);
                }
            }
            KeyAction::First => {
                if let Some(palette) = self.palette.as_mut() {
                    palette.select_first();
                }
            }
            KeyAction::Last => {
                if let Some(palette) = self.palette.as_mut() {
                    palette.select_last();
                }
            }
            KeyAction::Backspace => {
                if let Some(palette) = self.palette.as_mut() {
                    palette.backspace();
                }
            }
        }
    }

    pub(crate) fn palette_cycle_color(&mut self) {
        let Some(PaletteItem::Tab(tab)) = self
            .palette
            .as_ref()
            .and_then(|palette| palette.selected_item().cloned())
        else {
            return;
        };
        let next = TabColor::after(tab.color);
        if set_tab_color(
            &self.tab_index,
            tab.window,
            tab.tab_index,
            &tab.location,
            next,
        ) {
            self.persist_aliases();
        }
        self.refresh_palette_data();
    }

    pub(crate) fn palette_commit_alias_edit(&mut self) {
        let Some(request) = self
            .palette
            .as_mut()
            .and_then(|palette| palette.commit_alias_edit())
        else {
            return;
        };
        let alias = if request.raw_alias.is_empty() {
            None
        } else {
            match validate_alias(&request.raw_alias) {
                Ok(value) => Some(value),
                Err(error) => {
                    self.tray.notify(
                        APP_TITLE,
                        &format!("Could not rename the tab: {error}"),
                        true,
                    );
                    self.refresh_palette_data();
                    return;
                }
            }
        };
        let updated = set_tab_alias(
            &self.tab_index,
            request.window,
            request.tab_index,
            &request.location,
            alias,
        );
        if updated {
            self.persist_aliases();
        } else {
            self.tray
                .notify(APP_TITLE, "The tab is no longer open.", true);
        }
        self.refresh_palette_data();
    }

    pub(crate) fn palette_activate_selected(&mut self) {
        let Some(item) = self
            .palette
            .as_ref()
            .and_then(|palette| palette.selected_item().cloned())
        else {
            self.hide_palette();
            return;
        };
        match item {
            PaletteItem::Tab(entry) => {
                let slot = TabSlot {
                    window: entry.window,
                    index: entry.tab_index,
                };
                match self.client.activate(slot) {
                    Ok(()) => {
                        // The palette currently owns the foreground, so our process is
                        // allowed to hand it to the target Explorer window.
                        let _ = win::focus(win::hwnd(entry.window.get()));
                        self.hide_palette();
                    }
                    Err(error) => {
                        tracing::warn!(%error, "palette: cannot switch to the tab");
                        self.hide_palette();
                        self.tray.notify(
                            APP_TITLE,
                            &format!("Could not switch to the tab: {error}"),
                            true,
                        );
                    }
                }
            }
            PaletteItem::Command(command) => {
                self.hide_palette();
                self.run_palette_command(command.action);
            }
        }
    }

    fn run_palette_command(&mut self, command: PaletteCommand) {
        match command {
            PaletteCommand::RestoreLast => self.restore_last_session(),
            PaletteCommand::SaveSession => self.start_save_session(),
            PaletteCommand::SavePreset => self.start_save_preset(),
            PaletteCommand::RestorePreset { id, name } => {
                let store = FilePresetStore::new(self.paths.clone());
                match store.load(id) {
                    Ok(Some(preset)) => {
                        self.start_restore(preset.windows, &format!("Preset \"{name}\""));
                    }
                    Ok(None) => self
                        .tray
                        .notify(APP_TITLE, "The preset no longer exists.", true),
                    Err(error) => {
                        tracing::warn!(%error, preset = %name, "palette: cannot load a preset");
                        self.tray.notify(
                            APP_TITLE,
                            &format!("Could not load the preset: {error}"),
                            true,
                        );
                    }
                }
            }
            PaletteCommand::OpenSettings => self.open_settings(),
        }
    }

    fn selected_preset(&self) -> Option<(Uuid, String)> {
        let palette = self.palette.as_ref()?;
        match palette.selected_item()? {
            PaletteItem::Command(command) => match &command.action {
                PaletteCommand::RestorePreset { id, name } => Some((*id, name.clone())),
                _ => None,
            },
            PaletteItem::Tab(_) => None,
        }
    }

    pub(crate) fn palette_delete_selected_preset(&mut self) {
        let Some((id, name)) = self.selected_preset() else {
            return;
        };
        self.hide_palette();
        self.delete_preset(id, &name);
    }

    pub(crate) fn palette_close_selected(&mut self) {
        let Some(item) = self
            .palette
            .as_ref()
            .and_then(|palette| palette.selected_item().cloned())
        else {
            return;
        };
        let PaletteItem::Tab(entry) = item else {
            let Some((id, name)) = self.selected_preset() else {
                return;
            };
            self.hide_palette();
            self.delete_preset(id, &name);
            return;
        };
        let slot = TabSlot {
            window: entry.window,
            index: entry.tab_index,
        };
        match self.client.close(slot) {
            Ok(()) => {
                remove_tab(&self.tab_index, entry.window, entry.tab_index);
                self.persist_aliases();
                self.refresh_palette_data();
                self.spawn_index_refresh(Duration::from_millis(300));
            }
            Err(error) => {
                tracing::warn!(%error, "palette: cannot close the tab");
                self.tray.notify(
                    APP_TITLE,
                    &format!("Could not close the tab: {error}"),
                    true,
                );
            }
        }
    }

    // ----- settings window -------------------------------------------------

    pub fn open_settings(&mut self) {
        if let Some(window) = &self.settings_window {
            // SAFETY: the handle belongs to the live settings window owned by this App.
            unsafe {
                let _ = ShowWindow(window.hwnd, SW_RESTORE);
                let _ = SetForegroundWindow(window.hwnd);
            }
            return;
        }

        let app_ptr: *mut App = self;
        match SettingsWindow::create(self, app_ptr) {
            Ok(mut window) => {
                window.set_available_update(
                    self.ready_update
                        .as_ref()
                        .map(|ready| ready.version.clone()),
                );
                let settings_hwnd = window.hwnd;
                self.settings_window = Some(window);
                // SAFETY: the window was just created and is owned by this App.
                unsafe {
                    let _ = ShowWindow(settings_hwnd, SW_SHOW);
                    let _ = SetForegroundWindow(settings_hwnd);
                }
            }
            Err(error) => {
                tracing::warn!(%error, "failed to open the settings window");
                self.tray.notify(
                    APP_TITLE,
                    &format!("Could not open settings: {error}"),
                    true,
                );
            }
        }
    }

    pub fn apply_settings_from_window(&mut self) {
        let Some(window) = &self.settings_window else {
            return;
        };
        let autostart_wanted = window.autostart_checked();
        let start_minimized_wanted = window.start_minimized_checked();
        let prompt_restore_wanted = window.prompt_restore_checked();
        let autosave_wanted = window.autosave_checked();
        let autosave_interval_wanted = window.autosave_interval_ms();
        let history_limit_wanted = window.history_limit();

        let autostart_changed = autostart_wanted != autostart::is_enabled();
        let startup_command_changed =
            autostart_wanted && start_minimized_wanted != self.settings.startup.start_minimized;
        if autostart_changed || startup_command_changed {
            let executable = match std::env::current_exe() {
                Ok(executable) => executable,
                Err(error) => {
                    self.show_error_dialog(&format!(
                        "Cannot determine the executable path: {error}"
                    ));
                    return;
                }
            };
            if let Err(error) =
                autostart::set_enabled(autostart_wanted, &executable, start_minimized_wanted)
            {
                self.show_error_dialog(&format!("Cannot update autostart: {error}"));
                return;
            }
        }

        let mut settings = self.settings.clone();
        settings.startup.prompt_restore = prompt_restore_wanted;
        settings.startup.start_minimized = start_minimized_wanted;
        settings.autosave.enabled = autosave_wanted;
        settings.autosave.poll_interval_ms = autosave_interval_wanted;
        settings.autosave.history_limit = history_limit_wanted;
        match wxp_store::save_settings(&self.paths, &settings) {
            Ok(saved) => {
                self.autosave_enabled
                    .store(saved.autosave.enabled, Ordering::SeqCst);
                self.autosave_interval_ms
                    .store(saved.autosave.poll_interval_ms, Ordering::SeqCst);
                self.session_history_limit
                    .store(saved.autosave.history_limit, Ordering::SeqCst);
                self.settings = saved;
                self.close_settings_window();
            }
            Err(error) => self.show_error_dialog(&format!("Cannot save settings: {error}")),
        }
    }

    pub fn close_settings_window(&mut self) {
        if let Some(window) = self.settings_window.take() {
            window.destroy();
        }
    }

    pub(crate) fn settings_render(&mut self) {
        if let Some(window) = self.settings_window.as_mut() {
            window.render();
        }
    }

    pub(crate) fn settings_nchittest(&self, screen_x: i32, screen_y: i32) -> isize {
        self.settings_window
            .as_ref()
            .map(|window| window.nc_hit_test(screen_x, screen_y))
            .unwrap_or(0)
    }

    pub(crate) fn settings_mouse_move(&mut self, x: i32, y: i32) {
        if let Some(window) = self.settings_window.as_mut() {
            window.mouse_move(x, y);
        }
    }

    pub(crate) fn settings_mouse_leave(&mut self) {
        if let Some(window) = self.settings_window.as_mut() {
            window.mouse_leave();
        }
    }

    pub(crate) fn settings_click(&mut self, x: i32, y: i32) {
        let action = self
            .settings_window
            .as_mut()
            .map(|window| window.click(x, y))
            .unwrap_or(SettingsAction::None);
        match action {
            SettingsAction::Save => self.apply_settings_from_window(),
            SettingsAction::Cancel => self.close_settings_window(),
            SettingsAction::OpenDataFolder => self.open_data_folder(),
            SettingsAction::CopyDataPath => self.copy_data_path(),
            SettingsAction::OpenRepository => self.open_repository(),
            SettingsAction::Update => self.handle_settings_update(),
            SettingsAction::None => {}
        }
    }

    pub(crate) fn settings_key(&mut self, vk: u32) {
        // SAFETY: GetKeyState reads the calling thread's keyboard state; high bit = pressed.
        let backwards = unsafe { GetKeyState(i32::from(VK_SHIFT.0)) } < 0;
        let action = self
            .settings_window
            .as_mut()
            .map(|window| window.key(vk, backwards))
            .unwrap_or(SettingsKeyAction::None);
        match action {
            SettingsKeyAction::Save => self.apply_settings_from_window(),
            SettingsKeyAction::Cancel => self.close_settings_window(),
            SettingsKeyAction::OpenDataFolder => self.open_data_folder(),
            SettingsKeyAction::CopyDataPath => self.copy_data_path(),
            SettingsKeyAction::OpenRepository => self.open_repository(),
            SettingsKeyAction::Update => self.handle_settings_update(),
            SettingsKeyAction::None => {}
        }
    }

    fn open_data_folder(&mut self) {
        if let Err(error) = self.paths.ensure() {
            self.show_error_dialog(&format!("Cannot open the data folder: {error}"));
            return;
        }
        if let Err(error) = win::open_path(self.paths.root()) {
            self.show_error_dialog(&format!("Cannot open the data folder: {error}"));
        }
    }

    fn copy_data_path(&mut self) {
        let path = self.paths.root().display().to_string();
        match clipboard::copy_text(&path) {
            Ok(()) => self
                .tray
                .notify(APP_TITLE, "Data folder path copied.", false),
            Err(error) => {
                self.show_error_dialog(&format!("Cannot copy the data folder path: {error}"))
            }
        }
    }

    fn open_repository(&mut self) {
        if let Err(error) = win::open_url(crate::settings_window::REPOSITORY_URL) {
            self.show_error_dialog(&format!("Cannot open the repository: {error}"));
        }
    }

    pub(crate) fn settings_set_dpi(&mut self, dpi: u32) {
        if let Some(window) = self.settings_window.as_mut() {
            window.set_dpi(dpi);
        }
    }

    // ----- restore progress toast ----------------------------------------

    fn ensure_restore_progress(&mut self) -> Option<&mut RestoreProgressWindow> {
        if self.restore_progress_unavailable {
            return None;
        }
        if self.restore_progress.is_none() {
            let app_ptr: *mut App = self;
            match RestoreProgressWindow::create(app_ptr) {
                Ok(window) => self.restore_progress = Some(window),
                Err(error) => {
                    tracing::warn!(%error, "failed to create the restore progress window");
                    self.restore_progress_unavailable = true;
                    return None;
                }
            }
        }
        self.restore_progress.as_mut()
    }

    fn show_restore_progress(&mut self, title: &str, detail: &str, progress: f32) {
        if let Some(window) = self.ensure_restore_progress() {
            window.update(title, detail, progress);
        }
    }

    pub(crate) fn apply_restore_progress(&mut self, event: RestoreProgressEvent) {
        match event {
            RestoreProgressEvent::Update {
                title,
                detail,
                progress,
            } => {
                if let Some(window) = self.ensure_restore_progress() {
                    window.update(&title, &detail, progress);
                }
            }
            RestoreProgressEvent::Finished {
                title,
                detail,
                warning,
            } => {
                if let Some(window) = self.ensure_restore_progress() {
                    window.finish(&title, &detail, warning);
                }
            }
        }
    }

    pub(crate) fn restore_progress_render(&mut self) {
        if let Some(window) = self.restore_progress.as_mut() {
            window.render();
        }
    }

    pub(crate) fn restore_progress_set_dpi(&mut self, dpi: u32) {
        if let Some(window) = self.restore_progress.as_mut() {
            window.set_dpi(dpi);
        }
    }

    pub(crate) fn hide_restore_progress(&mut self) {
        if let Some(window) = self.restore_progress.as_mut() {
            window.hide();
        }
    }

    pub(crate) fn close_restore_progress(&mut self) {
        if let Some(window) = self.restore_progress.take() {
            window.destroy();
        }
    }

    fn show_error_dialog(&self, text: &str) {
        let owner = self
            .settings_window
            .as_ref()
            .map(|window| window.hwnd)
            .unwrap_or(self.hwnd);
        message_dialog::error(Some(owner), "WinExplorer+", text);
    }

    // ----- updates ---------------------------------------------------------

    fn handle_settings_update(&mut self) {
        if self.ready_update.is_some() {
            self.install_ready_update();
        } else {
            self.start_update_check();
        }
    }

    fn start_update_check(&mut self) {
        if self
            .update_checking
            .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
            .is_err()
        {
            self.tray
                .notify(APP_TITLE, "An update check is already in progress.", false);
            return;
        }
        if let Err(error) = spawn_manual_check(
            self.hwnd_raw(),
            self.paths.clone(),
            Arc::clone(&self.update_checking),
        ) {
            self.update_checking.store(false, Ordering::SeqCst);
            tracing::warn!(%error, "failed to start update check thread");
            self.tray.notify(
                APP_TITLE,
                &format!("Could not start the update check: {error:#}"),
                true,
            );
        }
    }

    fn apply_update_event(&mut self, event: UpdateEvent) {
        self.update_checking.store(false, Ordering::SeqCst);
        let manual = event.manual;
        match event.result {
            Ok(UpdateOutcome::Ready(ready)) => {
                let version = ready.version.clone();
                let unchanged = self
                    .ready_update
                    .as_ref()
                    .is_some_and(|current| current == &ready);
                self.ready_update = Some(ready);
                if let Some(window) = self.settings_window.as_mut() {
                    window.set_available_update(Some(version.clone()));
                }
                tracing::info!(%version, manual, "update downloaded and verified");
                if manual || !unchanged {
                    self.tray.notify(
                        APP_TITLE,
                        &format!(
                            "Update v{version} is ready. Right-click the tray icon and choose \"Install update v{version}\" to install and relaunch."
                        ),
                        false,
                    );
                }
                self.refresh_tooltip();
            }
            Ok(UpdateOutcome::UpToDate { current }) => {
                tracing::info!(%current, manual, "update check: up to date");
                if manual {
                    self.tray.notify(
                        APP_TITLE,
                        &format!("WinExplorer+ v{current} is up to date."),
                        false,
                    );
                }
            }
            Err(error) => {
                tracing::warn!(%error, manual, "update check failed");
                if manual {
                    self.tray
                        .notify(APP_TITLE, &format!("Update check failed: {error}"), true);
                }
            }
        }
    }

    fn install_ready_update(&mut self) {
        let Some(ready) = self.ready_update.clone() else {
            return;
        };
        let message = format!(
            "Install WinExplorer+ v{} now?\n\nWinExplorer+ will close, run the installer silently and relaunch when setup finishes.",
            ready.version
        );
        let owner = self
            .settings_window
            .as_ref()
            .map(|window| window.hwnd)
            .unwrap_or(self.hwnd);
        if !message_dialog::confirm(
            Some(owner),
            "Install update?",
            &message,
            "Install",
            "Cancel",
        ) {
            return;
        }
        if let Err(error) = wxp_update::launch_installer(&ready.installer) {
            tracing::warn!(%error, "failed to launch update installer");
            self.tray.notify(
                APP_TITLE,
                &format!("Could not start the update installer: {error:#}"),
                true,
            );
            return;
        }
        tracing::info!(version = %ready.version, "update installer launched; closing the tray app");
        // SAFETY: posting WM_CLOSE to our own tray window; tray_wnd_proc shuts
        // down background threads and destroys the window.
        let _ = unsafe { PostMessageW(Some(self.hwnd), WM_CLOSE, WPARAM(0), LPARAM(0)) };
    }

    // ----- startup restore prompt -----------------------------------------

    pub fn maybe_prompt_restore(&mut self) {
        let store = FileSessionStore::new(self.paths.clone());
        let session = match store.load() {
            Ok(session) => session,
            Err(error) => {
                tracing::warn!(%error, "startup: cannot load session.json");
                None
            }
        };

        // SAFETY: GetTickCount64 has no preconditions.
        let uptime_secs = unsafe { GetTickCount64() } / 1000;
        let now = unix_now();
        if !should_prompt_restore(session.as_ref(), &self.settings, now, uptime_secs) {
            return;
        }
        let Some(session) = session else {
            return;
        };

        let text = format!(
            "WinExplorer+ found a session with {} window(s) and {} tab(s) from before the last restart.",
            session.windows.len(),
            session.tab_count()
        );
        if message_dialog::confirm(
            Some(self.hwnd),
            "Restore previous session?",
            &text,
            "Restore",
            "Not now",
        ) {
            self.start_restore(session.windows, "Previous session");
        }
    }
}

/// Compact preset summary for menus and palette commands: new presets are
/// single-window, while legacy multi-window presets still show the window count.
fn preset_brief(meta: &PresetMeta) -> String {
    if meta.windows == 1 {
        format!("{}t", meta.tabs)
    } else {
        format!("{}w/{}t", meta.windows, meta.tabs)
    }
}

/// Builds the auto-generated name for a quick-saved preset from local time.
fn auto_preset_name() -> String {
    // SAFETY: GetLocalTime has no preconditions and returns the current local time.
    let time: SYSTEMTIME = unsafe { windows::Win32::System::SystemInformation::GetLocalTime() };
    format!(
        "Preset {:04}-{:02}-{:02} {:02}-{:02}-{:02}",
        time.wYear, time.wMonth, time.wDay, time.wHour, time.wMinute, time.wSecond
    )
}

fn unix_now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_secs() as i64)
        .unwrap_or(0)
}

// SAFETY: `menu` is a valid HMENU and `label` is copied before the call returns.
unsafe fn append_item(
    menu: windows::Win32::UI::WindowsAndMessaging::HMENU,
    flags: MENU_ITEM_FLAGS,
    id: usize,
    label: &str,
) {
    let wide = win::wide(label);
    // SAFETY: `wide` is NUL-terminated and lives for the call; `menu` is valid.
    let _ = unsafe { AppendMenuW(menu, flags, id, PCWSTR(wide.as_ptr())) };
}

/// Window procedure of the hidden tray window.
///
/// # Safety
/// Called by Windows with a valid window handle.
pub unsafe extern "system" fn tray_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    // SAFETY: reads the App pointer stored by main after creating the window.
    let app_ptr = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *mut App;
    if app_ptr.is_null() {
        // SAFETY: default handling before the App pointer is installed or after it is cleared.
        return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) };
    }
    // SAFETY: `app_ptr` is the live Box<App> owned by main for the duration of the message loop.
    let app = unsafe { &mut *app_ptr };

    match msg {
        WM_APP_TRAY => {
            let event = (lparam.0 & 0xFFFF) as u32;
            if event == WM_RBUTTONUP || event == WM_CONTEXTMENU {
                app.show_menu();
            } else if event == WM_LBUTTONUP {
                app.open_settings();
            }
            LRESULT(0)
        }
        WM_APP_STATUS => {
            app.refresh_tooltip();
            LRESULT(0)
        }
        WM_APP_NOTIFY => {
            // SAFETY: lParam is the pointer produced by `Box::into_raw(NotifyPayload::post)`.
            let payload = unsafe { Box::from_raw(lparam.0 as *mut NotifyPayload) };
            app.tray
                .notify(&payload.title, &payload.text, payload.warning);
            LRESULT(0)
        }
        WM_APP_RESTORE_PROGRESS => {
            // SAFETY: lParam is the pointer produced by `Box::into_raw(RestoreProgressEvent::post)`.
            let event = unsafe { Box::from_raw(lparam.0 as *mut RestoreProgressEvent) };
            app.apply_restore_progress(*event);
            LRESULT(0)
        }
        WM_APP_SAVE_PRESET_CANDIDATES => {
            // SAFETY: lParam is the pointer produced by `Box::into_raw(SavePresetCandidates::post)`.
            let payload = unsafe { Box::from_raw(lparam.0 as *mut SavePresetCandidates) };
            app.finish_save_preset_gather(*payload);
            LRESULT(0)
        }
        WM_APP_UPDATE => {
            // SAFETY: lParam is the pointer produced by `Box::into_raw(UpdateEvent::post)`.
            let event = unsafe { Box::from_raw(lparam.0 as *mut UpdateEvent) };
            app.apply_update_event(*event);
            LRESULT(0)
        }
        WM_APP_PROMPT_RESTORE => {
            app.maybe_prompt_restore();
            LRESULT(0)
        }
        m if m == app.show_settings_message => {
            app.open_settings();
            LRESULT(0)
        }
        WM_HOTKEY => {
            if wparam.0 == HOTKEY_ID as usize {
                app.toggle_palette();
            }
            LRESULT(0)
        }
        WM_CLOSE => {
            app.close_restore_progress();
            app.close_settings_window();
            app.shutdown();
            // SAFETY: destroys our tray window; WM_DESTROY posts WM_QUIT.
            let _ = unsafe { DestroyWindow(hwnd) };
            LRESULT(0)
        }
        WM_DESTROY => {
            // SAFETY: asks the message loop in main to exit.
            unsafe { PostQuitMessage(0) };
            LRESULT(0)
        }
        // SAFETY: default handling for all other messages.
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use wxp_core::{Location, TabSnapshot};

    fn session(captured_at: i64, windows: usize) -> SessionSnapshot {
        let window = WindowSnapshot::new(
            vec![TabSnapshot::new(
                Location::parse(r"C:\Windows").expect("location"),
                "Windows",
            )],
            0,
        )
        .expect("window");
        SessionSnapshot::new(SessionSource::Auto, vec![window; windows], captured_at)
            .expect("snapshot")
    }

    #[test]
    fn preset_brief_omits_window_count_for_single_window_presets() {
        let meta = |windows, tabs| PresetMeta {
            id: Uuid::new_v4(),
            name: "Work".to_owned(),
            windows,
            tabs,
            updated_at: 0,
        };

        assert_eq!(preset_brief(&meta(1, 5)), "5t");
        assert_eq!(preset_brief(&meta(2, 5)), "2w/5t");
    }

    #[test]
    fn prompts_only_for_a_previous_boot() {
        let settings = Settings::default();
        let now = 10_000;
        let uptime = 1_000; // boot time = 9_000

        assert!(!should_prompt_restore(None, &settings, now, uptime));
        assert!(should_prompt_restore(
            Some(&session(8_000, 1)),
            &settings,
            now,
            uptime
        ));
        assert!(!should_prompt_restore(
            Some(&session(9_500, 1)),
            &settings,
            now,
            uptime
        ));
        assert!(!should_prompt_restore(
            Some(&session(9_000, 1)),
            &settings,
            now,
            uptime
        ));
    }

    #[test]
    fn does_not_prompt_for_empty_session_or_disabled_setting() {
        let now = 10_000;
        let uptime = 1_000;
        let old_empty = session(8_000, 0);

        let mut settings = Settings::default();
        assert!(!should_prompt_restore(
            Some(&old_empty),
            &settings,
            now,
            uptime
        ));

        settings.startup.prompt_restore = false;
        assert!(!should_prompt_restore(
            Some(&session(8_000, 2)),
            &settings,
            now,
            uptime
        ));
    }
}
