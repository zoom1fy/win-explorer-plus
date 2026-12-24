//! Modal window picker for "Save current window as preset".
//!
//! When several Explorer windows are open, the user chooses which window to
//! capture instead of relying on an implicit Z-order rule. The dialog matches
//! `message_dialog`: borderless Direct2D/DirectWrite, DWM backdrop, theme and
//! accent from the palette, DPI scaling, keyboard and mouse support, and a
//! modal message loop that disables the owner while open.
//!
//! Candidate collection and formatting live here too; the pure model,
//! layout and hit-testing functions are unit-tested without Windows.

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
    DWRITE_TEXT_ALIGNMENT, DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT_LEADING,
    DWRITE_TRIMMING, DWRITE_TRIMMING_GRANULARITY_CHARACTER, DWRITE_WORD_WRAPPING_NO_WRAP,
    DWriteCreateFactory, IDWriteFactory, IDWriteFontCollection, IDWriteInlineObject,
    IDWriteTextFormat,
};
use windows::Win32::Graphics::Dwm::{
    DWMSBT_TRANSIENTWINDOW, DWMWA_SYSTEMBACKDROP_TYPE, DWMWA_USE_IMMERSIVE_DARK_MODE,
    DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND, DwmExtendFrameIntoClientArea,
    DwmSetWindowAttribute,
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
    EnableWindow, GetKeyState, SetFocus, TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent, VK_DOWN,
    VK_END, VK_ESCAPE, VK_HOME, VK_NEXT, VK_PRIOR, VK_RETURN, VK_SHIFT, VK_SPACE, VK_TAB, VK_UP,
};
use windows::Win32::UI::WindowsAndMessaging::{
    BringWindowToTop, CREATESTRUCTW, CS_DBLCLKS, CreateWindowExW, DefWindowProcW, DestroyWindow,
    DispatchMessageW, GWLP_USERDATA, GetClientRect, GetCursorPos, GetMessageW, GetSystemMetrics,
    GetWindowLongPtrW, GetWindowRect, HTCAPTION, HTCLIENT, IDC_ARROW, IsWindow, LoadCursorW, MSG,
    PostQuitMessage, RegisterClassExW, SM_CXSCREEN, SM_CYSCREEN, SW_SHOW, SWP_NOACTIVATE,
    SWP_NOZORDER, SetForegroundWindow, SetWindowLongPtrW, SetWindowPos, ShowWindow,
    TranslateMessage, WM_CLOSE, WM_DPICHANGED, WM_ERASEBKGND, WM_KEYDOWN, WM_LBUTTONDBLCLK,
    WM_LBUTTONUP, WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_NCCALCSIZE, WM_NCCREATE, WM_NCHITTEST, WM_PAINT,
    WM_QUIT, WNDCLASSEXW, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP, WS_THICKFRAME,
};
use windows::core::PCWSTR;

use wxp_core::{Explorer, ExplorerError, Placement, WindowHandle};

use crate::location_text::display_location;
use crate::palette::{accent_color, system_uses_dark_theme};
use crate::win;

const PICKER_CLASS: &str = "WxpWindowPicker";
const PICKER_TITLE: &str = "Save window as preset";
const WIDTH: f32 = 540.0;
const PADDING: f32 = 24.0;
const TITLE_TOP: f32 = 16.0;
const SUBTITLE_TOP: f32 = 44.0;
const LIST_TOP: f32 = 76.0;
const ROW_HEIGHT: f32 = 56.0;
const ROW_GAP: f32 = 4.0;
const ROW_PADDING_X: f32 = 14.0;
const MAX_VISIBLE_ROWS: usize = 6;
const SCROLL_STEP_ROWS: usize = 3;
const BUTTONS_GAP: f32 = 20.0;
const BUTTON_WIDTH: f32 = 104.0;
const BUTTON_HEIGHT: f32 = 36.0;
const BUTTON_GAP: f32 = 10.0;
const BOTTOM_PADDING: f32 = 24.0;
const TOPMOST_TAG: &str = "Topmost";
const TOPMOST_TAG_WIDTH: f32 = 72.0;
const TOPMOST_TAG_HEIGHT: f32 = 22.0;
const CLOSE_RECT: RectF = RectF {
    x: WIDTH - PADDING - 32.0,
    y: 12.0,
    w: 32.0,
    h: 32.0,
};
const GLYPH_CLOSE: char = '\u{E8BB}';
const SUBTITLE_TEXT: &str = "Choose the Explorer window to save";
const CANCEL_LABEL: &str = "Cancel";
const SAVE_LABEL: &str = "Save";
const FALLBACK_TITLE: &str = "Explorer window";

/// One Explorer window offered by the picker.
///
/// `title`, `location` and `tab_count` are already cleaned for display; the
/// handle is what `PresetService::save_window` receives after confirmation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct WindowCandidate {
    handle: WindowHandle,
    title: String,
    location: Option<String>,
    tab_count: usize,
    minimized: bool,
}

impl WindowCandidate {
    fn new(
        handle: WindowHandle,
        title: String,
        location: Option<String>,
        tab_count: usize,
        minimized: bool,
    ) -> Self {
        Self {
            handle,
            title,
            location,
            tab_count,
            minimized,
        }
    }

    /// The window handle this candidate will save.
    pub(crate) fn handle(&self) -> WindowHandle {
        self.handle
    }

