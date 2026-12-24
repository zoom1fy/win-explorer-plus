//! Win11-style Direct2D/DirectWrite context menu window for the tab overlay.
//!
//! The menu is a borderless topmost tool popup with the DWM transient
//! backdrop and rounded corners, matching the palette/settings visual
//! language. Two popup windows are used: the main card and, while the pointer
//! or keyboard selects `Color`, a no-activate submenu card beside it. Both
//! live on the overlay thread; `overlay_menu_wnd_proc` in `tab_overlay`
//! forwards window messages into `OverlayApp`, which keeps the menu in sync
//! with the overlay/target window.

use std::ffi::c_void;
use std::mem::size_of;

use anyhow::Context;
use windows::Win32::Foundation::{HINSTANCE, HWND, POINT, RECT};
use windows::Win32::Graphics::Direct2D::Common::{
    D2D_RECT_F, D2D_SIZE_U, D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_COLOR_F, D2D1_PIXEL_FORMAT,
};
use windows::Win32::Graphics::Direct2D::{
    D2D1_DRAW_TEXT_OPTIONS_CLIP, D2D1_FEATURE_LEVEL_DEFAULT, D2D1_HWND_RENDER_TARGET_PROPERTIES,
    D2D1_PRESENT_OPTIONS_NONE, D2D1_RENDER_TARGET_PROPERTIES, D2D1_RENDER_TARGET_TYPE_SOFTWARE,
    D2D1_RENDER_TARGET_USAGE_NONE, D2D1_ROUNDED_RECT, ID2D1Factory, ID2D1HwndRenderTarget,
    ID2D1SolidColorBrush, ID2D1StrokeStyle,
};
use windows::Win32::Graphics::DirectWrite::{
    DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_WEIGHT,
    DWRITE_FONT_WEIGHT_NORMAL, DWRITE_MEASURING_MODE_NATURAL, DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
    DWRITE_TEXT_ALIGNMENT, DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT_LEADING,
    DWRITE_WORD_WRAPPING_NO_WRAP, IDWriteFactory, IDWriteFontCollection, IDWriteTextFormat,
};
use windows::Win32::Graphics::Dwm::{
    DWMSBT_TRANSIENTWINDOW, DWMWA_SYSTEMBACKDROP_TYPE, DWMWA_USE_IMMERSIVE_DARK_MODE,
    DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND, DwmExtendFrameIntoClientArea,
    DwmSetWindowAttribute,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Gdi::{
    GetMonitorInfoW, InvalidateRect, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromPoint,
};
use windows::Win32::UI::Controls::MARGINS;
use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    VK_DOWN, VK_ESCAPE, VK_LEFT, VK_RETURN, VK_RIGHT, VK_UP,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DestroyWindow, GetClientRect, GetSystemMetrics, HWND_TOPMOST, IsWindow,
    SM_CXSCREEN, SM_CYSCREEN, SWP_NOACTIVATE, SWP_SHOWWINDOW, SetWindowPos, WINDOW_EX_STYLE,
    WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};
use windows::core::PCWSTR;
use wxp_core::PixelRect;

use crate::overlay_menu::{
    CARD_RADIUS_DIP, ITEM_PADDING_X_DIP, ITEM_RADIUS_DIP, LEADING_COLUMN_DIP, MAIN_MIN_WIDTH_DIP,
    MenuEntry, MenuEntryKind, MenuLayout, OverlayMenuAction, SUBMENU_MIN_WIDTH_DIP,
    SWATCH_SIZE_DIP, TRAILING_COLUMN_DIP, place_main_menu, place_submenu_menu,
};
use crate::palette::force_foreground;
use crate::tab_colors::color_rgb;
use crate::win;

pub(crate) const OVERLAY_MENU_CLASS: &str = "WxpOverlayMenu";
pub(crate) const OVERLAY_MENU_TITLE: &str = "WinExplorer+ Menu";

const GLYPH_CHEVRON_RIGHT: char = '\u{E76C}';
const GLYPH_CHECK: char = '\u{E73E}';
const MENU_TEXT_SIZE_DIP: f32 = 13.0;
const MENU_ICON_SIZE_DIP: f32 = 11.5;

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

struct MenuFormats {
    text: IDWriteTextFormat,
    icon: IDWriteTextFormat,
}

