use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;

use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, SYSTEMTIME, WPARAM};
use windows::Win32::System::SystemInformation::GetTickCount64;
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, DefWindowProcW, DestroyMenu, DestroyWindow, GWLP_USERDATA,
    GetCursorPos, GetWindowLongPtrW, IDYES, MB_ICONERROR, MB_ICONQUESTION, MB_OK, MB_SETFOREGROUND,
    MB_TOPMOST, MB_YESNO, MENU_ITEM_FLAGS, MF_GRAYED, MF_SEPARATOR, MF_STRING, MessageBoxW,
    PostMessageW, PostQuitMessage, SW_RESTORE, SW_SHOW, SetForegroundWindow, ShowWindow,
    TPM_NONOTIFY, TPM_RETURNCMD, TPM_RIGHTBUTTON, TrackPopupMenuEx, WM_CLOSE, WM_CONTEXTMENU,
    WM_DESTROY, WM_LBUTTONUP, WM_NULL, WM_RBUTTONUP,
};
use windows::core::PCWSTR;
use wxp_core::{
    PresetError, PresetService, PresetStore, RestorePolicy, RestoreSink, RestoreWarning,
    SessionService, SessionSnapshot, SessionSource, SessionStore, WindowSnapshot, restore_windows,
};
use wxp_explorer::ExplorerClient;
use wxp_store::{FilePresetStore, FileSessionStore, Paths, Settings};

use crate::autostart;
use crate::messages::{WM_APP_NOTIFY, WM_APP_PROMPT_RESTORE, WM_APP_STATUS, WM_APP_TRAY};
use crate::monitor::{MonitorContext, MonitorHandle};
use crate::settings_window::SettingsWindow;
use crate::status::set_status;
use crate::tray::Tray;
use crate::win;

const MENU_RESTORE_LAST: usize = 1001;
const MENU_SAVE_SESSION: usize = 1002;
const MENU_SAVE_PRESET: usize = 1003;
const MENU_SETTINGS: usize = 1004;
const MENU_EXIT: usize = 1005;
const MENU_PRESET_BASE: usize = 2000;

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

/// Reports restore progress into the shared tray status string.
struct DesktopSink {
    status: Arc<Mutex<String>>,
    hwnd: isize,
}

impl RestoreSink for DesktopSink {
    fn window_started(&self, window: usize, total: usize) {
        set_status(
            &self.status,
            self.hwnd,
            &format!("Restoring: window {}/{}", window + 1, total),
        );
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
    }

    fn warning(&self, warning: &RestoreWarning) {
        tracing::warn!(%warning, "restore warning");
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
    resync: Arc<AtomicBool>,
    status: Arc<Mutex<String>>,
    show_settings_message: u32,
    tray: Tray,
    settings_window: Option<SettingsWindow>,
    monitor: Option<MonitorHandle>,
}

impl App {
    pub fn new(
        hwnd: HWND,
        paths: Paths,
        settings: Settings,
        show_settings_message: u32,
    ) -> anyhow::Result<Self> {
        let client = Arc::new(ExplorerClient::start()?);
        let tray = Tray::new(hwnd)?;

        let last_session = FileSessionStore::new(paths.clone())
            .load()
            .map_err(|error| tracing::warn!(%error, "cannot load session.json"))
            .ok()
            .flatten();
        let busy = Arc::new(AtomicBool::new(false));
        let autosave_enabled = Arc::new(AtomicBool::new(settings.autosave.enabled));
        let resync = Arc::new(AtomicBool::new(false));
        let status = Arc::new(Mutex::new(APP_TITLE.to_owned()));
        let monitor = MonitorHandle::start(MonitorContext {
            hwnd: win::raw(hwnd),
            client: Arc::clone(&client),
            paths: paths.clone(),
            settings: settings.clone(),
            last_session,
            autosave_enabled: Arc::clone(&autosave_enabled),
            busy: Arc::clone(&busy),
            resync: Arc::clone(&resync),
            status: Arc::clone(&status),
        });

        Ok(Self {
            hwnd,
            paths,
            settings,
            client,
            busy,
            autosave_enabled,
            resync,
            status,
            show_settings_message,
            tray,
            settings_window: None,
            monitor: Some(monitor),
        })
    }

    pub fn settings_hwnd(&self) -> Option<HWND> {
        self.settings_window.as_ref().map(|window| window.hwnd)
    }

