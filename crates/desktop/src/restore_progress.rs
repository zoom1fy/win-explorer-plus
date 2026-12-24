//! Non-activating restore-progress toast.
//!
//! A small topmost `WS_POPUP` window (`WxpRestoreProgress`) placed in the
//! bottom-right corner of the primary monitor work area while a restore runs.
//! It never activates or steals focus (`WS_EX_NOACTIVATE`,
//! `WM_MOUSEACTIVATE = MA_NOACTIVATE`) and is painted with Direct2D/DirectWrite
//! in the same dark/light visual language as the settings window and palette:
//! a title, a single-line detail with ellipsis, and a rounded progress bar
//! (accent, or red on failure). The worker thread posts
//! `RestoreProgressEvent` values through `WM_APP_RESTORE_PROGRESS`; a single
//! auto-hide timer hides the toast shortly after the final state.

use std::ffi::c_void;
use std::mem::size_of;

use anyhow::{Context, anyhow};
use windows::Win32::Foundation::{
    ERROR_CLASS_ALREADY_EXISTS, GetLastError, HINSTANCE, HWND, LPARAM, LRESULT, RECT, WPARAM,
};
use windows::Win32::Graphics::Direct2D::Common::{
    D2D_RECT_F, D2D_SIZE_U, D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_COLOR_F, D2D1_PIXEL_FORMAT,
};
use windows::Win32::Graphics::Direct2D::{
    D2D1_DRAW_TEXT_OPTIONS_CLIP, D2D1_FACTORY_TYPE_SINGLE_THREADED, D2D1_FEATURE_LEVEL_DEFAULT,
    D2D1_HWND_RENDER_TARGET_PROPERTIES, D2D1_PRESENT_OPTIONS_NONE, D2D1_RENDER_TARGET_PROPERTIES,
    D2D1_RENDER_TARGET_TYPE_SOFTWARE, D2D1_RENDER_TARGET_USAGE_NONE, D2D1_ROUNDED_RECT,
    D2D1CreateFactory, ID2D1Factory, ID2D1HwndRenderTarget, ID2D1SolidColorBrush, ID2D1StrokeStyle,
};
use windows::Win32::Graphics::DirectWrite::{
    DWRITE_FACTORY_TYPE_SHARED, DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_NORMAL,
    DWRITE_FONT_WEIGHT, DWRITE_FONT_WEIGHT_NORMAL, DWRITE_FONT_WEIGHT_SEMI_BOLD,
    DWRITE_MEASURING_MODE_NATURAL, DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
    DWRITE_TEXT_ALIGNMENT_LEADING, DWRITE_TRIMMING, DWRITE_TRIMMING_GRANULARITY_CHARACTER,
    DWRITE_WORD_WRAPPING_NO_WRAP, DWriteCreateFactory, IDWriteFactory, IDWriteFontCollection,
    IDWriteInlineObject, IDWriteTextFormat,
};
use windows::Win32::Graphics::Dwm::{
    DWMSBT_TRANSIENTWINDOW, DWMWA_SYSTEMBACKDROP_TYPE, DWMWA_USE_IMMERSIVE_DARK_MODE,
    DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND, DwmExtendFrameIntoClientArea,
    DwmGetColorizationColor, DwmSetWindowAttribute,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Gdi::{BeginPaint, EndPaint, InvalidateRect, PAINTSTRUCT};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Controls::MARGINS;
use windows::Win32::UI::HiDpi::GetDpiForSystem;
use windows::Win32::UI::WindowsAndMessaging::{
    CREATESTRUCTW, CreateWindowExW, DefWindowProcW, DestroyWindow, GWLP_USERDATA, GetClientRect,
    GetSystemMetrics, GetWindowLongPtrW, HTCLIENT, IDC_ARROW, KillTimer, LoadCursorW,
    MA_NOACTIVATE, PostMessageW, RegisterClassExW, SM_CXSCREEN, SM_CYSCREEN, SPI_GETWORKAREA,
    SW_HIDE, SWP_NOACTIVATE, SWP_NOZORDER, SWP_SHOWWINDOW, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS,
    SetTimer, SetWindowLongPtrW, SetWindowPos, ShowWindow, SystemParametersInfoW, WM_CLOSE,
    WM_DPICHANGED, WM_ERASEBKGND, WM_MOUSEACTIVATE, WM_NCCALCSIZE, WM_NCCREATE, WM_NCHITTEST,
    WM_PAINT, WM_TIMER, WNDCLASSEXW, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};
use windows::core::{BOOL, PCWSTR};

use crate::app::App;
use crate::messages::WM_APP_RESTORE_PROGRESS;
use crate::palette::system_uses_dark_theme;
use crate::win;

const PROGRESS_CLASS: &str = "WxpRestoreProgress";
const PROGRESS_TITLE: &str = "WinExplorer+ Restore Progress";

const WIDTH_DIP: f32 = 360.0;
const HEIGHT_DIP: f32 = 92.0;
const MARGIN_DIP: f32 = 24.0;

const TIMER_HIDE: usize = 1;
const AUTO_HIDE_MS: u32 = 1800;

/// Worker-to-UI update delivered through `WM_APP_RESTORE_PROGRESS`.
#[derive(Debug)]
pub(crate) enum RestoreProgressEvent {
    /// Restore is in progress; `progress` is in `0.0..=1.0`.
    Update {
        title: String,
        detail: String,
        progress: f32,
    },
    /// Restore finished; the bar becomes full and turns red when `warning`.
    Finished {
        title: String,
        detail: String,
        warning: bool,
    },
}

impl RestoreProgressEvent {
    /// Posts this event to `hwnd_raw` (the tray window), reclaiming the boxed
    /// payload if the post fails.
    pub(crate) fn post(self, hwnd_raw: isize) {
        let raw = Box::into_raw(Box::new(self));
        // SAFETY: ownership of the boxed payload moves to the window procedure via
        // WM_APP_RESTORE_PROGRESS and is reclaimed there; on failure we reclaim it here.
        let posted = unsafe {
            PostMessageW(
                Some(win::hwnd(hwnd_raw)),
                WM_APP_RESTORE_PROGRESS,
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

/// Clamps a raw progress fraction to `0.0..=1.0`.
pub(crate) fn clamp_progress(value: f32) -> f32 {
    if value.is_finite() {
        value.clamp(0.0, 1.0)
    } else {
        0.0
    }
}

/// Computes a progress fraction from completed and total counts.
///
/// A zero total yields `0.0` (never `NaN`), and overshoot is clamped to `1.0`.
pub(crate) fn progress_fraction(done: usize, total: usize) -> f32 {
    if total == 0 {
        return 0.0;
    }
    clamp_progress(done as f32 / total as f32)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct WorkArea {
    left: i32,
    top: i32,
    right: i32,
    bottom: i32,
}

/// Places a `width x height` toast in the bottom-right of `work`, `margin`
/// pixels from the edges, clamped so it always stays inside `work` even when
/// the work area is smaller than the toast.
fn place_toast(work: WorkArea, width: i32, height: i32, margin: i32) -> (i32, i32) {
    let width = width.max(1);
    let height = height.max(1);
    let margin = margin.max(0);
    let max_x = (work.right - width).max(work.left);
    let max_y = (work.bottom - height).max(work.top);
    let x = (work.right - width - margin).clamp(work.left, max_x);
    let y = (work.bottom - height - margin).clamp(work.top, max_y);
    (x, y)
}

struct Formats {
    title: IDWriteTextFormat,
    detail: IDWriteTextFormat,
}

struct Brushes {
    shape: ID2D1SolidColorBrush,
    text: ID2D1SolidColorBrush,
}

struct Theme {
    text: D2D1_COLOR_F,
    secondary: D2D1_COLOR_F,
    card: D2D1_COLOR_F,
    border: D2D1_COLOR_F,
    track: D2D1_COLOR_F,
    accent: D2D1_COLOR_F,
    warning: D2D1_COLOR_F,
}

impl Theme {
    fn new(dark: bool, accent: (f32, f32, f32)) -> Self {
        if dark {
            Self {
                text: rgba(1.0, 1.0, 1.0, 0.97),
                secondary: rgba(1.0, 1.0, 1.0, 0.68),
                card: rgba(1.0, 1.0, 1.0, 0.06),
                border: rgba(1.0, 1.0, 1.0, 0.11),
                track: rgba(1.0, 1.0, 1.0, 0.16),
                accent: rgb(accent.0, accent.1, accent.2),
                warning: rgb(0.88, 0.26, 0.21),
            }
        } else {
            Self {
                text: rgba(0.09, 0.09, 0.09, 0.95),
                secondary: rgba(0.20, 0.20, 0.20, 0.72),
                card: rgba(1.0, 1.0, 1.0, 0.58),
                border: rgba(0.0, 0.0, 0.0, 0.09),
                track: rgba(0.0, 0.0, 0.0, 0.16),
                accent: rgb(accent.0, accent.1, accent.2),
                warning: rgb(0.86, 0.24, 0.20),
            }
        }
    }
}

#[derive(Clone, Copy, Debug)]
struct RectF {
    x: f32,
    y: f32,
    w: f32,
    h: f32,
}

/// Borderless non-activating toast window and its Direct2D resources.
pub(crate) struct RestoreProgressWindow {
    pub hwnd: HWND,
    factory: ID2D1Factory,
    write_factory: IDWriteFactory,
    target: Option<ID2D1HwndRenderTarget>,
    target_size: (u32, u32),
    formats: Option<Formats>,
    brushes: Option<Brushes>,
    title: String,
    detail: String,
    progress: f32,
    warning: bool,
    finished: bool,
    dark: bool,
    accent: (f32, f32, f32),
    scale: f32,
    timer_active: bool,
}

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

    /// Updates the toast text/progress and shows it without activating it.
    pub(crate) fn update(&mut self, title: &str, detail: &str, progress: f32) {
        self.stop_timer();
        self.title.clear();
        self.title.push_str(title);
        self.detail.clear();
        self.detail.push_str(detail);
        self.progress = clamp_progress(progress);
        self.warning = false;
        self.finished = false;
        self.show_no_activate();
    }

    /// Shows the final result with a full bar (red when `warning`) and starts
    /// the one-shot auto-hide timer.
    pub(crate) fn finish(&mut self, title: &str, detail: &str, warning: bool) {
        self.stop_timer();
        self.title.clear();
        self.title.push_str(title);
        self.detail.clear();
        self.detail.push_str(detail);
        self.progress = 1.0;
        self.warning = warning;
        self.finished = true;
        self.show_no_activate();
        // SAFETY: installs a timer on our own window; WM_TIMER hides the toast.
        let id = unsafe { SetTimer(Some(self.hwnd), TIMER_HIDE, AUTO_HIDE_MS, None) };
        self.timer_active = id != 0;
        if !self.timer_active {
            tracing::warn!("failed to start the restore-progress auto-hide timer");
        }
    }

    /// Hides the toast and cancels any pending auto-hide timer.
    pub(crate) fn hide(&mut self) {
        self.stop_timer();
        // SAFETY: hides our own window without touching focus.
        let _ = unsafe { ShowWindow(self.hwnd, SW_HIDE) };
    }

    /// Updates the DPI scale, font formats and window placement.
    pub(crate) fn set_dpi(&mut self, dpi: u32) {
        let dpi = dpi.max(96);
        let scale = dpi as f32 / 96.0;
        if (scale - self.scale).abs() < f32::EPSILON {
            return;
        }
        self.scale = scale;
        self.formats = None;
        self.position_window();
        self.invalidate();
    }

    fn stop_timer(&mut self) {
        if self.timer_active {
            // SAFETY: kills the timer installed on our own window.
            unsafe {
                let _ = KillTimer(Some(self.hwnd), TIMER_HIDE);
            }
            self.timer_active = false;
        }
    }

    fn show_no_activate(&mut self) {
        self.refresh_theme();
        let (x, y, width, height) = self.placement();
        // SAFETY: positions and shows our own topmost popup without activating it.
        unsafe {
            let _ = SetWindowPos(
                self.hwnd,
                None,
                x,
                y,
                width,
                height,
                SWP_NOZORDER | SWP_NOACTIVATE | SWP_SHOWWINDOW,
            );
        }
        self.invalidate();
    }

    fn position_window(&mut self) {
        let (x, y, width, height) = self.placement();
        // SAFETY: repositions our own window without activating or changing Z-order.
        unsafe {
            let _ = SetWindowPos(
                self.hwnd,
                None,
                x,
                y,
                width,
                height,
                SWP_NOZORDER | SWP_NOACTIVATE,
            );
        }
    }

    fn placement(&self) -> (i32, i32, i32, i32) {
        let width = (WIDTH_DIP * self.scale).round().max(1.0) as i32;
        let height = (HEIGHT_DIP * self.scale).round().max(1.0) as i32;
        let margin = (MARGIN_DIP * self.scale).round().max(0.0) as i32;
        let (x, y) = place_toast(primary_work_area(), width, height, margin);
        (x, y, width, height)
    }

    fn refresh_theme(&mut self) {
        let dark = system_uses_dark_theme();
        let accent = accent_color();
        if dark != self.dark || accent != self.accent {
            self.dark = dark;
            self.accent = accent;
            apply_dwm_attributes(self.hwnd, dark);
        }
    }

    fn invalidate(&self) {
        // SAFETY: asks the system to repaint our own window.
        let _ = unsafe { InvalidateRect(Some(self.hwnd), None, false) };
    }

    fn create_target(&mut self) -> anyhow::Result<()> {
        let mut rect = RECT::default();
        // SAFETY: valid window handle and out pointer.
        unsafe { GetClientRect(self.hwnd, &mut rect) }
            .context("GetClientRect(restore progress)")?;
        let size = D2D_SIZE_U {
            width: (rect.right - rect.left).max(1) as u32,
            height: (rect.bottom - rect.top).max(1) as u32,
        };
        let rt_props = D2D1_RENDER_TARGET_PROPERTIES {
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
        // SAFETY: the window is alive and both property structs are fully initialized.
        let target = unsafe { self.factory.CreateHwndRenderTarget(&rt_props, &hwnd_props) }
            .context("CreateHwndRenderTarget(restore progress)")?;
        self.target = Some(target);
        self.target_size = (size.width, size.height);
        self.brushes = None;
        Ok(())
    }

    /// Paints the toast into its client area. Safe to call from `WM_PAINT`.
    pub(crate) fn render(&mut self) {
        if let Err(error) = self.render_inner() {
            tracing::debug!(%error, "restore progress: render failed; recreating target");
            self.target = None;
            self.brushes = None;
            self.target_size = (0, 0);
            self.invalidate();
        }
    }

    fn render_inner(&mut self) -> anyhow::Result<()> {
        if self.target.is_none() {
            self.create_target()?;
        }
        let Some(target) = self.target.clone() else {
            return Ok(());
        };
        let mut rect = RECT::default();
        // SAFETY: valid window handle and out pointer.
        unsafe { GetClientRect(self.hwnd, &mut rect) }
            .context("GetClientRect(restore progress)")?;
        let width = (rect.right - rect.left).max(1) as u32;
        let height = (rect.bottom - rect.top).max(1) as u32;
        if (width, height) != self.target_size {
            let size = D2D_SIZE_U { width, height };
            // SAFETY: resizes the render target to the current client area.
            if unsafe { target.Resize(&size) }.is_ok() {
                self.target_size = (width, height);
            } else {
                self.target = None;
                self.brushes = None;
                return Ok(());
            }
        }
        if self.formats.is_none() {
            self.formats = create_formats(&self.write_factory, self.scale).ok();
        }
        if self.brushes.is_none() {
            let base = rgba(1.0, 1.0, 1.0, 1.0);
            // SAFETY: creates solid brushes on our live render target.
            let brushes = (|| -> windows::core::Result<Brushes> {
                Ok(Brushes {
                    shape: unsafe { target.CreateSolidColorBrush(&base, None) }?,
                    text: unsafe { target.CreateSolidColorBrush(&base, None) }?,
                })
            })();
            self.brushes = Some(brushes?);
        }
        let Some(formats) = self.formats.as_ref() else {
            return Ok(());
        };
        let Some(brushes) = self.brushes.as_ref() else {
            return Ok(());
        };
        let theme = Theme::new(self.dark, self.accent);
        // SAFETY: BeginDraw/Clear/EndDraw are paired on our own render target.
        unsafe {
            target.BeginDraw();
            target.Clear(Some(&rgba(0.0, 0.0, 0.0, 0.0)));
        }
        let result = self.draw(
            &target,
            formats,
            brushes,
            &theme,
            width as f32,
            height as f32,
        );
        // SAFETY: pairs with BeginDraw above.
        let end = unsafe { target.EndDraw(None, None) };
        result.and(end).map_err(Into::into)
    }

    fn draw(
        &self,
        target: &ID2D1HwndRenderTarget,
        formats: &Formats,
        brushes: &Brushes,
        theme: &Theme,
        width: f32,
        height: f32,
    ) -> windows::core::Result<()> {
        let scale = self.scale;
        let card = RectF {
            x: 0.5 * scale,
            y: 0.5 * scale,
            w: (width - scale).max(1.0),
            h: (height - scale).max(1.0),
        };
        let radius = 10.0 * scale;
        fill_round(target, &brushes.shape, card, radius, theme.card, 1.0);
        stroke_round(
            target,
            &brushes.shape,
            card,
            radius,
            theme.border,
            1.0 * scale,
        );

        let text_left = 18.0 * scale;
        let text_right = (width - 18.0 * scale).max(text_left + 1.0);
        set_brush_color(&brushes.text, theme.text);
        draw_text(
            target,
            &self.title,
            &formats.title,
            &D2D_RECT_F {
                left: text_left,
                top: 12.0 * scale,
                right: text_right,
                bottom: 37.0 * scale,
            },
            &brushes.text,
        );
        set_brush_color(&brushes.text, theme.secondary);
        draw_text(
            target,
            &self.detail,
            &formats.detail,
            &D2D_RECT_F {
                left: text_left,
                top: 37.0 * scale,
                right: text_right,
                bottom: 61.0 * scale,
            },
            &brushes.text,
        );

        let track_h = 6.0 * scale;
        let track = RectF {
            x: text_left,
            y: (height - 14.0 * scale - track_h).max(0.0),
            w: (width - 2.0 * text_left).max(1.0),
            h: track_h,
        };
        let track_radius = track_h / 2.0;
        fill_round(
            target,
            &brushes.shape,
            track,
            track_radius,
            theme.track,
            1.0,
        );
        let progress = if self.finished {
            1.0
        } else {
            clamp_progress(self.progress)
        };
        let fill_width = track.w * progress;
        if fill_width > 0.0 {
            let fill = RectF {
                x: track.x,
                y: track.y,
                w: fill_width,
                h: track.h,
            };
            let fill_radius = track_radius.min(fill_width / 2.0).max(0.0);
            let color = if self.warning {
                theme.warning
            } else {
                theme.accent
            };
            fill_round(target, &brushes.shape, fill, fill_radius, color, 1.0);
        }
        Ok(())
    }

    /// Destroys the window and releases Direct2D resources.
    pub(crate) fn destroy(mut self) {
        self.stop_timer();
        self.target = None;
        self.brushes = None;
        self.formats = None;
        // SAFETY: `self.hwnd` is the window created in `create` and not destroyed yet.
        unsafe {
            let _ = DestroyWindow(self.hwnd);
        }
    }
}

fn primary_work_area() -> WorkArea {
    let mut rect = RECT::default();
    // SAFETY: SPI_GETWORKAREA writes the primary monitor work area into `rect`.
    let ok = unsafe {
        SystemParametersInfoW(
            SPI_GETWORKAREA,
            0,
            Some(&mut rect as *mut RECT as *mut c_void),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        )
    }
    .is_ok();
    if ok && rect.right > rect.left && rect.bottom > rect.top {
        return WorkArea {
            left: rect.left,
            top: rect.top,
            right: rect.right,
            bottom: rect.bottom,
        };
    }
    // SAFETY: reads primary screen metrics as a fallback.
    let (width, height) = unsafe { (GetSystemMetrics(SM_CXSCREEN), GetSystemMetrics(SM_CYSCREEN)) };
    WorkArea {
        left: 0,
        top: 0,
        right: width.max(1),
        bottom: height.max(1),
    }
}

fn create_formats(factory: &IDWriteFactory, scale: f32) -> anyhow::Result<Formats> {
    Ok(Formats {
        title: create_format(
            factory,
            "Segoe UI Variable Text",
            "Segoe UI",
            14.5 * scale,
            DWRITE_FONT_WEIGHT_SEMI_BOLD,
        )?,
        detail: create_format(
            factory,
            "Segoe UI Variable Text",
            "Segoe UI",
            12.0 * scale,
            DWRITE_FONT_WEIGHT_NORMAL,
        )?,
    })
}

fn create_format(
    factory: &IDWriteFactory,
    family: &str,
    fallback: &str,
    size: f32,
    weight: DWRITE_FONT_WEIGHT,
) -> anyhow::Result<IDWriteTextFormat> {
    let locale = win::wide("en-US");
    let format = match create_format_with_family(factory, family, size, weight, &locale) {
        Ok(format) => format,
        Err(_) => create_format_with_family(factory, fallback, size, weight, &locale)?,
    };
    // SAFETY: `format` is a live interface; setters copy their arguments.
    unsafe {
        format.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP)?;
        format.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER)?;
        format.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_LEADING)?;
        let sign: IDWriteInlineObject = factory.CreateEllipsisTrimmingSign(&format)?;
        let trimming = DWRITE_TRIMMING {
            granularity: DWRITE_TRIMMING_GRANULARITY_CHARACTER,
            delimiter: 0,
            delimiterCount: 0,
        };
        format.SetTrimming(&trimming, &sign)?;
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

fn fill_round(
    target: &ID2D1HwndRenderTarget,
    brush: &ID2D1SolidColorBrush,
    rect: RectF,
    radius: f32,
    color: D2D1_COLOR_F,
    opacity: f32,
) {
    set_brush_color(brush, color);
    set_brush_opacity(brush, opacity);
    let rounded = D2D1_ROUNDED_RECT {
        rect: rect_from(rect),
        radiusX: radius,
        radiusY: radius,
    };
    // SAFETY: brush and render target belong to this render pass.
    unsafe {
        target.FillRoundedRectangle(&rounded, brush);
    }
}

fn stroke_round(
    target: &ID2D1HwndRenderTarget,
    brush: &ID2D1SolidColorBrush,
    rect: RectF,
    radius: f32,
    color: D2D1_COLOR_F,
    stroke_width: f32,
) {
    set_brush_color(brush, color);
    set_brush_opacity(brush, 1.0);
    let rounded = D2D1_ROUNDED_RECT {
        rect: rect_from(rect),
        radiusX: radius,
        radiusY: radius,
    };
    // SAFETY: brush and render target belong to this render pass.
    unsafe {
        target.DrawRoundedRectangle(&rounded, brush, stroke_width, None::<&ID2D1StrokeStyle>);
    }
}

fn rect_from(rect: RectF) -> D2D_RECT_F {
    D2D_RECT_F {
        left: rect.x,
        top: rect.y,
        right: rect.x + rect.w,
        bottom: rect.y + rect.h,
    }
}

fn set_brush_color(brush: &ID2D1SolidColorBrush, color: D2D1_COLOR_F) {
    // SAFETY: `color` is a valid stack value copied by Direct2D.
    unsafe {
        brush.SetColor(&color);
    }
}

fn set_brush_opacity(brush: &ID2D1SolidColorBrush, opacity: f32) {
    // SAFETY: adjusts our private brush only.
    unsafe {
        brush.SetOpacity(opacity.clamp(0.0, 1.0));
    }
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

fn accent_color() -> (f32, f32, f32) {
    let mut colorization = 0u32;
    let mut opaque_blend = BOOL::default();
    // SAFETY: both out pointers are valid.
    let ok = unsafe { DwmGetColorizationColor(&mut colorization, &mut opaque_blend) }.is_ok();
    if ok {
        let red = ((colorization >> 16) & 0xFF) as f32 / 255.0;
        let green = ((colorization >> 8) & 0xFF) as f32 / 255.0;
        let blue = (colorization & 0xFF) as f32 / 255.0;
        (red, green, blue)
    } else {
        (0.0, 0.47, 0.83)
    }
}

fn rgb(r: f32, g: f32, b: f32) -> D2D1_COLOR_F {
    D2D1_COLOR_F { r, g, b, a: 1.0 }
}

fn rgba(r: f32, g: f32, b: f32, a: f32) -> D2D1_COLOR_F {
    D2D1_COLOR_F { r, g, b, a }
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn progress_fraction_clamps_and_handles_zero_total() {
        assert_eq!(progress_fraction(0, 0), 0.0);
        assert_eq!(progress_fraction(5, 0), 0.0);
        assert!(progress_fraction(0, 0).is_finite());
        assert_eq!(progress_fraction(0, 5), 0.0);
        assert!((progress_fraction(2, 5) - 0.4).abs() < 1e-6);
        assert_eq!(progress_fraction(5, 5), 1.0);
        assert_eq!(progress_fraction(9, 5), 1.0);
        assert_eq!(progress_fraction(usize::MAX, usize::MAX), 1.0);
        assert!((progress_fraction(usize::MAX, 1) - 1.0).abs() < 1e-6);
    }

    #[test]
    fn progress_clamp_handles_non_finite_values() {
        assert_eq!(clamp_progress(f32::NAN), 0.0);
        assert_eq!(clamp_progress(f32::INFINITY), 0.0);
        assert_eq!(clamp_progress(f32::NEG_INFINITY), 0.0);
        assert_eq!(clamp_progress(-0.5), 0.0);
        assert_eq!(clamp_progress(0.25), 0.25);
        assert_eq!(clamp_progress(2.0), 1.0);
    }

    #[test]
    fn toast_placement_is_bottom_right_with_margin() {
        let work = WorkArea {
            left: 0,
            top: 0,
            right: 1920,
            bottom: 1040,
        };
        assert_eq!(place_toast(work, 360, 92, 24), (1536, 924));
        let shifted = WorkArea {
            left: -1280,
            top: -100,
            right: 0,
            bottom: 900,
        };
        assert_eq!(place_toast(shifted, 360, 92, 24), (-384, 784));
    }

    #[test]
    fn toast_placement_clamps_to_small_work_area() {
        let work = WorkArea {
            left: 10,
            top: 20,
            right: 210,
            bottom: 100,
        };
        let (x, y) = place_toast(work, 360, 92, 24);
        assert_eq!((x, y), (10, 20));
        let narrow = WorkArea {
            left: 0,
            top: 0,
            right: 100,
            bottom: 500,
        };
        let (x, y) = place_toast(narrow, 360, 92, 90);
        assert_eq!(x, 0);
        assert_eq!(y, 500 - 92 - 90);
    }

    #[test]
    fn creates_hit_tests_and_destroys_the_progress_window() {
        let window = RestoreProgressWindow::create(std::ptr::null_mut()).expect("progress window");
        let hwnd = window.hwnd;
        assert!(unsafe { windows::Win32::UI::WindowsAndMessaging::IsWindow(Some(hwnd)) }.as_bool());

        let hit = unsafe {
            windows::Win32::UI::WindowsAndMessaging::SendMessageW(
                hwnd,
                windows::Win32::UI::WindowsAndMessaging::WM_NCHITTEST,
                Some(windows::Win32::Foundation::WPARAM(0)),
                Some(windows::Win32::Foundation::LPARAM(0)),
            )
        };
        assert_eq!(
            hit.0,
            windows::Win32::UI::WindowsAndMessaging::HTCLIENT as isize
        );
        let activate = unsafe {
            windows::Win32::UI::WindowsAndMessaging::SendMessageW(
                hwnd,
                windows::Win32::UI::WindowsAndMessaging::WM_MOUSEACTIVATE,
                Some(windows::Win32::Foundation::WPARAM(0)),
                Some(windows::Win32::Foundation::LPARAM(0)),
            )
        };
        assert_eq!(
            activate.0,
            windows::Win32::UI::WindowsAndMessaging::MA_NOACTIVATE as isize
        );
        let erase = unsafe {
            windows::Win32::UI::WindowsAndMessaging::SendMessageW(
                hwnd,
                windows::Win32::UI::WindowsAndMessaging::WM_ERASEBKGND,
                Some(windows::Win32::Foundation::WPARAM(0)),
                Some(windows::Win32::Foundation::LPARAM(0)),
            )
        };
        assert_eq!(erase.0, 1);

        window.destroy();
        assert!(
            !unsafe { windows::Win32::UI::WindowsAndMessaging::IsWindow(Some(hwnd)) }.as_bool()
        );
    }
}
