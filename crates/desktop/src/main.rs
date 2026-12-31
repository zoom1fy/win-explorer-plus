#![windows_subsystem = "windows"]
//! WinExplorer+ tray application.
//!
//! A single instance that lives in the notification area, captures Explorer
//! sessions in the background, restores sessions/presets from the tray menu
//! and keeps its settings in `%APPDATA%\WinExplorerPlus\settings.json`.

use std::mem::size_of;

use anyhow::{Context, anyhow};
use windows::Win32::Foundation::{ERROR_ALREADY_EXISTS, GetLastError, HINSTANCE, LPARAM, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::CreateMutexW;
use windows::Win32::UI::HiDpi::{
    DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetProcessDpiAwarenessContext,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DispatchMessageW, GWLP_USERDATA, GetMessageW, HWND_BROADCAST, MSG,
    PostMessageW, RegisterClassExW, RegisterWindowMessageW, SetWindowLongPtrW, TranslateMessage,
    WINDOW_EX_STYLE, WNDCLASSEXW, WS_OVERLAPPEDWINDOW,
};
use windows::core::PCWSTR;
use wxp_store::Paths;

mod alias_tooltip;
mod app;
mod app_icon;
mod autostart;
mod clipboard;
mod folder_icon;
mod hotkey;
mod location_text;
mod message_dialog;
mod messages;
mod monitor;
mod overlay_menu;
mod overlay_menu_view;
mod palette;
mod restore_progress;
mod safe_mode;
mod settings_window;
mod status;
mod tab_colors;
mod tab_index;
mod tab_overlay;
mod tray;
mod updater;
mod win;
mod window_picker;

const TRAY_CLASS: &str = "WxpTrayWindow";
const TRAY_TITLE: &str = "WinExplorer+ Tray";
const MUTEX_NAME: &str = "Local\\WinExplorerPlus.Desktop";
const SHOW_SETTINGS_MESSAGE: &str = "WinExplorerPlus.ShowSettings";
const LOG_FILTER: &str = "wxp_desktop=info,wxp_core=info,wxp_store=info,wxp_explorer=info";

fn main() -> std::process::ExitCode {
    if let Some(result) = wxp_update::finish_update_helper(std::env::args_os().skip(1)) {
        if let Err(error) = result {
            message_dialog::error(
                None,
                "WinExplorer+ update",
                &format!("WinExplorer+ could not relaunch after updating:\n{error:#}"),
            );
            return std::process::ExitCode::from(1);
        }
        return std::process::ExitCode::SUCCESS;
    }

    // SAFETY: affects only this process; an error (context already set) is harmless.
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    }

    match run() {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(error) => {
            message_dialog::error(
                None,
                "WinExplorer+ could not start",
                &format!("WinExplorer+ could not start:\n{error:#}"),
            );
            std::process::ExitCode::from(1)
        }
    }
}