    /// Secondary line: human-readable location (when available), tab count and
    /// an optional minimized marker, separated by middle dots.
    fn secondary_line(&self) -> String {
        let mut parts = Vec::with_capacity(3);
        if let Some(location) = &self.location {
            let trimmed = location.trim();
            if !trimmed.is_empty() {
                parts.push(trimmed.to_owned());
            }
        }
        parts.push(if self.tab_count == 1 {
            "1 tab".to_owned()
        } else {
            format!("{} tabs", self.tab_count)
        });
        if self.minimized {
            parts.push("Minimized".to_owned());
        }
        parts.join("  ·  ")
    }
}

/// Collects all live Explorer windows that have at least one tab.
///
/// Order follows `Explorer::windows()`, so the topmost window is first.
/// Windows that vanish between calls are skipped; other adapter errors are
/// returned unchanged.
pub(crate) fn collect_candidates(
    explorer: &dyn Explorer,
) -> Result<Vec<WindowCandidate>, ExplorerError> {
    let mut candidates = Vec::new();
    for info in explorer.windows()? {
        let observed = match explorer.tabs(info.handle) {
            Ok(tabs) => tabs,
            Err(ExplorerError::WindowGone) => continue,
            Err(error) => return Err(error),
        };
        if observed.is_empty() {
            continue;
        }
        let active_raw = match explorer.active_tab(info.handle) {
            Ok(active) => active,
            Err(ExplorerError::WindowGone) => continue,
            Err(error) => return Err(error),
        };
        let active = active_raw
            .unwrap_or(0)
            .min(observed.len().saturating_sub(1));
        let Some(active_tab) = observed.get(active) else {
            continue;
        };
        let location = display_location(&active_tab.location);
        let active_title = clean_title(&active_tab.title);
        let window_title = clean_title(&info.title);
        let first_title = observed.first().and_then(|tab| clean_title(&tab.title));
        let title = active_title
            .or(window_title)
            .or(first_title)
            .or_else(|| location.clone())
            .unwrap_or_else(|| FALLBACK_TITLE.to_owned());
        candidates.push(WindowCandidate::new(
            info.handle,
            title,
            location,
            observed.len(),
            matches!(info.placement, Placement::Minimized),
        ));
    }
    Ok(candidates)
}

