//! Modern custom-drawn settings window.
//!
//! The window is a borderless DWM-rounded popup painted with Direct2D and
//! DirectWrite, matching the palette and tab overlay: toggle cards for
//! autostart, minimized startup, restore prompt and autosave, steppers for the
//! autosave interval and snapshot history limit, a data-folder card with Open
//! folder / Copy path buttons, and Save / Cancel buttons. The header info
//! button toggles an About view with version, license and repository details.
//! Keyboard focus (Tab / Shift+Tab, Space, Enter, Esc, Left/Right for steppers)
//! and mouse interaction are handled directly; there are no native child controls.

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
    D2D1_BITMAP_INTERPOLATION_MODE_LINEAR, D2D1_BITMAP_PROPERTIES, D2D1_DRAW_TEXT_OPTIONS_CLIP,
    D2D1_FACTORY_TYPE_SINGLE_THREADED, D2D1_FEATURE_LEVEL_DEFAULT,
    D2D1_HWND_RENDER_TARGET_PROPERTIES, D2D1_PRESENT_OPTIONS_NONE, D2D1_RENDER_TARGET_PROPERTIES,
    D2D1_RENDER_TARGET_TYPE_SOFTWARE, D2D1_RENDER_TARGET_USAGE_NONE, D2D1_ROUNDED_RECT,
    D2D1CreateFactory, ID2D1Bitmap, ID2D1Factory, ID2D1HwndRenderTarget, ID2D1SolidColorBrush,
    ID2D1StrokeStyle,
};
use windows::Win32::Graphics::DirectWrite::{
    DWRITE_FACTORY_TYPE_SHARED, DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_NORMAL,
    DWRITE_FONT_WEIGHT, DWRITE_FONT_WEIGHT_NORMAL, DWRITE_FONT_WEIGHT_SEMI_BOLD,
    DWRITE_MEASURING_MODE_NATURAL, DWRITE_PARAGRAPH_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT,
    DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT_LEADING, DWRITE_TRIMMING,
    DWRITE_TRIMMING_GRANULARITY_CHARACTER, DWRITE_WORD_WRAPPING_NO_WRAP, DWriteCreateFactory,
    IDWriteFactory, IDWriteFontCollection, IDWriteInlineObject, IDWriteTextFormat,
};
use windows::Win32::Graphics::Dwm::{
    DWMSBT_TRANSIENTWINDOW, DWMWA_SYSTEMBACKDROP_TYPE, DWMWA_USE_IMMERSIVE_DARK_MODE,
    DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND, DwmExtendFrameIntoClientArea,
    DwmGetColorizationColor, DwmSetWindowAttribute,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Gdi::{BeginPaint, EndPaint, InvalidateRect, PAINTSTRUCT};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Controls::{MARGINS, WM_MOUSELEAVE};
use windows::Win32::UI::HiDpi::GetDpiForSystem;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent, VK_ESCAPE, VK_LEFT, VK_RETURN, VK_RIGHT, VK_SPACE,
    VK_TAB,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CREATESTRUCTW, CreateWindowExW, DefWindowProcW, DestroyWindow, GWLP_USERDATA, GetClientRect,
    GetSystemMetrics, GetWindowLongPtrW, GetWindowRect, HTCAPTION, HTCLIENT, IDC_ARROW,
    LoadCursorW, RegisterClassExW, SM_CXSCREEN, SM_CYSCREEN, SWP_NOACTIVATE, SWP_NOZORDER,
    SetWindowLongPtrW, SetWindowPos, WM_CLOSE, WM_DPICHANGED, WM_ERASEBKGND, WM_KEYDOWN,
    WM_LBUTTONUP, WM_MOUSEMOVE, WM_NCCALCSIZE, WM_NCCREATE, WM_NCHITTEST, WM_PAINT, WNDCLASSEXW,
    WS_EX_APPWINDOW, WS_POPUP, WS_THICKFRAME,
};
use windows::core::{BOOL, PCWSTR};

use crate::app::App;
use crate::app_icon;
use crate::autostart;
use crate::palette::system_uses_dark_theme;
use crate::win;
use wxp_store::{
    AUTOSAVE_INTERVAL_OPTIONS_MS, MAX_SNAPSHOT_LIMIT, MIN_SNAPSHOT_LIMIT,
    normalize_autosave_interval_ms,
};

pub const SETTINGS_CLASS: &str = "WxpSettingsWindow";
pub const SETTINGS_TITLE: &str = "WinExplorer+ Settings";
pub(crate) const REPOSITORY_URL: &str = "https://github.com/zoom1fy/win-explorer-plus";

const WIDTH: f32 = 540.0;
const HEIGHT: f32 = 680.0;
const CARD_X: f32 = 24.0;
const CARD_W: f32 = 492.0;
const CARD_H: f32 = 64.0;
const VALUE_ROW_H: f32 = 46.0;
const STARTUP_SECTION_Y: f32 = 76.0;
const SESSION_SECTION_Y: f32 = 312.0;
const AUTOSTART_Y: f32 = 96.0;
const START_MINIMIZED_Y: f32 = 166.0;
const PROMPT_RESTORE_Y: f32 = 236.0;
const AUTOSAVE_Y: f32 = 330.0;
const INTERVAL_Y: f32 = 400.0;
const HISTORY_Y: f32 = 452.0;
const STEPPER_BUTTON: f32 = 28.0;
const STEPPER_GAP: f32 = 6.0;
const STEPPER_VALUE_W: f32 = 76.0;
const DATA_Y: f32 = 508.0;
const DATA_H: f32 = 100.0;
const DATA_OPEN_X: f32 = CARD_X + 16.0;
const DATA_OPEN_W: f32 = 124.0;
const DATA_COPY_X: f32 = DATA_OPEN_X + DATA_OPEN_W + 8.0;
const DATA_COPY_W: f32 = 112.0;
const DATA_BUTTON_Y: f32 = DATA_Y + 58.0;
const DATA_BUTTON_H: f32 = 30.0;
const BUTTON_W: f32 = 96.0;
const BUTTON_H: f32 = 36.0;
const BUTTON_Y: f32 = 624.0;
const INFO_RECT: RectF = RectF {
    x: 448.0,
    y: 18.0,
    w: 32.0,
    h: 32.0,
};
const CLOSE_RECT: RectF = RectF {
    x: 488.0,
    y: 18.0,
    w: 32.0,
    h: 32.0,
};
const ABOUT_CARD_Y: f32 = 102.0;
const ABOUT_CARD_H: f32 = 92.0;
const REPO_SECTION_Y: f32 = 208.0;
const REPO_CARD_Y: f32 = 232.0;
const REPO_CARD_H: f32 = 72.0;
const REPO_BUTTON_W: f32 = 158.0;
const REPO_BUTTON_H: f32 = 32.0;
const UPDATE_SECTION_Y: f32 = 324.0;
const UPDATE_CARD_Y: f32 = 348.0;
const UPDATE_CARD_H: f32 = 72.0;
const UPDATE_BUTTON_W: f32 = 158.0;
const UPDATE_BUTTON_H: f32 = 32.0;
const BACK_W: f32 = 142.0;

const GLYPH_CLOSE: char = '\u{E8BB}';
const GLYPH_INFO: char = '\u{E946}';

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Focus {
    Autostart,
    StartMinimized,
    PromptRestore,
    Autosave,
    AutosaveInterval,
    HistoryLimit,
    DataOpen,
    DataCopy,
    Save,
    Cancel,
    Info,
    Update,
    Repo,
    Back,
}