impl MenuFormats {
    fn create(factory: &IDWriteFactory, scale: f32) -> anyhow::Result<Self> {
        let text = create_text_format(
            factory,
            "Segoe UI Variable Text",
            Some("Segoe UI"),
            MENU_TEXT_SIZE_DIP * scale,
            DWRITE_FONT_WEIGHT_NORMAL,
            DWRITE_TEXT_ALIGNMENT_LEADING,
        )?;
        let icon = create_text_format(
            factory,
            "Segoe Fluent Icons",
            Some("Segoe MDL2 Assets"),
            MENU_ICON_SIZE_DIP * scale,
            DWRITE_FONT_WEIGHT_NORMAL,
            DWRITE_TEXT_ALIGNMENT_CENTER,
        )?;
        Ok(Self { text, icon })
    }
}

struct MenuSurfaceInit {
    entries: Vec<MenuEntry>,
    layout: MenuLayout,
    rect: PixelRect,
    scale: f32,
}

struct MenuSurface {
    hwnd: HWND,
    rect: PixelRect,
    entries: Vec<MenuEntry>,
    layout: MenuLayout,
    hover: Option<usize>,
    scale: f32,
    target_size: (u32, u32),
    formats: Option<MenuFormats>,
    brush: Option<ID2D1SolidColorBrush>,
    render_target: Option<ID2D1HwndRenderTarget>,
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

    fn show(&self, activate: bool) {
        let flags = if activate {
            SWP_SHOWWINDOW
        } else {
            SWP_NOACTIVATE | SWP_SHOWWINDOW
        };
        // SAFETY: repositions and shows our own topmost popup window.
        let _ = unsafe {
            SetWindowPos(
                self.hwnd,
                Some(HWND_TOPMOST),
                self.rect.x,
                self.rect.y,
                self.rect.w,
                self.rect.h,
                flags,
            )
        };
        if activate {
            force_foreground(self.hwnd);
        }
        self.invalidate();
    }

    fn invalidate(&self) {
        // SAFETY: repaints our own live menu window.
        let _ = unsafe { InvalidateRect(Some(self.hwnd), None, false) };
    }

    fn item_at(&self, x: i32, y: i32) -> Option<usize> {
        self.layout.item_at(x, y)
    }

    fn row_rect_screen(&self, index: usize) -> Option<PixelRect> {
        let local = self.layout.row_rect(index)?;
        Some(PixelRect {
            x: self.rect.x.saturating_add(local.x),
            y: self.rect.y.saturating_add(local.y),
            w: local.w,
            h: local.h,
        })
    }

    fn create_target(&mut self, factory: &ID2D1Factory) -> anyhow::Result<()> {
        let mut rect = RECT::default();
        // SAFETY: valid window handle and out pointer.
        unsafe { GetClientRect(self.hwnd, &mut rect) }.context("GetClientRect(overlay menu)")?;
        let size = D2D_SIZE_U {
            width: (rect.right - rect.left).max(1) as u32,
            height: (rect.bottom - rect.top).max(1) as u32,
        };
        let props = D2D1_RENDER_TARGET_PROPERTIES {
            r#type: D2D1_RENDER_TARGET_TYPE_SOFTWARE,
            pixelFormat: D2D1_PIXEL_FORMAT {
                format: DXGI_FORMAT_B8G8R8A8_UNORM,
                alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
            },
            dpiX: 96.0,
            dpiY: 96.0,
            usage: D2D1_RENDER_TARGET_USAGE_NONE,
            minLevel: D2D1_FEATURE_LEVEL_DEFAULT,
        };
        let hwnd_props = D2D1_HWND_RENDER_TARGET_PROPERTIES {
            hwnd: self.hwnd,
            pixelSize: size,
            presentOptions: D2D1_PRESENT_OPTIONS_NONE,
        };
        // SAFETY: the menu window is alive and both property structs are initialized.
        let target = unsafe { factory.CreateHwndRenderTarget(&props, &hwnd_props) }
            .context("CreateHwndRenderTarget(overlay menu)")?;
        self.render_target = Some(target);
        self.target_size = (size.width, size.height);
        Ok(())
    }

