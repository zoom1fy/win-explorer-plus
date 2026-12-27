//! Win11-style Direct2D/DirectWrite context menu window for the tab overlay.
//!
//! The menu is a borderless topmost tool popup with the DWM transient
//! backdrop and rounded corners, matching the palette/settings visual
//! language. Two popup windows are used: the main card and, while the pointer
//! or keyboard selects `Color`, a no-activate submenu card beside it. Both
//! live on the overlay thread; `overlay_menu_wnd_proc` in `tab_overlay`
//! forwards window messages into `OverlayApp`, which keeps the menu in sync
//! with the overlay/target window.

mod render;
mod state;

use std::ffi::c_void;
use std::mem::size_of;

use anyhow::Context;
use windows::Win32::Foundation::{HINSTANCE, HWND, POINT, RECT};
use windows::Win32::Graphics::Dwm::{
    DWMSBT_TRANSIENTWINDOW, DWMWA_SYSTEMBACKDROP_TYPE, DWMWA_USE_IMMERSIVE_DARK_MODE,
    DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND, DwmExtendFrameIntoClientArea,
    DwmSetWindowAttribute,
};
use windows::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromPoint,
};
use windows::Win32::UI::Controls::MARGINS;
use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, GetSystemMetrics, SM_CXSCREEN, SM_CYSCREEN, WINDOW_EX_STYLE, WS_EX_NOACTIVATE,
    WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};
use windows::core::PCWSTR;
use wxp_core::PixelRect;

use crate::overlay_menu::{
    MAIN_MIN_WIDTH_DIP, MenuEntry, MenuLayout, OverlayMenuAction, place_main_menu,
};
use crate::win;

use self::state::{MenuSurface, MenuSurfaceInit};

pub(crate) use self::state::OverlayMenu;

pub(crate) const OVERLAY_MENU_CLASS: &str = "WxpOverlayMenu";
pub(crate) const OVERLAY_MENU_TITLE: &str = "WinExplorer+ Menu";

#[derive(Clone, Copy, Debug)]
pub(crate) struct MenuAppearance {
    pub scale: f32,
    pub dark: bool,
    pub accent: (f32, f32, f32),
    pub work_area: PixelRect,
}

pub(crate) struct MenuOpenSpec {
    pub app_ptr: *const c_void,
    pub hinstance: HINSTANCE,
    pub entries: Vec<MenuEntry>,
    pub submenu_entries: Vec<MenuEntry>,
    pub cursor: (i32, i32),
    pub appearance: MenuAppearance,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum MenuClickResult {
    None,
    Dismiss,
    Execute(OverlayMenuAction),
}

/// Work area and DPI scale of the monitor containing `point`.
pub(crate) fn cursor_work_area_and_scale(point: POINT) -> (PixelRect, f32) {
    // SAFETY: MonitorFromPoint accepts any point and always returns a monitor
    // handle (nearest monitor fallback).
    let monitor = unsafe { MonitorFromPoint(point, MONITOR_DEFAULTTONEAREST) };
    let mut info = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        rcMonitor: RECT::default(),
        rcWork: RECT::default(),
        dwFlags: 0,
    };
    // SAFETY: `info.cbSize` is initialized and `info` is a valid out pointer.
    let work = if unsafe { GetMonitorInfoW(monitor, &mut info) }.as_bool() {
        PixelRect {
            x: info.rcWork.left,
            y: info.rcWork.top,
            w: (info.rcWork.right - info.rcWork.left).max(1),
            h: (info.rcWork.bottom - info.rcWork.top).max(1),
        }
    } else {
        // SAFETY: reads the primary screen metrics; failure is not possible for
        // these indices.
        let (width, height) =
            unsafe { (GetSystemMetrics(SM_CXSCREEN), GetSystemMetrics(SM_CYSCREEN)) };
        PixelRect {
            x: 0,
            y: 0,
            w: width.max(1),
            h: height.max(1),
        }
    };
    let mut dpi_x = 96u32;
    let mut dpi_y = 96u32;
    // SAFETY: both out pointers are valid; failure keeps the 96 DPI fallback.
    let _ = unsafe { GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dpi_x, &mut dpi_y) };
    (work, dpi_x.max(96) as f32 / 96.0)
}

