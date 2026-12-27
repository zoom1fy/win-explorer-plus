//! Overlay thread event loop, window class registration and thread handle.

use std::collections::HashMap;
use std::ffi::c_void;
use std::mem::size_of;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::thread::{self, JoinHandle};
use std::time::Instant;

use windows::Win32::Foundation::{ERROR_CLASS_ALREADY_EXISTS, GetLastError, HINSTANCE};
use windows::Win32::Graphics::Direct2D::{D2D1_FACTORY_TYPE_SINGLE_THREADED, D2D1CreateFactory};
use windows::Win32::Graphics::DirectWrite::{DWRITE_FACTORY_TYPE_SHARED, DWriteCreateFactory};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::{
    CS_DBLCLKS, CreateWindowExW, DestroyWindow, DispatchMessageW, IDC_ARROW, IDC_IBEAM,
    LoadCursorW, MSG, PM_REMOVE, PeekMessageW, RegisterClassExW, TranslateMessage, WINDOW_EX_STYLE,
    WNDCLASS_STYLES, WNDCLASSEXW, WS_POPUP,
};
use windows::core::PCWSTR;
use wxp_explorer::ExplorerClient;
use wxp_store::Paths;

use crate::folder_icon::FolderIcons;
use crate::palette::system_uses_dark_theme;
use crate::tab_index::TabIndex;
use crate::win;

use super::super::app::OverlayApp;
use super::super::host::{HiResTimer, WindowHooks};
use super::super::state::{EventSender, OverlayHoverRegistry};
use super::super::{ALIAS_EDITOR_CLASS, OVERLAY_CLASS, WAKE_CLASS, WAKE_TITLE};
use super::editor::alias_editor_wnd_proc;
use super::proc::{overlay_wake_wnd_proc, overlay_wnd_proc};
use super::{WAKE_HWND, poll_interval, register_overlay_menu_class, update_due};