    fn render(
        &mut self,
        factory: &ID2D1Factory,
        write_factory: &IDWriteFactory,
        dark: bool,
        accent: (f32, f32, f32),
    ) -> anyhow::Result<()> {
        if self.formats.is_none() {
            self.formats = Some(MenuFormats::create(write_factory, self.scale)?);
        }
        if self.render_target.is_none() {
            self.create_target(factory)?;
            self.brush = None;
        }
        let Some(target) = self.render_target.clone() else {
            return Ok(());
        };
        if self.brush.is_none() {
            self.brush = Some(solid(&target, rgba(1.0, 1.0, 1.0, 1.0))?);
        }
        let mut rect = RECT::default();
        // SAFETY: valid window handle and out pointer.
        unsafe { GetClientRect(self.hwnd, &mut rect) }.context("GetClientRect(overlay menu)")?;
        let width = (rect.right - rect.left).max(1) as u32;
        let height = (rect.bottom - rect.top).max(1) as u32;
        if (width, height) != self.target_size {
            let size = D2D_SIZE_U { width, height };
            // SAFETY: resizes the menu render target to its client area.
            if unsafe { target.Resize(&size) }.is_ok() {
                self.target_size = (width, height);
                self.brush = None;
            } else {
                self.render_target = None;
                self.brush = None;
                self.target_size = (0, 0);
                return Ok(());
            }
        }
        if self.brush.is_none() {
            self.brush = Some(solid(&target, rgba(1.0, 1.0, 1.0, 1.0))?);
        }
        let Some(formats) = self.formats.as_ref() else {
            return Ok(());
        };
        let Some(brush) = self.brush.as_ref() else {
            return Ok(());
        };
        // SAFETY: BeginDraw/EndDraw are paired on our live render target.
        unsafe {
            target.BeginDraw();
            target.Clear(Some(&rgba(0.0, 0.0, 0.0, 0.0)));
        }
        let result = self.draw(
            &target,
            formats,
            brush,
            width as f32,
            height as f32,
            dark,
            accent,
        );
        // SAFETY: pairs with BeginDraw above.
        let end = unsafe { target.EndDraw(None, None) };
        if result.and(end).is_err() {
            self.render_target = None;
            self.brush = None;
            self.target_size = (0, 0);
            self.invalidate();
        }
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn draw(
        &self,
        target: &ID2D1HwndRenderTarget,
        formats: &MenuFormats,
        brush: &ID2D1SolidColorBrush,
        width: f32,
        height: f32,
        dark: bool,
        accent: (f32, f32, f32),
    ) -> windows::core::Result<()> {
        let scale = self.scale.max(0.5);
        let text = if dark {
            rgba(1.0, 1.0, 1.0, 0.97)
        } else {
            rgba(0.09, 0.09, 0.09, 0.95)
        };
        let muted = if dark {
            rgba(1.0, 1.0, 1.0, 0.64)
        } else {
            rgba(0.20, 0.20, 0.20, 0.66)
        };
        let border = if dark {
            rgba(1.0, 1.0, 1.0, 0.12)
        } else {
            rgba(0.0, 0.0, 0.0, 0.10)
        };
        let separator = if dark {
            rgba(1.0, 1.0, 1.0, 0.10)
        } else {
            rgba(0.0, 0.0, 0.0, 0.08)
        };
        let hover = if dark {
            rgba(accent.0, accent.1, accent.2, 0.30)
        } else {
            rgba(accent.0, accent.1, accent.2, 0.16)
        };
        let accent_color = rgb(accent.0, accent.1, accent.2);

        set_brush_color(brush, border);
        let card = round_rect(0.5, 0.5, width - 1.0, height - 1.0, CARD_RADIUS_DIP * scale);
        // SAFETY: brush and render target belong to this paint pass.
        unsafe {
            target.DrawRoundedRectangle(&card, brush, 1.0, None::<&ID2D1StrokeStyle>);
        }

        for (index, entry) in self.entries.iter().enumerate() {
            let Some(row) = self.layout.rows.get(index) else {
                continue;
            };
            let x = row.x as f32;
            let y = row.y as f32;
            let w = row.w as f32;
            let h = row.h as f32;
            if row.separator {
                let inset = x + 8.0 * scale;
                let right = (x + w - 8.0 * scale).max(inset + 1.0);
                let mid = y + (h - 1.0) / 2.0;
                set_brush_color(brush, separator);
                // SAFETY: draws the separator line into our render target.
                unsafe {
                    target.FillRectangle(
                        &D2D_RECT_F {
                            left: inset,
                            top: mid,
                            right,
                            bottom: mid + 1.0,
                        },
                        brush,
                    );
                }
                continue;
            }
            if self.hover == Some(index) {
                set_brush_color(brush, hover);
                let highlight = round_rect(x, y, w, h, ITEM_RADIUS_DIP * scale);
                // SAFETY: draws the rounded hover highlight into our render target.
                unsafe {
                    target.FillRoundedRectangle(&highlight, brush);
                }
            }
            let leading_x = x + ITEM_PADDING_X_DIP * scale;
            let leading_w = LEADING_COLUMN_DIP * scale;
            if let Some(color) = entry.swatch {
                let (red, green, blue) = color_rgb(color);
                let swatch = (SWATCH_SIZE_DIP * scale).max(1.0);
                let sx = leading_x + (leading_w - swatch) / 2.0;
                let sy = y + (h - swatch) / 2.0;
                let swatch_rect = round_rect(sx, sy, swatch, swatch, swatch / 2.0);
                set_brush_color(brush, rgb(red, green, blue));
                // SAFETY: draws the color swatch into our render target.
                unsafe {
                    target.FillRoundedRectangle(&swatch_rect, brush);
                }
                set_brush_color(brush, border);
                // SAFETY: strokes a subtle ring around the color swatch.
                unsafe {
                    target.DrawRoundedRectangle(
                        &swatch_rect,
                        brush,
                        scale.max(1.0),
                        None::<&ID2D1StrokeStyle>,
                    );
                }
            }
            let label_left = x + (ITEM_PADDING_X_DIP + LEADING_COLUMN_DIP) * scale;
            let label_right =
                (x + w - (ITEM_PADDING_X_DIP + TRAILING_COLUMN_DIP) * scale).max(label_left + 1.0);
            set_brush_color(brush, text);
            let label_rect = D2D_RECT_F {
                left: label_left,
                top: y,
                right: label_right,
                bottom: y + h,
            };
            draw_text(target, entry.label, &formats.text, &label_rect, brush);

            let trailing_left = x + w - (ITEM_PADDING_X_DIP + TRAILING_COLUMN_DIP) * scale;
            let trailing_right = x + w - ITEM_PADDING_X_DIP * scale;
            let icon_rect = D2D_RECT_F {
                left: trailing_left,
                top: y,
                right: trailing_right,
                bottom: y + h,
            };
            if matches!(entry.kind, MenuEntryKind::Submenu) {
                set_brush_color(brush, muted);
                draw_glyph(
                    target,
                    GLYPH_CHEVRON_RIGHT,
                    &formats.icon,
                    &icon_rect,
                    brush,
                );
            } else if entry.checked {
                set_brush_color(brush, accent_color);
                draw_glyph(target, GLYPH_CHECK, &formats.icon, &icon_rect, brush);
            }
        }
        Ok(())
    }
}

impl Drop for MenuSurface {
    fn drop(&mut self) {
        // SAFETY: the menu window belongs to the overlay thread; guard against
        // an already-destroyed handle.
        unsafe {
            if IsWindow(Some(self.hwnd)).as_bool() {
                let _ = DestroyWindow(self.hwnd);
            }
        }
    }
}

pub(crate) struct OverlayMenu {
    main: MenuSurface,
    submenu: Option<MenuSurface>,
    submenu_anchor: Option<usize>,
    submenu_entries: Vec<MenuEntry>,
    app_ptr: *const c_void,
    hinstance: HINSTANCE,
    appearance: MenuAppearance,
    activated: bool,
    keyboard_submenu: bool,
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

