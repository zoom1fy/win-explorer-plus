//! Command palette: a native Win32 popup rendered with Direct2D and DirectWrite.
//!
//! The palette is a borderless topmost window with a Win11 flyout backdrop.
//! It shows all Explorer tabs (filtered as you type) and, when the query starts
//! with `>`, a list of commands (restore/save session, presets, settings).
//! Rendering is pure Direct2D; input is handled by `palette_wnd_proc`, which
//! delegates every action to `App`.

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
    DWRITE_MEASURING_MODE_NATURAL, DWRITE_PARAGRAPH_ALIGNMENT_CENTER, DWRITE_TEXT_METRICS,
    DWRITE_TRIMMING, DWRITE_TRIMMING_GRANULARITY_CHARACTER, DWRITE_WORD_WRAPPING_NO_WRAP,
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
    MonitorFromPoint, PAINTSTRUCT,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::AttachThreadInput;
use windows::Win32::UI::Controls::MARGINS;
use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
use windows::Win32::UI::Input::KeyboardAndMouse::SetFocus;
use windows::Win32::UI::WindowsAndMessaging::{
    BringWindowToTop, CREATESTRUCTW, CreateWindowExW, DefWindowProcW, DestroyWindow, GWLP_USERDATA,
    GetClientRect, GetCursorPos, GetForegroundWindow, GetSystemMetrics, GetWindowLongPtrW,
    GetWindowThreadProcessId, HTCLIENT, HWND_TOPMOST, IDC_ARROW, KillTimer, LoadCursorW,
    RegisterClassExW, SM_CXSCREEN, SM_CYSCREEN, SW_HIDE, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOZORDER,
    SWP_SHOWWINDOW, SetForegroundWindow, SetTimer, SetWindowLongPtrW, SetWindowPos, ShowWindow,
    SwitchToThisWindow, WA_INACTIVE, WM_ACTIVATE, WM_CHAR, WM_CLOSE, WM_ERASEBKGND, WM_KEYDOWN,
    WM_LBUTTONUP, WM_MOUSEWHEEL, WM_NCCALCSIZE, WM_NCCREATE, WM_NCHITTEST, WM_PAINT, WM_TIMER,
    WNDCLASSEXW, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP, WS_THICKFRAME,
};
use windows::core::{BOOL, PCWSTR};

use crate::app::App;
use crate::location_text::display_location;
use crate::messages::WM_APP_PALETTE_REFRESH;
use crate::tab_colors::color_rgb;
use crate::tab_index::{PaletteCommand, PaletteData, PaletteItem, TabEntry, filter_items};
use crate::win;
use uuid::Uuid;
use wxp_core::{Location, MAX_ALIAS_CHARS, MAX_LABEL_CHARS, WindowHandle};

pub(crate) const PALETTE_CLASS: &str = "WxpPaletteWindow";
pub(crate) const PALETTE_TITLE: &str = "WinExplorer+ Palette";
pub(crate) const TIMER_CARET: usize = 1;

const WIDTH: f32 = 660.0;
const SEARCH_HEIGHT: f32 = 56.0;
const ROW_HEIGHT: f32 = 46.0;
const FOOTER_HEIGHT: f32 = 34.0;
const MAX_ROWS: usize = 8;
const PADDING_X: f32 = 20.0;
const CORNER_RADIUS: f32 = 10.0;
const CARET_BLINK_MS: u32 = 530;

/// When true the palette clears to transparent and lets the DWM flyout
/// backdrop (acrylic) show through; when false it paints an opaque background.
const USE_BACKDROP: bool = true;

const HINT_TABS: &str = "↑↓ move   Enter open   Ctrl+Del close   F2 alias   F3 color   Esc close";
const HINT_COMMANDS: &str = "↑↓ move    Enter run    Esc close";
const HINT_PRESETS: &str = "↑↓ move   Enter restore   F2 rename   Del delete   Esc close";
const HINT_ALIAS: &str = "Enter save alias    Esc cancel    empty clears alias";
const HINT_PRESET_RENAME: &str = "Enter save name    Esc cancel";
const PLACEHOLDER_TABS: &str = "Search tabs or type > for commands";
const PLACEHOLDER_ALIAS: &str = "New alias (empty clears)";
const PLACEHOLDER_PRESET_NAME: &str = "New preset name";
const EMPTY_TABS: &str = "No Explorer tabs found";
const EMPTY_COMMANDS: &str = "No matching commands";
const EMPTY_PRESET_RENAME: &str = "Type a new preset name";

/// Logical-to-physical layout for the current window size and item count.
#[derive(Clone, Copy, Debug, Default)]
struct Metrics {
    search_h: i32,
    row_h: i32,
    footer_h: i32,
    list_top: i32,
    rows_visible: usize,
    width: i32,
    height: i32,
}

impl Metrics {
    fn compute(scale: f32, width: i32, items: usize) -> Self {
        let search_h = (SEARCH_HEIGHT * scale).round() as i32;
        let row_h = (ROW_HEIGHT * scale).round() as i32;
        let footer_h = (FOOTER_HEIGHT * scale).round() as i32;
        let rows_visible = items.clamp(1, MAX_ROWS);
        let height = search_h + rows_visible as i32 * row_h + footer_h;
        Self {
            search_h,
            row_h,
            footer_h,
            list_top: search_h,
            rows_visible,
            width,
            height,
        }
    }
}

struct Formats {
    title: IDWriteTextFormat,
    path: IDWriteTextFormat,
    query: IDWriteTextFormat,
    hint: IDWriteTextFormat,
    empty: IDWriteTextFormat,
}

struct Theme {
    base: D2D1_COLOR_F,
    text: D2D1_COLOR_F,
    secondary: D2D1_COLOR_F,
    hint: D2D1_COLOR_F,
    placeholder: D2D1_COLOR_F,
    separator: D2D1_COLOR_F,
    border: D2D1_COLOR_F,
    selection: D2D1_COLOR_F,
    accent: D2D1_COLOR_F,
}