fn run(
    client: Arc<ExplorerClient>,
    tab_index: TabIndex,
    paths: Paths,
    hover: OverlayHoverRegistry,
    shutdown: &AtomicBool,
) {
    // SAFETY: GetModuleHandleW(NULL) returns this executable's module handle.
    let Ok(module) = (unsafe { GetModuleHandleW(PCWSTR::null()) }) else {
        tracing::warn!("tab overlay: GetModuleHandleW failed");
        return;
    };
    let hinstance = HINSTANCE(module.0);
    let class_name = win::wide(OVERLAY_CLASS);
    let wc = WNDCLASSEXW {
        cbSize: size_of::<WNDCLASSEXW>() as u32,
        style: CS_DBLCLKS,
        lpfnWndProc: Some(overlay_wnd_proc),
        cbClsExtra: 0,
        cbWndExtra: 0,
        hInstance: hinstance,
        hIcon: crate::app_icon::large(),
        // SAFETY: IDC_ARROW is a shared system cursor.
        hCursor: unsafe { LoadCursorW(None, IDC_ARROW) }.unwrap_or_default(),
        hbrBackground: Default::default(),
        lpszMenuName: PCWSTR::null(),
        lpszClassName: PCWSTR(class_name.as_ptr()),
        hIconSm: crate::app_icon::small(),
    };
    // SAFETY: `wc` is fully initialized with cbSize and a valid class name.
    let atom = unsafe { RegisterClassExW(&wc) };
    if atom == 0 && unsafe { GetLastError() } != ERROR_CLASS_ALREADY_EXISTS {
        tracing::warn!("tab overlay: RegisterClassExW failed");
        return;
    }
    let editor_class_name = win::wide(ALIAS_EDITOR_CLASS);
    let editor_wc = WNDCLASSEXW {
        cbSize: size_of::<WNDCLASSEXW>() as u32,
        style: WNDCLASS_STYLES(0),
        lpfnWndProc: Some(alias_editor_wnd_proc),
        cbClsExtra: 0,
        cbWndExtra: 0,
        hInstance: hinstance,
        hIcon: crate::app_icon::large(),
        // SAFETY: IDC_IBEAM is a shared system cursor.
        hCursor: unsafe { LoadCursorW(None, IDC_IBEAM) }.unwrap_or_default(),
        hbrBackground: Default::default(),
        lpszMenuName: PCWSTR::null(),
        lpszClassName: PCWSTR(editor_class_name.as_ptr()),
        hIconSm: crate::app_icon::small(),
    };
    // SAFETY: `editor_wc` is fully initialized with cbSize and a valid class name.
    let editor_atom = unsafe { RegisterClassExW(&editor_wc) };
    if editor_atom == 0 && unsafe { GetLastError() } != ERROR_CLASS_ALREADY_EXISTS {
        tracing::warn!("tab overlay: RegisterClassExW(alias editor) failed");
        return;
    }
    if let Err(error) = register_overlay_menu_class(hinstance) {
        tracing::warn!(%error, "tab overlay: failed to register context menu class");
        return;
    }
    let wake_class_name = win::wide(WAKE_CLASS);
    let wake_wc = WNDCLASSEXW {
        cbSize: size_of::<WNDCLASSEXW>() as u32,
        style: WNDCLASS_STYLES(0),
        lpfnWndProc: Some(overlay_wake_wnd_proc),
        cbClsExtra: 0,
        cbWndExtra: 0,
        hInstance: hinstance,
        hIcon: crate::app_icon::large(),
        // SAFETY: IDC_ARROW is a shared system cursor.
        hCursor: unsafe { LoadCursorW(None, IDC_ARROW) }.unwrap_or_default(),
        hbrBackground: Default::default(),
        lpszMenuName: PCWSTR::null(),
        lpszClassName: PCWSTR(wake_class_name.as_ptr()),
        hIconSm: crate::app_icon::small(),
    };
    // SAFETY: `wake_wc` is fully initialized with cbSize and a valid class name.
    let wake_atom = unsafe { RegisterClassExW(&wake_wc) };
    if wake_atom == 0 && unsafe { GetLastError() } != ERROR_CLASS_ALREADY_EXISTS {
        tracing::warn!("tab overlay: RegisterClassExW(wake) failed");
        return;
    }
    // SAFETY: creates the single-threaded D2D factory.
    let factory = match unsafe { D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None) } {
        Ok(factory) => factory,
        Err(error) => {
            tracing::warn!(%error, "tab overlay: D2D1CreateFactory failed");
            return;
        }
    };
    // SAFETY: creates the shared DirectWrite factory.
    let write_factory = match unsafe { DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED) } {
        Ok(factory) => factory,
        Err(error) => {
            tracing::warn!(%error, "tab overlay: DWriteCreateFactory failed");
            return;
        }
    };

    let (events_tx, events_rx) = mpsc::channel();
    let now = Instant::now();
    let folder_icons = FolderIcons::load();
    if folder_icons.is_none() {
        tracing::warn!("tab overlay: stock folder icon unavailable; using glyph fallback");
    }
    let mut app = Box::new(OverlayApp {
        factory,
        write_factory,
        client,
        tab_index: Arc::clone(&tab_index),
        paths,
        windows: HashMap::new(),
        desired: HashMap::new(),
        editor: None,
        menu: None,
        hinstance,
        events_tx: EventSender(events_tx),
        hover,
        theme_dark: system_uses_dark_theme(),
        last_theme_check: now,
        cache_revision: u64::MAX,
        folder_icons,
        wake: false,
    });
    let app_ptr: *mut OverlayApp = &mut *app;
    let wake_title = win::wide(WAKE_TITLE);
    // SAFETY: creates a hidden top-level wake window on this thread; the
    // OverlayApp pointer is stored through WM_NCCREATE.
    let wake_hwnd = match unsafe {
        CreateWindowExW(
            WINDOW_EX_STYLE(0),
            PCWSTR(wake_class_name.as_ptr()),
            PCWSTR(wake_title.as_ptr()),
            WS_POPUP,
            0,
            0,
            0,
            0,
            None,
            None,
            Some(hinstance),
            Some(app_ptr as *const c_void),
        )
    } {
        Ok(hwnd) => hwnd,
        Err(error) => {
            tracing::warn!(%error, "tab overlay: cannot create wake window");
            return;
        }
    };
    let wake_raw = win::raw(wake_hwnd);
    WAKE_HWND.store(wake_raw, Ordering::Release);
    {
        let cache = tab_index
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        cache.set_overlay_wake(wake_raw);
    }
    let window_hooks = WindowHooks::install();
    if window_hooks.is_none() {
        tracing::warn!("tab overlay: SetWinEventHook failed; using fallback polling only");
    }
    let timer = HiResTimer::new();
    let mut message = MSG::default();
    let mut next_tick = Instant::now();
    loop {
        // SAFETY: standard non-blocking pump of messages for this thread's overlay windows.
        unsafe {
            while PeekMessageW(&mut message, None, 0, 0, PM_REMOVE).as_bool() {
                let _ = TranslateMessage(&message);
                DispatchMessageW(&message);
            }
        }
        if shutdown.load(Ordering::SeqCst) {
            break;
        }
        let mut handled_event = false;
        while let Ok(event) = events_rx.try_recv() {
            // SAFETY: `app_ptr` points to the live Box<OverlayApp> owned by this thread.
            unsafe {
                (&mut *app_ptr).handle_event(event, Instant::now());
            }
            handled_event = true;
        }
        let now = Instant::now();
        // SAFETY: `app_ptr` points to the live Box<OverlayApp> owned by this thread.
        let (due, busy, has_windows) = unsafe {
            let app = &mut *app_ptr;
            let wake = std::mem::take(&mut app.wake);
            let due = update_due(wake, handled_event, now, next_tick);
            let busy = if due { app.update(now) } else { false };
            (due, busy, !app.windows.is_empty())
        };
        if due {
            next_tick = now + poll_interval(busy, has_windows);
        }
        if shutdown.load(Ordering::SeqCst) {
            break;
        }
        let delay = next_tick.saturating_duration_since(Instant::now());
        if !delay.is_zero() {
            timer.sleep(delay);
        }
    }
    drop(window_hooks);
    WAKE_HWND.store(0, Ordering::Release);
    {
        let cache = tab_index
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        cache.set_overlay_wake(0);
    }
    // SAFETY: destroys our own hidden wake window while `app` is still alive.
    let _ = unsafe { DestroyWindow(wake_hwnd) };
    // Destroying the menu, editor and overlays while `app` is still alive keeps
    // their window procedures from observing a dangling pointer.
    app.menu = None;
    app.menu = None;
    app.editor = None;
    app.windows.clear();
}