    /// Shows and activates the main menu. Called after the menu is stored in
    /// `OverlayApp` so synchronous activation/paint messages can find it.
    pub(crate) fn show(&mut self) {
        self.main.show(true);
    }

    pub(crate) fn render(
        &mut self,
        hwnd: HWND,
        factory: &ID2D1Factory,
        write_factory: &IDWriteFactory,
    ) -> anyhow::Result<()> {
        let dark = self.appearance.dark;
        let accent = self.appearance.accent;
        if hwnd == self.main.hwnd {
            self.main.render(factory, write_factory, dark, accent)
        } else if let Some(submenu) = self.submenu.as_mut() {
            if submenu.hwnd == hwnd {
                submenu.render(factory, write_factory, dark, accent)
            } else {
                Ok(())
            }
        } else {
            Ok(())
        }
    }

    pub(crate) fn pointer_moved(&mut self, hwnd: HWND, x: i32, y: i32) {
        if hwnd == self.main.hwnd {
            let row = self.main.item_at(x, y);
            if row != self.main.hover {
                self.main.hover = row;
                self.main.invalidate();
            }
            self.keyboard_submenu = false;
            match row {
                Some(index)
                    if self
                        .main
                        .entries
                        .get(index)
                        .is_some_and(|entry| matches!(entry.kind, MenuEntryKind::Submenu)) =>
                {
                    if self.submenu_anchor != Some(index) || self.submenu.is_none() {
                        self.open_submenu(index);
                    }
                }
                Some(_) if self.submenu.is_some() => {
                    self.submenu = None;
                    self.submenu_anchor = None;
                }
                Some(_) | None => {}
            }
            return;
        }
        let mut in_submenu = false;
        if let Some(submenu) = self.submenu.as_mut() {
            if submenu.hwnd == hwnd {
                in_submenu = true;
                let row = submenu.item_at(x, y);
                if row != submenu.hover {
                    submenu.hover = row;
                    submenu.invalidate();
                }
            }
        }
        if in_submenu {
            self.keyboard_submenu = true;
        }
    }