    /// Stops background threads and removes the tray icon; called on WM_CLOSE
    /// while the window still exists.
    pub fn shutdown(&mut self) {
        if let Some(monitor) = self.monitor.take() {
            monitor.stop();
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
                "Save current as preset",
            );
            append_item(menu, MF_SEPARATOR, 0, "");
            append_item(menu, MF_STRING | MF_GRAYED, 0, "Presets:");
            if presets.is_empty() {
                append_item(menu, MF_STRING | MF_GRAYED, 0, "  (none)");
            } else {
                for (index, meta) in presets.iter().enumerate() {
                    let label = format!("  {}  ({}w/{}t)", meta.name, meta.windows, meta.tabs);
                    append_item(menu, enabled(true), MENU_PRESET_BASE + index, &label);
                }
            }
            append_item(menu, MF_SEPARATOR, 0, "");
            append_item(menu, MF_STRING, MENU_SETTINGS, "Settings…");
            append_item(menu, MF_STRING, MENU_EXIT, "Exit");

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
            MENU_RESTORE_LAST => self.restore_last_session(),
            MENU_SAVE_SESSION => self.start_save_session(),
            MENU_SAVE_PRESET => self.start_save_preset(),
            MENU_SETTINGS => self.open_settings(),
            MENU_EXIT => {
                // SAFETY: posting WM_CLOSE to our own tray window; handled by tray_wnd_proc.
                let _ = unsafe { PostMessageW(Some(self.hwnd), WM_CLOSE, WPARAM(0), LPARAM(0)) };
            }
            id if id >= MENU_PRESET_BASE => self.restore_preset(id - MENU_PRESET_BASE),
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

    fn restore_preset(&mut self, index: usize) {
        let store = FilePresetStore::new(self.paths.clone());
        let metas = match store.list() {
            Ok(metas) => metas,
            Err(error) => {
                tracing::warn!(%error, "failed to list presets");
                self.tray
                    .notify(APP_TITLE, &format!("Could not list presets: {error}"), true);
                return;
            }
        };
        let Some(meta) = metas.get(index) else {
            self.tray
                .notify(APP_TITLE, "The preset no longer exists.", true);
            return;
        };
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

    // ----- background actions ----------------------------------------------

    fn start_restore(&mut self, windows: Vec<WindowSnapshot>, label: &str) {
        let Some(guard) = self.try_busy() else {
            self.busy_notification();
            return;
        };
        let client = Arc::clone(&self.client);
        let status = Arc::clone(&self.status);
        let hwnd = self.hwnd_raw();
        let label = label.to_owned();
        let policy = RestorePolicy::default();

        thread::spawn(move || {
            let _guard = guard;
            set_status(&status, hwnd, "Restoring…");
            let sink = DesktopSink {
                status: Arc::clone(&status),
                hwnd,
            };
            let result = restore_windows(client.as_ref(), &windows, &policy, &sink);
            let (text, warning) = match result {
                Ok(report) if !report.has_failures() => (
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
                        format!(
                            "{label}: restored {} window(s), {} tab(s) with {} issue(s)",
                            report.windows_ok,
                            report.tabs_ok,
                            report.failures.len()
                        ),
                        true,
                    )
                }
                Err(error) => (format!("{label}: restore failed: {error}"), true),
            };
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
        let hwnd = self.hwnd_raw();

        set_status(&status, hwnd, "Saving session…");
        thread::spawn(move || {
            let _guard = guard;
            let store = FileSessionStore::new(paths);
            let service = SessionService::new(client.as_ref(), &store);
            let (text, warning) = match service.capture(SessionSource::Manual) {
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
        let paths = self.paths.clone();
        let hwnd = self.hwnd_raw();

        thread::spawn(move || {
            let _guard = guard;
            let store = FilePresetStore::new(paths);
            let service = PresetService::new(&store);
            let base = auto_preset_name();
            let mut saved = None;
            let mut failure = None;
            for attempt in 1..=10 {
                let name = if attempt == 1 {
                    base.clone()
                } else {
                    format!("{base} ({attempt})")
                };
                match service.save_current(client.as_ref(), &name) {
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
                        "Preset saved: \"{}\" ({} window(s), {} tab(s))",
                        preset.name,
                        preset.windows.len(),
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
            Ok(window) => {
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
        let autosave_wanted = window.autosave_checked();

        if autostart_wanted != autostart::is_enabled() {
            let executable = match std::env::current_exe() {
                Ok(executable) => executable,
                Err(error) => {
                    self.show_error_dialog(&format!(
                        "Cannot determine the executable path: {error}"
                    ));
                    return;
                }
            };
            if let Err(error) = autostart::set_enabled(autostart_wanted, &executable) {
                self.show_error_dialog(&format!("Cannot update autostart: {error}"));
                return;
            }
        }

        let mut settings = self.settings.clone();
        settings.autosave.enabled = autosave_wanted;
        match wxp_store::save_settings(&self.paths, &settings) {
            Ok(saved) => {
                self.autosave_enabled
                    .store(saved.autosave.enabled, Ordering::SeqCst);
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

    fn show_error_dialog(&self, text: &str) {
        let owner = self
            .settings_window
            .as_ref()
            .map(|window| window.hwnd)
            .unwrap_or(self.hwnd);
        let text_wide = win::wide(text);
        let caption_wide = win::wide(APP_TITLE);
        // SAFETY: valid owner window and NUL-terminated strings alive for the call.
        unsafe {
            let _ = MessageBoxW(
                Some(owner),
                PCWSTR(text_wide.as_ptr()),
                PCWSTR(caption_wide.as_ptr()),
                MB_OK | MB_ICONERROR | MB_SETFOREGROUND,
            );
        }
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
            "Restore the previous session ({} window(s), {} tab(s))?",
            session.windows.len(),
            session.tab_count()
        );
        let text_wide = win::wide(&text);
        let caption_wide = win::wide(APP_TITLE);
        // SAFETY: valid owner window and NUL-terminated strings alive for the call.
        let answer = unsafe {
            MessageBoxW(
                Some(self.hwnd),
                PCWSTR(text_wide.as_ptr()),
                PCWSTR(caption_wide.as_ptr()),
                MB_YESNO | MB_ICONQUESTION | MB_SETFOREGROUND | MB_TOPMOST,
            )
        };
        if answer == IDYES {
            self.start_restore(session.windows, "Previous session");
        }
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
        WM_APP_PROMPT_RESTORE => {
            app.maybe_prompt_restore();
            LRESULT(0)
        }
        m if m == app.show_settings_message => {
            app.open_settings();
            LRESULT(0)
        }
        WM_CLOSE => {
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
