//! Palette window creation and window procedure.

use std::mem::size_of;

use anyhow::{Context, anyhow};
use windows::Win32::Foundation::{ERROR_CLASS_ALREADY_EXISTS, GetLastError, HINSTANCE};
use windows::Win32::Graphics::Direct2D::{
    D2D1_FACTORY_TYPE_SINGLE_THREADED, D2D1CreateFactory, ID2D1Factory,
};
use windows::Win32::Graphics::DirectWrite::{
    DWRITE_FACTORY_TYPE_SHARED, DWriteCreateFactory, IDWriteFactory,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, IDC_ARROW, LoadCursorW, RegisterClassExW, WNDCLASSEXW, WS_EX_TOOLWINDOW,
    WS_EX_TOPMOST, WS_POPUP, WS_THICKFRAME,
};
use windows::core::PCWSTR;

use crate::app::App;
use crate::tab_index::PaletteData;
use crate::win;

use super::layout::Metrics;
use super::state::Palette;
use super::{PALETTE_CLASS, PALETTE_TITLE, palette_wnd_proc};

impl Palette {
    pub fn create(app_ptr: *mut App) -> anyhow::Result<Self> {
        // SAFETY: GetModuleHandleW(NULL) returns this executable's module handle.
        let module = unsafe { GetModuleHandleW(PCWSTR::null()) }.context("GetModuleHandleW")?;
        let hinstance = HINSTANCE(module.0);
        let class_name = win::wide(PALETTE_CLASS);
        let wc = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            style: Default::default(),
            lpfnWndProc: Some(palette_wnd_proc),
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
            return Err(anyhow!("RegisterClassExW failed for the palette window"));
        }

        let title = win::wide(PALETTE_TITLE);
        // SAFETY: creates a hidden borderless topmost tool window; the class is registered
        // and `app_ptr` is passed to WM_NCCREATE for GWLP_USERDATA.
        let hwnd = unsafe {
            CreateWindowExW(
                WS_EX_TOOLWINDOW | WS_EX_TOPMOST,
                PCWSTR(class_name.as_ptr()),
                PCWSTR(title.as_ptr()),
                WS_POPUP | WS_THICKFRAME,
                0,
                0,
                660,
                300,
                None,
                None,
                Some(hinstance),
                Some(app_ptr as *const std::ffi::c_void),
            )
        }
        .context("CreateWindowExW(palette)")?;

        // SAFETY: creates the single-threaded D2D factory; no options are needed.
        let factory: ID2D1Factory =
            unsafe { D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None) }
                .context("D2D1CreateFactory")?;
        // SAFETY: creates the shared DirectWrite factory.
        let write_factory: IDWriteFactory =
            unsafe { DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED) }
                .context("DWriteCreateFactory")?;

        Ok(Self {
            hwnd,
            factory,
            target: None,
            target_size: (0, 0),
            brushes: None,
            write_factory,
            formats: None,
            data: PaletteData::default(),
            items: Vec::new(),
            query: String::new(),
            edit: None,
            open: false,
            active: false,
            activating: false,
            selected: 0,
            scroll: 0,
            caret_visible: true,
            caret_timer: false,
            width: 660,
            height: 300,
            scale: 1.0,
            dark: false,
            accent: (0.0, 0.47, 0.83),
            metrics: Metrics::default(),
        })
    }
}
