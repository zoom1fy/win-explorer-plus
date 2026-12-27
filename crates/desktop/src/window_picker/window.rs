//! Picker window creation, placement and window procedure.

use std::ffi::c_void;
use std::mem::size_of;

use anyhow::{Context, anyhow};
use windows::Win32::Foundation::{
    ERROR_CLASS_ALREADY_EXISTS, GetLastError, HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM,
};
use windows::Win32::Graphics::Direct2D::{
    D2D1_FACTORY_TYPE_SINGLE_THREADED, D2D1CreateFactory, ID2D1Factory,
};
use windows::Win32::Graphics::DirectWrite::{
    DWRITE_FACTORY_TYPE_SHARED, DWriteCreateFactory, IDWriteFactory,
};
use windows::Win32::Graphics::Dwm::{
    DWMSBT_TRANSIENTWINDOW, DWMWA_SYSTEMBACKDROP_TYPE, DWMWA_USE_IMMERSIVE_DARK_MODE,
    DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND, DwmExtendFrameIntoClientArea,
    DwmSetWindowAttribute,
};
use windows::Win32::Graphics::Gdi::{
    BeginPaint, EndPaint, GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromPoint,
    MonitorFromWindow, PAINTSTRUCT,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Controls::{MARGINS, WM_MOUSELEAVE};
use windows::Win32::UI::HiDpi::{GetDpiForSystem, GetDpiForWindow};
use windows::Win32::UI::Input::KeyboardAndMouse::{GetKeyState, VK_SHIFT};
use windows::Win32::UI::WindowsAndMessaging::{
    CREATESTRUCTW, CS_DBLCLKS, CreateWindowExW, DefWindowProcW, GWLP_USERDATA, GetCursorPos,
    GetSystemMetrics, GetWindowLongPtrW, IDC_ARROW, LoadCursorW, RegisterClassExW, SM_CXSCREEN,
    SM_CYSCREEN, SWP_NOACTIVATE, SWP_NOZORDER, SetWindowLongPtrW, SetWindowPos, WM_CLOSE,
    WM_DPICHANGED, WM_ERASEBKGND, WM_KEYDOWN, WM_LBUTTONDBLCLK, WM_LBUTTONUP, WM_MOUSEMOVE,
    WM_MOUSEWHEEL, WM_NCCALCSIZE, WM_NCCREATE, WM_NCHITTEST, WM_PAINT, WNDCLASSEXW,
    WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP, WS_THICKFRAME,
};
use windows::core::PCWSTR;

use crate::palette::{accent_color, system_uses_dark_theme};
use crate::win;

use super::render::create_formats;
use super::state::{PickerState, WindowPickerModel};
use super::{PICKER_CLASS, PICKER_TITLE, WindowCandidate, finish_picker};

impl PickerState {
    pub(super) fn open(
        owner: Option<HWND>,
        candidates: &[WindowCandidate],
    ) -> anyhow::Result<(Box<Self>, HWND)> {
        // SAFETY: GetModuleHandleW(NULL) returns this executable's module handle.
        let module = unsafe { GetModuleHandleW(PCWSTR::null()) }.context("GetModuleHandleW")?;
        let hinstance = HINSTANCE(module.0);
        let class_name = win::wide(PICKER_CLASS);
        let wc = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            style: CS_DBLCLKS,
            lpfnWndProc: Some(picker_wnd_proc),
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
        // SAFETY: `wc` is fully initialized with cbSize and a class-name pointer.
        let atom = unsafe { RegisterClassExW(&wc) };
        if atom == 0 {
            // SAFETY: GetLastError reports the registration failure reason.
            if unsafe { GetLastError() } != ERROR_CLASS_ALREADY_EXISTS {
                return Err(anyhow!("RegisterClassExW failed for the window picker"));
            }
        }

        // SAFETY: reads the owner's/system DPI; fallback is 96 DPI.
        let dpi = owner
            .map(|owner| unsafe { GetDpiForWindow(owner) })
            .unwrap_or_else(|| unsafe { GetDpiForSystem() })
            .max(96);
        let scale = dpi as f32 / 96.0;
        // SAFETY: creates the single-threaded D2D factory; no options are needed.
        let factory: ID2D1Factory =
            unsafe { D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None) }
                .context("D2D1CreateFactory(window picker)")?;
        // SAFETY: creates the shared DirectWrite factory.
        let write_factory: IDWriteFactory =
            unsafe { DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED) }
                .context("DWriteCreateFactory(window picker)")?;
        let formats = create_formats(&write_factory, scale)?;
        let model = WindowPickerModel::new(candidates.to_vec());
        let layout = model.layout();
        let width_px = (layout.width * scale).round() as i32;
        let height_px = (layout.height * scale).round() as i32;
        let (x, y) = place_picker(owner, width_px, height_px);
        let dark = system_uses_dark_theme();
        let accent = accent_color();
        let title_wide = win::wide(PICKER_TITLE);

        let mut state = Box::new(Self {
            hwnd: HWND::default(),
            factory,
            write_factory,
            target: None,
            target_size: (0, 0),
            formats: Some(formats),
            brushes: None,
            model,
            layout,
            dark,
            accent,
            scale,
            hover: None,
            tracking_mouse: false,
            result: None,
            done: false,
        });
        let state_ptr: *mut PickerState = &mut *state;
        // SAFETY: creates a hidden owned popup; `state_ptr` is stored via
        // WM_NCCREATE and the box lives until after the modal loop.
        let hwnd = unsafe {
            CreateWindowExW(
                WS_EX_TOOLWINDOW | WS_EX_TOPMOST,
                PCWSTR(class_name.as_ptr()),
                PCWSTR(title_wide.as_ptr()),
                WS_POPUP | WS_THICKFRAME,
                x,
                y,
                width_px,
                height_px,
                owner,
                None,
                Some(hinstance),
                Some(state_ptr as *const c_void),
            )
        }
        .context("CreateWindowExW(window picker)")?;
        state.hwnd = hwnd;
        apply_dwm_attributes(hwnd, dark);
        Ok((state, hwnd))
    }
}