impl Theme {
    fn new(dark: bool, accent: (f32, f32, f32)) -> Self {
        let base_alpha = if USE_BACKDROP { 0.0 } else { 1.0 };
        if dark {
            Self {
                base: rgba(0.125, 0.125, 0.125, base_alpha),
                text: gray(1.0),
                secondary: gray(0.72),
                hint: gray(0.58),
                placeholder: gray(0.62),
                separator: rgba(1.0, 1.0, 1.0, 0.10),
                border: rgba(1.0, 1.0, 1.0, 0.12),
                selection: rgba(accent.0, accent.1, accent.2, 0.34),
                accent: rgb(accent.0, accent.1, accent.2),
            }
        } else {
            Self {
                base: rgba(0.953, 0.953, 0.953, base_alpha),
                text: gray(0.10),
                secondary: gray(0.38),
                hint: gray(0.42),
                placeholder: gray(0.45),
                separator: rgba(0.0, 0.0, 0.0, 0.08),
                border: rgba(0.0, 0.0, 0.0, 0.10),
                selection: rgba(accent.0, accent.1, accent.2, 0.18),
                accent: rgb(accent.0, accent.1, accent.2),
            }
        }
    }
}

enum EditMode {
    Alias {
        window: WindowHandle,
        tab_index: u32,
        location: Location,
    },
    PresetRename {
        id: Uuid,
    },
}

/// State kept while the user edits an alias or a preset name in place of the
/// search query.
struct EditState {
    mode: EditMode,
    saved_query: String,
    saved_selected: usize,
    saved_scroll: usize,
}

/// Result of committing the inline alias editor.
pub(crate) struct AliasEditRequest {
    pub window: WindowHandle,
    pub tab_index: u32,
    pub location: Location,
    pub raw_alias: String,
}

struct PaletteBrushes {
    text: ID2D1SolidColorBrush,
    secondary: ID2D1SolidColorBrush,
    hint: ID2D1SolidColorBrush,
    placeholder: ID2D1SolidColorBrush,
    separator: ID2D1SolidColorBrush,
    border: ID2D1SolidColorBrush,
    selection: ID2D1SolidColorBrush,
    accent: ID2D1SolidColorBrush,
    scroll_track: ID2D1SolidColorBrush,
    scroll_thumb: ID2D1SolidColorBrush,
    color: ID2D1SolidColorBrush,
}

impl PaletteBrushes {
    fn new(
        target: &ID2D1HwndRenderTarget,
        theme: &Theme,
        dark: bool,
    ) -> windows::core::Result<Self> {
        let scroll_track_color = if dark {
            D2D1_COLOR_F {
                r: 1.0,
                g: 1.0,
                b: 1.0,
                a: 0.08,
            }
        } else {
            D2D1_COLOR_F {
                r: 0.0,
                g: 0.0,
                b: 0.0,
                a: 0.07,
            }
        };
        let scroll_thumb_color = if dark {
            D2D1_COLOR_F {
                r: 1.0,
                g: 1.0,
                b: 1.0,
                a: 0.32,
            }
        } else {
            D2D1_COLOR_F {
                r: 0.0,
                g: 0.0,
                b: 0.0,
                a: 0.28,
            }
        };
        // SAFETY: creates solid color brushes on our live render target.
        let (
            text,
            secondary,
            hint,
            placeholder,
            separator,
            border,
            selection,
            accent,
            scroll_track,
            scroll_thumb,
            color,
        ) = unsafe {
            (
                target.CreateSolidColorBrush(&theme.text, None)?,
                target.CreateSolidColorBrush(&theme.secondary, None)?,
                target.CreateSolidColorBrush(&theme.hint, None)?,
                target.CreateSolidColorBrush(&theme.placeholder, None)?,
                target.CreateSolidColorBrush(&theme.separator, None)?,
                target.CreateSolidColorBrush(&theme.border, None)?,
                target.CreateSolidColorBrush(&theme.selection, None)?,
                target.CreateSolidColorBrush(&theme.accent, None)?,
                target.CreateSolidColorBrush(&scroll_track_color, None)?,
                target.CreateSolidColorBrush(&scroll_thumb_color, None)?,
                target.CreateSolidColorBrush(&theme.text, None)?,
            )
        };
        Ok(Self {
            text,
            secondary,
            hint,
            placeholder,
            separator,
            border,
            selection,
            accent,
            scroll_track,
            scroll_thumb,
            color,
        })
    }
}