/// Trims and collapses whitespace so titles never inject line breaks.
fn clean_title(raw: &str) -> Option<String> {
    let cleaned = raw.split_whitespace().collect::<Vec<_>>().join(" ");
    (!cleaned.is_empty()).then_some(cleaned)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PickerFocus {
    List,
    Cancel,
    Save,
}

impl PickerFocus {
    fn next(self) -> Self {
        match self {
            Self::List => Self::Cancel,
            Self::Cancel => Self::Save,
            Self::Save => Self::List,
        }
    }

    fn previous(self) -> Self {
        match self {
            Self::List => Self::Save,
            Self::Save => Self::Cancel,
            Self::Cancel => Self::List,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PickerHit {
    Row(usize),
    Cancel,
    Save,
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

/// Logical (DIP) layout of the picker for a given number of candidates.
#[derive(Clone, Copy, Debug, PartialEq)]
struct PickerLayout {
    width: f32,
    height: f32,
    list_top: f32,
    list_height: f32,
    visible_rows: usize,
    cancel: RectF,
    save: RectF,
}

impl PickerLayout {
    fn new(candidate_count: usize) -> Self {
        let visible_rows = candidate_count.clamp(1, MAX_VISIBLE_ROWS);
        let list_height =
            visible_rows as f32 * ROW_HEIGHT + visible_rows.saturating_sub(1) as f32 * ROW_GAP;
        let buttons_top = LIST_TOP + list_height + BUTTONS_GAP;
        let height = buttons_top + BUTTON_HEIGHT + BOTTOM_PADDING;
        let save = RectF {
            x: WIDTH - PADDING - BUTTON_WIDTH,
            y: buttons_top,
            w: BUTTON_WIDTH,
            h: BUTTON_HEIGHT,
        };
        let cancel = RectF {
            x: save.x - BUTTON_GAP - BUTTON_WIDTH,
            y: buttons_top,
            w: BUTTON_WIDTH,
            h: BUTTON_HEIGHT,
        };
        Self {
            width: WIDTH,
            height,
            list_top: LIST_TOP,
            list_height,
            visible_rows,
            cancel,
            save,
        }
    }

    fn pitch() -> f32 {
        ROW_HEIGHT + ROW_GAP
    }

    fn row_rect(&self, visual_row: usize) -> RectF {
        RectF {
            x: PADDING,
            y: self.list_top + visual_row as f32 * Self::pitch(),
            w: self.width - PADDING * 2.0,
            h: ROW_HEIGHT,
        }
    }

    fn row_at(&self, candidate_count: usize, scroll: usize, x: f32, y: f32) -> Option<usize> {
        if candidate_count == 0
            || x < PADDING
            || x >= self.width - PADDING
            || y < self.list_top
            || y >= self.list_top + self.list_height
        {
            return None;
        }
        let offset = y - self.list_top;
        let pitch = Self::pitch();
        let visual = (offset / pitch).floor() as usize;
        let within = offset - visual as f32 * pitch;
        if visual >= self.visible_rows || within >= ROW_HEIGHT {
            return None;
        }
        let index = scroll + visual;
        (index < candidate_count).then_some(index)
    }

    fn hit_test(
        &self,
        candidate_count: usize,
        scroll: usize,
        x_px: i32,
        y_px: i32,
        scale: f32,
    ) -> Option<PickerHit> {
        let scale = scale.max(0.5);
        let x = x_px as f32 / scale;
        let y = y_px as f32 / scale;
        if CLOSE_RECT.contains(x, y) {
            return Some(PickerHit::Close);
        }
        if self.cancel.contains(x, y) {
            return Some(PickerHit::Cancel);
        }
        if self.save.contains(x, y) {
            return Some(PickerHit::Save);
        }
        self.row_at(candidate_count, scroll, x, y)
            .map(PickerHit::Row)
    }
}

/// Pure picker state: candidates, selection, scroll offset and focus.
struct WindowPickerModel {
    candidates: Vec<WindowCandidate>,
    selected: usize,
    scroll: usize,
    focus: PickerFocus,
}

impl WindowPickerModel {
    fn new(candidates: Vec<WindowCandidate>) -> Self {
        Self {
            candidates,
            selected: 0,
            scroll: 0,
            focus: PickerFocus::List,
        }
    }

    fn len(&self) -> usize {
        self.candidates.len()
    }

    fn visible_rows(&self) -> usize {
        self.candidates.len().clamp(1, MAX_VISIBLE_ROWS)
    }

    fn max_scroll(&self) -> usize {
        self.candidates.len().saturating_sub(self.visible_rows())
    }

    fn layout(&self) -> PickerLayout {
        PickerLayout::new(self.candidates.len())
    }

    fn selected_index(&self) -> usize {
        self.selected
    }

    fn scroll(&self) -> usize {
        self.scroll
    }

    fn focus(&self) -> PickerFocus {
        self.focus
    }

    fn selected_handle(&self) -> Option<WindowHandle> {
        self.candidates
            .get(self.selected)
            .map(|candidate| candidate.handle)
    }

    fn candidate(&self, index: usize) -> Option<&WindowCandidate> {
        self.candidates.get(index)
    }

    fn select(&mut self, index: usize) {
        if self.candidates.is_empty() {
            return;
        }
        self.selected = index.min(self.candidates.len() - 1);
        self.focus = PickerFocus::List;
        self.ensure_visible();
    }

    fn move_by(&mut self, delta: isize) {
        if self.candidates.is_empty() {
            return;
        }
        let max = self.candidates.len() - 1;
        let next = self.selected as isize + delta;
        self.selected = next.clamp(0, max as isize) as usize;
        self.ensure_visible();
    }

    fn first(&mut self) {
        self.selected = 0;
        self.ensure_visible();
    }

    fn last(&mut self) {
        self.selected = self.candidates.len().saturating_sub(1);
        self.ensure_visible();
    }

    fn page(&mut self, direction: isize) {
        let step = self.visible_rows() as isize;
        self.move_by(direction * step);
    }

    fn scroll_by(&mut self, delta: isize) {
        let next = self.scroll as isize + delta;
        self.scroll = next.clamp(0, self.max_scroll() as isize) as usize;
    }

    /// Scrolls the viewport by mouse wheel delta (multiples of 120 per notch).
    fn wheel(&mut self, delta: i32) {
        if delta == 0 {
            return;
        }
        let notches = delta / 120;
        let rows = if notches == 0 {
            SCROLL_STEP_ROWS
        } else {
            (notches.unsigned_abs() as usize).max(1) * SCROLL_STEP_ROWS
        };
        let direction = if delta > 0 { -1 } else { 1 };
        self.scroll_by(direction * rows as isize);
    }

    fn cycle_focus(&mut self, backwards: bool) {
        self.focus = if backwards {
            self.focus.previous()
        } else {
            self.focus.next()
        };
    }

    fn ensure_visible(&mut self) {
        let visible = self.visible_rows();
        if self.selected < self.scroll {
            self.scroll = self.selected;
        } else if self.selected >= self.scroll.saturating_add(visible) {
            self.scroll = self.selected + 1 - visible;
        }
        self.scroll = self.scroll.min(self.max_scroll());
    }
}

struct Formats {
    title: IDWriteTextFormat,
    subtitle: IDWriteTextFormat,
    primary: IDWriteTextFormat,
    secondary: IDWriteTextFormat,
    tag: IDWriteTextFormat,
    button: IDWriteTextFormat,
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
    selection: D2D1_COLOR_F,
    row_hover: D2D1_COLOR_F,
    button_secondary: D2D1_COLOR_F,
    button_secondary_hover: D2D1_COLOR_F,
    close_hover: D2D1_COLOR_F,
    scroll_track: D2D1_COLOR_F,
    scroll_thumb: D2D1_COLOR_F,
    tag_fill: D2D1_COLOR_F,
    tag_text: D2D1_COLOR_F,
}

impl Theme {
    fn new(dark: bool, accent: (f32, f32, f32)) -> Self {
        let accent_rgb = rgb(accent.0, accent.1, accent.2);
        if dark {
            Self {
                text: rgba(1.0, 1.0, 1.0, 0.97),
                secondary: rgba(1.0, 1.0, 1.0, 0.66),
                border: rgba(1.0, 1.0, 1.0, 0.11),
                accent: accent_rgb,
                accent_hover: mix(accent_rgb, rgba(1.0, 1.0, 1.0, 1.0), 0.12),
                on_accent: rgba(1.0, 1.0, 1.0, 1.0),
                selection: rgba(accent.0, accent.1, accent.2, 0.34),
                row_hover: rgba(1.0, 1.0, 1.0, 0.07),
                button_secondary: rgba(1.0, 1.0, 1.0, 0.07),
                button_secondary_hover: rgba(1.0, 1.0, 1.0, 0.14),
                close_hover: rgba(0.86, 0.20, 0.20, 0.88),
                scroll_track: rgba(1.0, 1.0, 1.0, 0.10),
                scroll_thumb: rgba(1.0, 1.0, 1.0, 0.34),
                tag_fill: rgba(accent.0, accent.1, accent.2, 0.22),
                tag_text: mix(accent_rgb, rgba(1.0, 1.0, 1.0, 1.0), 0.25),
            }
        } else {
            Self {
                text: rgba(0.09, 0.09, 0.09, 0.95),
                secondary: rgba(0.20, 0.20, 0.20, 0.72),
                border: rgba(0.0, 0.0, 0.0, 0.10),
                accent: accent_rgb,
                accent_hover: mix(accent_rgb, rgba(0.0, 0.0, 0.0, 1.0), 0.10),
                on_accent: rgba(1.0, 1.0, 1.0, 1.0),
                selection: rgba(accent.0, accent.1, accent.2, 0.18),
                row_hover: rgba(0.0, 0.0, 0.0, 0.05),
                button_secondary: rgba(1.0, 1.0, 1.0, 0.62),
                button_secondary_hover: rgba(1.0, 1.0, 1.0, 0.88),
                close_hover: rgba(0.86, 0.20, 0.20, 0.88),
                scroll_track: rgba(0.0, 0.0, 0.0, 0.10),
                scroll_thumb: rgba(0.0, 0.0, 0.0, 0.32),
                tag_fill: rgba(accent.0, accent.1, accent.2, 0.14),
                tag_text: mix(accent_rgb, rgba(0.0, 0.0, 0.0, 1.0), 0.10),
            }
        }
    }
}

struct PickerState {
    hwnd: HWND,
    factory: ID2D1Factory,
    write_factory: IDWriteFactory,
    target: Option<ID2D1HwndRenderTarget>,
    target_size: (u32, u32),
    formats: Option<Formats>,
    brushes: Option<Brushes>,
    model: WindowPickerModel,
    layout: PickerLayout,
    dark: bool,
    accent: (f32, f32, f32),
    scale: f32,
    hover: Option<PickerHit>,
    tracking_mouse: bool,
    result: Option<WindowHandle>,
    done: bool,
}

impl PickerState {
    fn open(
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

    fn invalidate(&self) {
        // SAFETY: asks the system to repaint our own window.
        let _ = unsafe { InvalidateRect(Some(self.hwnd), None, false) };
    }

    fn create_target(&mut self) -> anyhow::Result<()> {
        let mut rect = RECT::default();
        // SAFETY: valid window handle and out pointer.
        unsafe { GetClientRect(self.hwnd, &mut rect) }.context("GetClientRect(window picker)")?;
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
            .context("CreateHwndRenderTarget(window picker)")?;
        self.target = Some(target);
        self.target_size = (size.width, size.height);
        self.brushes = None;
        Ok(())
    }

    fn render(&mut self) {
        if let Err(error) = self.render_inner() {
            tracing::debug!(%error, "window picker: render failed; recreating target");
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
        unsafe { GetClientRect(self.hwnd, &mut rect) }.context("GetClientRect(window picker)")?;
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

        // Title and subtitle.
        set_brush_color(&brushes.text, theme.text);
        draw_text(
            target,
            PICKER_TITLE,
            &formats.title,
            &D2D_RECT_F {
                left: PADDING * scale,
                top: TITLE_TOP * scale,
                right: (WIDTH - PADDING - 40.0) * scale,
                bottom: (TITLE_TOP + 28.0) * scale,
            },
            &brushes.text,
        );
        set_brush_color(&brushes.text, theme.secondary);
        draw_text(
            target,
            SUBTITLE_TEXT,
            &formats.subtitle,
            &D2D_RECT_F {
                left: PADDING * scale,
                top: SUBTITLE_TOP * scale,
                right: (WIDTH - PADDING - 40.0) * scale,
                bottom: (SUBTITLE_TOP + 20.0) * scale,
            },
            &brushes.text,
        );

        // Close button.
        let close = scaled_rect(CLOSE_RECT, scale);
        if self.hover == Some(PickerHit::Close) {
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

        // Candidate rows.
        let scroll = self.model.scroll();
        let visible = self.model.visible_rows();
        for visual in 0..visible {
            let index = scroll + visual;
            let Some(candidate) = self.model.candidate(index) else {
                break;
            };
            let row = self.layout.row_rect(visual);
            let row_px = scaled_rect(row, scale);
            let selected = index == self.model.selected_index();
            if selected {
                fill_round(
                    target,
                    &brushes.shape,
                    row_px,
                    8.0 * scale,
                    theme.selection,
                    1.0,
                );
                if self.model.focus() == PickerFocus::List {
                    stroke_round(
                        target,
                        &brushes.shape,
                        row_px,
                        8.0 * scale,
                        theme.accent,
                        1.5,
                    );
                }
            } else if self.hover == Some(PickerHit::Row(index)) {
                fill_round(
                    target,
                    &brushes.shape,
                    row_px,
                    8.0 * scale,
                    theme.row_hover,
                    1.0,
                );
            }

            let show_topmost_tag = index == 0 && self.model.len() > 1;
            let text_left = (row.x + ROW_PADDING_X) * scale;
            let text_right = if show_topmost_tag {
                (row.x + row.w - ROW_PADDING_X - TOPMOST_TAG_WIDTH - 8.0) * scale
            } else {
                (row.x + row.w - ROW_PADDING_X) * scale
            };
            set_brush_color(&brushes.text, theme.text);
            draw_text(
                target,
                &candidate.title,
                &formats.primary,
                &D2D_RECT_F {
                    left: text_left,
                    top: (row.y + 8.0) * scale,
                    right: text_right,
                    bottom: (row.y + 26.0) * scale,
                },
                &brushes.text,
            );
            set_brush_color(&brushes.text, theme.secondary);
            let secondary = candidate.secondary_line();
            draw_text(
                target,
                &secondary,
                &formats.secondary,
                &D2D_RECT_F {
                    left: text_left,
                    top: (row.y + 29.0) * scale,
                    right: text_right,
                    bottom: (row.y + 46.0) * scale,
                },
                &brushes.text,
            );

            if show_topmost_tag {
                let tag = RectF {
                    x: row.x + row.w - ROW_PADDING_X - TOPMOST_TAG_WIDTH,
                    y: row.y + (ROW_HEIGHT - TOPMOST_TAG_HEIGHT) / 2.0,
                    w: TOPMOST_TAG_WIDTH,
                    h: TOPMOST_TAG_HEIGHT,
                };
                let tag_px = scaled_rect(tag, scale);
                fill_round(
                    target,
                    &brushes.shape,
                    tag_px,
                    11.0 * scale,
                    theme.tag_fill,
                    1.0,
                );
                set_brush_color(&brushes.text, theme.tag_text);
                draw_text(
                    target,
                    TOPMOST_TAG,
                    &formats.tag,
                    &rect_from(tag_px),
                    &brushes.text,
                );
            }
        }

        // Scrollbar when more candidates exist than visible rows.
        if self.model.len() > visible {
            let track = RectF {
                x: WIDTH - PADDING - 3.0,
                y: self.layout.list_top + 4.0,
                w: 3.0,
                h: self.layout.list_height - 8.0,
            };
            fill_round(
                target,
                &brushes.shape,
                scaled_rect(track, scale),
                1.5 * scale,
                theme.scroll_track,
                1.0,
            );
            let total = self.model.len() as f32;
            let thumb_height = (track.h * visible as f32 / total).max(24.0).min(track.h);
            let max_scroll = self.model.max_scroll().max(1) as f32;
            let progress = self.model.scroll() as f32 / max_scroll;
            let thumb = RectF {
                x: track.x,
                y: track.y + (track.h - thumb_height) * progress,
                w: track.w,
                h: thumb_height,
            };
            fill_round(
                target,
                &brushes.shape,
                scaled_rect(thumb, scale),
                1.5 * scale,
                theme.scroll_thumb,
                1.0,
            );
        }

        // Buttons: Cancel (secondary) and Save (primary accent).
        let cancel = scaled_rect(self.layout.cancel, scale);
        let cancel_active =
            self.hover == Some(PickerHit::Cancel) || self.model.focus() == PickerFocus::Cancel;
        fill_round(
            target,
            &brushes.shape,
            cancel,
            8.0 * scale,
            if cancel_active {
                theme.button_secondary_hover
            } else {
                theme.button_secondary
            },
            1.0,
        );
        stroke_round(
            target,
            &brushes.shape,
            cancel,
            8.0 * scale,
            if self.model.focus() == PickerFocus::Cancel {
                theme.accent
            } else {
                theme.border
            },
            if self.model.focus() == PickerFocus::Cancel {
                1.5
            } else {
                1.0
            },
        );
        set_brush_color(&brushes.text, theme.text);
        draw_text(
            target,
            CANCEL_LABEL,
            &formats.button,
            &rect_from(cancel),
            &brushes.text,
        );

        let save = scaled_rect(self.layout.save, scale);
        let save_active =
            self.hover == Some(PickerHit::Save) || self.model.focus() == PickerFocus::Save;
        fill_round(
            target,
            &brushes.shape,
            save,
            8.0 * scale,
            if save_active {
                theme.accent_hover
            } else {
                theme.accent
            },
            1.0,
        );
        if self.model.focus() == PickerFocus::Save {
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
            SAVE_LABEL,
            &formats.button,
            &rect_from(save),
            &brushes.text,
        );
        Ok(())
    }

    fn hit_at(&self, x: i32, y: i32) -> Option<PickerHit> {
        self.layout
            .hit_test(self.model.len(), self.model.scroll(), x, y, self.scale)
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
            // SAFETY: registers a one-shot WM_MOUSELEAVE for our picker window.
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
            Some(PickerHit::Row(index)) => {
                self.model.select(index);
                self.invalidate();
            }
            Some(PickerHit::Cancel) | Some(PickerHit::Close) => {
                finish_picker(self, hwnd, None);
            }
            Some(PickerHit::Save) => {
                let handle = self.model.selected_handle();
                finish_picker(self, hwnd, handle);
            }
            None => {}
        }
    }

    fn double_click(&mut self, x: i32, y: i32, hwnd: HWND) {
        if let Some(PickerHit::Row(index)) = self.hit_at(x, y) {
            self.model.select(index);
            let handle = self.model.selected_handle();
            finish_picker(self, hwnd, handle);
        }
    }

    fn wheel(&mut self, delta: i32) {
        let before = self.model.scroll();
        self.model.wheel(delta);
        if self.model.scroll() != before {
            self.hover = None;
            self.invalidate();
        }
    }

    fn move_selection(&mut self, delta: isize) {
        self.model.focus = PickerFocus::List;
        self.model.move_by(delta);
        self.invalidate();
    }

    fn page_selection(&mut self, direction: isize) {
        self.model.focus = PickerFocus::List;
        self.model.page(direction);
        self.invalidate();
    }

    fn key(&mut self, vk: u32, shift: bool, hwnd: HWND) {
        if vk == u32::from(VK_ESCAPE.0) {
            finish_picker(self, hwnd, None);
        } else if vk == u32::from(VK_RETURN.0) || vk == u32::from(VK_SPACE.0) {
            if self.model.focus() == PickerFocus::Cancel {
                finish_picker(self, hwnd, None);
            } else {
                let handle = self.model.selected_handle();
                finish_picker(self, hwnd, handle);
            }
        } else if vk == u32::from(VK_TAB.0) {
            self.model.cycle_focus(shift);
            self.invalidate();
        } else if vk == u32::from(VK_UP.0) {
            self.move_selection(-1);
        } else if vk == u32::from(VK_DOWN.0) {
            self.move_selection(1);
        } else if vk == u32::from(VK_HOME.0) {
            self.model.focus = PickerFocus::List;
            self.model.first();
            self.invalidate();
        } else if vk == u32::from(VK_END.0) {
            self.model.focus = PickerFocus::List;
            self.model.last();
            self.invalidate();
        } else if vk == u32::from(VK_PRIOR.0) {
            self.page_selection(-1);
        } else if vk == u32::from(VK_NEXT.0) {
            self.page_selection(1);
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

/// Shows the picker modally over `owner` and returns the chosen window handle.
///
/// `None` means the user cancelled (Esc, Cancel, close button or closing the
/// dialog). If the dialog cannot be created, an error alert is shown and the
/// function returns `None` without saving anything.
pub(crate) fn pick(owner: Option<HWND>, candidates: &[WindowCandidate]) -> Option<WindowHandle> {
    if candidates.is_empty() {
        return None;
    }
    match PickerState::open(owner, candidates) {
        Ok((state, hwnd)) => {
            if let Some(owner) = owner {
                // SAFETY: owner was checked as a live window; disabling it makes
                // this dialog modal over that owner like MessageBox.
                if unsafe { IsWindow(Some(owner)).as_bool() } {
                    let _ = unsafe { EnableWindow(owner, false) };
                }
            }
            // SAFETY: brings our freshly created picker to the foreground.
            unsafe {
                let _ = ShowWindow(hwnd, SW_SHOW);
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
                        // Preserve a quit requested while the picker was open.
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
                // SAFETY: destroys the picker if the message loop exited early.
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
            tracing::warn!(%error, "window picker unavailable");
            crate::message_dialog::error(
                owner,
                "WinExplorer+",
                &format!("Could not open the window picker: {error}"),
            );
            None
        }
    }
}

fn finish_picker(state: &mut PickerState, hwnd: HWND, result: Option<WindowHandle>) {
    state.result = result;
    state.done = true;
    // SAFETY: destroys our picker window; the message loop sees `done` and exits.
    let _ = unsafe { DestroyWindow(hwnd) };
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
            false,
        )?,
        subtitle: create_format(
            factory,
            "Segoe UI Variable Text",
            "Segoe UI",
            12.5 * scale,
            DWRITE_FONT_WEIGHT_NORMAL,
            DWRITE_TEXT_ALIGNMENT_LEADING,
            DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
            true,
        )?,
        primary: create_format(
            factory,
            "Segoe UI Variable Text",
            "Segoe UI",
            13.5 * scale,
            DWRITE_FONT_WEIGHT_SEMI_BOLD,
            DWRITE_TEXT_ALIGNMENT_LEADING,
            DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
            true,
        )?,
        secondary: create_format(
            factory,
            "Segoe UI Variable Text",
            "Segoe UI",
            11.5 * scale,
            DWRITE_FONT_WEIGHT_NORMAL,
            DWRITE_TEXT_ALIGNMENT_LEADING,
            DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
            true,
        )?,
        tag: create_format(
            factory,
            "Segoe UI Variable Text",
            "Segoe UI",
            10.5 * scale,
            DWRITE_FONT_WEIGHT_SEMI_BOLD,
            DWRITE_TEXT_ALIGNMENT_CENTER,
            DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
            false,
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
) -> anyhow::Result<IDWriteTextFormat> {
    let locale = win::wide("en-US");
    let format = match create_format_with_family(factory, family, size, weight, &locale) {
        Ok(format) => format,
        Err(_) => create_format_with_family(factory, fallback, size, weight, &locale)?,
    };
    // SAFETY: `format` is a live interface; setters copy their arguments.
    unsafe {
        format.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP)?;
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

fn mouse_point(lparam: LPARAM) -> (i32, i32) {
    (
        (lparam.0 & 0xFFFF) as i16 as i32,
        ((lparam.0 >> 16) & 0xFFFF) as i16 as i32,
    )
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

#[cfg(test)]
mod tests {
    use super::*;

    fn handle(raw: isize) -> WindowHandle {
        WindowHandle::new(raw).expect("valid handle")
    }

    fn candidate(
        raw: isize,
        title: &str,
        location: Option<&str>,
        tab_count: usize,
        minimized: bool,
    ) -> WindowCandidate {
        WindowCandidate::new(
            handle(raw),
            title.to_owned(),
            location.map(str::to_owned),
            tab_count,
            minimized,
        )
    }

    #[test]
    fn picker_defaults_to_topmost_candidate() {
        let model = WindowPickerModel::new(vec![
            candidate(0x100, "Top", Some(r"C:\Top"), 2, false),
            candidate(0x110, "Second", Some(r"C:\Second"), 1, false),
        ]);
        assert_eq!(model.selected_index(), 0);
        assert_eq!(model.selected_handle(), Some(handle(0x100)));
        assert_eq!(model.focus(), PickerFocus::List);
    }

    #[test]
    fn selection_clamps_pages_and_keeps_it_visible() {
        let candidates = (1..=10)
            .map(|index| {
                candidate(
                    0x100 + index,
                    &format!("Window {index}"),
                    Some(r"C:\Work"),
                    index as usize,
                    false,
                )
            })
            .collect();
        let mut model = WindowPickerModel::new(candidates);
        assert_eq!(model.visible_rows(), MAX_VISIBLE_ROWS);
        assert_eq!(model.max_scroll(), 4);

        model.move_by(-5);
        assert_eq!(model.selected_index(), 0);
        assert_eq!(model.scroll(), 0);

        model.move_by(1);
        assert_eq!(model.selected_index(), 1);

        model.last();
        assert_eq!(model.selected_index(), 9);
        assert_eq!(model.scroll(), 4);

        model.move_by(100);
        assert_eq!(model.selected_index(), 9);
        assert_eq!(model.scroll(), 4);

        model.first();
        assert_eq!(model.selected_index(), 0);
        assert_eq!(model.scroll(), 0);

        model.page(1);
        assert_eq!(model.selected_index(), 6);
        assert_eq!(model.scroll(), 1);

        model.page(1);
        assert_eq!(model.selected_index(), 9);
        assert_eq!(model.scroll(), 4);

        model.page(-1);
        assert_eq!(model.selected_index(), 3);
        assert_eq!(model.scroll(), 3);

        model.select(100);
        assert_eq!(model.selected_index(), 9);
        assert_eq!(model.scroll(), 4);
        assert_eq!(model.focus(), PickerFocus::List);
    }

    #[test]
    fn wheel_scrolls_viewport_without_changing_selection() {
        let candidates = (1..=10)
            .map(|index| candidate(0x100 + index, "Window", None, 1, false))
            .collect();
        let mut model = WindowPickerModel::new(candidates);
        model.select(3);
        assert_eq!(model.scroll(), 0);

        model.wheel(120);
        assert_eq!(model.scroll(), 0);
        model.wheel(-120);
        assert_eq!(model.scroll(), 3);
        assert_eq!(model.selected_index(), 3);

        model.wheel(-120);
        assert_eq!(model.scroll(), 4);
        model.wheel(-240);
        assert_eq!(model.scroll(), 4);

        model.wheel(120);
        assert_eq!(model.scroll(), 1);
        model.wheel(0);
        assert_eq!(model.scroll(), 1);
        assert_eq!(model.selected_index(), 3);
    }

    #[test]
    fn focus_cycles_forward_and_backward_through_controls() {
        let mut model = WindowPickerModel::new(vec![
            candidate(0x100, "A", None, 1, false),
            candidate(0x110, "B", None, 1, false),
        ]);
        assert_eq!(model.focus(), PickerFocus::List);
        model.cycle_focus(false);
        assert_eq!(model.focus(), PickerFocus::Cancel);
        model.cycle_focus(false);
        assert_eq!(model.focus(), PickerFocus::Save);
        model.cycle_focus(false);
        assert_eq!(model.focus(), PickerFocus::List);
        model.cycle_focus(true);
        assert_eq!(model.focus(), PickerFocus::Save);
        model.cycle_focus(true);
        assert_eq!(model.focus(), PickerFocus::Cancel);
        model.cycle_focus(true);
        assert_eq!(model.focus(), PickerFocus::List);
        model.cycle_focus(false);
        model.select(1);
        assert_eq!(model.focus(), PickerFocus::List);
        assert_eq!(model.selected_handle(), Some(handle(0x110)));
    }

    #[test]
    fn secondary_line_formats_location_tabs_and_minimized_marker() {
        let with_location = candidate(0x100, "Projects", Some(r"C:\Projects"), 3, false);
        assert_eq!(with_location.secondary_line(), r"C:\Projects  ·  3 tabs");

        let single_minimized = candidate(0x110, "Home", None, 1, true);
        assert_eq!(single_minimized.secondary_line(), "1 tab  ·  Minimized");

        let virtual_shell = candidate(0x120, "Home", None, 2, false);
        assert_eq!(virtual_shell.secondary_line(), "2 tabs");

        let blank_location = candidate(0x130, "Home", Some("   "), 4, false);
        assert_eq!(blank_location.secondary_line(), "4 tabs");
    }

    #[test]
    fn titles_are_trimmed_and_control_whitespace_collapsed() {
        assert_eq!(
            clean_title("  Work\t\n Window  ").as_deref(),
            Some("Work Window")
        );
        assert_eq!(clean_title(" \r\n "), None);
    }

    #[test]
    fn layout_shrinks_rows_when_scrolled_and_hit_tests_rows_across_dpi() {
        let layout = PickerLayout::new(10);
        assert_eq!(layout.visible_rows, MAX_VISIBLE_ROWS);
        let first = layout.row_rect(0);
        let second = layout.row_rect(1);
        let row0_y = first.y + 10.0;
        let row1_y = second.y + 10.0;
        for scale in [1.0_f32, 1.25, 1.5, 2.0] {
            let at = |x: f32, y: f32, scroll: usize| {
                layout.hit_test(
                    10,
                    scroll,
                    (x * scale).round() as i32,
                    (y * scale).round() as i32,
                    scale,
                )
            };
            assert_eq!(at(first.x + 30.0, row0_y, 0), Some(PickerHit::Row(0)));
            assert_eq!(at(second.x + 30.0, row1_y, 0), Some(PickerHit::Row(1)));
            // Gap between rows is not clickable.
            assert_eq!(
                at(first.x + 30.0, first.y + ROW_HEIGHT + ROW_GAP / 2.0, 0),
                None
            );
            // Scrolling shifts the visual rows to later candidates.
            assert_eq!(at(first.x + 30.0, row0_y, 2), Some(PickerHit::Row(2)));
            assert_eq!(at(first.x + 30.0, row0_y, 9), Some(PickerHit::Row(9)));
            // Outside the list and card.
            assert_eq!(at(5.0, 5.0, 0), None);
            assert_eq!(at(first.x - 5.0, row0_y, 0), None);
            // Buttons and close.
            assert_eq!(
                at(layout.cancel.x + 10.0, layout.cancel.y + 10.0, 0),
                Some(PickerHit::Cancel)
            );
            assert_eq!(
                at(layout.save.x + 10.0, layout.save.y + 10.0, 0),
                Some(PickerHit::Save)
            );
            assert_eq!(
                at(CLOSE_RECT.x + 5.0, CLOSE_RECT.y + 5.0, 0),
                Some(PickerHit::Close)
            );
        }
        // Last visual row maps to the scrolled candidate index.
        let last_visual = layout.visible_rows - 1;
        let last_row = layout.row_rect(last_visual);
        assert_eq!(
            layout.hit_test(
                10,
                4,
                ((last_row.x + 30.0) * 1.0) as i32,
                ((last_row.y + 10.0) * 1.0) as i32,
                1.0
            ),
            Some(PickerHit::Row(4 + last_visual))
        );
        // A scroll offset past the candidate count yields no row.
        assert_eq!(
            layout.hit_test(10, 10, (first.x + 30.0) as i32, (row0_y) as i32, 1.0),
            None
        );
    }

    #[test]
    fn layout_grows_with_visible_rows_and_handles_empty_lists() {
        let two = PickerLayout::new(2);
        assert_eq!(two.visible_rows, 2);
        assert!(two.height < PickerLayout::new(MAX_VISIBLE_ROWS).height);
        let many = PickerLayout::new(20);
        assert_eq!(many.visible_rows, MAX_VISIBLE_ROWS);
        let empty = PickerLayout::new(0);
        assert_eq!(empty.visible_rows, 1);
        assert_eq!(empty.hit_test(0, 0, 100, 90, 1.0), None);
    }

    #[test]
    fn hundred_candidates_keep_fixed_viewport_and_scroll_bounds() {
        let candidates: Vec<WindowCandidate> = (0..100)
            .map(|index| {
                candidate(
                    0x1000 + index,
                    &format!("Window {index}"),
                    Some(r"C:\Work"),
                    1,
                    false,
                )
            })
            .collect();
        let mut model = WindowPickerModel::new(candidates);
        let layout = model.layout();
        assert_eq!(layout.visible_rows, MAX_VISIBLE_ROWS);
        assert_eq!(layout.height, PickerLayout::new(MAX_VISIBLE_ROWS).height);
        assert_eq!(model.max_scroll(), 94);

        model.last();
        assert_eq!(model.selected_index(), 99);
        assert_eq!(model.scroll(), 94);
        let last_visual = layout.row_rect(MAX_VISIBLE_ROWS - 1);
        assert_eq!(
            layout.hit_test(
                100,
                94,
                (last_visual.x + 30.0) as i32,
                (last_visual.y + 10.0) as i32,
                1.0
            ),
            Some(PickerHit::Row(99))
        );

        model.first();
        assert_eq!(model.selected_index(), 0);
        assert_eq!(model.scroll(), 0);
        model.wheel(-120);
        assert_eq!(model.scroll(), 3);
        model.wheel(-100_000);
        assert_eq!(model.scroll(), 94);
        model.wheel(100_000);
        assert_eq!(model.scroll(), 0);
    }

    #[test]
    fn opens_static_hit_tests_and_destroys_the_picker_window() {
        let (state, hwnd) = PickerState::open(
            None,
            &[candidate(0x200, "Project", Some(r"C:\Work"), 3, false)],
        )
        .expect("picker window");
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