impl Focus {
    fn next(self, backwards: bool, about: bool) -> Self {
        const SETTINGS: [Focus; 11] = [
            Focus::Autostart,
            Focus::StartMinimized,
            Focus::PromptRestore,
            Focus::Autosave,
            Focus::AutosaveInterval,
            Focus::HistoryLimit,
            Focus::DataOpen,
            Focus::DataCopy,
            Focus::Save,
            Focus::Cancel,
            Focus::Info,
        ];
        const ABOUT: [Focus; 4] = [Focus::Info, Focus::Update, Focus::Repo, Focus::Back];
        let order: &[Focus] = if about { &ABOUT } else { &SETTINGS };
        let index = order.iter().position(|item| *item == self).unwrap_or(0);
        let step = if backwards { order.len() - 1 } else { 1 };
        order[(index + step) % order.len()]
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Hit {
    Autostart,
    StartMinimized,
    PromptRestore,
    Autosave,
    IntervalDecrease,
    IntervalIncrease,
    HistoryDecrease,
    HistoryIncrease,
    DataOpen,
    DataCopy,
    Save,
    Cancel,
    Close,
    Info,
    Update,
    Repo,
    Back,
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

pub(crate) enum SettingsAction {
    None,
    Save,
    Cancel,
    OpenDataFolder,
    CopyDataPath,
    OpenRepository,
    Update,
}

pub(crate) enum SettingsKeyAction {
    None,
    Save,
    Cancel,
    OpenDataFolder,
    CopyDataPath,
    OpenRepository,
    Update,
}

struct Formats {
    title: IDWriteTextFormat,
    section: IDWriteTextFormat,
    card_title: IDWriteTextFormat,
    card_desc: IDWriteTextFormat,
    hint: IDWriteTextFormat,
    button: IDWriteTextFormat,
    badge: IDWriteTextFormat,
    icon: IDWriteTextFormat,
    info_icon: IDWriteTextFormat,
}

struct Brushes {
    shape: ID2D1SolidColorBrush,
    text: ID2D1SolidColorBrush,
}

struct Theme {
    text: D2D1_COLOR_F,
    secondary: D2D1_COLOR_F,
    hint: D2D1_COLOR_F,
    card: D2D1_COLOR_F,
    card_hover: D2D1_COLOR_F,
    border: D2D1_COLOR_F,
    accent: D2D1_COLOR_F,
    accent_hover: D2D1_COLOR_F,
    on_accent: D2D1_COLOR_F,
    toggle_off: D2D1_COLOR_F,
    knob_off: D2D1_COLOR_F,
    button_secondary: D2D1_COLOR_F,
    button_secondary_hover: D2D1_COLOR_F,
    close_hover: D2D1_COLOR_F,
}

impl Theme {
    fn new(dark: bool, accent: (f32, f32, f32)) -> Self {
        if dark {
            Self {
                text: rgba(1.0, 1.0, 1.0, 0.97),
                secondary: rgba(1.0, 1.0, 1.0, 0.68),
                hint: rgba(1.0, 1.0, 1.0, 0.52),
                card: rgba(1.0, 1.0, 1.0, 0.055),
                card_hover: rgba(1.0, 1.0, 1.0, 0.09),
                border: rgba(1.0, 1.0, 1.0, 0.11),
                accent: rgb(accent.0, accent.1, accent.2),
                accent_hover: mix(
                    rgb(accent.0, accent.1, accent.2),
                    rgba(1.0, 1.0, 1.0, 1.0),
                    0.12,
                ),
                on_accent: rgba(1.0, 1.0, 1.0, 1.0),
                toggle_off: rgba(1.0, 1.0, 1.0, 0.16),
                knob_off: rgba(1.0, 1.0, 1.0, 0.78),
                button_secondary: rgba(1.0, 1.0, 1.0, 0.07),
                button_secondary_hover: rgba(1.0, 1.0, 1.0, 0.13),
                close_hover: rgba(0.86, 0.20, 0.20, 0.88),
            }
        } else {
            Self {
                text: rgba(0.09, 0.09, 0.09, 0.95),
                secondary: rgba(0.20, 0.20, 0.20, 0.72),
                hint: rgba(0.22, 0.22, 0.22, 0.58),
                card: rgba(1.0, 1.0, 1.0, 0.58),
                card_hover: rgba(1.0, 1.0, 1.0, 0.82),
                border: rgba(0.0, 0.0, 0.0, 0.09),
                accent: rgb(accent.0, accent.1, accent.2),
                accent_hover: mix(
                    rgb(accent.0, accent.1, accent.2),
                    rgba(0.0, 0.0, 0.0, 1.0),
                    0.10,
                ),
                on_accent: rgba(1.0, 1.0, 1.0, 1.0),
                toggle_off: rgba(0.0, 0.0, 0.0, 0.18),
                knob_off: rgba(1.0, 1.0, 1.0, 0.96),
                button_secondary: rgba(1.0, 1.0, 1.0, 0.62),
                button_secondary_hover: rgba(1.0, 1.0, 1.0, 0.86),
                close_hover: rgba(0.86, 0.20, 0.20, 0.88),
            }
        }
    }
}

/// Custom borderless settings dialog and its Direct2D resources.
pub struct SettingsWindow {
    pub hwnd: HWND,
    factory: ID2D1Factory,
    write_factory: IDWriteFactory,
    target: Option<ID2D1HwndRenderTarget>,
    logo: Option<(u32, ID2D1Bitmap)>,
    target_size: (u32, u32),
    formats: Option<Formats>,
    brushes: Option<Brushes>,
    autostart_enabled: bool,
    start_minimized_enabled: bool,
    prompt_restore_enabled: bool,
    autosave_enabled: bool,
    autosave_interval_ms: u64,
    history_limit: usize,
    focus: Focus,
    hover: Option<Hit>,
    dark: bool,
    accent: (f32, f32, f32),
    scale: f32,
    tracking_mouse: bool,
    data_path: String,
    show_about: bool,
    available_update: Option<String>,
}

impl SettingsWindow {
    /// Creates the hidden modern settings window.
    ///
    /// `app_ptr` is stored in `GWLP_USERDATA` so the window procedure can call
    /// back into the single `App` owned by `main`.
    pub fn create(app: &App, app_ptr: *mut App) -> anyhow::Result<Self> {
        Self::create_with(
            app.settings.startup.prompt_restore,
            app.settings.startup.start_minimized,
            app.settings.autosave.enabled,
            app.settings.autosave.poll_interval_ms,
            app.settings.autosave.history_limit,
            app.paths.root().display().to_string(),
            app_ptr,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn create_with(
        prompt_restore_enabled: bool,
        start_minimized_enabled: bool,
        autosave_enabled: bool,
        autosave_interval_ms: u64,
        history_limit: usize,
        data_path: String,
        app_ptr: *mut App,
    ) -> anyhow::Result<Self> {
        // SAFETY: GetModuleHandleW(NULL) returns the module handle of this executable.
        let module = unsafe { GetModuleHandleW(PCWSTR::null()) }.context("GetModuleHandleW")?;
        let hinstance = HINSTANCE(module.0);
        let class_name = win::wide(SETTINGS_CLASS);
        let wc = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            style: Default::default(),
            lpfnWndProc: Some(settings_wnd_proc),
            cbClsExtra: 0,
            cbWndExtra: 0,
            hInstance: hinstance,
            hIcon: app_icon::large(),
            // SAFETY: IDC_ARROW is a shared system cursor.
            hCursor: unsafe { LoadCursorW(None, IDC_ARROW) }.unwrap_or_default(),
            hbrBackground: Default::default(),
            lpszMenuName: PCWSTR::null(),
            lpszClassName: PCWSTR(class_name.as_ptr()),
            hIconSm: app_icon::small(),
        };
        // SAFETY: `wc` is fully initialized with cbSize and a valid class name pointer.
        let atom = unsafe { RegisterClassExW(&wc) };
        if atom == 0 && unsafe { GetLastError() } != ERROR_CLASS_ALREADY_EXISTS {
            return Err(anyhow!("RegisterClassExW failed for the settings window"));
        }

        // SAFETY: reads the system DPI (per-monitor awareness v2 is enabled in main).
        let dpi = unsafe { GetDpiForSystem() }.max(96);
        let scale = dpi as f32 / 96.0;
        let width = (WIDTH * scale).round() as i32;
        let height = (HEIGHT * scale).round() as i32;
        // SAFETY: reads primary screen metrics.
        let (screen_width, screen_height) =
            unsafe { (GetSystemMetrics(SM_CXSCREEN), GetSystemMetrics(SM_CYSCREEN)) };
        let x = (screen_width - width) / 2;
        let y = (screen_height - height) / 2;
        let title = win::wide(SETTINGS_TITLE);
        let style = WS_POPUP | WS_THICKFRAME;

        // SAFETY: CreateWindowExW creates the window and passes `app_ptr` to WM_NCCREATE.
        let hwnd = unsafe {
            CreateWindowExW(
                WS_EX_APPWINDOW,
                PCWSTR(class_name.as_ptr()),
                PCWSTR(title.as_ptr()),
                style,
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
        .context("CreateWindowExW(settings)")?;

        let dark = system_uses_dark_theme();
        let accent = accent_color();
        apply_dwm_attributes(hwnd, dark);

        // SAFETY: creates the single-threaded D2D factory; no options are needed.
        let factory: ID2D1Factory =
            unsafe { D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None) }
                .context("D2D1CreateFactory(settings)")?;
        // SAFETY: creates the shared DirectWrite factory.
        let write_factory: IDWriteFactory =
            unsafe { DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED) }
                .context("DWriteCreateFactory(settings)")?;
        let formats = create_formats(&write_factory, scale).ok();

        Ok(Self {
            hwnd,
            factory,
            write_factory,
            target: None,
            logo: None,
            target_size: (0, 0),
            formats,
            brushes: None,
            autostart_enabled: autostart::is_enabled(),
            start_minimized_enabled,
            prompt_restore_enabled,
            autosave_enabled,
            autosave_interval_ms: normalize_autosave_interval_ms(autosave_interval_ms),
            history_limit: history_limit.clamp(MIN_SNAPSHOT_LIMIT, MAX_SNAPSHOT_LIMIT),
            focus: Focus::Autostart,
            hover: None,
            dark,
            accent,
            scale,
            tracking_mouse: false,
            data_path,
            show_about: false,
            available_update: None,
        })
    }

    /// Updates the "update available" hint shown next to the version in About.
    pub(crate) fn set_available_update(&mut self, version: Option<String>) {
        if self.available_update != version {
            self.available_update = version;
            self.invalidate();
        }
    }

    pub fn autostart_checked(&self) -> bool {
        self.autostart_enabled
    }

    pub fn autosave_checked(&self) -> bool {
        self.autosave_enabled
    }

    pub(crate) fn start_minimized_checked(&self) -> bool {
        self.start_minimized_enabled
    }

    pub(crate) fn prompt_restore_checked(&self) -> bool {
        self.prompt_restore_enabled
    }

    pub(crate) fn autosave_interval_ms(&self) -> u64 {
        self.autosave_interval_ms
    }

    pub(crate) fn history_limit(&self) -> usize {
        self.history_limit
    }

    /// Destroys the window and releases Direct2D resources.
    pub fn destroy(mut self) {
        self.target = None;
        self.brushes = None;
        // SAFETY: `self.hwnd` is the window created in `create` and not destroyed yet.
        unsafe {
            let _ = DestroyWindow(self.hwnd);
        }
    }

    fn invalidate(&self) {
        // SAFETY: asks the system to repaint our own window.
        let _ = unsafe { InvalidateRect(Some(self.hwnd), None, false) };
    }

    fn create_target(&mut self) -> anyhow::Result<()> {
        let mut rect = RECT::default();
        // SAFETY: valid window handle and out pointer.
        unsafe { GetClientRect(self.hwnd, &mut rect) }.context("GetClientRect(settings)")?;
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
            .context("CreateHwndRenderTarget(settings)")?;
        self.target = Some(target);
        self.target_size = (size.width, size.height);
        self.brushes = None;
        self.logo = None;
        Ok(())
    }

    /// Paints the window into its client area. Safe to call from WM_PAINT.
    pub fn render(&mut self) {
        if let Err(error) = self.render_inner() {
            tracing::debug!(%error, "settings: render failed; recreating target");
            self.target = None;
            self.logo = None;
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
        unsafe { GetClientRect(self.hwnd, &mut rect) }.context("GetClientRect(settings)")?;
        let width = (rect.right - rect.left).max(1) as u32;
        let height = (rect.bottom - rect.top).max(1) as u32;
        if (width, height) != self.target_size {
            let size = D2D_SIZE_U { width, height };
            // SAFETY: resizes the render target to the current client area.
            if unsafe { target.Resize(&size) }.is_ok() {
                self.target_size = (width, height);
            } else {
                self.target = None;
                self.logo = None;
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
            let brushes = brushes?;
            self.brushes = Some(brushes);
        }
        let Some(formats) = self.formats.as_ref() else {
            return Ok(());
        };
        let logo_px = (40.0 * self.scale).ceil() as u32;
        if !matches!(&self.logo, Some((px, _)) if *px == logo_px) {
            self.logo = app_icon::AppIconPixels::load(logo_px).and_then(|pixels| {
                create_logo_bitmap(&target, &pixels)
                    .ok()
                    .map(|bitmap| (logo_px, bitmap))
            });
        }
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
        let card_radius = 10.0 * scale;
        let outer_radius = 10.0 * scale;

        // Outer window border.
        stroke_round(
            target,
            &brushes.shape,
            RectF {
                x: 0.5,
                y: 0.5,
                w: width - 1.0,
                h: height - 1.0,
            },
            outer_radius,
            rgba(theme.text.r, theme.text.g, theme.text.b, 0.12),
            1.0,
        );

        // Header logo (falls back to the text badge if the icon is unavailable).
        if let Some((_, logo)) = &self.logo {
            let logo_rect = rect_from(RectF {
                x: 22.0 * scale,
                y: 20.0 * scale,
                w: 40.0 * scale,
                h: 40.0 * scale,
            });
            // SAFETY: the bitmap was created on this live render target and the
            // destination rect is valid for the current frame.
            unsafe {
                target.DrawBitmap(
                    logo,
                    Some(&logo_rect),
                    1.0,
                    D2D1_BITMAP_INTERPOLATION_MODE_LINEAR,
                    None,
                );
            }
        } else {
            let badge = RectF {
                x: 24.0 * scale,
                y: 22.0 * scale,
                w: 36.0 * scale,
                h: 36.0 * scale,
            };
            fill_round(
                target,
                &brushes.shape,
                badge,
                9.0 * scale,
                theme.accent,
                1.0,
            );
            set_brush_color(&brushes.text, theme.on_accent);
            draw_text(
                target,
                "W+",
                &formats.badge,
                &rect_from(badge),
                &brushes.text,
            );
        }

        // Title.
        set_brush_color(&brushes.text, theme.text);
        draw_text(
            target,
            "Settings",
            &formats.title,
            &D2D_RECT_F {
                left: 72.0 * scale,
                top: 20.0 * scale,
                right: width - 116.0 * scale,
                bottom: 56.0 * scale,
            },
            &brushes.text,
        );

        // Header buttons: info (About) and close.
        let info = scaled_rect(INFO_RECT, scale);
        if self.show_about || self.hover == Some(Hit::Info) {
            fill_round(
                target,
                &brushes.shape,
                info,
                7.0 * scale,
                if self.show_about {
                    theme.card_hover
                } else {
                    theme.card
                },
                1.0,
            );
        }
        if self.focus == Focus::Info {
            stroke_round(target, &brushes.shape, info, 7.0 * scale, theme.accent, 1.5);
        }
        set_brush_color(
            &brushes.text,
            if self.show_about || self.hover == Some(Hit::Info) {
                theme.text
            } else {
                theme.secondary
            },
        );
        draw_glyph(
            target,
            GLYPH_INFO,
            &formats.info_icon,
            &rect_from(info),
            &brushes.text,
        );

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

        if self.show_about {
            self.draw_about(target, formats, brushes, theme);
            return Ok(());
        }

        // Section labels and cards.
        self.draw_section(
            target,
            formats,
            brushes,
            theme,
            "Startup",
            STARTUP_SECTION_Y * scale,
        );
        self.draw_toggle_card(
            target,
            formats,
            brushes,
            theme,
            RectF {
                x: CARD_X * scale,
                y: AUTOSTART_Y * scale,
                w: CARD_W * scale,
                h: CARD_H * scale,
            },
            Hit::Autostart,
            Focus::Autostart,
            "Start with Windows",
            "Launch WinExplorer+ in the tray when you sign in",
            self.autostart_enabled,
        );
        self.draw_toggle_card(
            target,
            formats,
            brushes,
            theme,
            RectF {
                x: CARD_X * scale,
                y: START_MINIMIZED_Y * scale,
                w: CARD_W * scale,
                h: CARD_H * scale,
            },
            Hit::StartMinimized,
            Focus::StartMinimized,
            "Start minimized",
            "Open in the tray without showing the settings window",
            self.start_minimized_enabled,
        );
        self.draw_toggle_card(
            target,
            formats,
            brushes,
            theme,
            RectF {
                x: CARD_X * scale,
                y: PROMPT_RESTORE_Y * scale,
                w: CARD_W * scale,
                h: CARD_H * scale,
            },
            Hit::PromptRestore,
            Focus::PromptRestore,
            "Restore prompt after restart",
            "Ask before reopening the previous session when Windows starts",
            self.prompt_restore_enabled,
        );
        self.draw_section(
            target,
            formats,
            brushes,
            theme,
            "Session",
            SESSION_SECTION_Y * scale,
        );
        self.draw_toggle_card(
            target,
            formats,
            brushes,
            theme,
            RectF {
                x: CARD_X * scale,
                y: AUTOSAVE_Y * scale,
                w: CARD_W * scale,
                h: CARD_H * scale,
            },
            Hit::Autosave,
            Focus::Autosave,
            "Autosave session",
            "Remember open Explorer windows and tabs in the background",
            self.autosave_enabled,
        );
        let interval_value = format_interval(self.autosave_interval_ms);
        self.draw_value_row(
            target,
            formats,
            brushes,
            theme,
            INTERVAL_Y,
            "Autosave interval",
            "How often Explorer is polled (10 s - 5 min)",
            &interval_value,
            Hit::IntervalDecrease,
            Hit::IntervalIncrease,
            Focus::AutosaveInterval,
        );
        self.draw_value_row(
            target,
            formats,
            brushes,
            theme,
            HISTORY_Y,
            "Snapshot limit",
            "Old snapshots kept in sessions/ (1-20)",
            &self.history_limit.to_string(),
            Hit::HistoryDecrease,
            Hit::HistoryIncrease,
            Focus::HistoryLimit,
        );

        // Data folder card.
        let data = RectF {
            x: CARD_X * scale,
            y: DATA_Y * scale,
            w: CARD_W * scale,
            h: DATA_H * scale,
        };
        fill_round(target, &brushes.shape, data, card_radius, theme.card, 1.0);
        stroke_round(target, &brushes.shape, data, card_radius, theme.border, 1.0);
        set_brush_color(&brushes.text, theme.text);
        draw_text(
            target,
            "Data folder",
            &formats.card_title,
            &D2D_RECT_F {
                left: (CARD_X + 16.0) * scale,
                top: (DATA_Y + 10.0) * scale,
                right: (CARD_X + CARD_W - 16.0) * scale,
                bottom: (DATA_Y + 30.0) * scale,
            },
            &brushes.text,
        );
        set_brush_color(&brushes.text, theme.secondary);
        draw_text(
            target,
            &self.data_path,
            &formats.card_desc,
            &D2D_RECT_F {
                left: (CARD_X + 16.0) * scale,
                top: (DATA_Y + 30.0) * scale,
                right: (CARD_X + CARD_W - 16.0) * scale,
                bottom: (DATA_Y + 50.0) * scale,
            },
            &brushes.text,
        );
        let data_open = scaled_rect(data_open_rect(), scale);
        self.draw_secondary_button(
            target,
            formats,
            brushes,
            theme,
            data_open,
            "Open folder",
            Hit::DataOpen,
            Focus::DataOpen,
        );
        let data_copy = scaled_rect(data_copy_rect(), scale);
        self.draw_secondary_button(
            target,
            formats,
            brushes,
            theme,
            data_copy,
            "Copy path",
            Hit::DataCopy,
            Focus::DataCopy,
        );

        // Footer hint and buttons.
        set_brush_color(&brushes.text, theme.hint);
        draw_text(
            target,
            "Tab  Space  ←/→  Enter save  Esc cancel",
            &formats.hint,
            &D2D_RECT_F {
                left: 24.0 * scale,
                top: BUTTON_Y * scale,
                right: 310.0 * scale,
                bottom: (BUTTON_Y + BUTTON_H) * scale,
            },
            &brushes.text,
        );

        let cancel = RectF {
            x: (WIDTH - 24.0 - BUTTON_W * 2.0 - 10.0) * scale,
            y: BUTTON_Y * scale,
            w: BUTTON_W * scale,
            h: BUTTON_H * scale,
        };
        let save = RectF {
            x: (WIDTH - 24.0 - BUTTON_W) * scale,
            y: BUTTON_Y * scale,
            w: BUTTON_W * scale,
            h: BUTTON_H * scale,
        };
        self.draw_secondary_button(
            target,
            formats,
            brushes,
            theme,
            cancel,
            "Cancel",
            Hit::Cancel,
            Focus::Cancel,
        );

        let save_hover = self.hover == Some(Hit::Save) || self.focus == Focus::Save;
        let save_fill = if save_hover {
            theme.accent_hover
        } else {
            theme.accent
        };
        fill_round(target, &brushes.shape, save, 8.0 * scale, save_fill, 1.0);
        if self.focus == Focus::Save {
            stroke_round(
                target,
                &brushes.shape,
                save,
                8.0 * scale,
                theme.on_accent,
                1.5,
            );
        }
        set_brush_color(&brushes.text, theme.on_accent);
        draw_text(
            target,
            "Save",
            &formats.button,
            &rect_from(save),
            &brushes.text,
        );
        Ok(())
    }

    fn draw_about(
        &self,
        target: &ID2D1HwndRenderTarget,
        formats: &Formats,
        brushes: &Brushes,
        theme: &Theme,
    ) {
        let scale = self.scale;
        let card_radius = 10.0 * scale;

        self.draw_section(target, formats, brushes, theme, "About", 82.0 * scale);
        let about = RectF {
            x: CARD_X * scale,
            y: ABOUT_CARD_Y * scale,
            w: CARD_W * scale,
            h: ABOUT_CARD_H * scale,
        };
        fill_round(target, &brushes.shape, about, card_radius, theme.card, 1.0);
        stroke_round(
            target,
            &brushes.shape,
            about,
            card_radius,
            theme.border,
            1.0,
        );

        let left = (CARD_X + 16.0) * scale;
        let right = (CARD_X + CARD_W - 16.0) * scale;
        set_brush_color(&brushes.text, theme.text);
        draw_text(
            target,
            "WinExplorer+",
            &formats.card_title,
            &D2D_RECT_F {
                left,
                top: (ABOUT_CARD_Y + 20.0) * scale,
                right,
                bottom: (ABOUT_CARD_Y + 42.0) * scale,
            },
            &brushes.text,
        );
        let version_line = match &self.available_update {
            Some(version) => format!(
                "Version {} — update v{version} available",
                env!("CARGO_PKG_VERSION")
            ),
            None => format!("Version {}", env!("CARGO_PKG_VERSION")),
        };
        set_brush_color(
            &brushes.text,
            if self.available_update.is_some() {
                theme.accent
            } else {
                theme.secondary
            },
        );
        draw_text(
            target,
            &version_line,
            &formats.card_desc,
            &D2D_RECT_F {
                left,
                top: (ABOUT_CARD_Y + 46.0) * scale,
                right,
                bottom: (ABOUT_CARD_Y + 66.0) * scale,
            },
            &brushes.text,
        );

        self.draw_section(
            target,
            formats,
            brushes,
            theme,
            "Repository",
            REPO_SECTION_Y * scale,
        );
        let repo = RectF {
            x: CARD_X * scale,
            y: REPO_CARD_Y * scale,
            w: CARD_W * scale,
            h: REPO_CARD_H * scale,
        };
        fill_round(target, &brushes.shape, repo, card_radius, theme.card, 1.0);
        stroke_round(target, &brushes.shape, repo, card_radius, theme.border, 1.0);

        let repo_button = scaled_rect(repo_button_rect(), scale);
        set_brush_color(&brushes.text, theme.text);
        draw_text(
            target,
            "GitHub repository",
            &formats.card_title,
            &D2D_RECT_F {
                left,
                top: (REPO_CARD_Y + 20.0) * scale,
                right: repo_button.x - 12.0 * scale,
                bottom: (REPO_CARD_Y + 44.0) * scale,
            },
            &brushes.text,
        );
        self.draw_secondary_button(
            target,
            formats,
            brushes,
            theme,
            repo_button,
            "Open on GitHub",
            Hit::Repo,
            Focus::Repo,
        );

        self.draw_section(
            target,
            formats,
            brushes,
            theme,
            "Updates",
            UPDATE_SECTION_Y * scale,
        );
        let update = RectF {
            x: CARD_X * scale,
            y: UPDATE_CARD_Y * scale,
            w: CARD_W * scale,
            h: UPDATE_CARD_H * scale,
        };
        fill_round(target, &brushes.shape, update, card_radius, theme.card, 1.0);
        stroke_round(
            target,
            &brushes.shape,
            update,
            card_radius,
            theme.border,
            1.0,
        );
        let update_button = scaled_rect(update_button_rect(), scale);
        let (update_title, update_description, update_label) =
            if let Some(version) = &self.available_update {
                (
                    format!("Update v{version} is ready"),
                    "Downloaded and verified".to_owned(),
                    "Install update",
                )
            } else {
                (
                    "Updates".to_owned(),
                    "Check GitHub Releases for a newer version".to_owned(),
                    "Check for updates",
                )
            };
        set_brush_color(
            &brushes.text,
            if self.available_update.is_some() {
                theme.accent
            } else {
                theme.text
            },
        );
        draw_text(
            target,
            &update_title,
            &formats.card_title,
            &D2D_RECT_F {
                left,
                top: (UPDATE_CARD_Y + 14.0) * scale,
                right: update_button.x - 12.0 * scale,
                bottom: (UPDATE_CARD_Y + 36.0) * scale,
            },
            &brushes.text,
        );
        set_brush_color(&brushes.text, theme.secondary);
        draw_text(
            target,
            &update_description,
            &formats.card_desc,
            &D2D_RECT_F {
                left,
                top: (UPDATE_CARD_Y + 38.0) * scale,
                right: update_button.x - 12.0 * scale,
                bottom: (UPDATE_CARD_Y + 60.0) * scale,
            },
            &brushes.text,
        );
        self.draw_secondary_button(
            target,
            formats,
            brushes,
            theme,
            update_button,
            update_label,
            Hit::Update,
            Focus::Update,
        );

        set_brush_color(&brushes.text, theme.hint);
        draw_text(
            target,
            "Tab / Space select   Esc back",
            &formats.hint,
            &D2D_RECT_F {
                left: 24.0 * scale,
                top: BUTTON_Y * scale,
                right: 340.0 * scale,
                bottom: (BUTTON_Y + BUTTON_H) * scale,
            },
            &brushes.text,
        );
        let back = RectF {
            x: (WIDTH - 24.0 - BACK_W) * scale,
            y: BUTTON_Y * scale,
            w: BACK_W * scale,
            h: BUTTON_H * scale,
        };
        let back_hover = self.hover == Some(Hit::Back) || self.focus == Focus::Back;
        fill_round(
            target,
            &brushes.shape,
            back,
            8.0 * scale,
            if back_hover {
                theme.accent_hover
            } else {
                theme.accent
            },
            1.0,
        );
        if self.focus == Focus::Back {
            stroke_round(
                target,
                &brushes.shape,
                back,
                8.0 * scale,
                theme.on_accent,
                1.5,
            );
        }
        set_brush_color(&brushes.text, theme.on_accent);
        draw_text(
            target,
            "Back to settings",
            &formats.button,
            &rect_from(back),
            &brushes.text,
        );
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_section(
        &self,
        target: &ID2D1HwndRenderTarget,
        formats: &Formats,
        brushes: &Brushes,
        theme: &Theme,
        label: &str,
        top: f32,
    ) {
        set_brush_color(&brushes.text, theme.hint);
        draw_text(
            target,
            label,
            &formats.section,
            &D2D_RECT_F {
                left: CARD_X * self.scale,
                top,
                right: (CARD_X + CARD_W) * self.scale,
                bottom: top + 18.0 * self.scale,
            },
            &brushes.text,
        );
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_toggle_card(
        &self,
        target: &ID2D1HwndRenderTarget,
        formats: &Formats,
        brushes: &Brushes,
        theme: &Theme,
        rect: RectF,
        hit: Hit,
        focus: Focus,
        title: &str,
        description: &str,
        enabled: bool,
    ) {
        let scale = self.scale;
        let hovered = self.hover == Some(hit);
        let focused = self.focus == focus;
        let fill = if hovered {
            theme.card_hover
        } else {
            theme.card
        };
        fill_round(target, &brushes.shape, rect, 10.0 * scale, fill, 1.0);
        stroke_round(
            target,
            &brushes.shape,
            rect,
            10.0 * scale,
            if focused { theme.accent } else { theme.border },
            if focused { 1.5 } else { 1.0 },
        );

        set_brush_color(&brushes.text, theme.text);
        draw_text(
            target,
            title,
            &formats.card_title,
            &D2D_RECT_F {
                left: rect.x + 16.0 * scale,
                top: rect.y + 8.0 * scale,
                right: rect.x + rect.w - 76.0 * scale,
                bottom: rect.y + 30.0 * scale,
            },
            &brushes.text,
        );
        set_brush_color(&brushes.text, theme.secondary);
        draw_text(
            target,
            description,
            &formats.card_desc,
            &D2D_RECT_F {
                left: rect.x + 16.0 * scale,
                top: rect.y + 30.0 * scale,
                right: rect.x + rect.w - 76.0 * scale,
                bottom: rect.y + 54.0 * scale,
            },
            &brushes.text,
        );

        // Toggle switch.
        let switch_w = 44.0 * scale;
        let switch_h = 24.0 * scale;
        let switch = RectF {
            x: rect.x + rect.w - 16.0 * scale - switch_w,
            y: rect.y + (rect.h - switch_h) / 2.0,
            w: switch_w,
            h: switch_h,
        };
        fill_round(
            target,
            &brushes.shape,
            switch,
            switch_h / 2.0,
            if enabled {
                theme.accent
            } else {
                theme.toggle_off
            },
            1.0,
        );
        let knob_size = 18.0 * scale;
        let knob_x = if enabled {
            switch.x + switch.w - knob_size - 3.0 * scale
        } else {
            switch.x + 3.0 * scale
        };
        let knob = RectF {
            x: knob_x,
            y: switch.y + (switch.h - knob_size) / 2.0,
            w: knob_size,
            h: knob_size,
        };
        fill_round(
            target,
            &brushes.shape,
            knob,
            knob_size / 2.0,
            if enabled {
                theme.on_accent
            } else {
                theme.knob_off
            },
            1.0,
        );
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_value_row(
        &self,
        target: &ID2D1HwndRenderTarget,
        formats: &Formats,
        brushes: &Brushes,
        theme: &Theme,
        row_y: f32,
        title: &str,
        description: &str,
        value: &str,
        hit_decrease: Hit,
        hit_increase: Hit,
        focus: Focus,
    ) {
        let scale = self.scale;
        let row = RectF {
            x: CARD_X * scale,
            y: row_y * scale,
            w: CARD_W * scale,
            h: VALUE_ROW_H * scale,
        };
        let focused = self.focus == focus;
        let hovered = self.hover == Some(hit_decrease) || self.hover == Some(hit_increase);
        fill_round(
            target,
            &brushes.shape,
            row,
            10.0 * scale,
            if focused || hovered {
                theme.card_hover
            } else {
                theme.card
            },
            1.0,
        );
        stroke_round(
            target,
            &brushes.shape,
            row,
            10.0 * scale,
            if focused { theme.accent } else { theme.border },
            if focused { 1.5 } else { 1.0 },
        );

        let label_right = (CARD_X + CARD_W - 168.0) * scale;
        set_brush_color(&brushes.text, theme.text);
        draw_text(
            target,
            title,
            &formats.card_title,
            &D2D_RECT_F {
                left: (CARD_X + 16.0) * scale,
                top: (row_y + 5.0) * scale,
                right: label_right,
                bottom: (row_y + 24.0) * scale,
            },
            &brushes.text,
        );
        set_brush_color(&brushes.text, theme.secondary);
        draw_text(
            target,
            description,
            &formats.card_desc,
            &D2D_RECT_F {
                left: (CARD_X + 16.0) * scale,
                top: (row_y + 24.0) * scale,
                right: label_right,
                bottom: (row_y + 43.0) * scale,
            },
            &brushes.text,
        );

        let (decrease, value_rect, increase) = stepper_rects(row_y);
        self.draw_stepper_button(
            target,
            formats,
            brushes,
            theme,
            scaled_rect(decrease, scale),
            "-",
            hit_decrease,
        );
        self.draw_stepper_button(
            target,
            formats,
            brushes,
            theme,
            scaled_rect(increase, scale),
            "+",
            hit_increase,
        );
        set_brush_color(&brushes.text, theme.text);
        draw_text(
            target,
            value,
            &formats.button,
            &rect_from(scaled_rect(value_rect, scale)),
            &brushes.text,
        );
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_stepper_button(
        &self,
        target: &ID2D1HwndRenderTarget,
        formats: &Formats,
        brushes: &Brushes,
        theme: &Theme,
        rect: RectF,
        symbol: &str,
        hit: Hit,
    ) {
        let hovered = self.hover == Some(hit);
        fill_round(
            target,
            &brushes.shape,
            rect,
            6.0 * self.scale,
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
            rect,
            6.0 * self.scale,
            theme.border,
            1.0,
        );
        set_brush_color(&brushes.text, theme.text);
        draw_text(
            target,
            symbol,
            &formats.button,
            &rect_from(rect),
            &brushes.text,
        );
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_secondary_button(
        &self,
        target: &ID2D1HwndRenderTarget,
        formats: &Formats,
        brushes: &Brushes,
        theme: &Theme,
        rect: RectF,
        label: &str,
        hit: Hit,
        focus: Focus,
    ) {
        let scale = self.scale;
        let focused = self.focus == focus;
        let fill = if self.hover == Some(hit) || focused {
            theme.button_secondary_hover
        } else {
            theme.button_secondary
        };
        fill_round(target, &brushes.shape, rect, 8.0 * scale, fill, 1.0);
        stroke_round(
            target,
            &brushes.shape,
            rect,
            8.0 * scale,
            if focused { theme.accent } else { theme.border },
            if focused { 1.5 } else { 1.0 },
        );
        set_brush_color(&brushes.text, theme.text);
        draw_text(
            target,
            label,
            &formats.button,
            &rect_from(rect),
            &brushes.text,
        );
    }

    fn hit_at(&self, x: i32, y: i32) -> Option<Hit> {
        hit_test(x, y, self.scale, self.show_about)
    }

    pub(crate) fn mouse_move(&mut self, x: i32, y: i32) {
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
            // SAFETY: registers a one-shot WM_MOUSELEAVE for our window.
            let _ = unsafe { TrackMouseEvent(&mut track) };
            self.tracking_mouse = true;
        }
    }

    pub(crate) fn mouse_leave(&mut self) {
        self.tracking_mouse = false;
        if self.hover.is_some() {
            self.hover = None;
            self.invalidate();
        }
    }

    pub(crate) fn click(&mut self, x: i32, y: i32) -> SettingsAction {
        match self.hit_at(x, y) {
            Some(Hit::Info) => {
                self.toggle_about();
                SettingsAction::None
            }
            Some(Hit::Repo) => {
                self.focus = Focus::Repo;
                self.invalidate();
                SettingsAction::OpenRepository
            }
            Some(Hit::Update) => {
                self.focus = Focus::Update;
                self.invalidate();
                SettingsAction::Update
            }
            Some(Hit::Back) => {
                self.set_about(false);
                SettingsAction::None
            }
            Some(Hit::Autostart) => {
                self.autostart_enabled = !self.autostart_enabled;
                self.focus = Focus::Autostart;
                self.invalidate();
                SettingsAction::None
            }
            Some(Hit::StartMinimized) => {
                self.start_minimized_enabled = !self.start_minimized_enabled;
                self.focus = Focus::StartMinimized;
                self.invalidate();
                SettingsAction::None
            }
            Some(Hit::PromptRestore) => {
                self.prompt_restore_enabled = !self.prompt_restore_enabled;
                self.focus = Focus::PromptRestore;
                self.invalidate();
                SettingsAction::None
            }
            Some(Hit::Autosave) => {
                self.autosave_enabled = !self.autosave_enabled;
                self.focus = Focus::Autosave;
                self.invalidate();
                SettingsAction::None
            }
            Some(Hit::IntervalDecrease) => {
                self.autosave_interval_ms = adjust_interval(self.autosave_interval_ms, -1);
                self.focus = Focus::AutosaveInterval;
                self.invalidate();
                SettingsAction::None
            }
            Some(Hit::IntervalIncrease) => {
                self.autosave_interval_ms = adjust_interval(self.autosave_interval_ms, 1);
                self.focus = Focus::AutosaveInterval;
                self.invalidate();
                SettingsAction::None
            }
            Some(Hit::HistoryDecrease) => {
                self.history_limit = adjust_history_limit(self.history_limit, -1);
                self.focus = Focus::HistoryLimit;
                self.invalidate();
                SettingsAction::None
            }
            Some(Hit::HistoryIncrease) => {
                self.history_limit = adjust_history_limit(self.history_limit, 1);
                self.focus = Focus::HistoryLimit;
                self.invalidate();
                SettingsAction::None
            }
            Some(Hit::DataOpen) => {
                self.focus = Focus::DataOpen;
                self.invalidate();
                SettingsAction::OpenDataFolder
            }
            Some(Hit::DataCopy) => {
                self.focus = Focus::DataCopy;
                self.invalidate();
                SettingsAction::CopyDataPath
            }
            Some(Hit::Save) => {
                self.focus = Focus::Save;
                self.invalidate();
                SettingsAction::Save
            }
            Some(Hit::Cancel) => SettingsAction::Cancel,
            Some(Hit::Close) => SettingsAction::Cancel,
            None => SettingsAction::None,
        }
    }

    fn toggle_about(&mut self) {
        self.set_about(!self.show_about);
    }

    fn set_about(&mut self, about: bool) {
        self.show_about = about;
        self.hover = None;
        self.focus = Focus::Info;
        self.invalidate();
    }

    pub(crate) fn key(&mut self, vk: u32, backwards: bool) -> SettingsKeyAction {
        if vk == u32::from(VK_ESCAPE.0) {
            if self.show_about {
                self.set_about(false);
                return SettingsKeyAction::None;
            }
            return SettingsKeyAction::Cancel;
        }
        if vk == u32::from(VK_RETURN.0) {
            if self.show_about {
                return match self.focus {
                    Focus::Update => SettingsKeyAction::Update,
                    Focus::Repo => SettingsKeyAction::OpenRepository,
                    _ => {
                        self.set_about(false);
                        SettingsKeyAction::None
                    }
                };
            }
            return SettingsKeyAction::Save;
        }
        if vk == u32::from(VK_TAB.0) {
            self.focus = self.focus.next(backwards, self.show_about);
            self.invalidate();
            return SettingsKeyAction::None;
        }
        if vk == u32::from(VK_LEFT.0) || vk == u32::from(VK_RIGHT.0) {
            let direction = if vk == u32::from(VK_LEFT.0) { -1 } else { 1 };
            match self.focus {
                Focus::AutosaveInterval => {
                    self.autosave_interval_ms =
                        adjust_interval(self.autosave_interval_ms, direction);
                    self.invalidate();
                }
                Focus::HistoryLimit => {
                    self.history_limit = adjust_history_limit(self.history_limit, direction);
                    self.invalidate();
                }
                _ => {}
            }
            return SettingsKeyAction::None;
        }
        if vk == u32::from(VK_SPACE.0) {
            match self.focus {
                Focus::Info => self.toggle_about(),
                Focus::Update => return SettingsKeyAction::Update,
                Focus::Repo => return SettingsKeyAction::OpenRepository,
                Focus::Back => self.set_about(false),
                Focus::Autostart => {
                    self.autostart_enabled = !self.autostart_enabled;
                    self.invalidate();
                }
                Focus::StartMinimized => {
                    self.start_minimized_enabled = !self.start_minimized_enabled;
                    self.invalidate();
                }
                Focus::PromptRestore => {
                    self.prompt_restore_enabled = !self.prompt_restore_enabled;
                    self.invalidate();
                }
                Focus::Autosave => {
                    self.autosave_enabled = !self.autosave_enabled;
                    self.invalidate();
                }
                Focus::AutosaveInterval | Focus::HistoryLimit => {}
                Focus::DataOpen => return SettingsKeyAction::OpenDataFolder,
                Focus::DataCopy => return SettingsKeyAction::CopyDataPath,
                Focus::Save => return SettingsKeyAction::Save,
                Focus::Cancel => return SettingsKeyAction::Cancel,
            }
        }
        SettingsKeyAction::None
    }

    pub(crate) fn set_dpi(&mut self, dpi: u32) {
        let scale = dpi.max(96) as f32 / 96.0;
        if (scale - self.scale).abs() > 0.001 {
            self.scale = scale;
            self.formats = create_formats(&self.write_factory, scale).ok();
            self.hover = None;
            self.invalidate();
        }
    }

    pub(crate) fn nc_hit_test(&self, screen_x: i32, screen_y: i32) -> isize {
        let mut rect = RECT::default();
        // SAFETY: valid window handle and out pointer.
        if unsafe { GetWindowRect(self.hwnd, &mut rect) }.is_err() {
            return HTCLIENT as isize;
        }
        let local_x = (screen_x - rect.left) as f32 / self.scale;
        let local_y = (screen_y - rect.top) as f32 / self.scale;
        // Header is draggable except the header buttons.
        if local_y < 64.0
            && !CLOSE_RECT.contains(local_x, local_y)
            && !INFO_RECT.contains(local_x, local_y)
        {
            return HTCAPTION as isize;
        }
        HTCLIENT as isize
    }
}

fn create_logo_bitmap(
    target: &ID2D1HwndRenderTarget,
    icon: &app_icon::AppIconPixels,
) -> windows::core::Result<ID2D1Bitmap> {
    let properties = D2D1_BITMAP_PROPERTIES {
        pixelFormat: D2D1_PIXEL_FORMAT {
            format: DXGI_FORMAT_B8G8R8A8_UNORM,
            alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
        },
        dpiX: 96.0,
        dpiY: 96.0,
    };
    let size = D2D_SIZE_U {
        width: icon.width(),
        height: icon.height(),
    };
    // SAFETY: the pixel buffer is alive for the call and its pitch/size match
    // the icon dimensions; the render target is live.
    unsafe {
        target.CreateBitmap(
            size,
            Some(icon.premultiplied_bgra().as_ptr().cast::<c_void>()),
            icon.width() * 4,
            &properties,
        )
    }
}

fn data_open_rect() -> RectF {
    RectF {
        x: DATA_OPEN_X,
        y: DATA_BUTTON_Y,
        w: DATA_OPEN_W,
        h: DATA_BUTTON_H,
    }
}

fn data_copy_rect() -> RectF {
    RectF {
        x: DATA_COPY_X,
        y: DATA_BUTTON_Y,
        w: DATA_COPY_W,
        h: DATA_BUTTON_H,
    }
}

fn repo_button_rect() -> RectF {
    RectF {
        x: CARD_X + CARD_W - 16.0 - REPO_BUTTON_W,
        y: REPO_CARD_Y + (REPO_CARD_H - REPO_BUTTON_H) / 2.0,
        w: REPO_BUTTON_W,
        h: REPO_BUTTON_H,
    }
}

fn update_button_rect() -> RectF {
    RectF {
        x: CARD_X + CARD_W - 16.0 - UPDATE_BUTTON_W,
        y: UPDATE_CARD_Y + (UPDATE_CARD_H - UPDATE_BUTTON_H) / 2.0,
        w: UPDATE_BUTTON_W,
        h: UPDATE_BUTTON_H,
    }
}

fn back_rect() -> RectF {
    RectF {
        x: WIDTH - 24.0 - BACK_W,
        y: BUTTON_Y,
        w: BACK_W,
        h: BUTTON_H,
    }
}

fn stepper_rects(row_y: f32) -> (RectF, RectF, RectF) {
    let button_y = row_y + (VALUE_ROW_H - STEPPER_BUTTON) / 2.0;
    let plus_x = CARD_X + CARD_W - 16.0 - STEPPER_BUTTON;
    let value_x = plus_x - STEPPER_GAP - STEPPER_VALUE_W;
    let minus_x = value_x - STEPPER_GAP - STEPPER_BUTTON;
    (
        RectF {
            x: minus_x,
            y: button_y,
            w: STEPPER_BUTTON,
            h: STEPPER_BUTTON,
        },
        RectF {
            x: value_x,
            y: button_y,
            w: STEPPER_VALUE_W,
            h: STEPPER_BUTTON,
        },
        RectF {
            x: plus_x,
            y: button_y,
            w: STEPPER_BUTTON,
            h: STEPPER_BUTTON,
        },
    )
}

fn adjust_interval(current_ms: u64, direction: i64) -> u64 {
    let current = normalize_autosave_interval_ms(current_ms);
    let index = AUTOSAVE_INTERVAL_OPTIONS_MS
        .iter()
        .position(|option| *option == current)
        .unwrap_or(0) as i64;
    let next = (index + direction).clamp(0, AUTOSAVE_INTERVAL_OPTIONS_MS.len() as i64 - 1);
    AUTOSAVE_INTERVAL_OPTIONS_MS[next as usize]
}

fn adjust_history_limit(current: usize, delta: i64) -> usize {
    let next = (current as i64 + delta).clamp(MIN_SNAPSHOT_LIMIT as i64, MAX_SNAPSHOT_LIMIT as i64);
    next as usize
}

fn format_interval(ms: u64) -> String {
    if ms >= 120_000 && ms % 60_000 == 0 {
        return format!("{} min", ms / 60_000);
    }
    if ms % 1000 == 0 {
        return format!("{} s", ms / 1000);
    }
    let seconds = ms as f64 / 1000.0;
    let text = format!("{seconds:.2}");
    let trimmed = text.trim_end_matches('0').trim_end_matches('.');
    format!("{trimmed} s")
}

fn hit_test(x: i32, y: i32, scale: f32, about: bool) -> Option<Hit> {
    let scale = scale.max(0.5);
    let px = x as f32 / scale;
    let py = y as f32 / scale;
    if INFO_RECT.contains(px, py) {
        return Some(Hit::Info);
    }
    if CLOSE_RECT.contains(px, py) {
        return Some(Hit::Close);
    }
    if about {
        if update_button_rect().contains(px, py) {
            return Some(Hit::Update);
        }
        if repo_button_rect().contains(px, py) {
            return Some(Hit::Repo);
        }
        if back_rect().contains(px, py) {
            return Some(Hit::Back);
        }
        return None;
    }
    if (RectF {
        x: CARD_X,
        y: AUTOSTART_Y,
        w: CARD_W,
        h: CARD_H,
    })
    .contains(px, py)
    {
        return Some(Hit::Autostart);
    }
    if (RectF {
        x: CARD_X,
        y: START_MINIMIZED_Y,
        w: CARD_W,
        h: CARD_H,
    })
    .contains(px, py)
    {
        return Some(Hit::StartMinimized);
    }
    if (RectF {
        x: CARD_X,
        y: PROMPT_RESTORE_Y,
        w: CARD_W,
        h: CARD_H,
    })
    .contains(px, py)
    {
        return Some(Hit::PromptRestore);
    }
    if (RectF {
        x: CARD_X,
        y: AUTOSAVE_Y,
        w: CARD_W,
        h: CARD_H,
    })
    .contains(px, py)
    {
        return Some(Hit::Autosave);
    }
    let (interval_minus, _, interval_plus) = stepper_rects(INTERVAL_Y);
    if interval_minus.contains(px, py) {
        return Some(Hit::IntervalDecrease);
    }
    if interval_plus.contains(px, py) {
        return Some(Hit::IntervalIncrease);
    }
    let (history_minus, _, history_plus) = stepper_rects(HISTORY_Y);
    if history_minus.contains(px, py) {
        return Some(Hit::HistoryDecrease);
    }
    if history_plus.contains(px, py) {
        return Some(Hit::HistoryIncrease);
    }
    if data_open_rect().contains(px, py) {
        return Some(Hit::DataOpen);
    }
    if data_copy_rect().contains(px, py) {
        return Some(Hit::DataCopy);
    }
    let cancel = RectF {
        x: WIDTH - 24.0 - BUTTON_W * 2.0 - 10.0,
        y: BUTTON_Y,
        w: BUTTON_W,
        h: BUTTON_H,
    };
    if cancel.contains(px, py) {
        return Some(Hit::Cancel);
    }
    let save = RectF {
        x: WIDTH - 24.0 - BUTTON_W,
        y: BUTTON_Y,
        w: BUTTON_W,
        h: BUTTON_H,
    };
    if save.contains(px, py) {
        return Some(Hit::Save);
    }
    None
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

fn create_formats(factory: &IDWriteFactory, scale: f32) -> anyhow::Result<Formats> {
    Ok(Formats {
        title: create_format(
            factory,
            "Segoe UI Variable Display",
            "Segoe UI",
            26.0 * scale,
            DWRITE_FONT_WEIGHT_SEMI_BOLD,
            DWRITE_TEXT_ALIGNMENT_LEADING,
            false,
        )?,
        section: create_format(
            factory,
            "Segoe UI Variable Text",
            "Segoe UI",
            11.5 * scale,
            DWRITE_FONT_WEIGHT_SEMI_BOLD,
            DWRITE_TEXT_ALIGNMENT_LEADING,
            false,
        )?,
        card_title: create_format(
            factory,
            "Segoe UI Variable Text",
            "Segoe UI",
            15.0 * scale,
            DWRITE_FONT_WEIGHT_SEMI_BOLD,
            DWRITE_TEXT_ALIGNMENT_LEADING,
            true,
        )?,
        card_desc: create_format(
            factory,
            "Segoe UI Variable Text",
            "Segoe UI",
            12.0 * scale,
            DWRITE_FONT_WEIGHT_NORMAL,
            DWRITE_TEXT_ALIGNMENT_LEADING,
            true,
        )?,
        hint: create_format(
            factory,
            "Segoe UI Variable Text",
            "Segoe UI",
            11.5 * scale,
            DWRITE_FONT_WEIGHT_NORMAL,
            DWRITE_TEXT_ALIGNMENT_LEADING,
            true,
        )?,
        button: create_format(
            factory,
            "Segoe UI Variable Text",
            "Segoe UI",
            13.0 * scale,
            DWRITE_FONT_WEIGHT_SEMI_BOLD,
            DWRITE_TEXT_ALIGNMENT_CENTER,
            false,
        )?,
        badge: create_format(
            factory,
            "Segoe UI Variable Text",
            "Segoe UI",
            14.0 * scale,
            DWRITE_FONT_WEIGHT_SEMI_BOLD,
            DWRITE_TEXT_ALIGNMENT_CENTER,
            false,
        )?,
        icon: create_format(
            factory,
            "Segoe Fluent Icons",
            "Segoe MDL2 Assets",
            11.0 * scale,
            DWRITE_FONT_WEIGHT_NORMAL,
            DWRITE_TEXT_ALIGNMENT_CENTER,
            false,
        )?,
        info_icon: create_format(
            factory,
            "Segoe Fluent Icons",
            "Segoe MDL2 Assets",
            16.0 * scale,
            DWRITE_FONT_WEIGHT_NORMAL,
            DWRITE_TEXT_ALIGNMENT_CENTER,
            false,
        )?,
    })
}

fn create_format(
    factory: &IDWriteFactory,
    family: &str,
    fallback: &str,
    size: f32,
    weight: DWRITE_FONT_WEIGHT,
    alignment: DWRITE_TEXT_ALIGNMENT,
    ellipsis: bool,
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

unsafe extern "system" fn settings_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if msg == WM_NCCALCSIZE && wparam.0 != 0 {
        return LRESULT(0);
    }
    if msg == WM_ERASEBKGND {
        return LRESULT(1);
    }
    if msg == WM_NCCREATE {
        let create = lparam.0 as *const CREATESTRUCTW;
        if !create.is_null() {
            // SAFETY: lpCreateParams is the App pointer passed by SettingsWindow::create.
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
            app.settings_render();
            // SAFETY: pairs with BeginPaint above.
            unsafe {
                let _ = EndPaint(hwnd, &paint);
            }
            LRESULT(0)
        }
        WM_NCHITTEST => {
            let x = (lparam.0 & 0xFFFF) as i16 as i32;
            let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
            LRESULT(app.settings_nchittest(x, y))
        }
        WM_MOUSEMOVE => {
            let x = (lparam.0 & 0xFFFF) as i16 as i32;
            let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
            app.settings_mouse_move(x, y);
            LRESULT(0)
        }
        WM_MOUSELEAVE => {
            app.settings_mouse_leave();
            LRESULT(0)
        }
        WM_LBUTTONUP => {
            let x = (lparam.0 & 0xFFFF) as i16 as i32;
            let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
            app.settings_click(x, y);
            LRESULT(0)
        }
        WM_KEYDOWN => {
            app.settings_key(wparam.0 as u32);
            LRESULT(0)
        }
        WM_DPICHANGED => {
            let dpi = ((wparam.0 >> 16) & 0xFFFF) as u32;
            let suggested = lparam.0 as *const RECT;
            if !suggested.is_null() {
                // SAFETY: Windows passes a valid suggested window rect for the new DPI.
                let rect = unsafe { *suggested };
                // SAFETY: moves our own window to the suggested DPI-scaled rect.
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
            app.settings_set_dpi(dpi);
            LRESULT(0)
        }
        WM_CLOSE => {
            app.close_settings_window();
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
    fn focus_cycles_through_controls_in_both_directions() {
        let mut focus = Focus::Autostart;
        for expected in [
            Focus::StartMinimized,
            Focus::PromptRestore,
            Focus::Autosave,
            Focus::AutosaveInterval,
            Focus::HistoryLimit,
            Focus::DataOpen,
            Focus::DataCopy,
            Focus::Save,
            Focus::Cancel,
            Focus::Info,
            Focus::Autostart,
        ] {
            focus = focus.next(false, false);
            assert_eq!(focus, expected);
        }
        for expected in [
            Focus::Info,
            Focus::Cancel,
            Focus::Save,
            Focus::DataCopy,
            Focus::DataOpen,
            Focus::HistoryLimit,
            Focus::AutosaveInterval,
            Focus::Autosave,
            Focus::PromptRestore,
            Focus::StartMinimized,
            Focus::Autostart,
        ] {
            focus = focus.next(true, false);
            assert_eq!(focus, expected);
        }
    }

    #[test]
    fn about_focus_cycles_between_info_update_repository_and_back() {
        let focus = Focus::Info;
        assert_eq!(focus.next(false, true), Focus::Update);
        assert_eq!(Focus::Update.next(false, true), Focus::Repo);
        assert_eq!(Focus::Repo.next(false, true), Focus::Back);
        assert_eq!(Focus::Back.next(false, true), Focus::Info);
        assert_eq!(Focus::Info.next(true, true), Focus::Back);
    }

    #[test]
    fn hit_test_matches_cards_buttons_and_close_across_dpi_scales() {
        for scale in [1.0_f32, 1.25, 1.5, 2.0] {
            let at = |x: f32, y: f32| {
                hit_test(
                    (x * scale).round() as i32,
                    (y * scale).round() as i32,
                    scale,
                    false,
                )
            };
            assert_eq!(at(100.0, 120.0), Some(Hit::Autostart));
            assert_eq!(at(100.0, 190.0), Some(Hit::StartMinimized));
            assert_eq!(at(100.0, 260.0), Some(Hit::PromptRestore));
            assert_eq!(at(100.0, 360.0), Some(Hit::Autosave));
            assert_eq!(at(100.0, 420.0), None);
            let (interval_minus, _, interval_plus) = stepper_rects(INTERVAL_Y);
            assert_eq!(
                at(
                    interval_minus.x + interval_minus.w / 2.0,
                    interval_minus.y + interval_minus.h / 2.0
                ),
                Some(Hit::IntervalDecrease)
            );
            assert_eq!(
                at(
                    interval_plus.x + interval_plus.w / 2.0,
                    interval_plus.y + interval_plus.h / 2.0
                ),
                Some(Hit::IntervalIncrease)
            );
            let (history_minus, _, history_plus) = stepper_rects(HISTORY_Y);
            assert_eq!(
                at(
                    history_minus.x + history_minus.w / 2.0,
                    history_minus.y + history_minus.h / 2.0
                ),
                Some(Hit::HistoryDecrease)
            );
            assert_eq!(
                at(
                    history_plus.x + history_plus.w / 2.0,
                    history_plus.y + history_plus.h / 2.0
                ),
                Some(Hit::HistoryIncrease)
            );
            assert_eq!(at(400.0, 581.0), None);
            assert_eq!(at(102.0, 581.0), Some(Hit::DataOpen));
            assert_eq!(at(228.0, 581.0), Some(Hit::DataCopy));
            assert_eq!(at(168.0, 581.0), None);
            assert_eq!(at(362.0, 642.0), Some(Hit::Cancel));
            assert_eq!(at(468.0, 642.0), Some(Hit::Save));
            assert_eq!(at(464.0, 34.0), Some(Hit::Info));
            assert_eq!(at(504.0, 34.0), Some(Hit::Close));
            assert_eq!(at(10.0, 10.0), None);
        }
    }

    #[test]
    fn hit_test_in_about_view_uses_about_controls_only() {
        for scale in [1.0_f32, 1.5, 2.0] {
            let at = |x: f32, y: f32| {
                hit_test(
                    (x * scale).round() as i32,
                    (y * scale).round() as i32,
                    scale,
                    true,
                )
            };
            assert_eq!(at(464.0, 34.0), Some(Hit::Info));
            assert_eq!(at(504.0, 34.0), Some(Hit::Close));
            assert_eq!(at(400.0, 265.0), Some(Hit::Repo));
            let update_button = update_button_rect();
            assert_eq!(
                at(
                    update_button.x + update_button.w / 2.0,
                    update_button.y + update_button.h / 2.0
                ),
                Some(Hit::Update)
            );
            assert_eq!(at(420.0, 642.0), Some(Hit::Back));
            assert_eq!(at(340.0, 642.0), None);
            assert_eq!(at(168.0, 581.0), None);
            assert_eq!(at(100.0, 120.0), None);
            assert_eq!(at(100.0, 190.0), None);
            assert_eq!(at(100.0, 260.0), None);
            assert_eq!(at(100.0, 360.0), None);
            let (interval_minus, _, _) = stepper_rects(INTERVAL_Y);
            assert_eq!(
                at(
                    interval_minus.x + interval_minus.w / 2.0,
                    interval_minus.y + interval_minus.h / 2.0
                ),
                None
            );
        }
    }

    #[test]
    fn creates_hit_tests_and_destroys_the_settings_window() {
        let mut window = SettingsWindow::create_with(
            true,
            true,
            true,
            30_000,
            5,
            r"C:\data".to_owned(),
            std::ptr::null_mut(),
        )
        .expect("settings window");
        assert!(window.start_minimized_checked());
        assert!(window.prompt_restore_checked());
        assert!(window.autosave_checked());
        assert_eq!(window.autosave_interval_ms(), 30_000);
        assert_eq!(window.history_limit(), 5);
        let hwnd = window.hwnd;

        window.set_available_update(Some("9.9.9".to_owned()));
        window.set_about(true);
        let update_button = update_button_rect();
        let click_x = ((update_button.x + update_button.w / 2.0) * window.scale).round() as i32;
        let click_y = ((update_button.y + update_button.h / 2.0) * window.scale).round() as i32;
        assert!(matches!(
            window.click(click_x, click_y),
            SettingsAction::Update
        ));
        assert!(unsafe { windows::Win32::UI::WindowsAndMessaging::IsWindow(Some(hwnd)) }.as_bool());

        let mut rect = RECT::default();
        // SAFETY: valid window handle and out pointer.
        unsafe { GetWindowRect(hwnd, &mut rect) }.expect("window rect");
        let scale = window.scale;
        let caption_x = rect.left + (120.0 * scale).round() as i32;
        let caption_y = rect.top + (12.0 * scale).round() as i32;
        assert_eq!(window.nc_hit_test(caption_x, caption_y), HTCAPTION as isize);
        let close_x = rect.left + ((CLOSE_RECT.x + CLOSE_RECT.w / 2.0) * scale).round() as i32;
        let close_y = rect.top + ((CLOSE_RECT.y + CLOSE_RECT.h / 2.0) * scale).round() as i32;
        assert_eq!(window.nc_hit_test(close_x, close_y), HTCLIENT as isize);
        let body_y = rect.top + (100.0 * scale).round() as i32;
        assert_eq!(window.nc_hit_test(caption_x, body_y), HTCLIENT as isize);

        window.destroy();
        assert!(
            !unsafe { windows::Win32::UI::WindowsAndMessaging::IsWindow(Some(hwnd)) }.as_bool()
        );
    }

    #[test]
    fn steppers_clamp_values_and_format_the_interval() {
        assert_eq!(adjust_interval(30_000, 1), 60_000);
        assert_eq!(adjust_interval(30_000, -1), 10_000);
        assert_eq!(adjust_interval(16_000, 1), 30_000);
        assert_eq!(adjust_interval(10_000, -1), 10_000);
        assert_eq!(adjust_interval(300_000, 1), 300_000);
        assert_eq!(adjust_history_limit(5, -1), 4);
        assert_eq!(
            adjust_history_limit(MIN_SNAPSHOT_LIMIT, -1),
            MIN_SNAPSHOT_LIMIT
        );
        assert_eq!(
            adjust_history_limit(MAX_SNAPSHOT_LIMIT, 1),
            MAX_SNAPSHOT_LIMIT
        );
        assert_eq!(format_interval(10_000), "10 s");
        assert_eq!(format_interval(30_000), "30 s");
        assert_eq!(format_interval(60_000), "60 s");
        assert_eq!(format_interval(300_000), "5 min");
    }
}