/// Command palette window, D2D resources and UI state.
pub(crate) struct Palette {
    hwnd: HWND,
    factory: ID2D1Factory,
    target: Option<ID2D1HwndRenderTarget>,
    target_size: (u32, u32),
    brushes: Option<PaletteBrushes>,
    write_factory: IDWriteFactory,
    formats: Option<Formats>,
    data: PaletteData,
    items: Vec<PaletteItem>,
    query: String,
    edit: Option<EditState>,
    open: bool,
    active: bool,
    activating: bool,
    selected: usize,
    scroll: usize,
    caret_visible: bool,
    caret_timer: bool,
    width: i32,
    height: i32,
    scale: f32,
    dark: bool,
    accent: (f32, f32, f32),
    metrics: Metrics,
}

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

    pub fn hwnd(&self) -> HWND {
        self.hwnd
    }

    pub fn is_open(&self) -> bool {
        self.open
    }

    /// Records that the window became active (WM_ACTIVATE with WA_ACTIVE).
    pub fn set_active(&mut self) {
        self.active = true;
    }

    /// Records deactivation; returns `true` when the window had been active,
    /// i.e. focus moved away from an open palette and it should hide.
    pub fn deactivate(&mut self) -> bool {
        let was_active = self.active;
        self.active = false;
        was_active
    }

    /// True while `open` is bringing the window to the foreground; transient
    /// `WM_ACTIVATE` deactivations during that window are ignored.
    pub fn is_activating(&self) -> bool {
        self.activating
    }

    pub fn selected_item(&self) -> Option<&PaletteItem> {
        self.items.get(self.selected)
    }

    pub fn page_size(&self) -> usize {
        self.metrics.rows_visible
    }

    pub fn is_editing(&self) -> bool {
        self.edit.is_some()
    }

    pub fn is_editing_alias(&self) -> bool {
        matches!(
            self.edit.as_ref().map(|edit| &edit.mode),
            Some(EditMode::Alias { .. })
        )
    }

    pub fn is_editing_preset(&self) -> bool {
        matches!(
            self.edit.as_ref().map(|edit| &edit.mode),
            Some(EditMode::PresetRename { .. })
        )
    }

    /// Enters inline alias editing for the selected tab. Returns `false` when
    /// the selected row is not a tab.
    pub fn begin_alias_edit(&mut self) -> bool {
        if !self.open || self.edit.is_some() {
            return false;
        }
        let Some(PaletteItem::Tab(tab)) = self.selected_item().cloned() else {
            return false;
        };
        self.edit = Some(EditState {
            mode: EditMode::Alias {
                window: tab.window,
                tab_index: tab.tab_index,
                location: tab.location,
            },
            saved_query: std::mem::take(&mut self.query),
            saved_selected: self.selected,
            saved_scroll: self.scroll,
        });
        self.query = tab.alias.unwrap_or_default();
        self.caret_visible = true;
        self.invalidate();
        true
    }

    /// Switches an open palette to inline preset renaming: the search field
    /// holds the current preset name and the result list collapses to a hint.
    pub fn begin_preset_rename(&mut self, id: Uuid, current_name: &str) {
        if !self.open || self.edit.is_some() {
            return;
        }
        self.edit = Some(EditState {
            mode: EditMode::PresetRename { id },
            saved_query: std::mem::take(&mut self.query),
            saved_selected: self.selected,
            saved_scroll: self.scroll,
        });
        self.query = current_name.to_owned();
        self.items.clear();
        self.selected = 0;
        self.scroll = 0;
        self.caret_visible = true;
        self.sync_size();
        self.invalidate();
    }

    /// Returns the preset id and trimmed input while renaming a preset.
    pub fn preset_rename_request(&self) -> Option<(Uuid, String)> {
        let edit = self.edit.as_ref()?;
        let EditMode::PresetRename { id } = edit.mode else {
            return None;
        };
        Some((id, self.query.trim().to_owned()))
    }

    /// Leaves alias editing without changing the query or selection.
    pub fn cancel_alias_edit(&mut self) {
        if !self.is_editing_alias() {
            return;
        }
        let Some(edit) = self.edit.take() else {
            return;
        };
        self.query = edit.saved_query;
        self.selected = edit.saved_selected.min(self.items.len().saturating_sub(1));
        self.scroll = edit.saved_scroll;
        self.clamp_scroll();
        self.caret_visible = true;
        self.invalidate();
    }

    /// Leaves preset renaming and restores the previous command/preset list.
    pub fn cancel_preset_rename(&mut self) {
        if !self.is_editing_preset() {
            return;
        }
        let Some(edit) = self.edit.take() else {
            return;
        };
        self.query = edit.saved_query;
        self.items = filter_items(&self.data, &self.query);
        self.selected = edit.saved_selected.min(self.items.len().saturating_sub(1));
        self.scroll = edit.saved_scroll;
        self.clamp_scroll();
        self.caret_visible = true;
        self.sync_size();
        self.invalidate();
    }

    /// Finishes alias editing and returns the requested tab and raw alias
    /// text (trimmed; empty means "clear"). The previous query and selection
    /// are restored; the caller validates and applies the alias.
    pub fn commit_alias_edit(&mut self) -> Option<AliasEditRequest> {
        if !self.is_editing_alias() {
            return None;
        }
        let edit = self.edit.take()?;
        let EditMode::Alias {
            window,
            tab_index,
            location,
        } = edit.mode
        else {
            return None;
        };
        let raw_alias = self.query.trim().to_owned();
        self.query = edit.saved_query;
        self.selected = edit.saved_selected.min(self.items.len().saturating_sub(1));
        self.scroll = edit.saved_scroll;
        self.clamp_scroll();
        self.caret_visible = true;
        self.invalidate();
        Some(AliasEditRequest {
            window,
            tab_index,
            location,
            raw_alias,
        })
    }

    /// Shows the palette with `data` and an empty query.
    pub fn open(&mut self, data: PaletteData) {
        self.data = data;
        self.edit = None;
        self.query.clear();
        self.selected = 0;
        self.scroll = 0;
        self.items = filter_items(&self.data, &self.query);
        self.dark = system_uses_dark_theme();
        self.accent = accent_color();
        self.brushes = None;

        let (work, dpi) = cursor_monitor_work_area();
        self.scale = dpi as f32 / 96.0;
        match create_formats(&self.write_factory, self.scale) {
            Ok(formats) => self.formats = Some(formats),
            Err(error) => tracing::warn!(%error, "palette: cannot create text formats"),
        }

        let width = (WIDTH * self.scale).round() as i32;
        self.width = width;
        self.metrics = Metrics::compute(self.scale, width, self.items.len());
        self.height = self.metrics.height;

        let work_width = work.right - work.left;
        let work_height = work.bottom - work.top;
        let x = work.left + ((work_width - width) / 2).max(0);
        let max_y = (work.bottom - self.height).max(work.top);
        let preferred_y = work.top + ((work_height - self.height).max(0) as f64 * 0.20) as i32;
        let y = preferred_y.clamp(work.top, max_y);

        self.open = true;
        self.active = false;
        self.caret_visible = true;
        apply_dwm_attributes(self.hwnd, self.dark);

        // SAFETY: all handles are valid; the window is repositioned, shown and activated.
        self.activating = true;
        unsafe {
            let _ = SetWindowPos(
                self.hwnd,
                Some(HWND_TOPMOST),
                x,
                y,
                width,
                self.height,
                SWP_SHOWWINDOW,
            );
            force_foreground(self.hwnd);
            if self.caret_timer {
                let _ = KillTimer(Some(self.hwnd), TIMER_CARET);
            }
            self.caret_timer = SetTimer(Some(self.hwnd), TIMER_CARET, CARET_BLINK_MS, None) != 0;
            let _ = InvalidateRect(Some(self.hwnd), None, false);
        }
        self.activating = false;
    }

    /// Hides the palette without destroying it and releases the resources
    /// that depend on the visible window: the Direct2D render target, brushes,
    /// DirectWrite formats and cached palette data. They are recreated on the
    /// next `open`/paint, so a closed palette does not retain a full-size
    /// software surface in memory.
    pub fn hide(&mut self) {
        if !self.open {
            return;
        }
        self.open = false;
        self.active = false;
        self.edit = None;
        // SAFETY: hides our topmost window and stops the caret timer.
        unsafe {
            let _ = ShowWindow(self.hwnd, SW_HIDE);
            if self.caret_timer {
                let _ = KillTimer(Some(self.hwnd), TIMER_CARET);
                self.caret_timer = false;
            }
        }
        self.target = None;
        self.target_size = (0, 0);
        self.brushes = None;
        self.formats = None;
        self.data = PaletteData::default();
        self.items = Vec::new();
        self.query = String::new();
        self.selected = 0;
        self.scroll = 0;
    }

    /// Destroys the window (called on application shutdown).
    pub fn destroy(mut self) {
        self.hide();
        // SAFETY: `self.hwnd` is the window created in `create` and not destroyed yet.
        unsafe {
            let _ = DestroyWindow(self.hwnd);
        }
    }

    /// Replaces only live tabs, keeping commands (session/preset menu) as-is.
    /// Periodic refreshes use this so they do not re-read disk files.
    pub fn set_tabs(&mut self, tabs: Vec<TabEntry>) {
        if self.data.tabs == tabs {
            return;
        }
        self.data.tabs = tabs;
        self.refresh_filter();
    }

    fn refresh_filter(&mut self) {
        if self.edit.is_some() {
            return;
        }
        let selected = self.selected;
        self.items = filter_items(&self.data, &self.query);
        self.selected = selected.min(self.items.len().saturating_sub(1));
        self.clamp_scroll();
        self.sync_size();
        self.invalidate();
    }

    fn refilter(&mut self) {
        self.items = filter_items(&self.data, &self.query);
        self.selected = 0;
        self.scroll = 0;
        self.sync_size();
        self.invalidate();
    }

    fn sync_size(&mut self) {
        let metrics = Metrics::compute(self.scale, self.width, self.items.len());
        self.metrics = metrics;
        if self.height != metrics.height {
            self.height = metrics.height;
            if self.open {
                // SAFETY: resizes our window in place without activating it.
                let _ = unsafe {
                    SetWindowPos(
                        self.hwnd,
                        None,
                        0,
                        0,
                        self.width,
                        self.height,
                        SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE,
                    )
                };
            }
        }
    }

    pub fn push_char(&mut self, ch: char) -> bool {
        if !self.open {
            return false;
        }
        let limit = self.edit.as_ref().map(|edit| match &edit.mode {
            EditMode::Alias { .. } => MAX_ALIAS_CHARS,
            EditMode::PresetRename { .. } => MAX_LABEL_CHARS,
        });
        if !append_query_char(&mut self.query, ch, limit) {
            return false;
        }
        if self.edit.is_some() {
            self.invalidate();
        } else {
            self.refilter();
        }
        true
    }

    pub fn backspace(&mut self) -> bool {
        if !self.open || self.query.pop().is_none() {
            return false;
        }
        if self.edit.is_some() {
            self.invalidate();
        } else {
            self.refilter();
        }
        true
    }

    pub fn move_selection(&mut self, delta: isize) -> bool {
        if self.items.is_empty() {
            return false;
        }
        let max = self.items.len() as isize - 1;
        let next = (self.selected as isize + delta).clamp(0, max) as usize;
        let changed = next != self.selected;
        self.selected = next;
        self.ensure_visible();
        if changed {
            self.invalidate();
        }
        changed
    }

    pub fn select_first(&mut self) {
        if self.selected != 0 && !self.items.is_empty() {
            self.selected = 0;
            self.scroll = 0;
            self.invalidate();
        }
    }

    pub fn select_last(&mut self) {
        if !self.items.is_empty() && self.selected + 1 != self.items.len() {
            self.selected = self.items.len() - 1;
            self.ensure_visible();
            self.invalidate();
        }
    }

    pub fn select_row(&mut self, row: usize) {
        if row < self.items.len() {
            self.selected = row;
            self.ensure_visible();
            self.invalidate();
        }
    }

    pub fn row_at(&self, x: i32, y: i32) -> Option<usize> {
        let m = self.metrics;
        if x < 0 || x >= m.width || self.items.is_empty() {
            return None;
        }
        let list_bottom = m.list_top + m.rows_visible as i32 * m.row_h;
        if y < m.list_top || y >= list_bottom {
            return None;
        }
        let row = self.scroll + ((y - m.list_top) / m.row_h) as usize;
        (row < self.items.len()).then_some(row)
    }

    pub fn toggle_caret(&mut self) {
        if !self.open {
            return;
        }
        self.caret_visible = !self.caret_visible;
        self.invalidate();
    }

    fn ensure_visible(&mut self) {
        let visible = self.metrics.rows_visible.max(1);
        if self.selected < self.scroll {
            self.scroll = self.selected;
        } else if self.selected >= self.scroll + visible {
            self.scroll = self.selected + 1 - visible;
        }
        self.clamp_scroll();
    }

    fn clamp_scroll(&mut self) {
        let visible = self.metrics.rows_visible.max(1);
        let max_scroll = self.items.len().saturating_sub(visible);
        if self.scroll > max_scroll {
            self.scroll = max_scroll;
        }
    }

    fn invalidate(&self) {
        // SAFETY: asks the system to repaint our window.
        let _ = unsafe { InvalidateRect(Some(self.hwnd), None, false) };
    }

    fn create_target(&mut self) -> anyhow::Result<()> {
        let mut rect = RECT::default();
        // SAFETY: valid window handle and out pointer.
        unsafe { GetClientRect(self.hwnd, &mut rect) }.context("GetClientRect(palette)")?;
        let size = D2D_SIZE_U {
            width: (rect.right - rect.left).max(1) as u32,
            height: (rect.bottom - rect.top).max(1) as u32,
        };
        // The software rasterizer avoids allocating a D3D11 hardware device
        // (~45 MB private bytes on this machine) for a small transient popup;
        // rendering itself still goes through Direct2D/DirectWrite and the
        // Win11 backdrop/rounded corners.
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
            .context("CreateHwndRenderTarget")?;
        self.target = Some(target);
        self.target_size = (size.width, size.height);
        self.brushes = None;
        Ok(())
    }

    /// Paints the palette into its window. Safe to call from WM_PAINT.
    pub fn render(&mut self) {
        if !self.open {
            return;
        }
        if self.target.is_none() {
            if let Err(error) = self.create_target() {
                tracing::warn!(%error, "palette: cannot create the render target");
                return;
            }
        }
        let Some(target) = self.target.clone() else {
            return;
        };

        let mut rect = RECT::default();
        // SAFETY: valid window handle and out pointer.
        if unsafe { GetClientRect(self.hwnd, &mut rect) }.is_ok() {
            let width = (rect.right - rect.left).max(1) as u32;
            let height = (rect.bottom - rect.top).max(1) as u32;
            if (width, height) != self.target_size {
                let size = D2D_SIZE_U { width, height };
                // Brushes are bound to the target; rebuild them for the resized one.
                self.brushes = None;
                // SAFETY: resizes the render target to the new client area.
                if unsafe { target.Resize(&size) }.is_ok() {
                    self.target_size = (width, height);
                } else {
                    self.target = None;
                    return;
                }
            }
        }

        let theme = Theme::new(self.dark, self.accent);
        if let Err(error) = self.ensure_brushes(&target, &theme) {
            tracing::warn!(%error, "palette: cannot create the solid color brushes");
            self.target = None;
            self.target_size = (0, 0);
            self.brushes = None;
            self.invalidate();
            return;
        }
        let result = (|| -> windows::core::Result<()> {
            // SAFETY: BeginDraw/Clear/EndDraw are paired on our own render target.
            unsafe {
                target.BeginDraw();
                target.Clear(Some(&theme.base));
            }
            self.draw(&target)?;
            // SAFETY: pairs with BeginDraw above.
            unsafe { target.EndDraw(None, None) }
        })();
        if result.is_err() {
            self.target = None;
            self.target_size = (0, 0);
            self.brushes = None;
            self.invalidate();
        }
    }

    fn ensure_brushes(
        &mut self,
        target: &ID2D1HwndRenderTarget,
        theme: &Theme,
    ) -> windows::core::Result<()> {
        if self.brushes.is_none() {
            self.brushes = Some(PaletteBrushes::new(target, theme, self.dark)?);
        }
        Ok(())
    }

    fn draw(&self, target: &ID2D1HwndRenderTarget) -> windows::core::Result<()> {
        let Some(formats) = &self.formats else {
            return Ok(());
        };
        let Some(brushes) = &self.brushes else {
            return Ok(());
        };
        let PaletteBrushes {
            text: text_brush,
            secondary: secondary_brush,
            hint: hint_brush,
            placeholder: placeholder_brush,
            separator: separator_brush,
            border: border_brush,
            selection: selection_brush,
            accent: accent_brush,
            scroll_track: scroll_track_brush,
            scroll_thumb: scroll_thumb_brush,
            color: color_brush,
        } = brushes;
        let scale = self.scale;
        let m = self.metrics;
        let width = m.width as f32;
        let height = m.height as f32;

        // Outer border (DWM draws the shadow and rounds the corners).
        let border = rounded_rect(0.5, 0.5, width - 0.5, height - 0.5, CORNER_RADIUS * scale);
        // SAFETY: all resources live during the call.
        unsafe {
            target.DrawRoundedRectangle(&border, border_brush, 1.0, None::<&ID2D1StrokeStyle>);
        }

        // Search field.
        let pad = PADDING_X * scale;
        let search_h = m.search_h as f32;
        let query_rect = D2D_RECT_F {
            left: pad,
            top: 0.0,
            right: width - pad,
            bottom: search_h,
        };
        let editing = self.edit.is_some();
        let preset_rename = self.is_editing_preset();
        let command_mode = !editing && self.query.starts_with('>');
        let query_text_width = if self.query.is_empty() {
            0.0
        } else {
            self.measure_text_width(&self.query, &formats.query)
        };
        // Keep the caret visible by showing the tail of a very long query.
        let query_overflow =
            (query_text_width - (query_rect.right - query_rect.left - 3.0 * scale)).max(0.0);
        let mut query_draw_rect = query_rect;
        query_draw_rect.left -= query_overflow;
        if self.query.is_empty() {
            let placeholder = if preset_rename {
                PLACEHOLDER_PRESET_NAME
            } else if editing {
                PLACEHOLDER_ALIAS
            } else {
                PLACEHOLDER_TABS
            };
            draw_text(
                target,
                placeholder,
                &formats.query,
                &query_rect,
                placeholder_brush,
            );
        } else {
            draw_text(
                target,
                &self.query,
                &formats.query,
                &query_draw_rect,
                text_brush,
            );
        }
        if self.caret_visible {
            let caret_x = (pad + query_text_width).min(width - pad - 2.0 * scale);
            let caret_height = 24.0 * scale;
            let caret_top = (search_h - caret_height) / 2.0;
            // SAFETY: draws a thin caret rectangle into our render target.
            unsafe {
                target.FillRectangle(
                    &D2D_RECT_F {
                        left: caret_x,
                        top: caret_top,
                        right: caret_x + 1.5 * scale,
                        bottom: caret_top + caret_height,
                    },
                    text_brush,
                );
            }
        }
        // SAFETY: draws the separator or the accent underline while editing an
        // alias (independent of caret blink).
        unsafe {
            if editing {
                target.FillRectangle(
                    &D2D_RECT_F {
                        left: pad,
                        top: search_h - 2.0 * scale,
                        right: width - pad,
                        bottom: search_h,
                    },
                    accent_brush,
                );
            } else {
                target.FillRectangle(
                    &D2D_RECT_F {
                        left: 0.0,
                        top: search_h - 1.0,
                        right: width,
                        bottom: search_h,
                    },
                    separator_brush,
                );
            }
        }

        // Result list.
        let row_h = m.row_h as f32;
        let list_top = m.list_top as f32;
        if self.items.is_empty() {
            let message = if preset_rename {
                EMPTY_PRESET_RENAME
            } else if command_mode {
                EMPTY_COMMANDS
            } else {
                EMPTY_TABS
            };
            let empty_rect = D2D_RECT_F {
                left: pad + 8.0 * scale,
                top: list_top,
                right: width - pad,
                bottom: list_top + row_h,
            };
            draw_text(
                target,
                message,
                &formats.empty,
                &empty_rect,
                placeholder_brush,
            );
        } else {
            let end = (self.scroll + m.rows_visible).min(self.items.len());
            for index in self.scroll..end {
                let slot = (index - self.scroll) as f32;
                let top = list_top + slot * row_h;
                let selected = index == self.selected;
                if selected {
                    let highlight = rounded_rect(
                        8.0 * scale,
                        top + 3.0 * scale,
                        width - 8.0 * scale,
                        top + row_h - 3.0 * scale,
                        6.0 * scale,
                    );
                    let bar = rounded_rect(
                        14.0 * scale,
                        top + 13.0 * scale,
                        17.0 * scale,
                        top + row_h - 13.0 * scale,
                        1.5 * scale,
                    );
                    // SAFETY: draws selection background and accent bar.
                    unsafe {
                        target.FillRoundedRectangle(&highlight, selection_brush);
                        target.FillRoundedRectangle(&bar, accent_brush);
                    }
                }
                match &self.items[index] {
                    PaletteItem::Tab(tab) => {
                        let left = 28.0 * scale;
                        let right = width - pad - 29.0 * scale;
                        let location_text = display_location(&tab.location);
                        let combined;
                        let secondary: &str = if tab.alias.is_some() {
                            match location_text.as_deref() {
                                Some(location) => {
                                    combined = format!("{}  ·  {}", tab.title, location);
                                    &combined
                                }
                                None => tab.title.as_str(),
                            }
                        } else {
                            location_text.as_deref().unwrap_or("")
                        };
                        let title_top = if secondary.is_empty() {
                            top + ((row_h - 20.0 * scale) / 2.0).max(0.0)
                        } else {
                            top + 3.0 * scale
                        };
                        let title_rect = D2D_RECT_F {
                            left,
                            top: title_top,
                            right,
                            bottom: title_top + 20.0 * scale,
                        };
                        draw_text(
                            target,
                            tab.display_title(),
                            &formats.title,
                            &title_rect,
                            text_brush,
                        );
                        if !secondary.is_empty() {
                            let path_rect = D2D_RECT_F {
                                left,
                                top: top + 22.0 * scale,
                                right,
                                bottom: top + row_h - 3.0 * scale,
                            };
                            draw_text(
                                target,
                                secondary,
                                &formats.path,
                                &path_rect,
                                secondary_brush,
                            );
                        }
                        if let Some(color) = tab.color {
                            let (red, green, blue) = color_rgb(color);
                            let swatch_color = D2D1_COLOR_F {
                                r: red,
                                g: green,
                                b: blue,
                                a: 1.0,
                            };
                            let swatch = rounded_rect(
                                width - pad - 23.0 * scale,
                                top + row_h / 2.0 - 5.0 * scale,
                                width - pad - 13.0 * scale,
                                top + row_h / 2.0 + 5.0 * scale,
                                2.5 * scale,
                            );
                            // SAFETY: recolors our private brush and fills the swatch.
                            unsafe {
                                color_brush.SetColor(&swatch_color);
                                color_brush.SetOpacity(1.0);
                                target.FillRoundedRectangle(&swatch, color_brush);
                            }
                        }
                        if tab.active {
                            let dot = rounded_rect(
                                width - pad - 8.0 * scale,
                                top + row_h / 2.0 - 3.0 * scale,
                                width - pad - 2.0 * scale,
                                top + row_h / 2.0 + 3.0 * scale,
                                3.0 * scale,
                            );
                            // SAFETY: marks the currently active tab with an accent dot.
                            unsafe {
                                target.FillRoundedRectangle(&dot, accent_brush);
                            }
                        }
                    }
                    PaletteItem::Command(command) => {
                        let command_rect = D2D_RECT_F {
                            left: 28.0 * scale,
                            top: top + 3.0 * scale,
                            right: width - pad,
                            bottom: top + row_h - 3.0 * scale,
                        };
                        draw_text(
                            target,
                            &command.label,
                            &formats.title,
                            &command_rect,
                            text_brush,
                        );
                    }
                }
            }
        }

        if self.items.len() > m.rows_visible {
            let list_height = m.rows_visible as f32 * row_h;
            let track_left = width - 5.0 * scale;
            let track_right = width - 2.0 * scale;
            let track_top = list_top + 6.0 * scale;
            let track_bottom = list_top + list_height - 6.0 * scale;
            let track_height = (track_bottom - track_top).max(1.0);
            let track = rounded_rect(
                track_left,
                track_top,
                track_right,
                track_bottom,
                1.5 * scale,
            );
            let thumb_height = (track_height * m.rows_visible as f32 / self.items.len() as f32)
                .max((22.0 * scale).min(track_height))
                .min(track_height);
            let max_scroll = self.items.len().saturating_sub(m.rows_visible);
            let fraction = if max_scroll == 0 {
                0.0
            } else {
                self.scroll as f32 / max_scroll as f32
            };
            let thumb_top = track_top + (track_height - thumb_height) * fraction;
            let thumb = rounded_rect(
                track_left,
                thumb_top,
                track_right,
                thumb_top + thumb_height,
                1.5 * scale,
            );
            // SAFETY: draws the scrollbar track and thumb into our render target.
            unsafe {
                target.FillRoundedRectangle(&track, scroll_track_brush);
                target.FillRoundedRectangle(&thumb, scroll_thumb_brush);
            }
        }

        // Footer hint.
        let footer_top = height - m.footer_h as f32;
        // SAFETY: draws the separator above the hint.
        unsafe {
            target.FillRectangle(
                &D2D_RECT_F {
                    left: 0.0,
                    top: footer_top,
                    right: width,
                    bottom: footer_top + 1.0,
                },
                separator_brush,
            );
        }
        let selected_preset = self.selected_item().is_some_and(|item| {
            matches!(
                item,
                PaletteItem::Command(command)
                    if matches!(command.action, PaletteCommand::RestorePreset { .. })
            )
        });
        let hint = if preset_rename {
            HINT_PRESET_RENAME
        } else if editing {
            HINT_ALIAS
        } else if command_mode && selected_preset {
            HINT_PRESETS
        } else if command_mode {
            HINT_COMMANDS
        } else {
            HINT_TABS
        };
        let hint_rect = D2D_RECT_F {
            left: pad,
            top: footer_top,
            right: width - pad,
            bottom: height,
        };
        draw_text(target, hint, &formats.hint, &hint_rect, hint_brush);

        Ok(())
    }

    fn measure_text_width(&self, text: &str, format: &IDWriteTextFormat) -> f32 {
        let buffer = utf16(text);
        // SAFETY: creates a temporary layout from live factories/formats and reads its metrics.
        unsafe {
            if let Ok(layout) = self
                .write_factory
                .CreateTextLayout(&buffer, format, 10_000.0, 100.0)
            {
                let mut metrics = DWRITE_TEXT_METRICS::default();
                if layout.GetMetrics(&mut metrics).is_ok() {
                    return metrics.widthIncludingTrailingWhitespace;
                }
            }
        }
        text.chars().count() as f32 * 10.0 * self.scale
    }
}