fn place_picker(owner: Option<HWND>, width: i32, height: i32) -> (i32, i32) {
    let monitor = owner
        .map(|owner| {
            // SAFETY: owner is either a valid live window or ignored by the helper.
            unsafe { MonitorFromWindow(owner, MONITOR_DEFAULTTONEAREST) }
        })
        .unwrap_or_else(|| {
            let mut point = POINT::default();
            // SAFETY: out pointer is valid; on failure point stays (0,0).
            let _ = unsafe { GetCursorPos(&mut point) };
            // SAFETY: MonitorFromPoint accepts any screen point.
            unsafe { MonitorFromPoint(point, MONITOR_DEFAULTTONEAREST) }
        });
    let mut info = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        ..MONITORINFO::default()
    };
    // SAFETY: `info.cbSize` is set and the pointer is valid.
    let work = if unsafe { GetMonitorInfoW(monitor, &mut info) }.as_bool() {
        info.rcWork
    } else {
        // SAFETY: reads primary screen metrics.
        let (screen_w, screen_h) =
            unsafe { (GetSystemMetrics(SM_CXSCREEN), GetSystemMetrics(SM_CYSCREEN)) };
        RECT {
            left: 0,
            top: 0,
            right: screen_w,
            bottom: screen_h,
        }
    };
    let x = work.left + (work.right - work.left - width).max(0) / 2;
    let y = work.top + (work.bottom - work.top - height).max(0) / 2;
    (x, y)
}

fn apply_dwm_attributes(hwnd: HWND, dark: bool) {
    // SAFETY: all pointers refer to initialized values valid for the calls.
    unsafe {
        let backdrop = DWMSBT_TRANSIENTWINDOW;
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_SYSTEMBACKDROP_TYPE,
            &backdrop as *const _ as *const c_void,
            size_of_val(&backdrop) as u32,
        );
        let dark_flag: i32 = i32::from(dark);
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_USE_IMMERSIVE_DARK_MODE,
            &dark_flag as *const _ as *const c_void,
            size_of_val(&dark_flag) as u32,
        );
        let corner = DWMWCP_ROUND;
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_WINDOW_CORNER_PREFERENCE,
            &corner as *const _ as *const c_void,
            size_of_val(&corner) as u32,
        );
        let margins = MARGINS {
            cxLeftWidth: -1,
            cxRightWidth: -1,
            cyTopHeight: -1,
            cyBottomHeight: -1,
        };
        let _ = DwmExtendFrameIntoClientArea(hwnd, &margins);
    }
}