    pub(crate) fn click(&mut self, hwnd: HWND, x: i32, y: i32) -> MenuClickResult {
        if hwnd == self.main.hwnd {
            let Some(row) = self.main.item_at(x, y) else {
                return MenuClickResult::Dismiss;
            };
            let Some(entry) = self.main.entries.get(row) else {
                return MenuClickResult::Dismiss;
            };
            match entry.kind {
                MenuEntryKind::Action(action) => MenuClickResult::Execute(action),
                MenuEntryKind::Submenu => {
                    if self.submenu_anchor != Some(row) || self.submenu.is_none() {
                        self.open_submenu(row);
                    }
                    self.keyboard_submenu = true;
                    MenuClickResult::None
                }
                MenuEntryKind::Separator => MenuClickResult::None,
            }
        } else if let Some(submenu) = self.submenu.as_ref().filter(|submenu| submenu.hwnd == hwnd) {
            match submenu
                .item_at(x, y)
                .and_then(|row| submenu.entries.get(row))
            {
                Some(MenuEntry {
                    kind: MenuEntryKind::Action(action),
                    ..
                }) => MenuClickResult::Execute(*action),
                Some(_) => MenuClickResult::None,
                None => MenuClickResult::Dismiss,
            }
        } else {
            MenuClickResult::Dismiss
        }
    }

    pub(crate) fn key(&mut self, hwnd: HWND, vk: u32) -> MenuClickResult {
        if vk == u32::from(VK_ESCAPE.0) {
            return MenuClickResult::Dismiss;
        }
        if vk == u32::from(VK_UP.0) {
            self.move_selection(-1);
        } else if vk == u32::from(VK_DOWN.0) {
            self.move_selection(1);
        } else if vk == u32::from(VK_RIGHT.0) {
            if hwnd == self.main.hwnd {
                if let Some(row) = self.main.hover {
                    let is_submenu = self
                        .main
                        .entries
                        .get(row)
                        .is_some_and(|entry| matches!(entry.kind, MenuEntryKind::Submenu));
                    if is_submenu {
                        if self.submenu_anchor != Some(row) || self.submenu.is_none() {
                            self.open_submenu(row);
                        }
                        self.keyboard_submenu = true;
                    }
                }
            }
        } else if vk == u32::from(VK_LEFT.0) {
            if self.submenu.is_some() {
                self.submenu = None;
                self.submenu_anchor = None;
            }
            self.keyboard_submenu = false;
        } else if vk == u32::from(VK_RETURN.0) {
            return self.activate_selection();
        }
        MenuClickResult::None
    }

    pub(crate) fn activation_changed(&mut self, hwnd: HWND, active: bool) -> bool {
        if hwnd != self.main.hwnd {
            return false;
        }
        if active {
            self.activated = true;
            false
        } else {
            self.activated
        }
    }

    pub(crate) fn is_submenu(&self, hwnd: HWND) -> bool {
        self.submenu
            .as_ref()
            .is_some_and(|submenu| submenu.hwnd == hwnd)
    }

