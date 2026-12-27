//! Restore-progress window creation and window procedure.

use std::ffi::c_void;
use std::mem::size_of;

use anyhow::{Context, anyhow};
use windows::Win32::Foundation::{
    ERROR_CLASS_ALREADY_EXISTS, GetLastError, HINSTANCE, HWND, LPARAM, LRESULT, WPARAM,
};
use windows::Win32::Graphics::Direct2D::{
    D2D1_FACTORY_TYPE_SINGLE_THREADED, D2D1CreateFactory, ID2D1Factory,
};
use windows::Win32::Graphics::DirectWrite::{
    DWRITE_FACTORY_TYPE_SHARED, DWriteCreateFactory, IDWriteFactory,
};
use windows::Win32::Graphics::Gdi::{BeginPaint, EndPaint, PAINTSTRUCT};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::GetDpiForSystem;
use windows::Win32::UI::WindowsAndMessaging::{
    CREATESTRUCTW, CreateWindowExW, DefWindowProcW, GWLP_USERDATA, GetWindowLongPtrW, HTCLIENT,
    IDC_ARROW, LoadCursorW, MA_NOACTIVATE, RegisterClassExW, SetWindowLongPtrW, WM_CLOSE,
    WM_DPICHANGED, WM_ERASEBKGND, WM_MOUSEACTIVATE, WM_NCCALCSIZE, WM_NCCREATE, WM_NCHITTEST,
    WM_PAINT, WM_TIMER, WNDCLASSEXW, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};
use windows::core::PCWSTR;

use crate::app::App;
use crate::palette::system_uses_dark_theme;
use crate::win;

use super::layout::{HEIGHT_DIP, MARGIN_DIP, WIDTH_DIP, place_toast};
use super::render::{accent_color, create_formats};
use super::state::RestoreProgressWindow;
use super::{PROGRESS_CLASS, PROGRESS_TITLE, TIMER_HIDE, apply_dwm_attributes, primary_work_area};

impl RestoreProgressWindow {
    /// Creates the hidden toast window. `app_ptr` is stored in `GWLP_USERDATA`
    /// by `WM_NCCREATE` so the window procedure can call back into `App`.
    pub(crate) fn create(app_ptr: *mut App) -> anyhow::Result<Self> {
        // SAFETY: GetModuleHandleW(NULL) returns this executable's module handle.
        let module = unsafe { GetModuleHandleW(PCWSTR::null()) }.context("GetModuleHandleW")?;
        let hinstance = HINSTANCE(module.0);

        let class_name = win::wide(PROGRESS_CLASS);
        let wc = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            style: Default::default(),
            lpfnWndProc: Some(progress_wnd_proc),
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
        // SAFETY: `wc` is fully initialized with cbSize and a valid class name pointer.
        let atom = unsafe { RegisterClassExW(&wc) };
        if atom == 0 && unsafe { GetLastError() } != ERROR_CLASS_ALREADY_EXISTS {
            return Err(anyhow!(
                "RegisterClassExW failed for the restore-progress window"
            ));
        }

        // SAFETY: reads the system DPI (per-monitor awareness v2 is enabled in main).
        let dpi = unsafe { GetDpiForSystem() }.max(96);
        let scale = dpi as f32 / 96.0;
        let width = (WIDTH_DIP * scale).round().max(1.0) as i32;
        let height = (HEIGHT_DIP * scale).round().max(1.0) as i32;
        let margin = (MARGIN_DIP * scale).round().max(0.0) as i32;
        let (x, y) = place_toast(primary_work_area(), width, height, margin);

        let title = win::wide(PROGRESS_TITLE);
        // SAFETY: creates a hidden topmost tool popup; `app_ptr` is passed to
        // WM_NCCREATE for GWLP_USERDATA.
        let hwnd = unsafe {
            CreateWindowExW(
                WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_NOACTIVATE,
                PCWSTR(class_name.as_ptr()),
                PCWSTR(title.as_ptr()),
                WS_POPUP,
                x,
                y,
                width,
                height,
                None,
                None,
                Some(hinstance),
                Some(app_ptr as *const c_void),
            )
        }
        .context("CreateWindowExW(restore progress)")?;

        let dark = system_uses_dark_theme();
        let accent = accent_color();
        apply_dwm_attributes(hwnd, dark);

        // SAFETY: creates the single-threaded D2D factory; no options are needed.
        let factory: ID2D1Factory =
            unsafe { D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None) }
                .context("D2D1CreateFactory(restore progress)")?;
        // SAFETY: creates the shared DirectWrite factory.
        let write_factory: IDWriteFactory =
            unsafe { DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED) }
                .context("DWriteCreateFactory(restore progress)")?;
        let formats = create_formats(&write_factory, scale).ok();

        Ok(Self {
            hwnd,
            factory,
            write_factory,
            target: None,
            target_size: (0, 0),
            formats,
            brushes: None,
            title: String::new(),
            detail: String::new(),
            progress: 0.0,
            warning: false,
            finished: false,
            dark,
            accent,
            scale,
            timer_active: false,
        })
    }
}

/// Window procedure of the restore-progress toast.
///
/// # Safety
/// Called by Windows with a valid window handle.
unsafe extern "system" fn progress_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if msg == WM_NCCALCSIZE && wparam.0 != 0 {
        return LRESULT(0);
    }
    if msg == WM_NCHITTEST {
        return LRESULT(HTCLIENT as isize);
    }
    if msg == WM_MOUSEACTIVATE {
        return LRESULT(MA_NOACTIVATE as isize);
    }
    if msg == WM_ERASEBKGND {
        return LRESULT(1);
    }
    if msg == WM_NCCREATE {
        let create = lparam.0 as *const CREATESTRUCTW;
        if !create.is_null() {
            // SAFETY: lpCreateParams is the App pointer passed by RestoreProgressWindow::create.
            let app_ptr = unsafe { (*create).lpCreateParams };
            // SAFETY: stores the App pointer for the lifetime of this window.
            unsafe {
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, app_ptr as isize);
            }
        }
        // SAFETY: default handling for WM_NCCREATE.
        return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) };
    }

    // SAFETY: reads back the App pointer stored in WM_NCCREATE.
    let app_ptr = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *mut App;
    if app_ptr.is_null() {
        // SAFETY: default handling before the App pointer is installed or after it is cleared.
        return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) };
    }
    // SAFETY: `app_ptr` points to the live App owned by main while the window exists.
    let app = unsafe { &mut *app_ptr };

    match msg {
        WM_PAINT => {
            let mut paint = PAINTSTRUCT::default();
            // SAFETY: BeginPaint/EndPaint bracket our Direct2D drawing for this window.
            unsafe {
                let _ = BeginPaint(hwnd, &mut paint);
            }
            app.restore_progress_render();
            // SAFETY: pairs with BeginPaint above.
            unsafe {
                let _ = EndPaint(hwnd, &paint);
            }
            LRESULT(0)
        }
        WM_TIMER => {
            if wparam.0 == TIMER_HIDE {
                app.hide_restore_progress();
            }
            LRESULT(0)
        }
        WM_DPICHANGED => {
            let dpi = ((wparam.0 >> 16) & 0xFFFF) as u32;
            app.restore_progress_set_dpi(dpi);
            LRESULT(0)
        }
        WM_CLOSE => {
            app.close_restore_progress();
            LRESULT(0)
        }
        // SAFETY: default handling for all other messages.
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}