/// Window procedure of the palette window.
///
/// # Safety
/// Called by Windows with a valid window handle.
pub(crate) unsafe extern "system" fn palette_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    // Borderless custom frame: the whole window rect is client area.
    if msg == WM_NCCALCSIZE && wparam.0 != 0 {
        return LRESULT(0);
    }
    // No resize borders; the palette is not resizable by the user.
    if msg == WM_NCHITTEST {
        return LRESULT(HTCLIENT as isize);
    }
    // D2D paints every pixel; skip the default background erase.
    if msg == WM_ERASEBKGND {
        return LRESULT(1);
    }

    if msg == WM_NCCREATE {
        let create = lparam.0 as *const CREATESTRUCTW;
        if !create.is_null() {
            // SAFETY: lpCreateParams is the App pointer passed by Palette::create.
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
        // SAFETY: default handling before the pointer is installed or after it is cleared.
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
            app.palette_render();
            // SAFETY: pairs with BeginPaint above.
            unsafe {
                let _ = EndPaint(hwnd, &paint);
            }
            LRESULT(0)
        }
        WM_CHAR => {
            if let Some(ch) = char::from_u32(wparam.0 as u32) {
                if ch >= ' ' && ch != '\u{7f}' {
                    app.palette_input_char(ch);
                }
            }
            LRESULT(0)
        }
        WM_KEYDOWN => {
            app.palette_key(wparam.0 as u32);
            LRESULT(0)
        }
        WM_TIMER => {
            if wparam.0 == TIMER_CARET {
                app.palette_toggle_caret();
            }
            LRESULT(0)
        }
        WM_LBUTTONUP => {
            let x = (lparam.0 & 0xFFFF) as i16 as i32;
            let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
            app.palette_click(x, y);
            LRESULT(0)
        }
        WM_MOUSEWHEEL => {
            let delta = ((wparam.0 >> 16) & 0xFFFF) as i16 as i32;
            if delta != 0 {
                app.palette_wheel(delta);
            }
            LRESULT(0)
        }
        WM_ACTIVATE => {
            if (wparam.0 & 0xFFFF) as u32 == WA_INACTIVE {
                // Hide only when the palette actually had focus before: showing an
                // inactive palette may deliver WA_INACTIVE before/without activation.
                // Transient deactivations while we bring the palette to the
                // foreground inside `open` must not hide it again.
                if !app.palette_is_activating() && app.palette_deactivate() {
                    app.hide_palette();
                }
            } else {
                app.palette_set_active();
            }
            LRESULT(0)
        }
        WM_APP_PALETTE_REFRESH => {
            app.refresh_palette_data();
            LRESULT(0)
        }
        WM_CLOSE => {
            app.hide_palette();
            LRESULT(0)
        }
        // SAFETY: default handling for all other messages.
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

fn create_formats(factory: &IDWriteFactory, scale: f32) -> anyhow::Result<Formats> {
    Ok(Formats {
        title: create_format(factory, 14.5 * scale, DWRITE_FONT_WEIGHT_SEMI_BOLD, true)?,
        path: create_format(factory, 11.5 * scale, DWRITE_FONT_WEIGHT_NORMAL, true)?,
        query: create_format(factory, 19.0 * scale, DWRITE_FONT_WEIGHT_NORMAL, false)?,
        hint: create_format(factory, 11.5 * scale, DWRITE_FONT_WEIGHT_NORMAL, false)?,
        empty: create_format(factory, 13.0 * scale, DWRITE_FONT_WEIGHT_NORMAL, false)?,
    })
}

fn create_format(
    factory: &IDWriteFactory,
    size: f32,
    weight: DWRITE_FONT_WEIGHT,
    ellipsis: bool,
) -> anyhow::Result<IDWriteTextFormat> {
    let locale = win::wide("en-US");
    let format =
        match create_format_with_family(factory, "Segoe UI Variable Text", size, weight, &locale) {
            Ok(format) => format,
            Err(_) => create_format_with_family(factory, "Segoe UI", size, weight, &locale)?,
        };
    // SAFETY: `format` is a live interface; the setters copy their arguments.
    unsafe {
        format.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP)?;
        format.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER)?;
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

fn apply_dwm_attributes(hwnd: HWND, dark: bool) {
    // SAFETY: all pointers refer to initialized values that live for the duration of each call.
    unsafe {
        let backdrop = DWMSBT_TRANSIENTWINDOW;
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_SYSTEMBACKDROP_TYPE,
            &backdrop as *const _ as *const std::ffi::c_void,
            size_of_val(&backdrop) as u32,
        );
        let dark_flag: i32 = i32::from(dark);
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_USE_IMMERSIVE_DARK_MODE,
            &dark_flag as *const _ as *const std::ffi::c_void,
            size_of_val(&dark_flag) as u32,
        );
        let corner = DWMWCP_ROUND;
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_WINDOW_CORNER_PREFERENCE,
            &corner as *const _ as *const std::ffi::c_void,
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

/// Brings the palette to the foreground even when another application owns
/// the foreground window: temporarily attaches our input queue to the current
/// foreground thread, then brings our window to the top and activates it.
pub(crate) fn force_foreground(hwnd: HWND) {
    // SAFETY: all handles are valid; AttachThreadInput pairs are balanced.
    unsafe {
        let foreground = GetForegroundWindow();
        let foreground_thread = GetWindowThreadProcessId(foreground, None);
        // The palette window belongs to the current (UI) thread.
        let current_thread = GetWindowThreadProcessId(hwnd, None);
        let attached = foreground_thread != 0
            && foreground_thread != current_thread
            && AttachThreadInput(current_thread, foreground_thread, true).as_bool();
        let _ = BringWindowToTop(hwnd);
        let _ = SetForegroundWindow(hwnd);
        if attached {
            let _ = AttachThreadInput(current_thread, foreground_thread, false);
        }
        let _ = SetFocus(Some(hwnd));
        if GetForegroundWindow() != hwnd {
            // Fallback for foreground-lock cases where SetForegroundWindow is denied.
            SwitchToThisWindow(hwnd, true);
            let _ = SetFocus(Some(hwnd));
        }
        if GetForegroundWindow() != hwnd {
            tracing::warn!("desktop: could not bring the window to the foreground");
        }
    }
}

fn cursor_monitor_work_area() -> (RECT, u32) {
    let mut point = POINT::default();
    // SAFETY: valid out pointer; failure keeps the default point.
    unsafe {
        let _ = GetCursorPos(&mut point);
    }
    // SAFETY: MonitorFromPoint never fails (falls back to the nearest monitor).
    let monitor = unsafe { MonitorFromPoint(point, MONITOR_DEFAULTTONEAREST) };
    let mut info = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        rcMonitor: RECT::default(),
        rcWork: RECT::default(),
        dwFlags: 0,
    };
    // SAFETY: `info.cbSize` is set and the pointer is valid.
    let work = if unsafe { GetMonitorInfoW(monitor, &mut info) }.as_bool() {
        info.rcWork
    } else {
        // SAFETY: reads primary screen metrics.
        let (width, height) =
            unsafe { (GetSystemMetrics(SM_CXSCREEN), GetSystemMetrics(SM_CYSCREEN)) };
        RECT {
            left: 0,
            top: 0,
            right: width,
            bottom: height,
        }
    };
    let mut dpi_x = 96u32;
    let mut dpi_y = 96u32;
    // SAFETY: both out pointers are valid; failure keeps the 96 DPI fallback.
    let _ = unsafe { GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dpi_x, &mut dpi_y) };
    (work, dpi_x.max(96))
}