fn run() -> anyhow::Result<()> {
    let paths = Paths::discover()?;
    paths.ensure()?;
    wxp_logging::init(&paths, "wxp-desktop.log", LOG_FILTER)?;
    tracing::info!("WinExplorer+ v{} starting", env!("CARGO_PKG_VERSION"));

    // Single instance: a named mutex that lives as long as this process.
    let mutex_name = win::wide(MUTEX_NAME);
    // SAFETY: CreateMutexW creates or opens a named mutex; the handle is held for the process lifetime.
    let _mutex = unsafe { CreateMutexW(None, true, PCWSTR(mutex_name.as_ptr())) }
        .context("create the single-instance mutex")?;
    // SAFETY: GetLastError reports whether the mutex already existed.
    let already_running = unsafe { GetLastError() } == ERROR_ALREADY_EXISTS;

    let message_name = win::wide(SHOW_SETTINGS_MESSAGE);
    // SAFETY: registers a private message name; no pointers are retained.
    let show_settings_message = unsafe { RegisterWindowMessageW(PCWSTR(message_name.as_ptr())) };

    if already_running {
        tracing::info!("another instance is already running; asking it to show settings");
        // SAFETY: broadcasts a registered message; the running instance opens its settings window.
        let _ = unsafe {
            PostMessageW(
                Some(HWND_BROADCAST),
                show_settings_message,
                WPARAM(0),
                LPARAM(0),
            )
        };
        return Ok(());
    }

    let settings = wxp_store::load_settings(&paths)?;
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    let background = autostart::background_requested(args.iter().cloned());
    let show_settings_on_start = !background && !settings.startup.start_minimized;
    let safe_mode = safe_mode::requested(args, std::env::var_os(safe_mode::ENV_VAR));

    // Hidden top-level window that owns the tray icon and receives callbacks.
    // SAFETY: GetModuleHandleW(NULL) returns this executable's module handle.
    let module = unsafe { GetModuleHandleW(PCWSTR::null()) }.context("GetModuleHandleW")?;
    let hinstance = HINSTANCE(module.0);
    let class_name = win::wide(TRAY_CLASS);
    let wc = WNDCLASSEXW {
        cbSize: size_of::<WNDCLASSEXW>() as u32,
        style: Default::default(),
        lpfnWndProc: Some(app::tray_wnd_proc),
        cbClsExtra: 0,
        cbWndExtra: 0,
        hInstance: hinstance,
        hIcon: app_icon::large(),
        hCursor: Default::default(),
        hbrBackground: Default::default(),
        lpszMenuName: PCWSTR::null(),
        lpszClassName: PCWSTR(class_name.as_ptr()),
        hIconSm: app_icon::small(),
    };
    // SAFETY: `wc` is fully initialized with cbSize and a valid class name.
    let atom = unsafe { RegisterClassExW(&wc) };
    if atom == 0 {
        return Err(anyhow!("RegisterClassExW failed for the tray window"));
    }

    let title = win::wide(TRAY_TITLE);
    // SAFETY: creates a hidden top-level window owned by this thread from the registered class.
    let hwnd = unsafe {
        CreateWindowExW(
            WINDOW_EX_STYLE(0),
            PCWSTR(class_name.as_ptr()),
            PCWSTR(title.as_ptr()),
            WS_OVERLAPPEDWINDOW,
            0,
            0,
            0,
            0,
            None,
            None,
            Some(hinstance),
            None,
        )
    }
    .context("CreateWindowExW(tray)")?;

    let mut app = Box::new(app::App::new(
        hwnd,
        paths,
        settings,
        show_settings_message,
        safe_mode,
    )?);
    let app_ptr: *mut app::App = &mut *app;
    // SAFETY: stores the boxed App pointer in the window; it outlives the message loop.
    unsafe {
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, app_ptr as isize);
    }
    app.start(app_ptr);
    if show_settings_on_start {
        app.open_settings();
    }
    // Ask about restoring the previous boot's session once the loop is running.
    // SAFETY: posting to our own window; handled by tray_wnd_proc.
    let _ = unsafe {
        PostMessageW(
            Some(hwnd),
            messages::WM_APP_PROMPT_RESTORE,
            WPARAM(0),
            LPARAM(0),
        )
    };
    tracing::info!("tray application started");

    let mut message = MSG::default();
    loop {
        // SAFETY: standard GetMessage loop; MSG is filled by GetMessageW.
        let result = unsafe { GetMessageW(&mut message, None, 0, 0) };
        if result.0 == 0 {
            break; // WM_QUIT
        }
        if result.0 == -1 {
            tracing::warn!("GetMessageW failed");
            break;
        }

        // SAFETY: `message` was filled by GetMessageW. The custom settings window
        // handles Tab/Enter/Esc itself in its window procedure.
        unsafe {
            let _ = TranslateMessage(&message);
            DispatchMessageW(&message);
        }
    }

    // The tray window is destroyed before WM_QUIT; App drops its tray/monitor state.
    drop(app);
    tracing::info!("tray application stopped");
    Ok(())
}