pub(crate) fn apply_menu_dwm_attributes(hwnd: HWND, dark: bool) {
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

impl MenuSurface {
    fn create(
        hinstance: HINSTANCE,
        app_ptr: *const c_void,
        init: MenuSurfaceInit,
        no_activate: bool,
        dark: bool,
    ) -> anyhow::Result<Self> {
        let MenuSurfaceInit {
            entries,
            layout,
            rect,
            scale,
        } = init;
        let class_name = win::wide(OVERLAY_MENU_CLASS);
        let title = win::wide(OVERLAY_MENU_TITLE);
        let mut ex_style: WINDOW_EX_STYLE = WS_EX_TOOLWINDOW | WS_EX_TOPMOST;
        if no_activate {
            ex_style |= WS_EX_NOACTIVATE;
        }
        // SAFETY: creates our hidden popup window for the registered menu
        // class; `app_ptr` is passed through WM_NCCREATE.
        let hwnd = unsafe {
            CreateWindowExW(
                ex_style,
                PCWSTR(class_name.as_ptr()),
                PCWSTR(title.as_ptr()),
                WS_POPUP,
                rect.x,
                rect.y,
                rect.w,
                rect.h,
                None,
                None,
                Some(hinstance),
                Some(app_ptr),
            )
        }
        .context("CreateWindowExW(overlay menu)")?;
        apply_menu_dwm_attributes(hwnd, dark);
        Ok(Self {
            hwnd,
            rect,
            entries,
            layout,
            hover: None,
            scale: scale.max(0.5),
            target_size: (0, 0),
            formats: None,
            brush: None,
            render_target: None,
        })
    }
}

impl OverlayMenu {
    pub(crate) fn open(spec: MenuOpenSpec) -> anyhow::Result<Self> {
        let scale = spec.appearance.scale.max(0.5);
        let layout = MenuLayout::build(&spec.entries, scale, MAIN_MIN_WIDTH_DIP);
        let rect = place_main_menu(spec.cursor, &layout, spec.appearance.work_area);
        let main = MenuSurface::create(
            spec.hinstance,
            spec.app_ptr,
            MenuSurfaceInit {
                entries: spec.entries,
                layout,
                rect,
                scale,
            },
            false,
            spec.appearance.dark,
        )?;
        Ok(Self {
            main,
            submenu: None,
            submenu_anchor: None,
            submenu_entries: spec.submenu_entries,
            app_ptr: spec.app_ptr,
            hinstance: spec.hinstance,
            appearance: spec.appearance,
            activated: false,
            keyboard_submenu: false,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::Foundation::{HINSTANCE, LPARAM, WPARAM};
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::UI::WindowsAndMessaging::{
        HTCLIENT, IsWindow, SendMessageW, WM_ERASEBKGND, WM_NCHITTEST,
    };
    use windows::core::PCWSTR;

    #[test]
    fn opens_static_hit_tests_and_destroys_the_menu_window() {
        // SAFETY: a null module name requests the current executable's module handle.
        let module = unsafe { GetModuleHandleW(PCWSTR::null()) }.expect("module handle");
        let hinstance = HINSTANCE(module.0);
        crate::tab_overlay::register_overlay_menu_class(hinstance).expect("register menu class");
        let spec = MenuOpenSpec {
            app_ptr: std::ptr::null(),
            hinstance,
            entries: crate::overlay_menu::tab_menu_entries(None, false),
            submenu_entries: crate::overlay_menu::color_menu_entries(None),
            cursor: (100, 100),
            appearance: MenuAppearance {
                scale: 1.0,
                dark: true,
                accent: (0.0, 0.47, 0.83),
                work_area: PixelRect::new(0, 0, 1920, 1080).expect("work area"),
            },
        };
        let menu = OverlayMenu::open(spec).expect("overlay menu window");
        assert!(menu.windows_alive());
        let hwnd = menu.main.hwnd;
        assert!(unsafe { IsWindow(Some(hwnd)) }.as_bool());

        let hit = unsafe { SendMessageW(hwnd, WM_NCHITTEST, Some(WPARAM(0)), Some(LPARAM(0))) };
        assert_eq!(hit.0, HTCLIENT as isize);
        let erase = unsafe { SendMessageW(hwnd, WM_ERASEBKGND, Some(WPARAM(0)), Some(LPARAM(0))) };
        assert_eq!(erase.0, 1);

        drop(menu);
        assert!(!unsafe { IsWindow(Some(hwnd)) }.as_bool());
    }
}
