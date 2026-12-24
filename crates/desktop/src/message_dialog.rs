//! Custom modal confirmation and alert dialogs.
//!
//! These replace native `MessageBoxW` dialogs with the same borderless
//! Direct2D/DirectWrite visual language as the settings window and palette:
//! DWM rounded backdrop, themed cards/buttons, hover/focus states and
//! keyboard support (`Tab`, `Space`, `Enter`, `Esc`). Each `show_*` call runs
//! a small modal message loop, disables its owner while open, and returns
//! the user's choice. A native message box is kept only as a failure fallback.

use std::ffi::c_void;
use std::mem::size_of;

use anyhow::{Context, anyhow};
use windows::Win32::Foundation::{
    ERROR_CLASS_ALREADY_EXISTS, GetLastError, HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM,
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
    DWRITE_MEASURING_MODE_NATURAL, DWRITE_PARAGRAPH_ALIGNMENT, DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
    DWRITE_PARAGRAPH_ALIGNMENT_NEAR, DWRITE_TEXT_ALIGNMENT, DWRITE_TEXT_ALIGNMENT_CENTER,
    DWRITE_TEXT_ALIGNMENT_LEADING, DWRITE_TEXT_METRICS, DWRITE_TRIMMING,
    DWRITE_TRIMMING_GRANULARITY_CHARACTER, DWRITE_WORD_WRAPPING_NO_WRAP, DWRITE_WORD_WRAPPING_WRAP,
    DWriteCreateFactory, IDWriteFactory, IDWriteFontCollection, IDWriteInlineObject,
    IDWriteTextFormat,
};
use windows::Win32::Graphics::Dwm::{
    DWMSBT_TRANSIENTWINDOW, DWMWA_SYSTEMBACKDROP_TYPE, DWMWA_USE_IMMERSIVE_DARK_MODE,
    DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND, DwmExtendFrameIntoClientArea,
    DwmGetColorizationColor, DwmSetWindowAttribute,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Gdi::{
    BeginPaint, EndPaint, GetMonitorInfoW, InvalidateRect, MONITOR_DEFAULTTONEAREST, MONITORINFO,
    MonitorFromPoint, MonitorFromWindow, PAINTSTRUCT,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Controls::{MARGINS, WM_MOUSELEAVE};
use windows::Win32::UI::HiDpi::{GetDpiForSystem, GetDpiForWindow};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    EnableWindow, SetFocus, TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent, VK_ESCAPE, VK_RETURN,
    VK_SPACE, VK_TAB,
};
use windows::Win32::UI::WindowsAndMessaging::{
    BringWindowToTop, CREATESTRUCTW, CreateWindowExW, DefWindowProcW, DestroyWindow,
    DispatchMessageW, GWLP_USERDATA, GetClientRect, GetCursorPos, GetMessageW, GetSystemMetrics,
    GetWindowLongPtrW, GetWindowRect, HTCAPTION, HTCLIENT, IDC_ARROW, IsWindow, LoadCursorW,
    MB_ICONERROR, MB_ICONQUESTION, MB_OK, MB_SETFOREGROUND, MB_TOPMOST, MB_YESNO, MSG, MessageBoxW,
    PostQuitMessage, RegisterClassExW, SM_CXSCREEN, SM_CYSCREEN, SW_SHOW, SWP_NOACTIVATE,
    SWP_NOZORDER, SetForegroundWindow, SetWindowLongPtrW, SetWindowPos, TranslateMessage, WM_CLOSE,
    WM_DPICHANGED, WM_ERASEBKGND, WM_KEYDOWN, WM_LBUTTONUP, WM_MOUSEMOVE, WM_NCCALCSIZE,
    WM_NCCREATE, WM_NCHITTEST, WM_PAINT, WM_QUIT, WNDCLASSEXW, WS_EX_TOOLWINDOW, WS_EX_TOPMOST,
    WS_POPUP, WS_THICKFRAME,
};
use windows::core::{BOOL, PCWSTR};

use crate::palette::system_uses_dark_theme;
use crate::win;

const DIALOG_CLASS: &str = "WxpMessageDialog";
const WIDTH: f32 = 460.0;
const PADDING: f32 = 24.0;
const MESSAGE_TOP: f32 = 70.0;
const MESSAGE_WIDTH: f32 = WIDTH - PADDING * 2.0;
const BUTTON_WIDTH: f32 = 104.0;
const BUTTON_HEIGHT: f32 = 36.0;
const BUTTON_GAP: f32 = 10.0;
const CLOSE_RECT: RectF = RectF {
    x: WIDTH - PADDING - 32.0,
    y: 16.0,
    w: 32.0,
    h: 32.0,
};
const GLYPH_CLOSE: char = '\u{E8BB}';

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DialogKind {
    Confirm,
    Destructive,
    Error,
}

#[derive(Clone, Debug)]
pub struct DialogSpec {
    pub title: String,
    pub message: String,
    pub confirm_label: String,
    pub cancel_label: Option<String>,
    pub kind: DialogKind,
}

impl DialogSpec {
    pub fn confirm(title: &str, message: &str, confirm_label: &str, cancel_label: &str) -> Self {
        Self {
            title: title.to_owned(),
            message: message.to_owned(),
            confirm_label: confirm_label.to_owned(),
            cancel_label: Some(cancel_label.to_owned()),
            kind: DialogKind::Confirm,
        }
    }

    pub fn destructive(
        title: &str,
        message: &str,
        confirm_label: &str,
        cancel_label: &str,
    ) -> Self {
        Self {
            kind: DialogKind::Destructive,
            ..Self::confirm(title, message, confirm_label, cancel_label)
        }
    }

    pub fn error(title: &str, message: &str) -> Self {
        Self {
            title: title.to_owned(),
            message: message.to_owned(),
            confirm_label: "OK".to_owned(),
            cancel_label: None,
            kind: DialogKind::Error,
        }
    }
}

/// Shows a themed confirmation dialog and returns `true` for the primary action.
pub fn confirm(
    owner: Option<HWND>,
    title: &str,
    message: &str,
    confirm_label: &str,
    cancel_label: &str,
) -> bool {
    show(
        owner,
        &DialogSpec::confirm(title, message, confirm_label, cancel_label),
    )
}

/// Shows a destructive confirmation (red badge/button).
pub fn destructive_confirm(
    owner: Option<HWND>,
    title: &str,
    message: &str,
    confirm_label: &str,
    cancel_label: &str,
) -> bool {
    show(
        owner,
        &DialogSpec::destructive(title, message, confirm_label, cancel_label),
    )
}

/// Shows a themed error alert with an OK button.
pub fn error(owner: Option<HWND>, title: &str, message: &str) {
    let _ = show(owner, &DialogSpec::error(title, message));
}

fn show(owner: Option<HWND>, spec: &DialogSpec) -> bool {
    match DialogState::open(owner, spec) {
        Ok((state, hwnd)) => {
            if let Some(owner) = owner {
                // SAFETY: owner was checked as a live window; disabling it makes
                // this dialog modal over that owner like MessageBox.
                if unsafe { IsWindow(Some(owner)).as_bool() } {
                    let _ = unsafe { EnableWindow(owner, false) };
                }
            }
            // SAFETY: brings our freshly created dialog to the foreground.
            unsafe {
                let _ = windows::Win32::UI::WindowsAndMessaging::ShowWindow(hwnd, SW_SHOW);
                let _ = BringWindowToTop(hwnd);
                let _ = SetForegroundWindow(hwnd);
                let _ = SetFocus(Some(hwnd));
            }
            let mut message = MSG::default();
            loop {
                if state.done {
                    break;
                }
                // SAFETY: standard modal message pump for this thread's windows.
                let got = unsafe { GetMessageW(&mut message, None, 0, 0) };
                if got.0 == 0 {
                    if message.message == WM_QUIT {
                        // Preserve a quit requested while the dialog was open.
                        // SAFETY: re-posts the WM_QUIT to the thread queue.
                        unsafe {
                            PostQuitMessage(message.wParam.0 as i32);
                        }
                    }
                    break;
                }
                if got.0 == -1 {
                    break;
                }
                // SAFETY: message was filled by GetMessageW.
                unsafe {
                    let _ = TranslateMessage(&message);
                    DispatchMessageW(&message);
                }
            }
            if unsafe { IsWindow(Some(hwnd)).as_bool() } {
                // SAFETY: destroys the dialog if the message loop exited early.
                let _ = unsafe { DestroyWindow(hwnd) };
            }
            if let Some(owner) = owner {
                // SAFETY: re-enables the owner if it survived the dialog.
                if unsafe { IsWindow(Some(owner)).as_bool() } {
                    let _ = unsafe { EnableWindow(owner, true) };
                    let _ = unsafe { SetForegroundWindow(owner) };
                }
            }
            state.result
        }
        Err(error) => {
            tracing::warn!(%error, "message dialog unavailable; using native fallback");
            fallback_message_box(owner, spec)
        }
    }
}

fn fallback_message_box(owner: Option<HWND>, spec: &DialogSpec) -> bool {
    let text = format!("{}\n\n{}", spec.title, spec.message);
    let text_wide = win::wide(&text);
    let caption_wide = win::wide("WinExplorer+");
    let flags = match spec.cancel_label {
        Some(_) => MB_YESNO | MB_ICONQUESTION | MB_SETFOREGROUND | MB_TOPMOST,
        None => MB_OK | MB_ICONERROR | MB_SETFOREGROUND,
    };
    // SAFETY: valid owner handle (or None) and NUL-terminated strings alive here.
    let answer = unsafe {
        MessageBoxW(
            owner,
            PCWSTR(text_wide.as_ptr()),
            PCWSTR(caption_wide.as_ptr()),
            flags,
        )
    };
    answer.0 == 6 // IDYES
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Focus {
    Primary,
    Secondary,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Hit {
    Primary,
    Secondary,
    Close,
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct RectF {
    x: f32,
    y: f32,
    w: f32,
    h: f32,
}

impl RectF {
    fn contains(self, x: f32, y: f32) -> bool {
        x >= self.x && x < self.x + self.w && y >= self.y && y < self.y + self.h
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct DialogLayout {
    width: f32,
    height: f32,
    message_height: f32,
    primary: RectF,
    secondary: Option<RectF>,
}

impl DialogLayout {
    fn for_message(message_height: f32, has_secondary: bool) -> Self {
        let message_height = message_height.ceil().max(18.0);
        let buttons_top = MESSAGE_TOP + message_height + 22.0;
        let height = buttons_top + BUTTON_HEIGHT + 24.0;
        let primary = RectF {
            x: WIDTH - PADDING - BUTTON_WIDTH,
            y: buttons_top,
            w: BUTTON_WIDTH,
            h: BUTTON_HEIGHT,
        };
        let secondary = has_secondary.then_some(RectF {
            x: primary.x - BUTTON_GAP - BUTTON_WIDTH,
            y: buttons_top,
            w: BUTTON_WIDTH,
            h: BUTTON_HEIGHT,
        });
        Self {
            width: WIDTH,
            height,
            message_height,
            primary,
            secondary,
        }
    }
}

fn hit_test(layout: &DialogLayout, x: i32, y: i32, scale: f32) -> Option<Hit> {
    let scale = scale.max(0.5);
    let px = x as f32 / scale;
    let py = y as f32 / scale;
    if CLOSE_RECT.contains(px, py) {
        return Some(Hit::Close);
    }
    if layout.primary.contains(px, py) {
        return Some(Hit::Primary);
    }
    if layout
        .secondary
        .is_some_and(|secondary| secondary.contains(px, py))
    {
        return Some(Hit::Secondary);
    }
    None
}

struct Formats {
    title: IDWriteTextFormat,
    message: IDWriteTextFormat,
    button: IDWriteTextFormat,
    badge: IDWriteTextFormat,
    icon: IDWriteTextFormat,
}

struct Brushes {
    shape: ID2D1SolidColorBrush,
    text: ID2D1SolidColorBrush,
}

struct Theme {
    text: D2D1_COLOR_F,
    secondary: D2D1_COLOR_F,
    border: D2D1_COLOR_F,
    accent: D2D1_COLOR_F,
    accent_hover: D2D1_COLOR_F,
    on_accent: D2D1_COLOR_F,
    danger: D2D1_COLOR_F,
    danger_hover: D2D1_COLOR_F,
    button_secondary: D2D1_COLOR_F,
    button_secondary_hover: D2D1_COLOR_F,
    close_hover: D2D1_COLOR_F,
}

impl Theme {
    fn new(dark: bool, accent: (f32, f32, f32)) -> Self {
        let accent_rgb = rgb(accent.0, accent.1, accent.2);
        let danger = rgb(0.78, 0.20, 0.22);
        if dark {
            Self {
                text: rgba(1.0, 1.0, 1.0, 0.97),
                secondary: rgba(1.0, 1.0, 1.0, 0.66),
                border: rgba(1.0, 1.0, 1.0, 0.11),
                accent: accent_rgb,
                accent_hover: mix(accent_rgb, rgba(1.0, 1.0, 1.0, 1.0), 0.12),
                on_accent: rgba(1.0, 1.0, 1.0, 1.0),
                danger,
                danger_hover: mix(danger, rgba(1.0, 1.0, 1.0, 1.0), 0.14),
                button_secondary: rgba(1.0, 1.0, 1.0, 0.07),
                button_secondary_hover: rgba(1.0, 1.0, 1.0, 0.14),
                close_hover: rgba(0.86, 0.20, 0.20, 0.88),
            }
        } else {
            Self {
                text: rgba(0.09, 0.09, 0.09, 0.95),
                secondary: rgba(0.20, 0.20, 0.20, 0.72),
                border: rgba(0.0, 0.0, 0.0, 0.10),
                accent: accent_rgb,
                accent_hover: mix(accent_rgb, rgba(0.0, 0.0, 0.0, 1.0), 0.10),
                on_accent: rgba(1.0, 1.0, 1.0, 1.0),
                danger,
                danger_hover: mix(danger, rgba(0.0, 0.0, 0.0, 1.0), 0.10),
                button_secondary: rgba(1.0, 1.0, 1.0, 0.62),
                button_secondary_hover: rgba(1.0, 1.0, 1.0, 0.88),
                close_hover: rgba(0.86, 0.20, 0.20, 0.88),
            }
        }
    }
}

struct DialogState {
    hwnd: HWND,
    factory: ID2D1Factory,
    write_factory: IDWriteFactory,
    target: Option<ID2D1HwndRenderTarget>,
    target_size: (u32, u32),
    formats: Option<Formats>,
    brushes: Option<Brushes>,
    title: String,
    message: String,
    confirm_label: String,
    cancel_label: Option<String>,
    kind: DialogKind,
    layout: DialogLayout,
    dark: bool,
    accent: (f32, f32, f32),
    scale: f32,
    hover: Option<Hit>,
    focus: Focus,
    tracking_mouse: bool,
    result: bool,
    done: bool,
}

impl DialogState {
    fn open(owner: Option<HWND>, spec: &DialogSpec) -> anyhow::Result<(Box<Self>, HWND)> {
        let module = unsafe { GetModuleHandleW(PCWSTR::null()) }.context("GetModuleHandleW")?;
        let hinstance = HINSTANCE(module.0);
        let class_name = win::wide(DIALOG_CLASS);
        let wc = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            style: Default::default(),
            lpfnWndProc: Some(dialog_wnd_proc),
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
        if atom == 0 && unsafe { GetLastError() } != ERROR_CLASS_ALREADY_EXISTS {
            return Err(anyhow!("RegisterClassExW failed for the message dialog"));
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
                .context("D2D1CreateFactory(dialog)")?;
        // SAFETY: creates the shared DirectWrite factory.
        let write_factory: IDWriteFactory =
            unsafe { DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED) }
                .context("DWriteCreateFactory(dialog)")?;
        let formats = create_formats(&write_factory, scale)?;
        let message_height_px = measure_text_height(
            &write_factory,
            &formats.message,
            &spec.message,
            MESSAGE_WIDTH * scale,
        )
        .unwrap_or(40.0 * scale);
        let message_height_dip = (message_height_px / scale).ceil().max(18.0);
        let layout = DialogLayout::for_message(message_height_dip, spec.cancel_label.is_some());
        let width_px = (layout.width * scale).round() as i32;
        let height_px = (layout.height * scale).round() as i32;
        let (x, y) = place_dialog(owner, width_px, height_px);
        let dark = system_uses_dark_theme();
        let accent = accent_color();
        let title_wide = win::wide(&spec.title);

        let mut state = Box::new(Self {
            hwnd: HWND::default(),
            factory,
            write_factory,
            target: None,
            target_size: (0, 0),
            formats: Some(formats),
            brushes: None,
            title: spec.title.clone(),
            message: spec.message.clone(),
            confirm_label: spec.confirm_label.clone(),
            cancel_label: spec.cancel_label.clone(),
            kind: spec.kind,
            layout,
            dark,
            accent,
            scale,
            hover: None,
            focus: Focus::Primary,
            tracking_mouse: false,
            result: false,
            done: false,
        });
        let state_ptr: *mut DialogState = &mut *state;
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
        .context("CreateWindowExW(message dialog)")?;
        state.hwnd = hwnd;
        apply_dwm_attributes(hwnd, dark);
        Ok((state, hwnd))
    }

    fn invalidate(&self) {
        // SAFETY: asks the system to repaint our own window.
        let _ = unsafe { InvalidateRect(Some(self.hwnd), None, false) };
    }

    fn create_target(&mut self) -> anyhow::Result<()> {
        let mut rect = RECT::default();
        // SAFETY: valid window handle and out pointer.
        unsafe { GetClientRect(self.hwnd, &mut rect) }.context("GetClientRect(dialog)")?;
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
        // SAFETY: window is alive and both property structs are initialized.
        let target = unsafe { self.factory.CreateHwndRenderTarget(&rt_props, &hwnd_props) }
            .context("CreateHwndRenderTarget(dialog)")?;
        self.target = Some(target);
        self.target_size = (size.width, size.height);
        self.brushes = None;
        Ok(())
    }

    fn render(&mut self) {
        if let Err(error) = self.render_inner() {
            tracing::debug!(%error, "message dialog: render failed; recreating target");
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
        unsafe { GetClientRect(self.hwnd, &mut rect) }.context("GetClientRect(dialog)")?;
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
            // SAFETY: creates solid color brushes on the live render target.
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
        let danger = matches!(self.kind, DialogKind::Destructive | DialogKind::Error);
        let badge_fill = if danger { theme.danger } else { theme.accent };
        let primary_fill = if self.kind == DialogKind::Destructive {
            theme.danger
        } else {
            theme.accent
        };
        let primary_hover = if self.kind == DialogKind::Destructive {
            theme.danger_hover
        } else {
            theme.accent_hover
        };

        // Outer border.
        stroke_round(
            target,
            &brushes.shape,
            RectF {
                x: 0.5,
                y: 0.5,
                w: width - 1.0,
                h: height - 1.0,
            },
            10.0 * scale,
            rgba(theme.text.r, theme.text.g, theme.text.b, 0.12),
            1.0,
        );

        // Badge.
        let badge = RectF {
            x: PADDING * scale,
            y: 20.0 * scale,
            w: 34.0 * scale,
            h: 34.0 * scale,
        };
        fill_round(target, &brushes.shape, badge, 9.0 * scale, badge_fill, 1.0);
        set_brush_color(&brushes.text, theme.on_accent);
        draw_text(
            target,
            if self.kind == DialogKind::Confirm {
                "?"
            } else {
                "!"
            },
            &formats.badge,
            &rect_from(badge),
            &brushes.text,
        );

        // Title.
        set_brush_color(&brushes.text, theme.text);
        draw_text(
            target,
            &self.title,
            &formats.title,
            &D2D_RECT_F {
                left: 70.0 * scale,
                top: 21.0 * scale,
                right: width - 64.0 * scale,
                bottom: 50.0 * scale,
            },
            &brushes.text,
        );

        // Close button.
        let close = scaled_rect(CLOSE_RECT, scale);
        if self.hover == Some(Hit::Close) {
            fill_round(
                target,
                &brushes.shape,
                close,
                7.0 * scale,
                theme.close_hover,
                1.0,
            );
        }
        set_brush_color(&brushes.text, theme.secondary);
        draw_glyph(
            target,
            GLYPH_CLOSE,
            &formats.icon,
            &rect_from(close),
            &brushes.text,
        );

        // Message (word-wrapped via the layout format).
        set_brush_color(&brushes.text, theme.secondary);
        draw_text(
            target,
            &self.message,
            &formats.message,
            &D2D_RECT_F {
                left: PADDING * scale,
                top: MESSAGE_TOP * scale,
                right: (WIDTH - PADDING) * scale,
                bottom: (MESSAGE_TOP + self.layout.message_height) * scale,
            },
            &brushes.text,
        );

        // Buttons.
        let primary = scaled_rect(self.layout.primary, scale);
        let primary_hovered = self.hover == Some(Hit::Primary) || self.focus == Focus::Primary;
        fill_round(
            target,
            &brushes.shape,
            primary,
            8.0 * scale,
            if primary_hovered {
                primary_hover
            } else {
                primary_fill
            },
            1.0,
        );
        if self.focus == Focus::Primary {
            stroke_round(
                target,
                &brushes.shape,
                primary,
                8.0 * scale,
                theme.on_accent,
                1.5,
            );
        }
        set_brush_color(&brushes.text, theme.on_accent);
        draw_text(
            target,
            &self.confirm_label,
            &formats.button,
            &rect_from(primary),
            &brushes.text,
        );

        if let (Some(rect), Some(label)) = (self.layout.secondary, self.cancel_label.as_deref()) {
            let secondary = scaled_rect(rect, scale);
            let hovered = self.hover == Some(Hit::Secondary) || self.focus == Focus::Secondary;
            fill_round(
                target,
                &brushes.shape,
                secondary,
                8.0 * scale,
                if hovered {
                    theme.button_secondary_hover
                } else {
                    theme.button_secondary
                },
                1.0,
            );
            stroke_round(
                target,
                &brushes.shape,
                secondary,
                8.0 * scale,
                if self.focus == Focus::Secondary {
                    theme.accent
                } else {
                    theme.border
                },
                if self.focus == Focus::Secondary {
                    1.5
                } else {
                    1.0
                },
            );
            set_brush_color(&brushes.text, theme.text);
            draw_text(
                target,
                label,
                &formats.button,
                &rect_from(secondary),
                &brushes.text,
            );
        }
        Ok(())
    }

    fn hit_at(&self, x: i32, y: i32) -> Option<Hit> {
        hit_test(&self.layout, x, y, self.scale)
    }

    fn mouse_move(&mut self, x: i32, y: i32) {
        let hover = self.hit_at(x, y);
        if hover != self.hover {
            self.hover = hover;
            self.invalidate();
        }
        if !self.tracking_mouse {
            let mut track = TRACKMOUSEEVENT {
                cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
                dwFlags: TME_LEAVE,
                hwndTrack: self.hwnd,
                dwHoverTime: 0,
            };
            // SAFETY: registers a one-shot WM_MOUSELEAVE for our dialog.
            let _ = unsafe { TrackMouseEvent(&mut track) };
            self.tracking_mouse = true;
        }
    }

    fn mouse_leave(&mut self) {
        self.tracking_mouse = false;
        if self.hover.is_some() {
            self.hover = None;
            self.invalidate();
        }
    }

    fn click(&mut self, x: i32, y: i32, hwnd: HWND) {
        match self.hit_at(x, y) {
            Some(Hit::Primary) => finish_dialog(self, hwnd, true),
            Some(Hit::Secondary) => finish_dialog(self, hwnd, false),
            Some(Hit::Close) => finish_dialog(self, hwnd, self.cancel_label.is_none()),
            None => {}
        }
    }

    fn key(&mut self, vk: u32, hwnd: HWND) {
        if vk == u32::from(VK_ESCAPE.0) {
            let result = self.cancel_label.is_none();
            finish_dialog(self, hwnd, result);
        } else if vk == u32::from(VK_RETURN.0) {
            finish_dialog(self, hwnd, true);
        } else if vk == u32::from(VK_TAB.0) && self.layout.secondary.is_some() {
            self.focus = match self.focus {
                Focus::Primary => Focus::Secondary,
                Focus::Secondary => Focus::Primary,
            };
            self.invalidate();
        } else if vk == u32::from(VK_SPACE.0) {
            let result = self.focus == Focus::Primary;
            finish_dialog(self, hwnd, result);
        }
    }

    fn set_dpi(&mut self, dpi: u32) {
        let scale = dpi.max(96) as f32 / 96.0;
        if (scale - self.scale).abs() > 0.001 {
            self.scale = scale;
            self.formats = create_formats(&self.write_factory, scale).ok();
            self.hover = None;
            self.invalidate();
        }
    }

    fn nc_hit_test(&self, screen_x: i32, screen_y: i32) -> isize {
        let mut rect = RECT::default();
        // SAFETY: valid window handle and out pointer.
        if unsafe { GetWindowRect(self.hwnd, &mut rect) }.is_err() {
            return HTCLIENT as isize;
        }
        let local_x = (screen_x - rect.left) as f32 / self.scale;
        let local_y = (screen_y - rect.top) as f32 / self.scale;
        if local_y < 64.0 && !CLOSE_RECT.contains(local_x, local_y) {
            return HTCAPTION as isize;
        }
        HTCLIENT as isize
    }
}

fn finish_dialog(state: &mut DialogState, hwnd: HWND, result: bool) {
    state.result = result;
    state.done = true;
    // SAFETY: destroys our dialog window; the message loop sees `done` and exits.
    let _ = unsafe { DestroyWindow(hwnd) };
}

fn place_dialog(owner: Option<HWND>, width: i32, height: i32) -> (i32, i32) {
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

fn measure_text_height(
    factory: &IDWriteFactory,
    format: &IDWriteTextFormat,
    text: &str,
    max_width: f32,
) -> anyhow::Result<f32> {
    let buffer: Vec<u16> = text.encode_utf16().collect();
    // SAFETY: all objects are live for the call; metrics is a valid out pointer.
    let layout = unsafe { factory.CreateTextLayout(&buffer, format, max_width, 10_000.0) }
        .context("CreateTextLayout(dialog message)")?;
    let mut metrics = DWRITE_TEXT_METRICS::default();
    // SAFETY: `metrics` is a valid out pointer on the live layout.
    unsafe { layout.GetMetrics(&mut metrics) }.context("IDWriteTextLayout::GetMetrics")?;
    Ok(metrics.height)
}

fn create_formats(factory: &IDWriteFactory, scale: f32) -> anyhow::Result<Formats> {
    Ok(Formats {
        title: create_format(
            factory,
            "Segoe UI Variable Display",
            "Segoe UI",
            20.0 * scale,
            DWRITE_FONT_WEIGHT_SEMI_BOLD,
            DWRITE_TEXT_ALIGNMENT_LEADING,
            DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
            true,
            false,
        )?,
        message: create_format(
            factory,
            "Segoe UI Variable Text",
            "Segoe UI",
            13.5 * scale,
            DWRITE_FONT_WEIGHT_NORMAL,
            DWRITE_TEXT_ALIGNMENT_LEADING,
            DWRITE_PARAGRAPH_ALIGNMENT_NEAR,
            false,
            true,
        )?,
        button: create_format(
            factory,
            "Segoe UI Variable Text",
            "Segoe UI",
            13.0 * scale,
            DWRITE_FONT_WEIGHT_SEMI_BOLD,
            DWRITE_TEXT_ALIGNMENT_CENTER,
            DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
            false,
            false,
        )?,
        badge: create_format(
            factory,
            "Segoe UI Variable Text",
            "Segoe UI",
            18.0 * scale,
            DWRITE_FONT_WEIGHT_SEMI_BOLD,
            DWRITE_TEXT_ALIGNMENT_CENTER,
            DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
            false,
            false,
        )?,
        icon: create_format(
            factory,
            "Segoe Fluent Icons",
            "Segoe MDL2 Assets",
            11.0 * scale,
            DWRITE_FONT_WEIGHT_NORMAL,
            DWRITE_TEXT_ALIGNMENT_CENTER,
            DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
            false,
            false,
        )?,
    })
}

#[allow(clippy::too_many_arguments)]
fn create_format(
    factory: &IDWriteFactory,
    family: &str,
    fallback: &str,
    size: f32,
    weight: DWRITE_FONT_WEIGHT,
    alignment: DWRITE_TEXT_ALIGNMENT,
    paragraph: DWRITE_PARAGRAPH_ALIGNMENT,
    ellipsis: bool,
    wrap: bool,
) -> anyhow::Result<IDWriteTextFormat> {
    let locale = win::wide("en-US");
    let format = match create_format_with_family(factory, family, size, weight, &locale) {
        Ok(format) => format,
        Err(_) => create_format_with_family(factory, fallback, size, weight, &locale)?,
    };
    // SAFETY: `format` is a live interface; setters copy their arguments.
    unsafe {
        format.SetWordWrapping(if wrap {
            DWRITE_WORD_WRAPPING_WRAP
        } else {
            DWRITE_WORD_WRAPPING_NO_WRAP
        })?;
        format.SetParagraphAlignment(paragraph)?;
        format.SetTextAlignment(alignment)?;
        if ellipsis {
            let sign: IDWriteInlineObject = factory.CreateEllipsisTrimmingSign(&format)?;
            let trimming = DWRITE_TRIMMING {
                granularity: DWRITE_TRIMMING_GRANULARITY_CHARACTER,
                delimiter: 0,
                delimiterCount: 0,
            };
            format.SetTrimming(&trimming, &sign)?;
        }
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

fn scaled_rect(rect: RectF, scale: f32) -> RectF {
    RectF {
        x: rect.x * scale,
        y: rect.y * scale,
        w: rect.w * scale,
        h: rect.h * scale,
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

fn mix(from: D2D1_COLOR_F, to: D2D1_COLOR_F, factor: f32) -> D2D1_COLOR_F {
    let factor = factor.clamp(0.0, 1.0);
    D2D1_COLOR_F {
        r: from.r + (to.r - from.r) * factor,
        g: from.g + (to.g - from.g) * factor,
        b: from.b + (to.b - from.b) * factor,
        a: from.a + (to.a - from.a) * factor,
    }
}

unsafe extern "system" fn dialog_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if msg == WM_NCCREATE {
        let create = lparam.0 as *const CREATESTRUCTW;
        if !create.is_null() {
            // SAFETY: lpCreateParams points to the Box<DialogState> owned by show().
            let state_ptr = unsafe { (*create).lpCreateParams };
            // SAFETY: stores the state pointer for the lifetime of this dialog.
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
    let state_ptr = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *mut DialogState;
    if state_ptr.is_null() {
        return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) };
    }
    // SAFETY: `state_ptr` points to the live Box<DialogState> borrowed by show().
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
            let x = (lparam.0 & 0xFFFF) as i16 as i32;
            let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
            state.mouse_move(x, y);
            LRESULT(0)
        }
        WM_MOUSELEAVE => {
            state.mouse_leave();
            LRESULT(0)
        }
        WM_LBUTTONUP => {
            let x = (lparam.0 & 0xFFFF) as i16 as i32;
            let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
            state.click(x, y, hwnd);
            LRESULT(0)
        }
        WM_KEYDOWN => {
            state.key(wparam.0 as u32, hwnd);
            LRESULT(0)
        }
        WM_CLOSE => {
            let result = state.cancel_label.is_none();
            finish_dialog(state, hwnd, result);
            LRESULT(0)
        }
        WM_DPICHANGED => {
            let dpi = ((wparam.0 >> 16) & 0xFFFF) as u32;
            let suggested = lparam.0 as *const RECT;
            if !suggested.is_null() {
                // SAFETY: Windows supplies a valid suggested rect for the new DPI.
                let rect = unsafe { *suggested };
                // SAFETY: moves our own dialog to the suggested DPI-scaled rect.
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn layout_grows_with_wrapped_message_and_places_buttons() {
        let short = DialogLayout::for_message(18.0, true);
        let tall = DialogLayout::for_message(72.0, true);
        assert!(short.secondary.is_some());
        assert!(tall.height > short.height);
        assert_eq!(short.primary.x + short.primary.w, WIDTH - PADDING);
        let secondary = short.secondary.expect("secondary");
        assert_eq!(secondary.x + secondary.w + BUTTON_GAP, short.primary.x);
        let alert = DialogLayout::for_message(18.0, false);
        assert!(alert.secondary.is_none());
    }

    #[test]
    fn hit_test_matches_buttons_close_and_empty_area_across_dpi() {
        let layout = DialogLayout::for_message(18.0, true);
        let secondary = layout.secondary.expect("secondary");
        for scale in [1.0_f32, 1.25, 1.5, 2.0] {
            let at = |x: f32, y: f32| {
                hit_test(
                    &layout,
                    (x * scale).round() as i32,
                    (y * scale).round() as i32,
                    scale,
                )
            };
            assert_eq!(
                at(layout.primary.x + 10.0, layout.primary.y + 10.0),
                Some(Hit::Primary)
            );
            assert_eq!(
                at(secondary.x + 10.0, secondary.y + 10.0),
                Some(Hit::Secondary)
            );
            assert_eq!(at(CLOSE_RECT.x + 5.0, CLOSE_RECT.y + 5.0), Some(Hit::Close));
            assert_eq!(at(10.0, 10.0), None);
        }
    }

    #[test]
    fn opens_static_hit_tests_and_destroys_the_message_dialog_window() {
        let spec = DialogSpec::confirm("Title", "Message", "OK", "Cancel");
        let (state, hwnd) = DialogState::open(None, &spec).expect("dialog window");
        assert!(unsafe { windows::Win32::UI::WindowsAndMessaging::IsWindow(Some(hwnd)) }.as_bool());

        let mut rect = RECT::default();
        // SAFETY: valid window handle and out pointer.
        unsafe { GetWindowRect(hwnd, &mut rect) }.expect("window rect");
        let scale = state.scale;
        let caption_x = rect.left + (20.0 * scale).round() as i32;
        let caption_y = rect.top + (10.0 * scale).round() as i32;
        assert_eq!(state.nc_hit_test(caption_x, caption_y), HTCAPTION as isize);
        let close_x = rect.left + ((CLOSE_RECT.x + CLOSE_RECT.w / 2.0) * scale).round() as i32;
        let close_y = rect.top + ((CLOSE_RECT.y + CLOSE_RECT.h / 2.0) * scale).round() as i32;
        assert_eq!(state.nc_hit_test(close_x, close_y), HTCLIENT as isize);
        let body_y = rect.top + (100.0 * scale).round() as i32;
        assert_eq!(state.nc_hit_test(caption_x, body_y), HTCLIENT as isize);

        let _ = unsafe { DestroyWindow(hwnd) };
        assert!(
            !unsafe { windows::Win32::UI::WindowsAndMessaging::IsWindow(Some(hwnd)) }.as_bool()
        );
        drop(state);
    }
}