    pub(crate) fn windows_alive(&self) -> bool {
        // SAFETY: IsWindow accepts any handle and returns false for destroyed ones.
        let main = unsafe { IsWindow(Some(self.main.hwnd)) }.as_bool();
        // SAFETY: same as above.
        main && self
            .submenu
            .as_ref()
            .is_none_or(|submenu| unsafe { IsWindow(Some(submenu.hwnd)) }.as_bool())
    }

    pub(crate) fn set_dark(&mut self, dark: bool) {
        if self.appearance.dark == dark {
            return;
        }
        self.appearance.dark = dark;
        apply_menu_dwm_attributes(self.main.hwnd, dark);
        self.main.invalidate();
        if let Some(submenu) = self.submenu.as_ref() {
            apply_menu_dwm_attributes(submenu.hwnd, dark);
            submenu.invalidate();
        }
    }

    fn open_submenu(&mut self, row_index: usize) {
        let Some(anchor) = self.main.row_rect_screen(row_index) else {
            return;
        };
        self.submenu = None;
        self.submenu_anchor = None;
        let scale = self.appearance.scale.max(0.5);
        let layout = MenuLayout::build(&self.submenu_entries, scale, SUBMENU_MIN_WIDTH_DIP);
        let rect = place_submenu_menu(
            self.main.rect,
            anchor,
            &layout,
            self.appearance.work_area,
            scale,
        );
        let surface = MenuSurface::create(
            self.hinstance,
            self.app_ptr,
            MenuSurfaceInit {
                entries: self.submenu_entries.clone(),
                layout,
                rect,
                scale,
            },
            true,
            self.appearance.dark,
        );
        match surface {
            Ok(surface) => {
                self.submenu = Some(surface);
                self.submenu_anchor = Some(row_index);
                if let Some(submenu) = self.submenu.as_ref() {
                    submenu.show(false);
                }
            }
            Err(error) => {
                tracing::warn!(%error, "tab overlay: cannot create context submenu");
            }
        }
    }

    fn move_selection(&mut self, delta: isize) {
        if self.keyboard_submenu {
            if let Some(submenu) = self.submenu.as_mut() {
                let next = submenu.layout.next_item(submenu.hover, delta);
                if next != submenu.hover {
                    submenu.hover = next;
                    submenu.invalidate();
                }
                return;
            }
            self.keyboard_submenu = false;
        }
        let next = self.main.layout.next_item(self.main.hover, delta);
        if next != self.main.hover {
            self.main.hover = next;
            self.main.invalidate();
        }
        if let Some(row) = next {
            let is_submenu = self
                .main
                .entries
                .get(row)
                .is_some_and(|entry| matches!(entry.kind, MenuEntryKind::Submenu));
            if is_submenu {
                if self.submenu_anchor != Some(row) || self.submenu.is_none() {
                    self.open_submenu(row);
                }
            } else if self.submenu.is_some() {
                self.submenu = None;
                self.submenu_anchor = None;
            }
        }
    }

    fn activate_selection(&mut self) -> MenuClickResult {
        if self.keyboard_submenu {
            if let Some(submenu) = self.submenu.as_ref() {
                if let Some(entry) = submenu.hover.and_then(|row| submenu.entries.get(row)) {
                    if let MenuEntryKind::Action(action) = entry.kind {
                        return MenuClickResult::Execute(action);
                    }
                }
                return MenuClickResult::None;
            }
            self.keyboard_submenu = false;
        }
        if let Some(entry) = self.main.hover.and_then(|row| self.main.entries.get(row)) {
            match entry.kind {
                MenuEntryKind::Action(action) => return MenuClickResult::Execute(action),
                MenuEntryKind::Submenu => {
                    if let Some(row) = self.main.hover {
                        if self.submenu_anchor != Some(row) || self.submenu.is_none() {
                            self.open_submenu(row);
                        }
                        self.keyboard_submenu = true;
                    }
                }
                MenuEntryKind::Separator => {}
            }
        }
        MenuClickResult::None
    }
}

fn create_text_format(
    factory: &IDWriteFactory,
    family: &str,
    fallback: Option<&str>,
    size: f32,
    weight: DWRITE_FONT_WEIGHT,
    alignment: DWRITE_TEXT_ALIGNMENT,
) -> anyhow::Result<IDWriteTextFormat> {
    let locale = win::wide("en-US");
    let format = match create_format_with_family(factory, family, size, weight, &locale) {
        Ok(format) => format,
        Err(_) if fallback.is_some() => {
            let fallback = fallback.unwrap_or("Segoe UI");
            create_format_with_family(factory, fallback, size, weight, &locale)?
        }
        Err(error) => return Err(error.into()),
    };
    // SAFETY: `format` is a live interface; the setters copy their arguments.
    unsafe {
        format.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP)?;
        format.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER)?;
        format.SetTextAlignment(alignment)?;
    }
    Ok(format)
}

