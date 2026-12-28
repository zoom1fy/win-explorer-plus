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
    Explorer, ExplorerError, LabelService, PresetError, PresetMeta, PresetService, PresetStore,
    RestorePolicy, RestoreReport, RestoreSink, RestoreWarning, SessionService, SessionSnapshot,
    SessionSource, SessionStore, Settings, SettingsStore, TabColor, TabSlot, WindowHandle,
    WindowSnapshot, restore_windows, validate_alias,
};
use wxp_explorer::ExplorerClient;
use wxp_store::{FileAliasStore, FilePresetStore, FileSessionStore, FileSettingsStore, Paths};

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

mod actions;
mod palette;
mod settings;
mod startup;
mod tray_menu;
mod updates;
mod views;
mod window_proc;

pub use window_proc::tray_wnd_proc;

#[cfg(test)]
mod tests;

use actions::BusyGuard;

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

        let alias_store = FileAliasStore::new(self.paths.clone());
        let pending_aliases = match LabelService::new(&alias_store).records() {
            Ok(records) => records,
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