/// Handle to the overlay thread. Dropping it stops and joins the thread.
pub struct TabOverlayHandle {
    shutdown: Arc<AtomicBool>,
    active: Arc<AtomicBool>,
    join: Option<JoinHandle<()>>,
}

impl TabOverlayHandle {
    pub(crate) fn start(
        client: Arc<ExplorerClient>,
        tab_index: TabIndex,
        paths: Paths,
        active: Arc<AtomicBool>,
        hover: OverlayHoverRegistry,
    ) -> Self {
        let shutdown = Arc::new(AtomicBool::new(false));
        let thread_shutdown = Arc::clone(&shutdown);
        let thread_active = Arc::clone(&active);
        active.store(true, Ordering::SeqCst);
        let join = thread::Builder::new()
            .name("wxp-tab-overlay".to_owned())
            .spawn(move || {
                run(client, tab_index, paths, hover, &thread_shutdown);
                thread_active.store(false, Ordering::SeqCst);
            })
            .ok();
        if join.is_none() {
            active.store(false, Ordering::SeqCst);
        }
        Self {
            shutdown,
            active,
            join,
        }
    }

    pub(crate) fn stop(mut self) {
        self.stop_inner();
    }

    fn stop_inner(&mut self) {
        self.shutdown.store(true, Ordering::SeqCst);
        self.active.store(false, Ordering::SeqCst);
        // Wake the loop out of its fallback/event wait so stop() joins quickly.
        win::post_overlay_wake(WAKE_HWND.load(Ordering::Acquire), 0);
        if let Some(join) = self.join.take() {
            let _ = join.join();
        }
    }
}

impl Drop for TabOverlayHandle {
    fn drop(&mut self) {
        self.stop_inner();
    }
}