pub(crate) fn system_uses_dark_theme() -> bool {
    use winreg::RegKey;
    use winreg::enums::HKEY_CURRENT_USER;

    let current_user = RegKey::predef(HKEY_CURRENT_USER);
    current_user
        .open_subkey(r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize")
        .and_then(|key| key.get_value::<u32, _>("AppsUseLightTheme"))
        .map(|light| light == 0)
        .unwrap_or(false)
}

pub(crate) fn accent_color() -> (f32, f32, f32) {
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

fn utf16(text: &str) -> Vec<u16> {
    text.encode_utf16().collect()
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

fn rounded_rect(left: f32, top: f32, right: f32, bottom: f32, radius: f32) -> D2D1_ROUNDED_RECT {
    D2D1_ROUNDED_RECT {
        rect: D2D_RECT_F {
            left,
            top,
            right,
            bottom,
        },
        radiusX: radius,
        radiusY: radius,
    }
}

fn rgb(r: f32, g: f32, b: f32) -> D2D1_COLOR_F {
    D2D1_COLOR_F { r, g, b, a: 1.0 }
}

fn rgba(r: f32, g: f32, b: f32, a: f32) -> D2D1_COLOR_F {
    D2D1_COLOR_F { r, g, b, a }
}

fn gray(value: f32) -> D2D1_COLOR_F {
    rgb(value, value, value)
}

/// Appends `ch` to `query`, enforcing a character limit when editing labels.
fn append_query_char(query: &mut String, ch: char, limit: Option<usize>) -> bool {
    if limit.is_some_and(|max| query.chars().count() >= max) {
        return false;
    }
    query.push(ch);
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn editing_query_is_capped_at_alias_or_preset_limit_but_search_is_not() {
        let mut alias = "я".repeat(MAX_ALIAS_CHARS - 1);
        assert!(append_query_char(&mut alias, 'x', Some(MAX_ALIAS_CHARS)));
        assert_eq!(alias.chars().count(), MAX_ALIAS_CHARS);
        assert!(!append_query_char(&mut alias, 'y', Some(MAX_ALIAS_CHARS)));
        assert_eq!(alias.chars().count(), MAX_ALIAS_CHARS);

        let mut preset = "p".repeat(MAX_LABEL_CHARS);
        assert!(!append_query_char(&mut preset, 'q', Some(MAX_LABEL_CHARS)));

        let mut search = "a".repeat(MAX_LABEL_CHARS);
        assert!(append_query_char(&mut search, 'b', None));
        assert_eq!(search.chars().count(), MAX_LABEL_CHARS + 1);
    }

    #[test]
    fn creates_hit_tests_and_destroys_the_palette_window() {
        let palette = Palette::create(std::ptr::null_mut()).expect("palette window");
        let hwnd = palette.hwnd();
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
        let erase = unsafe {
            windows::Win32::UI::WindowsAndMessaging::SendMessageW(
                hwnd,
                windows::Win32::UI::WindowsAndMessaging::WM_ERASEBKGND,
                Some(windows::Win32::Foundation::WPARAM(0)),
                Some(windows::Win32::Foundation::LPARAM(0)),
            )
        };
        assert_eq!(erase.0, 1);
        palette.destroy();
        assert!(
            !unsafe { windows::Win32::UI::WindowsAndMessaging::IsWindow(Some(hwnd)) }.as_bool()
        );
    }
}