fn create_format_with_family(
    factory: &IDWriteFactory,
    family: &str,
    size: f32,
    weight: DWRITE_FONT_WEIGHT,
    locale: &[u16],
) -> windows::core::Result<IDWriteTextFormat> {
    let family = win::wide(family);
    // SAFETY: the wide strings outlive the call; the factory creates a new format object.
    unsafe {
        factory.CreateTextFormat(
            PCWSTR(family.as_ptr()),
            None::<&IDWriteFontCollection>,
            weight,
            DWRITE_FONT_STYLE_NORMAL,
            DWRITE_FONT_STRETCH_NORMAL,
            size,
            PCWSTR(locale.as_ptr()),
        )
    }
}

fn draw_text(
    target: &ID2D1HwndRenderTarget,
    text: &str,
    format: &IDWriteTextFormat,
    rect: &D2D_RECT_F,
    brush: &ID2D1SolidColorBrush,
) {
    let mut stack = [0u16; 128];
    let heap;
    let buffer: &[u16] = if text.len() <= stack.len() {
        let mut len = 0;
        for (slot, unit) in stack.iter_mut().zip(text.encode_utf16()) {
            *slot = unit;
            len += 1;
        }
        &stack[..len]
    } else {
        heap = text.encode_utf16().collect::<Vec<u16>>();
        &heap
    };
    // SAFETY: all references are valid for the call; DrawText draws synchronously.
    unsafe {
        target.DrawText(
            buffer,
            format,
            rect,
            brush,
            D2D1_DRAW_TEXT_OPTIONS_CLIP,
            DWRITE_MEASURING_MODE_NATURAL,
        );
    }
}

fn draw_glyph(
    target: &ID2D1HwndRenderTarget,
    glyph: char,
    format: &IDWriteTextFormat,
    rect: &D2D_RECT_F,
    brush: &ID2D1SolidColorBrush,
) {
    let mut buffer = [0u16; 2];
    let encoded = glyph.encode_utf16(&mut buffer);
    // SAFETY: all references are valid for the call; DrawText draws synchronously.
    unsafe {
        target.DrawText(
            encoded,
            format,
            rect,
            brush,
            D2D1_DRAW_TEXT_OPTIONS_CLIP,
            DWRITE_MEASURING_MODE_NATURAL,
        );
    }
}

fn round_rect(x: f32, y: f32, w: f32, h: f32, radius: f32) -> D2D1_ROUNDED_RECT {
    let radius = radius.max(0.0);
    D2D1_ROUNDED_RECT {
        rect: D2D_RECT_F {
            left: x,
            top: y,
            right: x + w,
            bottom: y + h,
        },
        radiusX: radius,
        radiusY: radius,
    }
}

fn set_brush_color(brush: &ID2D1SolidColorBrush, color: D2D1_COLOR_F) {
    // SAFETY: `color` is a valid stack value copied by Direct2D.
    unsafe {
        brush.SetColor(&color);
    }
}

fn solid(
    target: &ID2D1HwndRenderTarget,
    color: D2D1_COLOR_F,
) -> windows::core::Result<ID2D1SolidColorBrush> {
    // SAFETY: the target is live and `color` is a valid stack value copied by Direct2D.
    unsafe { target.CreateSolidColorBrush(&color, None) }
}

fn rgb(r: f32, g: f32, b: f32) -> D2D1_COLOR_F {
    D2D1_COLOR_F { r, g, b, a: 1.0 }
}

fn rgba(r: f32, g: f32, b: f32, a: f32) -> D2D1_COLOR_F {
    D2D1_COLOR_F { r, g, b, a }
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