fn mouse_point(lparam: LPARAM) -> (i32, i32) {
    (
        (lparam.0 & 0xFFFF) as i16 as i32,
        ((lparam.0 >> 16) & 0xFFFF) as i16 as i32,
    )
}

unsafe extern "system" fn picker_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if msg == WM_NCCREATE {
        let create = lparam.0 as *const CREATESTRUCTW;
        if !create.is_null() {
            // SAFETY: lpCreateParams points to the Box<PickerState> owned by pick().
            let state_ptr = unsafe { (*create).lpCreateParams };
            // SAFETY: stores the state pointer for the lifetime of this picker.
            unsafe {
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, state_ptr as isize);
            }
        }
        // SAFETY: default handling for WM_NCCREATE.
        return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) };
    }
    if msg == WM_NCCALCSIZE && wparam.0 != 0 {
        return LRESULT(0);
    }
    if msg == WM_ERASEBKGND {
        return LRESULT(1);
    }
    // SAFETY: reads back the state pointer stored in WM_NCCREATE (GWLP_USERDATA).
    let state_ptr = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *mut PickerState;
    if state_ptr.is_null() {
        return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) };
    }
    // SAFETY: `state_ptr` points to the live Box<PickerState> borrowed by pick().
    let state = unsafe { &mut *state_ptr };

    match msg {
        WM_PAINT => {
            let mut paint = PAINTSTRUCT::default();
            // SAFETY: BeginPaint/EndPaint bracket our Direct2D drawing.
            unsafe {
                let _ = BeginPaint(hwnd, &mut paint);
            }
            state.hwnd = hwnd;
            state.render();
            // SAFETY: pairs with BeginPaint above.
            unsafe {
                let _ = EndPaint(hwnd, &paint);
            }
            LRESULT(0)
        }
        WM_NCHITTEST => {
            let x = (lparam.0 & 0xFFFF) as i16 as i32;
            let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
            LRESULT(state.nc_hit_test(x, y))
        }
        WM_MOUSEMOVE => {
            let (x, y) = mouse_point(lparam);
            state.mouse_move(x, y);
            LRESULT(0)
        }
        WM_MOUSELEAVE => {
            state.mouse_leave();
            LRESULT(0)
        }
        WM_LBUTTONUP => {
            let (x, y) = mouse_point(lparam);
            state.click(x, y, hwnd);
            LRESULT(0)
        }
        WM_LBUTTONDBLCLK => {
            let (x, y) = mouse_point(lparam);
            state.double_click(x, y, hwnd);
            LRESULT(0)
        }
        WM_MOUSEWHEEL => {
            let delta = ((wparam.0 >> 16) & 0xFFFF) as i16 as i32;
            state.wheel(delta);
            LRESULT(0)
        }
        WM_KEYDOWN => {
            // SAFETY: GetKeyState reads the calling thread's keyboard state; high bit = pressed.
            let shift = unsafe { GetKeyState(i32::from(VK_SHIFT.0)) } < 0;
            state.key(wparam.0 as u32, shift, hwnd);
            LRESULT(0)
        }
        WM_CLOSE => {
            finish_picker(state, hwnd, None);
            LRESULT(0)
        }
        WM_DPICHANGED => {
            let dpi = ((wparam.0 >> 16) & 0xFFFF) as u32;
            let suggested = lparam.0 as *const RECT;
            if !suggested.is_null() {
                // SAFETY: Windows supplies a valid suggested rect for the new DPI.
                let rect = unsafe { *suggested };
                // SAFETY: moves our own picker to the suggested DPI-scaled rect.
                let _ = unsafe {
                    SetWindowPos(
                        hwnd,
                        None,
                        rect.left,
                        rect.top,
                        rect.right - rect.left,
                        rect.bottom - rect.top,
                        SWP_NOZORDER | SWP_NOACTIVATE,
                    )
                };
            }
            state.set_dpi(dpi);
            LRESULT(0)
        }
        // SAFETY: default handling for all other messages.
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}
