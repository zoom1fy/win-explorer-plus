//! Interactive tab-strip overlay for Explorer windows.
//!
//! A separate thread owns one borderless, no-activate popup per Explorer
//! window, positioned over the native `TabView` (whose screen rectangle comes
//! from UI Automation). The popup draws our own adaptive tabs with aliases,
//! colored folder glyphs, overflow scrolling and close buttons, and relays
//! clicks to Explorer through the existing UI Automation worker. The native
//! strip stays underneath untouched; the overlay never injects anything into
//! Explorer.
//!
//! The overlay thread never blocks on UI Automation: geometry requests and tab
//! actions run on short-lived worker threads and report back through a
//! channel. A high-resolution waitable timer keeps motion, hover and layout
//! animation smooth instead of inheriting the default 15.6 ms timer tick.

use std::collections::{HashMap, HashSet};
use std::ffi::c_void;
use std::mem::size_of;
use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use anyhow::Context;
use windows::Win32::Foundation::{
    CloseHandle, ERROR_CLASS_ALREADY_EXISTS, GetLastError, HANDLE, HINSTANCE, HWND, LPARAM,
    LRESULT, POINT, RECT, WPARAM,
};
use windows::Win32::Graphics::Direct2D::Common::{
    D2D_RECT_F, D2D_SIZE_U, D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_COLOR_F, D2D1_PIXEL_FORMAT,
};
use windows::Win32::Graphics::Direct2D::{
    D2D1_ANTIALIAS_MODE_PER_PRIMITIVE, D2D1_BITMAP_INTERPOLATION_MODE_LINEAR,
    D2D1_BITMAP_PROPERTIES, D2D1_DRAW_TEXT_OPTIONS_CLIP, D2D1_FACTORY_TYPE_SINGLE_THREADED,
    D2D1_FEATURE_LEVEL_DEFAULT, D2D1_HWND_RENDER_TARGET_PROPERTIES, D2D1_PRESENT_OPTIONS_NONE,
    D2D1_RENDER_TARGET_PROPERTIES, D2D1_RENDER_TARGET_TYPE_SOFTWARE, D2D1_RENDER_TARGET_USAGE_NONE,
    D2D1_ROUNDED_RECT, D2D1CreateFactory, ID2D1Bitmap, ID2D1Factory, ID2D1HwndRenderTarget,
    ID2D1SolidColorBrush, ID2D1StrokeStyle,
};
use windows::Win32::Graphics::DirectWrite::{
    DWRITE_FACTORY_TYPE_SHARED, DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_NORMAL,
    DWRITE_FONT_WEIGHT, DWRITE_FONT_WEIGHT_NORMAL, DWRITE_MEASURING_MODE_NATURAL,
    DWRITE_PARAGRAPH_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT_LEADING,
    DWRITE_TEXT_METRICS, DWRITE_TRIMMING, DWRITE_TRIMMING_GRANULARITY_CHARACTER,
    DWRITE_WORD_WRAPPING_NO_WRAP, DWriteCreateFactory, IDWriteFactory, IDWriteFontCollection,
    IDWriteInlineObject, IDWriteTextFormat,
};
use windows::Win32::Graphics::Dwm::{
    DWMWA_BORDER_COLOR, DWMWA_CLOAKED, DWMWA_COLOR_NONE, DWMWA_TRANSITIONS_FORCEDISABLED,
    DWMWA_USE_IMMERSIVE_DARK_MODE, DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_DONOTROUND,
    DwmGetWindowAttribute, DwmSetWindowAttribute,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Gdi::{
    BeginPaint, CreateCompatibleBitmap, CreateCompatibleDC, DeleteDC, DeleteObject, EndPaint,
    GetDC, GetPixel, HGDIOBJ, InvalidateRect, PAINTSTRUCT, ReleaseDC, SelectObject,
};
use windows::Win32::Storage::Xps::{PRINT_WINDOW_FLAGS, PrintWindow};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::{
    CREATE_WAITABLE_TIMER_HIGH_RESOLUTION, CreateWaitableTimerExW, SetWaitableTimer,
    TIMER_ALL_ACCESS,
};
use windows::Win32::UI::Accessibility::{HWINEVENTHOOK, SetWinEventHook, UnhookWinEvent};
use windows::Win32::UI::Controls::WM_MOUSELEAVE;
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent, VK_BACK, VK_ESCAPE, VK_RETURN,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CHILDID_SELF, CREATESTRUCTW, CS_DBLCLKS, CreateWindowExW, DefWindowProcW, DestroyWindow,
    DispatchMessageW, EVENT_OBJECT_CLOAKED, EVENT_OBJECT_DESTROY, EVENT_OBJECT_HIDE,
    EVENT_OBJECT_LOCATIONCHANGE, EVENT_OBJECT_UNCLOAKED, EVENT_SYSTEM_FOREGROUND,
    EVENT_SYSTEM_MINIMIZEEND, EVENT_SYSTEM_MINIMIZESTART, GW_HWNDPREV, GWLP_HWNDPARENT,
    GWLP_USERDATA, GetClientRect, GetCursorPos, GetWindow, GetWindowLongPtrW, GetWindowRect,
    HTCAPTION, HTCLIENT, HWND_TOP, HWND_TOPMOST, IDC_ARROW, IDC_IBEAM, IsIconic, IsWindow,
    IsWindowVisible, IsZoomed, KillTimer, LoadCursorW, MA_NOACTIVATE, MSG,
    MsgWaitForMultipleObjects, OBJID_WINDOW, PM_REMOVE, PeekMessageW, PostMessageW, QS_ALLINPUT,
    RegisterClassExW, SC_MAXIMIZE, SC_RESTORE, SW_HIDE, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE,
    SWP_NOZORDER, SWP_SHOWWINDOW, SetTimer, SetWindowLongPtrW, SetWindowPos, ShowWindow,
    TranslateMessage, WA_INACTIVE, WINDOW_EX_STYLE, WINEVENT_OUTOFCONTEXT, WM_ACTIVATE, WM_CHAR,
    WM_CLOSE, WM_CONTEXTMENU, WM_DPICHANGED, WM_ERASEBKGND, WM_KEYDOWN, WM_KILLFOCUS,
    WM_LBUTTONDBLCLK, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MBUTTONDOWN, WM_MOUSEACTIVATE, WM_MOUSEMOVE,
    WM_MOUSEWHEEL, WM_NCCALCSIZE, WM_NCCREATE, WM_NCHITTEST, WM_NCLBUTTONDOWN, WM_PAINT,
    WM_RBUTTONUP, WM_SETFOCUS, WM_SYSCOMMAND, WM_TIMER, WNDCLASS_STYLES, WNDCLASSEXW,
    WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP, WS_THICKFRAME,
};
use windows::core::PCWSTR;
use wxp_core::{
    DomainError, Explorer, Location, MAX_ALIAS_CHARS, PixelRect, TabColor, TabSlot, WindowHandle,
    validate_alias,
};
use wxp_explorer::ExplorerClient;
use wxp_store::Paths;

use crate::folder_icon::{FolderIcon, FolderIcons};
use crate::overlay_menu::{
    OverlayMenuAction, color_menu_entries, general_menu_entries, tab_menu_entries,
};
use crate::overlay_menu_view::{
    MenuAppearance, MenuClickResult, MenuOpenSpec, OVERLAY_MENU_CLASS, OverlayMenu,
    cursor_work_area_and_scale,
};
use crate::palette::{accent_color, force_foreground, system_uses_dark_theme};
use crate::tab_colors::{DEFAULT_FOLDER_RGB, color_rgb};
use crate::tab_index::{
    TabEntry, TabIndex, persist_aliases, refresh_index, remove_tab, set_active_tab, set_tab_alias,
    set_tab_color,
};
use crate::win;

const OVERLAY_CLASS: &str = "WxpTabOverlay";
const OVERLAY_TITLE: &str = "WinExplorer+ Tabs";
const ALIAS_EDITOR_CLASS: &str = "WxpTabAliasEditor";
const ALIAS_EDITOR_TITLE: &str = "WinExplorer+ Alias";
const WAKE_CLASS: &str = "WxpTabOverlayWake";
const WAKE_TITLE: &str = "WinExplorer+ Overlay Wake";

/// Handle of the overlay thread's hidden wake window, read by the WinEvent
/// callback to post window-event wakes.
static WAKE_HWND: AtomicIsize = AtomicIsize::new(0);
/// Safety-net poll while overlay windows exist: recovers missed WinEvents,
/// cloak/DPI/theme changes and keeps slow state checks fresh. Theme changes
/// have no dedicated hook, so they are picked up on the next update — within
/// about one second while overlays are open.
const FALLBACK_POLL_INTERVAL: Duration = Duration::from_millis(1000);
/// Cheaper safety-net poll before any overlay window exists.
const EMPTY_FALLBACK_POLL_INTERVAL: Duration = Duration::from_millis(2000);
/// Active animation cadence while `update()` reports motion/animation
/// (~120 Hz). Move/resize itself is driven by WinEvents, so the old 1 ms
/// polling is no longer needed; 8 ms still keeps hover/layout tweens smooth.
const ANIMATION_POLL_INTERVAL: Duration = Duration::from_millis(8);
const MOTION_HOLD: Duration = Duration::from_millis(120);
const SETTLE_DELAY: Duration = Duration::from_millis(70);
const GEOMETRY_FALLBACK: Duration = Duration::from_secs(5);
const GEOMETRY_RETRY: Duration = Duration::from_millis(300);
const THEME_CHECK_INTERVAL: Duration = Duration::from_millis(500);

/// Animation time constants (seconds): time to cover ~63% of the distance.
const LAYOUT_TAU: f32 = 0.045;
const HOVER_TAU: f32 = 0.028;

const GLYPH_FOLDER: char = '\u{E8B7}';
const GLYPH_CLOSE: char = '\u{E8BB}';
const GLYPH_ADD: char = '\u{E710}';
const GLYPH_CHEVRON_LEFT: char = '\u{E76B}';
const GLYPH_CHEVRON_RIGHT: char = '\u{E76C}';

/// Width reserved on the right for the native minimize/maximize/close buttons
/// (three 46 DIP caption buttons plus a small margin), scaled per monitor.
const CAPTION_BUTTONS_DIP: f32 = 140.0;

// Adaptive tab-strip metrics, in DIPs.
const STRIP_SIDE_PADDING_DIP: f32 = 4.0;
const STRIP_ITEM_GAP_DIP: f32 = 3.0;
const STRIP_VERTICAL_INSET_DIP: f32 = 2.0;
const TAB_NATURAL_MIN_DIP: f32 = 104.0;
const TAB_NATURAL_MAX_DIP: f32 = 208.0;
const TAB_FIT_MIN_DIP: f32 = 84.0;
const TAB_OVERFLOW_MIN_DIP: f32 = 96.0;
const TAB_OVERFLOW_MAX_DIP: f32 = 132.0;
const TAB_TEXT_CHAR_DIP: f32 = 7.1;
const TAB_CHROME_DIP: f32 = 58.0;
const PLUS_SIZE_DIP: f32 = 28.0;
const SCROLL_BUTTON_SIZE_DIP: f32 = 24.0;
const CLOSE_SIZE_DIP: f32 = 22.0;
const SCROLL_BUTTON_STEP_DIP: f32 = 180.0;
const WHEEL_STEP_DIP: f32 = 120.0;

const EDITOR_MIN_WIDTH_DIP: f32 = 148.0;
const EDITOR_PLACEHOLDER: &str = "Alias (empty clears)";
const EDITOR_CARET_BLINK_MS: u32 = 530;
const EDITOR_CARET_TIMER_ID: usize = 1;

enum OverlayEvent {
    Geometry {
        window_raw: isize,
        request_rect: RECT,
        result: Result<PixelRect, String>,
        titlebar_rgb: Option<(u8, u8, u8)>,
    },
    Refresh {
        overlay_hwnd: Option<isize>,
    },
    FocusTarget {
        target_raw: isize,
    },
}

/// Sends `OverlayEvent`s from worker threads and wakes the overlay thread
/// immediately, so completion does not wait for the fallback poll.
#[derive(Clone)]
struct EventSender(Sender<OverlayEvent>);

impl EventSender {
    fn send(&self, event: OverlayEvent) {
        if self.0.send(event).is_ok() {
            win::post_overlay_wake(WAKE_HWND.load(Ordering::Acquire), 0);
        }
    }
}

/// Hovered overlay tab worth showing in the shared native tooltip: a tab with
/// an alias, or a tab whose title is truncated in the current layout.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct OverlayHoverInfo {
    pub overlay: isize,
    pub window: WindowHandle,
    pub tab_index: u32,
    pub text: String,
    pub bounds: PixelRect,
}

/// Overlay hover snapshots keyed by overlay window handle, shared with the
/// alias tooltip thread.
pub(crate) type OverlayHoverRegistry = Arc<Mutex<HashMap<isize, OverlayHoverInfo>>>;

pub(crate) fn publish_overlay_hover(
    registry: &OverlayHoverRegistry,
    overlay_raw: isize,
    info: Option<OverlayHoverInfo>,
) {
    let mut map = registry
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if let Some(info) = info {
        map.insert(overlay_raw, info);
    } else {
        map.remove(&overlay_raw);
    }
}

fn overlay_bounds(tab_view: PixelRect, scale: f32) -> PixelRect {
    let reserve = ((CAPTION_BUTTONS_DIP * scale).round() as i32).min((tab_view.w - 1).max(0));
    let width = (tab_view.w - reserve).max(1);
    PixelRect {
        x: tab_view.x,
        y: tab_view.y,
        w: width,
        h: tab_view.h,
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct FloatRect {
    x: f32,
    y: f32,
    w: f32,
    h: f32,
}

impl FloatRect {
    fn right(self) -> f32 {
        self.x + self.w
    }

    fn bottom(self) -> f32 {
        self.y + self.h
    }

    fn contains(self, x: f32, y: f32) -> bool {
        x >= self.x && x < self.x + self.w && y >= self.y && y < self.y + self.h
    }
}

/// Computes the screen rectangle of the inline alias editor from the overlay's
/// placed rectangle and the tab's current bounds. The editor always stays
/// inside the strip horizontally and is at least `EDITOR_MIN_WIDTH_DIP` wide.
fn editor_rect(placed: PixelRect, tab: FloatRect, scale: f32) -> PixelRect {
    let scale = scale.max(0.5);
    let min_width = (EDITOR_MIN_WIDTH_DIP * scale).round() as i32;
    let max_width = placed.w.max(1);
    let width = (tab.w.round() as i32).max(min_width).min(max_width);
    let tab_x = placed.x.saturating_add(tab.x.round() as i32);
    let right_limit = placed.x.saturating_add(placed.w);
    let x = tab_x.min(right_limit.saturating_sub(width)).max(placed.x);
    PixelRect {
        x,
        y: placed.y,
        w: width,
        h: placed.h.max(1),
    }
}

/// Inline alias editing buffer. Input is appended at the end and capped at
/// `MAX_ALIAS_CHARS`; control characters are rejected as they are typed.
#[derive(Debug, Default, PartialEq, Eq)]
struct AliasEditBuffer {
    text: String,
}

impl AliasEditBuffer {
    fn new(initial: impl Into<String>) -> Self {
        Self {
            text: initial.into(),
        }
    }

    fn text(&self) -> &str {
        &self.text
    }

    fn push_char(&mut self, ch: char) -> bool {
        if ch.is_control() || self.text.chars().count() >= MAX_ALIAS_CHARS {
            return false;
        }
        self.text.push(ch);
        true
    }

    fn backspace(&mut self) -> bool {
        self.text.pop().is_some()
    }

    /// Validates and trims the edited alias. Empty or whitespace-only input
    /// commits `None` (clears the alias); invalid text returns a domain error.
    fn commit(&self) -> Result<Option<String>, DomainError> {
        let trimmed = self.text.trim();
        if trimmed.is_empty() {
            Ok(None)
        } else {
            validate_alias(trimmed).map(Some)
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ContextMenuTarget {
    Tab { index: u32 },
    General,
}

impl ContextMenuTarget {
    fn from_hit(hit: Hit) -> Self {
        match hit {
            Hit::Tab { index, .. } => Self::Tab { index },
            Hit::Plus | Hit::Scroll(_) | Hit::Empty => Self::General,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
struct StripPlan {
    tabs: Vec<FloatRect>,
    plus: FloatRect,
    scroll_left: Option<FloatRect>,
    scroll_right: Option<FloatRect>,
    overflow: bool,
    scroll_pos: f32,
    max_scroll: f32,
    tabs_clip_right: f32,
}

fn natural_tab_width(title: &str, scale: f32) -> f32 {
    let chars = title.chars().count() as f32;
    let width = (TAB_CHROME_DIP + chars * TAB_TEXT_CHAR_DIP) * scale;
    width.clamp(TAB_NATURAL_MIN_DIP * scale, TAB_NATURAL_MAX_DIP * scale)
}

/// Lays the tabs out in the overlay's local coordinate space. Up to the fit
/// threshold the tabs shrink proportionally so all of them stay visible; with
/// more tabs the strip switches to compact tabs with horizontal scrolling and
/// dedicated chevron buttons. The "+" button sits right after the last tab
/// when everything fits, and is pinned to the right in overflow mode.
fn plan_strip(
    tabs: &[TabEntry],
    view_w: i32,
    view_h: i32,
    scale: f32,
    scroll_pos: f32,
    reveal_active: bool,
) -> StripPlan {
    let view_w = view_w.max(1) as f32;
    let view_h = view_h.max(1) as f32;
    let scale = scale.max(0.5);
    let left = STRIP_SIDE_PADDING_DIP * scale;
    let right = STRIP_SIDE_PADDING_DIP * scale;
    let gap = STRIP_ITEM_GAP_DIP * scale;
    let inset = (STRIP_VERTICAL_INSET_DIP * scale).min(view_h * 0.25);
    let tab_h = (view_h - inset * 2.0).max(1.0);
    let tab_y = (view_h - tab_h) / 2.0;
    let plus_w = (PLUS_SIZE_DIP * scale).min((view_h - 4.0 * scale).max(8.0));
    let plus_y = (view_h - plus_w) / 2.0;
    let plus_right_x = (view_w - right - plus_w).max(left);

    let count = tabs.len();
    if count == 0 {
        return StripPlan {
            tabs: Vec::new(),
            plus: FloatRect {
                x: left,
                y: plus_y,
                w: plus_w,
                h: plus_w,
            },
            scroll_left: None,
            scroll_right: None,
            overflow: false,
            scroll_pos: 0.0,
            max_scroll: 0.0,
            tabs_clip_right: view_w,
        };
    }

    let natural: Vec<f32> = tabs
        .iter()
        .map(|tab| natural_tab_width(tab.display_title(), scale))
        .collect();
    let gaps = gap * (count.saturating_sub(1)) as f32;
    let total_natural = natural.iter().sum::<f32>() + gaps;
    let fits_natural = left + total_natural + gap + plus_w + right <= view_w;

    let mut widths = Vec::with_capacity(count);
    let mut overflow = false;
    if fits_natural {
        widths.extend_from_slice(&natural);
    } else {
        let available_tabs = (view_w - left - right - plus_w - gap - gap).max(0.0);
        let target_w = ((available_tabs - gaps) / count as f32).max(0.0);
        let fit_min = TAB_FIT_MIN_DIP * scale;
        if target_w >= fit_min {
            widths.extend(natural.iter().map(|width| width.min(target_w)));
        } else {
            overflow = true;
            let compact_min = TAB_OVERFLOW_MIN_DIP * scale;
            let compact_max = TAB_OVERFLOW_MAX_DIP * scale;
            widths.extend(
                natural
                    .iter()
                    .map(|width| width.clamp(compact_min, compact_max)),
            );
        }
    }

    let total_tabs = widths.iter().sum::<f32>() + gaps;
    let (plus, scroll_left, scroll_right, clip_right, viewport_left, viewport_w) = if overflow {
        let button = (SCROLL_BUTTON_SIZE_DIP * scale).min(tab_h);
        let button_y = (view_h - button) / 2.0;
        let plus_x = plus_right_x;
        let right_x = plus_x - gap - button;
        let left_x = right_x - gap - button;
        let clip_right = (left_x - gap).max(left + 1.0);
        let scroll_left = FloatRect {
            x: left_x,
            y: button_y,
            w: button,
            h: button,
        };
        let scroll_right = FloatRect {
            x: right_x,
            y: button_y,
            w: button,
            h: button,
        };
        (
            FloatRect {
                x: plus_x,
                y: plus_y,
                w: plus_w,
                h: plus_w,
            },
            Some(scroll_left),
            Some(scroll_right),
            clip_right,
            left,
            (clip_right - left).max(1.0),
        )
    } else {
        let plus_x = (left + total_tabs + gap).min(plus_right_x).max(left);
        (
            FloatRect {
                x: plus_x,
                y: plus_y,
                w: plus_w,
                h: plus_w,
            },
            None,
            None,
            view_w,
            left,
            (view_w - left).max(1.0),
        )
    };

    let max_scroll = if overflow {
        (total_tabs - viewport_w).max(0.0)
    } else {
        0.0
    };
    let mut scroll = scroll_pos.clamp(0.0, max_scroll);
    if overflow && reveal_active {
        if let Some(active_index) = tabs.iter().position(|tab| tab.active) {
            let mut start = 0.0;
            for (index, width) in widths.iter().enumerate() {
                if index == active_index {
                    let end = start + *width;
                    if start - scroll < 0.0 {
                        scroll = start;
                    } else if end - scroll > viewport_w {
                        scroll = end - viewport_w;
                    }
                    break;
                }
                start += *width + gap;
            }
            scroll = scroll.clamp(0.0, max_scroll);
        }
    }

    let mut rects = Vec::with_capacity(count);
    let mut cursor = 0.0;
    for width in &widths {
        let x = if overflow {
            viewport_left + cursor - scroll
        } else {
            left + cursor
        };
        rects.push(FloatRect {
            x,
            y: tab_y,
            w: *width,
            h: tab_h,
        });
        cursor += *width + gap;
    }

    StripPlan {
        tabs: rects,
        plus,
        scroll_left,
        scroll_right,
        overflow,
        scroll_pos: scroll,
        max_scroll,
        tabs_clip_right: clip_right,
    }
}

struct TabLayout {
    tab_index: u32,
    bounds: FloatRect,
    target: FloatRect,
    active: f32,
    active_target: f32,
    hover: f32,
    truncated: bool,
}

/// Offsets between the Explorer window frame and its native `TabView`, kept
/// in DIPs so the overlay can track window moves, resizes, maximize/restore
/// and DPI changes without waiting for a new UIA round-trip. UIA reports one
/// of these rects for validation; while XAML catches up after a maximize it
/// can briefly return the previous width, which must not overwrite the cache.
#[derive(Clone, Copy, Debug, PartialEq)]
struct StripInsets {
    left: f32,
    right: f32,
    top: f32,
    height: f32,
}

impl StripInsets {
    fn from_rects(view: PixelRect, target: RECT, scale: f32) -> Option<Self> {
        let scale = scale.max(0.5);
        let left = (view.x - target.left) as f32 / scale;
        let right = (target.right - (view.x + view.w)) as f32 / scale;
        let top = (view.y - target.top) as f32 / scale;
        let height = view.h as f32 / scale;
        let plausible = (0.0..=48.0).contains(&left)
            && (0.0..=48.0).contains(&right)
            && (0.0..=48.0).contains(&top)
            && (16.0..=96.0).contains(&height);
        plausible.then_some(Self {
            left,
            right,
            top,
            height,
        })
    }

    fn apply(self, target: RECT, scale: f32) -> PixelRect {
        let scale = scale.max(0.5);
        let left = (self.left * scale).round() as i32;
        let right = (self.right * scale).round() as i32;
        let top = (self.top * scale).round() as i32;
        let height = (self.height * scale).round().max(12.0) as i32;
        let width = ((target.right - target.left) - left - right).max(32);
        PixelRect {
            x: target.left.saturating_add(left),
            y: target.top.saturating_add(top),
            w: width,
            h: height,
        }
    }

    fn consistent_with(self, other: Self) -> bool {
        (self.left - other.left).abs() <= 2.0
            && (self.right - other.right).abs() <= 2.0
            && (self.top - other.top).abs() <= 2.0
            && (self.height - other.height).abs() <= 2.0
    }
}

struct FolderBitmaps {
    scale: f32,
    default: ID2D1Bitmap,
    tinted: HashMap<TabColor, ID2D1Bitmap>,
}

struct OverlayBrushes {
    text: ID2D1SolidColorBrush,
    hover: ID2D1SolidColorBrush,
    active: ID2D1SolidColorBrush,
    close: ID2D1SolidColorBrush,
}

struct OverlayWindow {
    hwnd: HWND,
    target: HWND,
    target_raw: isize,
    tabs: Vec<TabEntry>,
    tab_view: Option<PixelRect>,
    insets: Option<StripInsets>,
    titlebar_rgb: Option<(u8, u8, u8)>,
    layout: Vec<TabLayout>,
    add_rect: Option<FloatRect>,
    add_target: Option<FloatRect>,
    scroll_left: Option<FloatRect>,
    scroll_right: Option<FloatRect>,
    overflow: bool,
    scroll_pos: f32,
    max_scroll: f32,
    tabs_clip_right: f32,
    force_geometry: bool,
    geometry_pending: bool,
    last_geometry: Instant,
    last_tick: Instant,
    target_rect: RECT,
    last_motion: Instant,
    suspended: bool,
    placed: Option<PixelRect>,
    scale: f32,
    dark: bool,
    hover_tab: Option<u32>,
    hover_close: Option<u32>,
    hover_plus: bool,
    hover_scroll: Option<i32>,
    plus_hover: f32,
    scroll_left_hover: f32,
    scroll_right_hover: f32,
    last_pointer: Option<(i32, i32)>,
    tracking_mouse: bool,
    transitions_forced: bool,
    pending_add: bool,
    formats: Option<OverlayFormats>,
    folder_bitmaps: Option<FolderBitmaps>,
    brushes: Option<OverlayBrushes>,
    render_target: Option<ID2D1HwndRenderTarget>,
    target_size: (u32, u32),
}

impl Drop for OverlayWindow {
    fn drop(&mut self) {
        // SAFETY: `hwnd` belongs to this thread; an owned window may already
        // have been destroyed by Windows when its Explorer owner closed.
        unsafe {
            if self.transitions_forced && IsWindow(Some(self.target)).as_bool() {
                restore_target_transitions(self.target);
                self.transitions_forced = false;
            }
            if IsWindow(Some(self.hwnd)).as_bool() {
                let _ = DestroyWindow(self.hwnd);
            }
        }
    }
}

impl OverlayWindow {
    fn new(hwnd: HWND, target: HWND) -> Self {
        let now = Instant::now();
        let initial = now.checked_sub(GEOMETRY_FALLBACK).unwrap_or(now);
        Self {
            hwnd,
            target,
            target_raw: win::raw(target),
            tabs: Vec::new(),
            tab_view: None,
            insets: None,
            titlebar_rgb: None,
            layout: Vec::new(),
            add_rect: None,
            add_target: None,
            scroll_left: None,
            scroll_right: None,
            overflow: false,
            scroll_pos: 0.0,
            max_scroll: 0.0,
            tabs_clip_right: 0.0,
            force_geometry: true,
            geometry_pending: false,
            last_geometry: initial,
            last_tick: now,
            target_rect: RECT::default(),
            last_motion: initial,
            suspended: false,
            placed: None,
            scale: 1.0,
            dark: system_uses_dark_theme(),
            hover_tab: None,
            hover_close: None,
            hover_plus: false,
            hover_scroll: None,
            plus_hover: 0.0,
            scroll_left_hover: 0.0,
            scroll_right_hover: 0.0,
            last_pointer: None,
            tracking_mouse: false,
            transitions_forced: false,
            pending_add: false,
            formats: None,
            folder_bitmaps: None,
            brushes: None,
            render_target: None,
            target_size: (0, 0),
        }
    }

    fn invalidate(&self) {
        // SAFETY: repaints our own live overlay window.
        let _ = unsafe { InvalidateRect(Some(self.hwnd), None, false) };
    }

    fn hide(&mut self) {
        // SAFETY: hides our own overlay window.
        let _ = unsafe { ShowWindow(self.hwnd, SW_HIDE) };
        self.placed = None;
    }

    fn ensure_formats(&mut self, write_factory: &IDWriteFactory, scale: f32) -> anyhow::Result<()> {
        if self
            .formats
            .as_ref()
            .is_some_and(|formats| (formats.scale - scale).abs() < 0.01)
        {
            return Ok(());
        }
        self.formats = Some(OverlayFormats::create(write_factory, scale)?);
        Ok(())
    }

    fn apply_tabs(&mut self, tabs: Vec<TabEntry>, now: Instant) {
        if self.tabs == tabs {
            return;
        }
        self.tabs = tabs;
        if self
            .hover_tab
            .is_some_and(|index| !self.tabs.iter().any(|tab| tab.tab_index == index))
        {
            self.hover_tab = None;
            self.hover_close = None;
        }
        self.rebuild_layout(now, true, true);
        self.invalidate();
    }

    fn rebuild_layout(&mut self, _now: Instant, animate: bool, reveal_active: bool) {
        let Some(tab_view) = self.tab_view else {
            return;
        };
        let view = overlay_bounds(tab_view, self.scale);
        let plan = plan_strip(
            &self.tabs,
            view.w,
            view.h,
            self.scale,
            self.scroll_pos,
            reveal_active,
        );
        self.scroll_pos = plan.scroll_pos;
        self.max_scroll = plan.max_scroll;
        self.overflow = plan.overflow;
        self.tabs_clip_right = plan.tabs_clip_right;
        self.scroll_left = plan.scroll_left;
        self.scroll_right = plan.scroll_right;

        let mut existing: HashMap<u32, TabLayout> = self
            .layout
            .drain(..)
            .map(|visual| (visual.tab_index, visual))
            .collect();
        let mut layout = Vec::with_capacity(self.tabs.len());
        for (entry, target) in self.tabs.iter().zip(plan.tabs) {
            let active_target = if entry.active { 1.0 } else { 0.0 };
            let hovered = self.hover_tab == Some(entry.tab_index);
            let truncated = target.w + 0.5 < natural_tab_width(entry.display_title(), self.scale);
            if let Some(mut visual) = existing.remove(&entry.tab_index) {
                visual.target = target;
                visual.active_target = active_target;
                visual.truncated = truncated;
                if !animate {
                    visual.bounds = target;
                    visual.active = active_target;
                    visual.hover = if hovered { 1.0 } else { 0.0 };
                }
                layout.push(visual);
            } else {
                let mut bounds = target;
                if animate {
                    // New tabs grow from their left anchor.
                    bounds.w = 0.0;
                }
                layout.push(TabLayout {
                    tab_index: entry.tab_index,
                    bounds,
                    target,
                    active: if animate { 0.0 } else { active_target },
                    active_target,
                    hover: if !animate && hovered { 1.0 } else { 0.0 },
                    truncated,
                });
            }
        }
        self.layout = layout;
        self.add_target = Some(plan.plus);
        if !animate || self.add_rect.is_none() {
            self.add_rect = Some(plan.plus);
        }
    }

    fn animate(&mut self, now: Instant) -> bool {
        let dt = now
            .saturating_duration_since(self.last_tick)
            .as_secs_f32()
            .clamp(0.001, 0.05);
        self.last_tick = now;
        let layout_factor = 1.0 - (-dt / LAYOUT_TAU).exp();
        let hover_factor = 1.0 - (-dt / HOVER_TAU).exp();
        let mut changed = false;
        let hover_tab = self.hover_tab;

        for visual in &mut self.layout {
            changed |= approach_f32(&mut visual.bounds.x, visual.target.x, layout_factor);
            changed |= approach_f32(&mut visual.bounds.y, visual.target.y, layout_factor);
            changed |= approach_f32(&mut visual.bounds.w, visual.target.w, layout_factor);
            changed |= approach_f32(&mut visual.bounds.h, visual.target.h, layout_factor);
            changed |= approach_f32(&mut visual.active, visual.active_target, layout_factor);
            let hover_target = if hover_tab == Some(visual.tab_index) {
                1.0
            } else {
                0.0
            };
            changed |= approach_f32(&mut visual.hover, hover_target, hover_factor);
        }
        if let (Some(add), Some(target)) = (self.add_rect.as_mut(), self.add_target) {
            changed |= approach_f32(&mut add.x, target.x, layout_factor);
            changed |= approach_f32(&mut add.y, target.y, layout_factor);
            changed |= approach_f32(&mut add.w, target.w, layout_factor);
            changed |= approach_f32(&mut add.h, target.h, layout_factor);
        }
        let plus_target = if self.hover_plus { 1.0 } else { 0.0 };
        changed |= approach_f32(&mut self.plus_hover, plus_target, hover_factor);
        let left_enabled = self.overflow && self.scroll_pos > 0.5;
        let right_enabled = self.overflow && self.scroll_pos < self.max_scroll - 0.5;
        let left_target = if self.hover_scroll == Some(-1) && left_enabled {
            1.0
        } else {
            0.0
        };
        let right_target = if self.hover_scroll == Some(1) && right_enabled {
            1.0
        } else {
            0.0
        };
        changed |= approach_f32(&mut self.scroll_left_hover, left_target, hover_factor);
        changed |= approach_f32(&mut self.scroll_right_hover, right_target, hover_factor);
        if changed {
            self.invalidate();
        }
        changed
    }

    fn scroll_by(&mut self, delta: f32, now: Instant) {
        if !self.overflow {
            return;
        }
        let next = (self.scroll_pos + delta).clamp(0.0, self.max_scroll);
        if (next - self.scroll_pos).abs() < 0.01 {
            return;
        }
        self.scroll_pos = next;
        self.rebuild_layout(now, true, false);
    }

    /// Recomputes the cached tab-view rect from the current window rect and
    /// the stored DIP insets. Returns `true` when its width or height changed.
    fn refresh_tab_view(&mut self) -> bool {
        let Some(insets) = self.insets else {
            return false;
        };
        if self.target_rect.right == 0 && self.target_rect.bottom == 0 {
            return false;
        }
        let view = insets.apply(self.target_rect, self.scale);
        let dimensions_changed = self
            .tab_view
            .map(|old| old.w != view.w || old.h != view.h)
            .unwrap_or(true);
        self.tab_view = Some(view);
        dimensions_changed
    }

    fn clear_hover(&mut self) {
        self.hover_tab = None;
        self.hover_close = None;
        self.hover_plus = false;
        self.hover_scroll = None;
    }

    fn hover_info(&self) -> Option<OverlayHoverInfo> {
        if self.suspended {
            return None;
        }
        let tab_index = self.hover_tab?;
        if self.hover_close == Some(tab_index) {
            return None;
        }
        let entry = self.tabs.iter().find(|tab| tab.tab_index == tab_index)?;
        let visual = self
            .layout
            .iter()
            .find(|visual| visual.tab_index == tab_index)?;
        if entry.alias.is_none() && !visual.truncated {
            return None;
        }
        let placed = self.placed?;
        let x = placed.x.saturating_add(visual.bounds.x.round() as i32);
        let y = placed.y.saturating_add(visual.bounds.y.round() as i32);
        let w = (visual.bounds.w.round() as i32).max(1);
        let h = (visual.bounds.h.round() as i32).max(1);
        let bounds = PixelRect::new(x, y, w, h).ok()?;
        Some(OverlayHoverInfo {
            overlay: win::raw(self.hwnd),
            window: WindowHandle::new(self.target_raw)?,
            tab_index,
            text: entry.display_title().to_owned(),
            bounds,
        })
    }

    fn close_rect_for(bounds: FloatRect, scale: f32) -> Option<FloatRect> {
        let size = (CLOSE_SIZE_DIP * scale)
            .min(bounds.h - 4.0 * scale)
            .max(12.0 * scale);
        if size <= 0.0 || bounds.w < 44.0 * scale {
            return None;
        }
        let right = bounds.right() - 4.0 * scale;
        Some(FloatRect {
            x: right - size,
            y: bounds.y + (bounds.h - size) / 2.0,
            w: size,
            h: size,
        })
    }

    /// Updates the hovered target from local coordinates and returns whether
    /// any hover state changed.
    fn update_hover_at(&mut self, x: i32, y: i32) -> bool {
        self.update_hover_at_inner(x, y, false)
    }

    /// Recomputes hover against the post-scroll target layout, so a stationary
    /// pointer highlights the tab that will end up under it.
    fn update_hover_at_target(&mut self, x: i32, y: i32) -> bool {
        self.update_hover_at_inner(x, y, true)
    }

    fn update_hover_at_inner(&mut self, x: i32, y: i32, use_target: bool) -> bool {
        let original_tab = self.hover_tab;
        let original_close = self.hover_close;
        let original_plus = self.hover_plus;
        let original_scroll = self.hover_scroll;
        let initial = self.hit_test_inner(x, y, use_target);
        let hit = match initial {
            Hit::Tab {
                index,
                close: false,
            } if original_tab != Some(index) => {
                // Re-run the hit test so entering an inactive tab's close
                // button highlights it immediately, without requiring motion.
                self.hover_tab = Some(index);
                self.hit_test_inner(x, y, use_target)
            }
            other => other,
        };
        let (hover_tab, hover_close, hover_plus, hover_scroll) = match hit {
            Hit::Tab { index, close: true } => (Some(index), Some(index), false, None),
            Hit::Tab {
                index,
                close: false,
            } => (Some(index), None, false, None),
            Hit::Plus => (None, None, true, None),
            Hit::Scroll(direction) => (None, None, false, Some(direction)),
            Hit::Empty => (None, None, false, None),
        };
        let changed = original_tab != hover_tab
            || original_close != hover_close
            || original_plus != hover_plus
            || original_scroll != hover_scroll;
        self.hover_tab = hover_tab;
        self.hover_close = hover_close;
        self.hover_plus = hover_plus;
        self.hover_scroll = hover_scroll;
        changed
    }

    fn hit_test(&self, x: i32, y: i32) -> Hit {
        self.hit_test_inner(x, y, false)
    }

    fn hit_test_inner(&self, x: i32, y: i32, use_target: bool) -> Hit {
        let px = x as f32;
        let py = y as f32;
        let add_rect = if use_target {
            self.add_target.or(self.add_rect)
        } else {
            self.add_rect
        };
        if add_rect.is_some_and(|rect| rect.contains(px, py)) {
            return Hit::Plus;
        }
        if self.scroll_left.is_some_and(|rect| rect.contains(px, py)) {
            return Hit::Scroll(-1);
        }
        if self.scroll_right.is_some_and(|rect| rect.contains(px, py)) {
            return Hit::Scroll(1);
        }
        if px >= self.tabs_clip_right {
            return Hit::Empty;
        }
        for visual in &self.layout {
            let bounds = if use_target {
                visual.target
            } else {
                visual.bounds
            };
            if bounds.w <= 1.0 || !bounds.contains(px, py) {
                continue;
            }
            let close_visible =
                visual.active_target > 0.5 || self.hover_tab == Some(visual.tab_index);
            if close_visible {
                if let Some(close) = Self::close_rect_for(bounds, self.scale) {
                    if close.contains(px, py) {
                        return Hit::Tab {
                            index: visual.tab_index,
                            close: true,
                        };
                    }
                }
            }
            return Hit::Tab {
                index: visual.tab_index,
                close: false,
            };
        }
        Hit::Empty
    }

    fn sync_position_and_zorder(&mut self) -> Option<()> {
        let view = overlay_bounds(self.tab_view?, self.scale);
        if self.placed != Some(view) {
            let same_size = self
                .placed
                .is_some_and(|placed| placed.w == view.w && placed.h == view.h);
            let mut flags = SWP_NOACTIVATE | SWP_NOZORDER | SWP_SHOWWINDOW;
            let (w, h) = if same_size {
                flags |= SWP_NOSIZE;
                (0, 0)
            } else {
                (view.w, view.h)
            };
            // SAFETY: repositions/shows our own overlay window without activating it.
            let _ = unsafe { SetWindowPos(self.hwnd, None, view.x, view.y, w, h, flags) };
            self.placed = Some(view);
        }
        // Keep the overlay directly above its Explorer window in the Z order.
        // Cross-process owner assignment alone does not keep the popup in the
        // target's Z-order band: it would stay above unrelated windows that
        // cover the Explorer window.
        place_above_target(self.target, self.hwnd);
        Some(())
    }

    fn ensure_folder_bitmaps(
        &mut self,
        target: &ID2D1HwndRenderTarget,
        icons: &FolderIcons,
    ) -> anyhow::Result<()> {
        if self
            .folder_bitmaps
            .as_ref()
            .is_some_and(|bitmaps| (bitmaps.scale - self.scale).abs() < 0.01)
        {
            return Ok(());
        }
        let source = icons.for_scale(self.scale);
        let default = create_icon_bitmap(target, source)?;
        let mut tinted = HashMap::with_capacity(TabColor::ALL.len());
        for color in TabColor::ALL {
            let variant = source.tinted(color_rgb(color));
            tinted.insert(color, create_icon_bitmap(target, &variant)?);
        }
        self.folder_bitmaps = Some(FolderBitmaps {
            scale: self.scale,
            default,
            tinted,
        });
        Ok(())
    }

    fn render(
        &mut self,
        factory: &ID2D1Factory,
        write_factory: &IDWriteFactory,
        folder_icons: Option<&FolderIcons>,
    ) -> anyhow::Result<()> {
        let scale = self.scale;
        self.ensure_formats(write_factory, scale)?;
        if self.render_target.is_none() {
            self.create_target(factory)?;
            self.folder_bitmaps = None;
            self.brushes = None;
        }
        let Some(target) = self.render_target.clone() else {
            return Ok(());
        };
        if self.brushes.is_none() {
            let base = rgba(1.0, 1.0, 1.0, 1.0);
            self.brushes = Some(OverlayBrushes {
                text: solid(&target, base)?,
                hover: solid(&target, base)?,
                active: solid(&target, base)?,
                close: solid(&target, base)?,
            });
        }
        if let Some(icons) = folder_icons {
            if let Err(error) = self.ensure_folder_bitmaps(&target, icons) {
                tracing::debug!(%error, "tab overlay: folder icon bitmap failed");
                self.folder_bitmaps = None;
            }
        }

        let mut rect = RECT::default();
        // SAFETY: valid window handle and out pointer.
        unsafe { GetClientRect(self.hwnd, &mut rect) }.context("GetClientRect(overlay)")?;
        let width = (rect.right - rect.left).max(1) as u32;
        let height = (rect.bottom - rect.top).max(1) as u32;
        if (width, height) != self.target_size {
            let size = D2D_SIZE_U { width, height };
            // SAFETY: resizes the render target to the current client area.
            if unsafe { target.Resize(&size) }.is_ok() {
                self.target_size = (width, height);
            } else {
                self.render_target = None;
                self.folder_bitmaps = None;
                self.brushes = None;
                return Ok(());
            }
        }

        let Some(formats) = self.formats.as_ref() else {
            return Ok(());
        };
        let result = self.draw(&target, formats, width as f32, height as f32);
        if result.is_err() {
            self.render_target = None;
            self.folder_bitmaps = None;
            self.brushes = None;
            self.target_size = (0, 0);
            self.invalidate();
        }
        Ok(())
    }

    fn create_target(&mut self, factory: &ID2D1Factory) -> anyhow::Result<()> {
        let mut rect = RECT::default();
        // SAFETY: valid window handle and out pointer.
        unsafe { GetClientRect(self.hwnd, &mut rect) }.context("GetClientRect(overlay)")?;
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
        // SAFETY: the window is alive and both property structs are initialized.
        let target = unsafe { factory.CreateHwndRenderTarget(&props, &hwnd_props) }
            .context("CreateHwndRenderTarget(overlay)")?;
        self.render_target = Some(target);
        self.target_size = (size.width, size.height);
        Ok(())
    }

    fn draw(
        &self,
        target: &ID2D1HwndRenderTarget,
        formats: &OverlayFormats,
        width: f32,
        height: f32,
    ) -> windows::core::Result<()> {
        let scale = self.scale;
        let dark = self.dark;
        // Match the Explorer titlebar background sampled in the caption strip
        // under the native window buttons. DWM's backdrop tint for our small
        // owned popup can differ from the full Explorer window (accent color,
        // wallpaper, active/inactive state), which leaves a visible seam next
        // to the native minimise/maximise/close buttons.
        let background = match self.titlebar_rgb {
            Some((red, green, blue)) => rgba(
                f32::from(red) / 255.0,
                f32::from(green) / 255.0,
                f32::from(blue) / 255.0,
                1.0,
            ),
            None if dark => rgba(0.125, 0.125, 0.125, 1.0),
            None => rgba(0.953, 0.953, 0.953, 1.0),
        };
        // SAFETY: BeginDraw/Clear/EndDraw are paired on our live render target.
        unsafe {
            target.BeginDraw();
            target.Clear(Some(&background));
        }

        let strong_text = if dark {
            (0.97, 0.97, 0.97)
        } else {
            (0.09, 0.09, 0.09)
        };
        let muted_text = if dark {
            (0.76, 0.76, 0.76)
        } else {
            (0.38, 0.38, 0.38)
        };
        let active_base = if dark {
            rgba(1.0, 1.0, 1.0, 1.0)
        } else {
            rgba(0.0, 0.0, 0.0, 1.0)
        };
        let active_strength = if dark { 0.10 } else { 0.06 };
        let hover_base = if dark {
            rgba(1.0, 1.0, 1.0, 1.0)
        } else {
            rgba(0.0, 0.0, 0.0, 1.0)
        };
        let hover_strength = if dark { 0.06 } else { 0.04 };
        let close_hover_base = if dark {
            rgba(1.0, 1.0, 1.0, 1.0)
        } else {
            rgba(0.0, 0.0, 0.0, 1.0)
        };
        let close_hover_strength = if dark { 0.14 } else { 0.08 };
        let separator_color = if dark {
            rgba(1.0, 1.0, 1.0, 1.0)
        } else {
            rgba(0.0, 0.0, 0.0, 1.0)
        };
        let separator_strength = if dark { 0.10 } else { 0.08 };

        let Some(brushes) = self.brushes.as_ref() else {
            return Ok(());
        };
        let text_brush = &brushes.text;
        let hover_brush = &brushes.hover;
        let active_brush = &brushes.active;
        let close_brush = &brushes.close;

        // Tabs are clipped to the scrollable viewport so they never draw under
        // the pinned controls.
        let clip_right = self.tabs_clip_right.clamp(0.0, width);
        if clip_right > 0.0 {
            let clip = D2D_RECT_F {
                left: 0.0,
                top: 0.0,
                right: clip_right,
                bottom: height,
            };
            // SAFETY: clips tab drawing to the visible viewport.
            unsafe {
                target.PushAxisAlignedClip(&clip, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
            }

            // Subtle separators between adjacent idle tabs.
            for pair in self.layout.windows(2) {
                let (previous, current) = (&pair[0], &pair[1]);
                let gap = current.bounds.x - previous.bounds.right();
                if gap < 2.0 * scale {
                    continue;
                }
                let calm = (1.0
                    - previous
                        .active
                        .max(previous.hover)
                        .max(current.active.max(current.hover)))
                .clamp(0.0, 1.0);
                if calm <= 0.02 {
                    continue;
                }
                let x = ((previous.bounds.right() + current.bounds.x) / 2.0).round();
                let h = (14.0 * scale).min(previous.bounds.h);
                let y = (height - h) / 2.0;
                let sep = FloatRect {
                    x,
                    y,
                    w: (1.0 * scale).max(1.0),
                    h,
                };
                paint_rect(
                    target,
                    text_brush,
                    sep,
                    0.0,
                    separator_color,
                    calm * separator_strength,
                );
            }

            for visual in &self.layout {
                if visual.bounds.w <= 0.5 {
                    continue;
                }
                let Some(entry) = self
                    .tabs
                    .iter()
                    .find(|tab| tab.tab_index == visual.tab_index)
                else {
                    continue;
                };
                let active = visual.active.clamp(0.0, 1.0);
                let hovered = visual.hover.clamp(0.0, 1.0);
                let left = visual.bounds.x + 1.0 * scale;
                let top = visual.bounds.y + 1.0 * scale;
                let right = visual.bounds.right() - 1.0 * scale;
                let bottom = visual.bounds.bottom() - 1.0 * scale;
                if right <= left || bottom <= top {
                    continue;
                }

                let (folder_rgb, tab_tint) = match entry.color {
                    Some(color) => (color_rgb(color), Some(color_rgb(color))),
                    None => (DEFAULT_FOLDER_RGB, None),
                };
                if active > 0.004 {
                    if let Some((red, green, blue)) = tab_tint {
                        let strength = if dark { 0.26 } else { 0.20 };
                        paint_pill(
                            target,
                            active_brush,
                            FloatRect {
                                x: left,
                                y: top,
                                w: right - left,
                                h: bottom - top,
                            },
                            6.0 * scale,
                            rgba(red, green, blue, 1.0),
                            active * strength,
                        );
                    } else {
                        paint_pill(
                            target,
                            active_brush,
                            FloatRect {
                                x: left,
                                y: top,
                                w: right - left,
                                h: bottom - top,
                            },
                            6.0 * scale,
                            active_base,
                            active * active_strength,
                        );
                    }
                }
                if hovered > 0.004 {
                    let strength = if active > 0.5 {
                        hover_strength * (1.0 - active * 0.5)
                    } else {
                        hover_strength
                    };
                    paint_pill(
                        target,
                        hover_brush,
                        FloatRect {
                            x: left,
                            y: top,
                            w: right - left,
                            h: bottom - top,
                        },
                        6.0 * scale,
                        hover_base,
                        hovered * strength,
                    );
                }

                let icon_size = 16.0 * scale;
                let icon_left = visual.bounds.x + 7.0 * scale;
                let icon_rect = D2D_RECT_F {
                    left: icon_left,
                    top: (visual.bounds.y + visual.bounds.bottom()) / 2.0 - icon_size / 2.0,
                    right: icon_left + icon_size,
                    bottom: (visual.bounds.y + visual.bounds.bottom()) / 2.0 + icon_size / 2.0,
                };
                let folder_bitmap = self.folder_bitmaps.as_ref().map(|bitmaps| {
                    entry
                        .color
                        .and_then(|color| bitmaps.tinted.get(&color))
                        .unwrap_or(&bitmaps.default)
                });
                if let Some(bitmap) = folder_bitmap {
                    // SAFETY: the bitmap belongs to this live render target and the
                    // destination rect is valid for the current frame.
                    unsafe {
                        target.DrawBitmap(
                            bitmap,
                            Some(&icon_rect),
                            1.0,
                            D2D1_BITMAP_INTERPOLATION_MODE_LINEAR,
                            None,
                        );
                    }
                } else {
                    set_brush_color(text_brush, rgb(folder_rgb));
                    set_brush_opacity(text_brush, 1.0);
                    draw_glyph(
                        target,
                        GLYPH_FOLDER,
                        &formats.folder,
                        &icon_rect,
                        text_brush,
                    );
                }

                let close_rect = Self::close_rect_for(visual.bounds, scale);
                let close_alpha = active.max(hovered);
                if let Some(close) = close_rect {
                    if close_alpha > 0.004 {
                        let close_hovered =
                            self.hover_close == Some(visual.tab_index) && hovered > 0.02;
                        if close_hovered {
                            paint_pill(
                                target,
                                close_brush,
                                FloatRect {
                                    x: close.x + 1.0 * scale,
                                    y: close.y + 1.0 * scale,
                                    w: close.w - 2.0 * scale,
                                    h: close.h - 2.0 * scale,
                                },
                                4.0 * scale,
                                close_hover_base,
                                hovered * close_hover_strength,
                            );
                        }
                        let color = mix_color(muted_text, strong_text, close_alpha);
                        set_brush_color(text_brush, rgba(color.0, color.1, color.2, 1.0));
                        set_brush_opacity(text_brush, close_alpha);
                        let glyph_rect = D2D_RECT_F {
                            left: close.x,
                            top: close.y,
                            right: close.right(),
                            bottom: close.bottom(),
                        };
                        draw_glyph(target, GLYPH_CLOSE, &formats.small, &glyph_rect, text_brush);
                    }
                }

                let title_left = icon_left + icon_size + 4.0 * scale;
                let title_right = close_rect
                    .map(|close| close.x - 2.0 * scale)
                    .unwrap_or_else(|| visual.bounds.right() - 6.0 * scale);
                if title_right > title_left + 1.0 {
                    let emphasis = active.max(hovered);
                    let color = mix_color(muted_text, strong_text, emphasis);
                    set_brush_color(text_brush, rgba(color.0, color.1, color.2, 1.0));
                    set_brush_opacity(text_brush, 1.0);
                    let title_rect = D2D_RECT_F {
                        left: title_left,
                        top: visual.bounds.y,
                        right: title_right,
                        bottom: visual.bounds.bottom(),
                    };
                    draw_text(
                        target,
                        entry.display_title(),
                        &formats.title,
                        &title_rect,
                        text_brush,
                    );
                }
            }

            // SAFETY: pairs with PushAxisAlignedClip above.
            unsafe {
                target.PopAxisAlignedClip();
            }
        }

        // Overflow navigation buttons.
        let left_enabled = self.overflow && self.scroll_pos > 0.5;
        let right_enabled = self.overflow && self.scroll_pos < self.max_scroll - 0.5;
        if let Some(rect) = self.scroll_left {
            draw_scroll_button(
                target,
                formats,
                text_brush,
                hover_brush,
                rect,
                GLYPH_CHEVRON_LEFT,
                self.scroll_left_hover,
                left_enabled,
                hover_base,
                muted_text,
                strong_text,
                scale,
            );
        }
        if let Some(rect) = self.scroll_right {
            draw_scroll_button(
                target,
                formats,
                text_brush,
                hover_brush,
                rect,
                GLYPH_CHEVRON_RIGHT,
                self.scroll_right_hover,
                right_enabled,
                hover_base,
                muted_text,
                strong_text,
                scale,
            );
        }

        // Pinned/floating "+" button.
        if let Some(add) = self.add_rect {
            let hover_alpha = self.plus_hover.clamp(0.0, 1.0);
            if hover_alpha > 0.004 {
                paint_pill(
                    target,
                    hover_brush,
                    FloatRect {
                        x: add.x + 2.0 * scale,
                        y: add.y + 2.0 * scale,
                        w: add.w - 4.0 * scale,
                        h: add.h - 4.0 * scale,
                    },
                    5.0 * scale,
                    hover_base,
                    hover_alpha * hover_strength * 1.5,
                );
            }
            let glyph_alpha = if self.pending_add {
                0.45
            } else if hover_alpha > 0.004 {
                1.0
            } else {
                0.82
            };
            let color = mix_color(muted_text, strong_text, hover_alpha.max(0.25));
            set_brush_color(text_brush, rgba(color.0, color.1, color.2, 1.0));
            set_brush_opacity(text_brush, glyph_alpha);
            let rect = D2D_RECT_F {
                left: add.x,
                top: add.y,
                right: add.right(),
                bottom: add.bottom(),
            };
            draw_glyph(target, GLYPH_ADD, &formats.plus, &rect, text_brush);
        }

        // SAFETY: pairs with BeginDraw above.
        unsafe { target.EndDraw(None, None) }
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_scroll_button(
    target: &ID2D1HwndRenderTarget,
    formats: &OverlayFormats,
    text_brush: &ID2D1SolidColorBrush,
    hover_brush: &ID2D1SolidColorBrush,
    rect: FloatRect,
    glyph: char,
    hover: f32,
    enabled: bool,
    hover_base: D2D1_COLOR_F,
    muted_text: (f32, f32, f32),
    strong_text: (f32, f32, f32),
    scale: f32,
) {
    let hover = hover.clamp(0.0, 1.0);
    if hover > 0.004 && enabled {
        paint_pill(
            target,
            hover_brush,
            FloatRect {
                x: rect.x + 1.0 * scale,
                y: rect.y + 1.0 * scale,
                w: rect.w - 2.0 * scale,
                h: rect.h - 2.0 * scale,
            },
            5.0 * scale,
            hover_base,
            hover * 0.08,
        );
    }
    let emphasis = if enabled { 0.35 + hover * 0.65 } else { 0.25 };
    let color = mix_color(muted_text, strong_text, emphasis);
    set_brush_color(text_brush, rgba(color.0, color.1, color.2, 1.0));
    set_brush_opacity(text_brush, if enabled { 0.65 + hover * 0.35 } else { 0.35 });
    let glyph_rect = D2D_RECT_F {
        left: rect.x,
        top: rect.y,
        right: rect.right(),
        bottom: rect.bottom(),
    };
    draw_glyph(target, glyph, &formats.chevron, &glyph_rect, text_brush);
}

fn create_icon_bitmap(
    target: &ID2D1HwndRenderTarget,
    icon: &FolderIcon,
) -> anyhow::Result<ID2D1Bitmap> {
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
    let bitmap = unsafe {
        target.CreateBitmap(
            size,
            Some(icon.premultiplied_bgra().as_ptr().cast::<c_void>()),
            icon.width() * 4,
            &properties,
        )
    }?;
    Ok(bitmap)
}

/// Samples the Explorer titlebar background just below the native caption
/// buttons (the thin strip under minimise/maximise/close). Keeping this a
/// solid colour avoids a visible seam between our overlay and native caption
/// area when DWM picks a different backdrop tint for the small owned popup.
fn sample_titlebar_color(
    target: HWND,
    target_rect: RECT,
    view: PixelRect,
    scale: f32,
) -> Option<(u8, u8, u8)> {
    let width = target_rect.right - target_rect.left;
    let height = target_rect.bottom - target_rect.top;
    if width <= 0 || height <= 0 {
        return None;
    }
    let scale = scale.max(0.5);
    let sample_y = ((view.y - target_rect.top) as f32 + view.h as f32 - 4.0 * scale).round() as i32;
    let sample_y = sample_y.clamp(0, height - 1);
    let xs: Vec<i32> = [18.0f32, 26.0, 34.0]
        .into_iter()
        .map(|offset| width - (offset * scale).round() as i32)
        .filter(|x| *x >= 0 && *x < width)
        .collect();
    if xs.is_empty() {
        return None;
    }
    // SAFETY: all GDI objects are created and released in this scope; the
    // target handle is a live Explorer window during the PrintWindow call.
    unsafe {
        let screen = GetDC(None);
        if screen.0.is_null() {
            return None;
        }
        let memory = CreateCompatibleDC(Some(screen));
        if memory.0.is_null() {
            let _ = ReleaseDC(None, screen);
            return None;
        }
        let bitmap = CreateCompatibleBitmap(screen, width, height);
        if bitmap.0.is_null() {
            let _ = DeleteDC(memory);
            let _ = ReleaseDC(None, screen);
            return None;
        }
        let old = SelectObject(memory, HGDIOBJ(bitmap.0));
        let printed = PrintWindow(target, memory, PRINT_WINDOW_FLAGS(2)).as_bool();
        let mut sums = (0u32, 0u32, 0u32);
        let mut count = 0u32;
        if printed {
            for x in xs {
                let color = GetPixel(memory, x, sample_y);
                if color.0 != u32::MAX {
                    sums.0 += color.0 & 0xFF;
                    sums.1 += (color.0 >> 8) & 0xFF;
                    sums.2 += (color.0 >> 16) & 0xFF;
                    count += 1;
                }
            }
        }
        let _ = SelectObject(memory, old);
        let _ = DeleteObject(HGDIOBJ(bitmap.0));
        let _ = DeleteDC(memory);
        let _ = ReleaseDC(None, screen);
        Some((
            sums.0.checked_div(count)? as u8,
            sums.1.checked_div(count)? as u8,
            sums.2.checked_div(count)? as u8,
        ))
    }
}

fn approach_f32(value: &mut f32, target: f32, factor: f32) -> bool {
    const EPSILON: f32 = 0.015;
    if (*value - target).abs() <= EPSILON {
        let moved = *value != target;
        *value = target;
        return moved;
    }
    *value = target + (*value - target) * (1.0 - factor.clamp(0.0, 1.0));
    true
}

fn mix_color(from: (f32, f32, f32), to: (f32, f32, f32), factor: f32) -> (f32, f32, f32) {
    let factor = factor.clamp(0.0, 1.0);
    (
        from.0 + (to.0 - from.0) * factor,
        from.1 + (to.1 - from.1) * factor,
        from.2 + (to.2 - from.2) * factor,
    )
}

struct OverlayFormats {
    scale: f32,
    title: IDWriteTextFormat,
    folder: IDWriteTextFormat,
    small: IDWriteTextFormat,
    plus: IDWriteTextFormat,
    chevron: IDWriteTextFormat,
}

impl OverlayFormats {
    fn create(factory: &IDWriteFactory, scale: f32) -> anyhow::Result<Self> {
        let title = create_text_format(
            factory,
            "Segoe UI Variable Text",
            Some("Segoe UI"),
            12.5 * scale,
            DWRITE_FONT_WEIGHT_NORMAL,
            DWRITE_TEXT_ALIGNMENT_LEADING,
            true,
        )?;
        let folder = create_icon_format(factory, 16.0 * scale)?;
        let small = create_icon_format(factory, 10.0 * scale)?;
        let plus = create_icon_format(factory, 14.0 * scale)?;
        let chevron = create_icon_format(factory, 11.0 * scale)?;
        Ok(Self {
            scale,
            title,
            folder,
            small,
            plus,
            chevron,
        })
    }
}

fn create_icon_format(factory: &IDWriteFactory, size: f32) -> anyhow::Result<IDWriteTextFormat> {
    create_text_format(
        factory,
        "Segoe Fluent Icons",
        Some("Segoe MDL2 Assets"),
        size,
        DWRITE_FONT_WEIGHT_NORMAL,
        DWRITE_TEXT_ALIGNMENT_CENTER,
        false,
    )
}

fn create_text_format(
    factory: &IDWriteFactory,
    family: &str,
    fallback: Option<&str>,
    size: f32,
    weight: DWRITE_FONT_WEIGHT,
    alignment: windows::Win32::Graphics::DirectWrite::DWRITE_TEXT_ALIGNMENT,
    ellipsis: bool,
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

enum EditorOutcome {
    Cancel,
    Save(Option<String>),
}

/// Everything needed to create a temporary inline alias editor for one tab.
struct AliasEditorSpec {
    overlay_hwnd: isize,
    window: WindowHandle,
    target: HWND,
    target_raw: isize,
    tab_index: u32,
    location: Location,
    initial_alias: String,
    scale: f32,
    dark: bool,
    accent: (f32, f32, f32),
    placed: PixelRect,
}

/// A small topmost popup that temporarily takes keyboard focus to edit a tab
/// alias in place. It is the only overlay-related window that activates; its
/// D2D surface and input handling live on the overlay thread.
struct AliasEditor {
    hwnd: HWND,
    overlay_hwnd: isize,
    window: WindowHandle,
    target: HWND,
    target_raw: isize,
    tab_index: u32,
    location: Location,
    buffer: AliasEditBuffer,
    pending_high: Option<u16>,
    focus_acquired: bool,
    focus_lost: bool,
    caret_visible: bool,
    caret_timer: bool,
    scale: f32,
    dark: bool,
    accent: (f32, f32, f32),
    placed: Option<PixelRect>,
    target_size: (u32, u32),
    text_format: Option<IDWriteTextFormat>,
    render_target: Option<ID2D1HwndRenderTarget>,
    brush: Option<ID2D1SolidColorBrush>,
}

impl AliasEditor {
    fn new(hwnd: HWND, spec: AliasEditorSpec) -> Self {
        Self {
            hwnd,
            overlay_hwnd: spec.overlay_hwnd,
            window: spec.window,
            target: spec.target,
            target_raw: spec.target_raw,
            tab_index: spec.tab_index,
            location: spec.location,
            buffer: AliasEditBuffer::new(spec.initial_alias),
            pending_high: None,
            focus_acquired: false,
            focus_lost: false,
            caret_visible: true,
            caret_timer: false,
            scale: spec.scale,
            dark: spec.dark,
            accent: spec.accent,
            placed: Some(spec.placed),
            target_size: (0, 0),
            text_format: None,
            render_target: None,
            brush: None,
        }
    }

    fn invalidate(&self) {
        // SAFETY: repaints our own live editor window.
        let _ = unsafe { InvalidateRect(Some(self.hwnd), None, false) };
    }

    /// Feeds one UTF-16 code unit from WM_CHAR, combining surrogate pairs so
    /// non-BMP characters are accepted as a single `char`.
    fn push_utf16(&mut self, unit: u16) -> bool {
        if let Some(high) = self.pending_high.take() {
            if (0xDC00..=0xDFFF).contains(&unit) {
                let code =
                    0x1_0000 + (((u32::from(high) - 0xD800) << 10) | (u32::from(unit) - 0xDC00));
                return char::from_u32(code).is_some_and(|ch| self.buffer.push_char(ch));
            }
        }
        if (0xD800..=0xDBFF).contains(&unit) {
            self.pending_high = Some(unit);
            return false;
        }
        if (0xDC00..=0xDFFF).contains(&unit) {
            return false;
        }
        char::from_u32(u32::from(unit)).is_some_and(|ch| self.buffer.push_char(ch))
    }

    fn backspace(&mut self) -> bool {
        self.pending_high = None;
        self.buffer.backspace()
    }

    fn ensure_format(&mut self, factory: &IDWriteFactory) -> anyhow::Result<()> {
        if self.text_format.is_none() {
            self.text_format = Some(create_text_format(
                factory,
                "Segoe UI Variable Text",
                Some("Segoe UI"),
                12.5 * self.scale,
                DWRITE_FONT_WEIGHT_NORMAL,
                DWRITE_TEXT_ALIGNMENT_LEADING,
                false,
            )?);
        }
        Ok(())
    }

    fn create_target(&mut self, factory: &ID2D1Factory) -> anyhow::Result<()> {
        let mut rect = RECT::default();
        // SAFETY: valid window handle and out pointer.
        unsafe { GetClientRect(self.hwnd, &mut rect) }.context("GetClientRect(alias editor)")?;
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
        // SAFETY: the editor window is alive and both property structs are initialized.
        let target = unsafe { factory.CreateHwndRenderTarget(&props, &hwnd_props) }
            .context("CreateHwndRenderTarget(alias editor)")?;
        self.render_target = Some(target);
        self.target_size = (size.width, size.height);
        Ok(())
    }

    fn render(
        &mut self,
        factory: &ID2D1Factory,
        write_factory: &IDWriteFactory,
    ) -> anyhow::Result<()> {
        self.ensure_format(write_factory)?;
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
        unsafe { GetClientRect(self.hwnd, &mut rect) }.context("GetClientRect(alias editor)")?;
        let width = (rect.right - rect.left).max(1) as u32;
        let height = (rect.bottom - rect.top).max(1) as u32;
        if (width, height) != self.target_size {
            let size = D2D_SIZE_U { width, height };
            // SAFETY: resizes the editor's render target to its client area.
            if unsafe { target.Resize(&size) }.is_ok() {
                self.target_size = (width, height);
            } else {
                self.render_target = None;
                self.brush = None;
                self.target_size = (0, 0);
                return Ok(());
            }
        }
        let Some(format) = self.text_format.as_ref() else {
            return Ok(());
        };
        let result = self.draw(&target, format, write_factory, width as f32, height as f32);
        if result.is_err() {
            self.render_target = None;
            self.brush = None;
            self.target_size = (0, 0);
            self.invalidate();
        }
        Ok(())
    }

    fn draw(
        &self,
        target: &ID2D1HwndRenderTarget,
        format: &IDWriteTextFormat,
        write_factory: &IDWriteFactory,
        width: f32,
        height: f32,
    ) -> windows::core::Result<()> {
        let scale = self.scale.max(0.5);
        let dark = self.dark;
        let background = if dark {
            rgba(0.16, 0.16, 0.16, 1.0)
        } else {
            rgba(0.98, 0.98, 0.98, 1.0)
        };
        // SAFETY: BeginDraw/EndDraw are paired on our live render target.
        unsafe {
            target.BeginDraw();
            target.Clear(Some(&background));
        }
        let Some(brush) = self.brush.as_ref() else {
            // SAFETY: pairs with BeginDraw above when no brush is available.
            unsafe {
                let _ = target.EndDraw(None, None);
            }
            return Ok(());
        };
        let text_color = if dark {
            (0.97, 0.97, 0.97)
        } else {
            (0.09, 0.09, 0.09)
        };
        let muted = if dark {
            (0.60, 0.60, 0.60)
        } else {
            (0.45, 0.45, 0.45)
        };
        let accent = self.accent;
        set_brush_color(brush, rgba(accent.0, accent.1, accent.2, 1.0));
        set_brush_opacity(brush, 1.0);
        let border = rounded_rect(
            1.5 * scale,
            1.5 * scale,
            (width - 1.5 * scale).max(2.0),
            (height - 1.5 * scale).max(2.0),
            6.0 * scale,
        );
        // SAFETY: draws the editor's focus border into our render target.
        unsafe {
            target.DrawRoundedRectangle(
                &border,
                brush,
                (1.5 * scale).max(1.0),
                None::<&ID2D1StrokeStyle>,
            );
        }

        let pad_x = 9.0 * scale;
        let text_rect = D2D_RECT_F {
            left: pad_x,
            top: 0.0,
            right: (width - pad_x).max(pad_x + 1.0),
            bottom: height,
        };
        let text = self.buffer.text();
        if text.is_empty() {
            set_brush_color(brush, rgba(muted.0, muted.1, muted.2, 1.0));
            set_brush_opacity(brush, 1.0);
            draw_text(target, EDITOR_PLACEHOLDER, format, &text_rect, brush);
        } else {
            set_brush_color(brush, rgba(text_color.0, text_color.1, text_color.2, 1.0));
            set_brush_opacity(brush, 1.0);
            draw_text(target, text, format, &text_rect, brush);
        }

        if self.caret_visible {
            let measured = if text.is_empty() {
                0.0
            } else {
                measure_text_width(write_factory, text, format, scale)
            };
            let max_x = (width - pad_x - 2.0 * scale).max(pad_x);
            let caret_x = (pad_x + measured).min(max_x);
            let caret_height = (height * 0.56).max(10.0 * scale).min(height - 8.0 * scale);
            let caret_top = (height - caret_height) / 2.0;
            set_brush_color(brush, rgba(text_color.0, text_color.1, text_color.2, 1.0));
            set_brush_opacity(brush, 1.0);
            // SAFETY: draws the caret rectangle into our render target.
            unsafe {
                target.FillRectangle(
                    &D2D_RECT_F {
                        left: caret_x,
                        top: caret_top,
                        right: caret_x + (1.5 * scale).max(1.0),
                        bottom: caret_top + caret_height,
                    },
                    brush,
                );
            }
        }
        // SAFETY: pairs with BeginDraw above.
        unsafe { target.EndDraw(None, None) }
    }
}

impl Drop for AliasEditor {
    fn drop(&mut self) {
        // SAFETY: the editor window belongs to this thread; guard against an
        // already-destroyed handle.
        unsafe {
            if IsWindow(Some(self.hwnd)).as_bool() {
                if self.caret_timer {
                    let _ = KillTimer(Some(self.hwnd), EDITOR_CARET_TIMER_ID);
                }
                let _ = DestroyWindow(self.hwnd);
            }
        }
    }
}

fn measure_text_width(
    factory: &IDWriteFactory,
    text: &str,
    format: &IDWriteTextFormat,
    scale: f32,
) -> f32 {
    let buffer = text.encode_utf16().collect::<Vec<u16>>();
    // SAFETY: creates a temporary layout from live factories/formats and reads its metrics.
    unsafe {
        if let Ok(layout) = factory.CreateTextLayout(&buffer, format, 10_000.0, 100.0) {
            let mut metrics = DWRITE_TEXT_METRICS::default();
            if layout.GetMetrics(&mut metrics).is_ok() {
                return metrics.widthIncludingTrailingWhitespace;
            }
        }
    }
    text.chars().count() as f32 * 7.0 * scale.max(0.5)
}

/// Finds an overlay by its own window handle. `OverlayApp::windows` stays
/// keyed by the target Explorer window raw handle, so lookups that start from
/// an overlay HWND must compare the stored handle instead of indexing the map.
fn overlay_by_hwnd_in(
    windows: &HashMap<isize, OverlayWindow>,
    overlay_hwnd_raw: isize,
) -> Option<&OverlayWindow> {
    windows
        .values()
        .find(|overlay| win::raw(overlay.hwnd) == overlay_hwnd_raw)
}

fn overlay_by_hwnd_in_mut(
    windows: &mut HashMap<isize, OverlayWindow>,
    overlay_hwnd_raw: isize,
) -> Option<&mut OverlayWindow> {
    windows
        .values_mut()
        .find(|overlay| win::raw(overlay.hwnd) == overlay_hwnd_raw)
}

fn rect_matches(left: RECT, right: RECT) -> bool {
    left.left == right.left
        && left.top == right.top
        && left.right == right.right
        && left.bottom == right.bottom
}

struct DesiredOverlay {
    window: WindowHandle,
    tabs: Vec<TabEntry>,
}

/// Everything the custom context menu needs to execute its chosen action and
/// to detect when the target/overlay it was opened for has moved or vanished.
struct MenuContext {
    overlay_hwnd_raw: isize,
    target: HWND,
    target_raw: isize,
    target_rect: RECT,
    menu_target: ContextMenuTarget,
    entry: Option<TabEntry>,
}

struct ActiveMenu {
    menu: OverlayMenu,
    context: MenuContext,
}

struct OverlayApp {
    factory: ID2D1Factory,
    write_factory: IDWriteFactory,
    client: Arc<ExplorerClient>,
    tab_index: TabIndex,
    paths: Paths,
    windows: HashMap<isize, OverlayWindow>,
    desired: HashMap<isize, DesiredOverlay>,
    editor: Option<AliasEditor>,
    menu: Option<ActiveMenu>,
    hinstance: HINSTANCE,
    events_tx: EventSender,
    hover: OverlayHoverRegistry,
    theme_dark: bool,
    last_theme_check: Instant,
    cache_revision: u64,
    folder_icons: Option<FolderIcons>,
    wake: bool,
}

impl OverlayApp {
    /// Handles a wake-window message: `0` is a generic wake (cache change,
    /// worker event); any other handle only wakes when it is a tracked target
    /// (existing overlay or desired window awaiting creation), so unrelated
    /// global WinEvents never trigger a full update pass.
    fn note_wake(&mut self, target_raw: isize) {
        if target_raw == 0
            || self.windows.contains_key(&target_raw)
            || self.desired.contains_key(&target_raw)
        {
            self.wake = true;
        }
    }

    /// Refreshes overlay state; returns `true` while motion or animation is
    /// active so the thread should poll at the faster tick rate.
    fn update(&mut self, now: Instant) -> bool {
        self.maintain_editor();
        self.maintain_menu();
        let mut busy = false;
        let hover_registry = Arc::clone(&self.hover);
        if now.saturating_duration_since(self.last_theme_check) >= THEME_CHECK_INTERVAL {
            self.last_theme_check = now;
            let dark = system_uses_dark_theme();
            if dark != self.theme_dark {
                self.theme_dark = dark;
                for overlay in self.windows.values_mut() {
                    overlay.dark = dark;
                    apply_dwm_attributes(overlay.hwnd, dark);
                    overlay.invalidate();
                    busy = true;
                }
                if let Some(active) = self.menu.as_mut() {
                    active.menu.set_dark(dark);
                }
                if let Some(editor) = self.editor.as_mut() {
                    editor.dark = dark;
                    editor.invalidate();
                }
            }
        }

        let revision = {
            let cache = self
                .tab_index
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            cache.revision()
        };

        if revision != self.cache_revision {
            self.cache_revision = revision;
            let entries = {
                let cache = self
                    .tab_index
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                cache.entries().to_vec()
            };
            let mut by_window: Vec<(WindowHandle, Vec<TabEntry>)> = Vec::new();
            for entry in entries {
                if let Some((_, tabs)) = by_window
                    .iter_mut()
                    .find(|(window, _)| *window == entry.window)
                {
                    tabs.push(entry);
                } else {
                    by_window.push((entry.window, vec![entry]));
                }
            }
            let live: HashSet<isize> = by_window.iter().map(|(window, _)| window.get()).collect();
            let stale: Vec<isize> = self
                .windows
                .keys()
                .copied()
                .filter(|raw| !live.contains(raw))
                .collect();
            for raw in stale {
                if let Some(overlay) = self.windows.get(&raw) {
                    publish_overlay_hover(&hover_registry, win::raw(overlay.hwnd), None);
                }
                self.windows.remove(&raw);
            }
            let mut desired = HashMap::with_capacity(by_window.len());
            for (window, tabs) in by_window {
                let raw = window.get();
                if self
                    .windows
                    .get(&raw)
                    .is_some_and(|overlay| overlay.tabs != tabs)
                {
                    if let Some(overlay) = self.windows.get_mut(&raw) {
                        overlay.apply_tabs(tabs.clone(), now);
                        let overlay_hwnd_raw = win::raw(overlay.hwnd);
                        publish_overlay_hover(
                            &hover_registry,
                            overlay_hwnd_raw,
                            overlay.hover_info(),
                        );
                        busy = true;
                    }
                }
                desired.insert(raw, DesiredOverlay { window, tabs });
            }
            self.desired = desired;
        }

        // Overlay windows may only be created for targets on the current
        // virtual desktop: a popup created while the target is cloaked would
        // stay on the current desktop and float over unrelated windows. Keep
        // the desired tabs cached and create the overlay once it becomes
        // visible on this desktop.
        let missing: Vec<isize> = self
            .desired
            .keys()
            .copied()
            .filter(|raw| !self.windows.contains_key(raw))
            .filter(|raw| target_is_overlayable(win::hwnd(*raw)))
            .collect();
        for raw in missing {
            let Some(desired) = self.desired.get(&raw) else {
                continue;
            };
            let window = desired.window;
            let tabs = desired.tabs.clone();
            if let Err(error) = self.create_overlay(window) {
                tracing::debug!(%error, window = %window, "tab overlay: cannot create window");
                continue;
            }
            if let Some(overlay) = self.windows.get_mut(&raw) {
                overlay.apply_tabs(tabs, now);
                let overlay_hwnd_raw = win::raw(overlay.hwnd);
                publish_overlay_hover(&hover_registry, overlay_hwnd_raw, overlay.hover_info());
            }
            busy = true;
        }

        let client_for_requests = Arc::clone(&self.client);
        let tx_for_requests = self.events_tx.clone();
        let theme_dark = self.theme_dark;
        let raws: Vec<isize> = self.windows.keys().copied().collect();
        let mut gone = Vec::new();

        for raw in raws {
            let Some(overlay) = self.windows.get_mut(&raw) else {
                continue;
            };
            let target = overlay.target;
            // SAFETY: handles are checked with IsWindow before use.
            if !unsafe { IsWindow(Some(target)) }.as_bool() || is_cloaked(target) {
                let overlay_hwnd_raw = win::raw(overlay.hwnd);
                gone.push(raw);
                publish_overlay_hover(&hover_registry, overlay_hwnd_raw, None);
                continue;
            }
            let visible =
                unsafe { IsWindowVisible(target).as_bool() && !IsIconic(target).as_bool() };
            if !visible {
                if !overlay.suspended {
                    overlay.suspended = true;
                    overlay.hide();
                    overlay.clear_hover();
                    let overlay_hwnd_raw = win::raw(overlay.hwnd);
                    publish_overlay_hover(&hover_registry, overlay_hwnd_raw, None);
                    overlay.force_geometry = overlay.tab_view.is_none();
                }
                continue;
            }
            if overlay.suspended {
                overlay.suspended = false;
                overlay.placed = None;
                overlay.force_geometry = true;
                // A restore is not a drag: allow the geometry request on the
                // first visible tick instead of waiting for the settle delay.
                overlay.last_motion = now.checked_sub(SETTLE_DELAY).unwrap_or(now);
                overlay.last_tick = now;
                overlay.invalidate();
                busy = true;
            }

            // SAFETY: `target` is a live Explorer window; DPI query falls back to 96.
            let dpi = unsafe { GetDpiForWindow(target) }.max(96);
            let scale = dpi as f32 / 96.0;
            if (overlay.scale - scale).abs() > 0.001 {
                overlay.scale = scale;
                overlay.force_geometry = true;
                overlay.refresh_tab_view();
                overlay.rebuild_layout(now, false, true);
                overlay.invalidate();
            }
            if overlay.dark != theme_dark {
                overlay.dark = theme_dark;
                overlay.titlebar_rgb = None;
                overlay.force_geometry = true;
                apply_dwm_attributes(overlay.hwnd, theme_dark);
                overlay.invalidate();
            }

            let mut rect = RECT::default();
            // SAFETY: valid window handle and out pointer.
            if unsafe { GetWindowRect(target, &mut rect) }.is_err() {
                continue;
            }
            let width = rect.right - rect.left;
            let height = rect.bottom - rect.top;
            if rect.left <= -20000 || rect.top <= -20000 || width < 64 || height < 32 {
                // Minimized/restoring windows briefly report an off-screen or
                // degenerate rectangle; keep the overlay hidden until it settles.
                overlay.last_motion = now;
                if overlay.placed.is_some() {
                    overlay.hide();
                }
                continue;
            }
            if overlay.target_rect.right == 0 && overlay.target_rect.bottom == 0 {
                overlay.target_rect = rect;
                if overlay.refresh_tab_view() {
                    overlay.rebuild_layout(now, false, true);
                    overlay.invalidate();
                }
            } else if rect.left != overlay.target_rect.left
                || rect.top != overlay.target_rect.top
                || rect.right != overlay.target_rect.right
                || rect.bottom != overlay.target_rect.bottom
            {
                let old_w = overlay.target_rect.right - overlay.target_rect.left;
                let old_h = overlay.target_rect.bottom - overlay.target_rect.top;
                let dw = width - old_w;
                let dh = height - old_h;
                overlay.target_rect = rect;
                overlay.last_motion = now;
                if overlay.refresh_tab_view() {
                    // Local tab layout is relative to the overlay: only a
                    // width/height change needs a reflow while the window moves.
                    overlay.rebuild_layout(now, false, false);
                    overlay.invalidate();
                }
                if overlay.hover_tab.is_some() {
                    let overlay_hwnd_raw = win::raw(overlay.hwnd);
                    publish_overlay_hover(&hover_registry, overlay_hwnd_raw, overlay.hover_info());
                }
                if dw != 0 || dh != 0 {
                    overlay.force_geometry = true;
                }
            }

            if now.saturating_duration_since(overlay.last_motion) < MOTION_HOLD {
                busy = true;
            }

            let stable = now.saturating_duration_since(overlay.last_motion) >= SETTLE_DELAY;
            // Retry only until geometry is known. Once cached, explicit triggers
            // (move/resize, DPI, theme, restore) refresh it; periodic UIA
            // revalidation of a static overlay just wastes CPU.
            let retry_due =
                overlay.tab_view.is_none() && overlay.last_geometry.elapsed() >= GEOMETRY_RETRY;
            let needs_geometry =
                !overlay.geometry_pending && stable && (retry_due || overlay.force_geometry);
            if needs_geometry {
                overlay.geometry_pending = true;
                let request_rect = overlay.target_rect;
                let client = Arc::clone(&client_for_requests);
                let tx = tx_for_requests.clone();
                let window = WindowHandle::new(raw);
                let scale = overlay.scale;
                let sample_color = overlay.titlebar_rgb.is_none();
                thread::spawn(move || {
                    let Some(window) = window else {
                        return;
                    };
                    let result = client
                        .tab_view_rect(window)
                        .map_err(|error| error.to_string());
                    let titlebar_rgb = match (&result, sample_color) {
                        (Ok(view), true) => {
                            sample_titlebar_color(win::hwnd(raw), request_rect, *view, scale)
                        }
                        _ => None,
                    };
                    tx.send(OverlayEvent::Geometry {
                        window_raw: raw,
                        request_rect,
                        result,
                        titlebar_rgb,
                    });
                });
            }

            if overlay.tab_view.is_some() {
                overlay.sync_position_and_zorder();
            } else if overlay.placed.is_some() {
                overlay.hide();
            }
            if overlay.animate(now) {
                busy = true;
            }
        }

        for raw in gone {
            self.windows.remove(&raw);
        }
        busy
    }

    fn handle_event(&mut self, event: OverlayEvent, now: Instant) {
        match event {
            OverlayEvent::Geometry {
                window_raw,
                request_rect,
                result,
                titlebar_rgb,
            } => {
                let Some(overlay) = self.windows.get_mut(&window_raw) else {
                    return;
                };
                overlay.geometry_pending = false;
                if let Some(color) = titlebar_rgb {
                    if overlay.titlebar_rgb != Some(color) {
                        overlay.titlebar_rgb = Some(color);
                        overlay.invalidate();
                    }
                }
                match result {
                    Ok(view) => {
                        let request_w = request_rect.right - request_rect.left;
                        let request_h = request_rect.bottom - request_rect.top;
                        let current_w = overlay.target_rect.right - overlay.target_rect.left;
                        let current_h = overlay.target_rect.bottom - overlay.target_rect.top;
                        if request_w != current_w || request_h != current_h {
                            // The window was resized (for example maximized or
                            // unmaximized) while this request was in flight.
                            tracing::debug!(
                                window = window_raw,
                                request_w,
                                request_h,
                                current_w,
                                current_h,
                                view_w = view.w,
                                view_h = view.h,
                                "tab overlay: discarding stale view geometry"
                            );
                            overlay.last_geometry = now;
                            // The window changed size while this request was in
                            // flight; request fresh geometry once motion settles.
                            overlay.force_geometry = true;
                            return;
                        }
                        let Some(candidate) =
                            StripInsets::from_rects(view, request_rect, overlay.scale)
                        else {
                            tracing::debug!(
                                window = window_raw,
                                view_x = view.x,
                                view_y = view.y,
                                view_w = view.w,
                                view_h = view.h,
                                "tab overlay: implausible view geometry"
                            );
                            overlay.last_geometry = now;
                            overlay.force_geometry = false;
                            return;
                        };
                        if let Some(existing) = overlay.insets {
                            if !existing.consistent_with(candidate) {
                                // XAML sometimes reports the width from the
                                // previous maximize/restore state; the cached
                                // DIP insets already give the right rect.
                                tracing::debug!(
                                    window = window_raw,
                                    view_w = view.w,
                                    view_h = view.h,
                                    "tab overlay: discarding inconsistent view geometry"
                                );
                                overlay.last_geometry = now;
                                overlay.force_geometry = false;
                                return;
                            }
                        }
                        overlay.insets = Some(candidate);
                        overlay.last_geometry = now;
                        let moved_recently =
                            now.saturating_duration_since(overlay.last_motion) < SETTLE_DELAY;
                        overlay.force_geometry = moved_recently;
                        let dimensions_changed = overlay.refresh_tab_view();
                        if dimensions_changed {
                            overlay.rebuild_layout(now, false, true);
                            let registry = Arc::clone(&self.hover);
                            let overlay_hwnd_raw = win::raw(overlay.hwnd);
                            publish_overlay_hover(
                                &registry,
                                overlay_hwnd_raw,
                                overlay.hover_info(),
                            );
                        }
                        tracing::debug!(
                            window = window_raw,
                            request_w,
                            request_h,
                            insets_left = candidate.left,
                            insets_right = candidate.right,
                            insets_top = candidate.top,
                            inset_height = candidate.height,
                            "tab overlay: geometry updated"
                        );
                        overlay.invalidate();
                    }
                    Err(error) => {
                        tracing::debug!(%error, window = window_raw, "tab overlay: view rect failed");
                        overlay.last_geometry = now;
                        overlay.force_geometry = false;
                    }
                }
            }
            OverlayEvent::Refresh { overlay_hwnd } => {
                if let Some(hwnd_raw) = overlay_hwnd {
                    if let Some(overlay) = self.overlay_by_hwnd_mut(hwnd_raw) {
                        overlay.pending_add = false;
                        overlay.invalidate();
                    }
                }
            }
            OverlayEvent::FocusTarget { target_raw } => {
                if self.editor.is_none() && self.menu.is_none() {
                    restore_target_focus(target_raw);
                }
            }
        }
    }

    fn overlay_by_hwnd(&self, overlay_hwnd_raw: isize) -> Option<&OverlayWindow> {
        overlay_by_hwnd_in(&self.windows, overlay_hwnd_raw)
    }

    fn overlay_by_hwnd_mut(&mut self, overlay_hwnd_raw: isize) -> Option<&mut OverlayWindow> {
        overlay_by_hwnd_in_mut(&mut self.windows, overlay_hwnd_raw)
    }

    fn create_overlay(&mut self, window: WindowHandle) -> anyhow::Result<()> {
        let class_name = win::wide(OVERLAY_CLASS);
        let title = win::wide(OVERLAY_TITLE);
        let app_ptr: *mut OverlayApp = self;
        // SAFETY: creates a hidden borderless popup; the class is registered and
        // `app_ptr` is stored through WM_NCCREATE.
        let hwnd = unsafe {
            CreateWindowExW(
                WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
                PCWSTR(class_name.as_ptr()),
                PCWSTR(title.as_ptr()),
                WS_POPUP | WS_THICKFRAME,
                0,
                0,
                100,
                32,
                None,
                None,
                Some(self.hinstance),
                Some(app_ptr as *const c_void),
            )
        }
        .context("CreateWindowExW(tab overlay)")?;
        let dark = self.theme_dark;
        apply_dwm_attributes(hwnd, dark);
        let target = win::hwnd(window.get());
        // Make the overlay an owned window of the Explorer frame so Windows
        // keeps it above the frame during activation/raise/close animations
        // without making it topmost over other applications.
        // SAFETY: both handles are live top-level windows; setting the owner of
        // a top-level window across processes is allowed.
        let applied = unsafe {
            let _ = SetWindowLongPtrW(hwnd, GWLP_HWNDPARENT, target.0 as isize);
            GetWindowLongPtrW(hwnd, GWLP_HWNDPARENT) == target.0 as isize
        };
        let mut overlay = OverlayWindow::new(hwnd, target);
        overlay.dark = dark;
        // Windows hides an owned popup immediately when its owner minimizes,
        // and DWM only animates the native Explorer frame — revealing the
        // native tab strip during the minimize/restore animation. Forcing
        // transitions off for the owner makes minimize/restore instant instead.
        let transitions_forced = disable_target_transitions(target);
        overlay.transitions_forced = transitions_forced;
        if !applied {
            tracing::debug!(window = %window, "tab overlay: owner assignment unavailable, using Z-order fallback");
        }
        self.windows.insert(window.get(), overlay);
        tracing::debug!(
            window = %window,
            owned = applied,
            transitions_forced,
            "tab overlay: created"
        );
        Ok(())
    }

    fn render(&mut self, hwnd: HWND) {
        let factory = self.factory.clone();
        let write_factory = self.write_factory.clone();
        let folder_icons = self.folder_icons.as_ref();
        let Some(overlay) = self
            .windows
            .values_mut()
            .find(|overlay| overlay.hwnd == hwnd)
        else {
            return;
        };
        if let Err(error) = overlay.render(&factory, &write_factory, folder_icons) {
            tracing::debug!(%error, "tab overlay: render failed");
        }
    }

    fn render_menu(&mut self, hwnd: HWND) {
        let factory = self.factory.clone();
        let write_factory = self.write_factory.clone();
        let Some(active) = self.menu.as_mut() else {
            return;
        };
        if let Err(error) = active.menu.render(hwnd, &factory, &write_factory) {
            tracing::debug!(%error, "tab overlay: context menu render failed");
        }
    }

    fn render_editor(&mut self, hwnd: HWND) {
        let factory = self.factory.clone();
        let write_factory = self.write_factory.clone();
        let Some(editor) = self.editor.as_mut().filter(|editor| editor.hwnd == hwnd) else {
            return;
        };
        if let Err(error) = editor.render(&factory, &write_factory) {
            tracing::debug!(%error, "tab overlay: alias editor render failed");
        }
    }

    fn handle_right_click(&mut self, hwnd: HWND, x: i32, y: i32) {
        let mut cursor = POINT::default();
        // SAFETY: valid out pointer.
        if unsafe { GetCursorPos(&mut cursor) }.is_err() {
            return;
        }
        self.show_context_menu(hwnd, cursor, Some(POINT { x, y }));
    }

    fn handle_context_menu(&mut self, hwnd: HWND, screen: POINT) {
        self.show_context_menu(hwnd, screen, None);
    }

    fn show_context_menu(&mut self, hwnd: HWND, screen: POINT, client: Option<POINT>) {
        if self.editor.is_some() {
            self.finish_editor(false, false);
        }
        if self.menu.is_some() {
            self.close_menu(false);
        }
        let overlay_hwnd_raw = win::raw(hwnd);
        let Some((target, target_raw, target_rect, menu_target, entry)) =
            self.overlay_by_hwnd(overlay_hwnd_raw).and_then(|overlay| {
                let placed = overlay.placed?;
                let local = client.unwrap_or(POINT {
                    x: screen.x - placed.x,
                    y: screen.y - placed.y,
                });
                let hit = overlay.hit_test(local.x, local.y);
                let menu_target = ContextMenuTarget::from_hit(hit);
                let entry = match menu_target {
                    ContextMenuTarget::Tab { index } => overlay
                        .tabs
                        .iter()
                        .find(|tab| tab.tab_index == index)
                        .cloned(),
                    ContextMenuTarget::General => None,
                };
                let (menu_target, entry) = match (menu_target, entry) {
                    (ContextMenuTarget::Tab { index }, Some(entry)) => {
                        (ContextMenuTarget::Tab { index }, Some(entry))
                    }
                    _ => (ContextMenuTarget::General, None),
                };
                Some((
                    overlay.target,
                    overlay.target_raw,
                    overlay.target_rect,
                    menu_target,
                    entry,
                ))
            })
        else {
            return;
        };
        if let Some(overlay) = self.overlay_by_hwnd_mut(overlay_hwnd_raw) {
            overlay.clear_hover();
            overlay.tracking_mouse = false;
            overlay.last_pointer = None;
            overlay.invalidate();
        }
        publish_overlay_hover(&self.hover, overlay_hwnd_raw, None);
        let current_color = entry.as_ref().and_then(|tab| tab.color);
        let has_alias = entry.as_ref().is_some_and(|tab| tab.alias.is_some());
        let (entries, submenu_entries) = match menu_target {
            ContextMenuTarget::Tab { .. } => (
                tab_menu_entries(current_color, has_alias),
                color_menu_entries(current_color),
            ),
            ContextMenuTarget::General => (general_menu_entries(), Vec::new()),
        };
        let (work_area, scale) = cursor_work_area_and_scale(screen);
        let appearance = MenuAppearance {
            scale,
            dark: system_uses_dark_theme(),
            accent: accent_color(),
            work_area,
        };
        let spec = MenuOpenSpec {
            app_ptr: self as *mut OverlayApp as *const c_void,
            hinstance: self.hinstance,
            entries,
            submenu_entries,
            cursor: (screen.x, screen.y),
            appearance,
        };
        let menu = match OverlayMenu::open(spec) {
            Ok(menu) => menu,
            Err(error) => {
                tracing::warn!(%error, window = target_raw, "tab overlay: cannot open context menu");
                return;
            }
        };
        self.menu = Some(ActiveMenu {
            menu,
            context: MenuContext {
                overlay_hwnd_raw,
                target,
                target_raw,
                target_rect,
                menu_target,
                entry,
            },
        });
        if let Some(active) = self.menu.as_mut() {
            active.menu.show();
        }
    }

    fn menu_mouse_move(&mut self, hwnd: HWND, x: i32, y: i32) {
        if let Some(active) = self.menu.as_mut() {
            active.menu.pointer_moved(hwnd, x, y);
        }
    }

    fn menu_left_up(&mut self, hwnd: HWND, x: i32, y: i32) {
        let result = self
            .menu
            .as_mut()
            .map(|active| active.menu.click(hwnd, x, y))
            .unwrap_or(MenuClickResult::None);
        match result {
            MenuClickResult::None => {}
            MenuClickResult::Dismiss => {
                self.close_menu(true);
            }
            MenuClickResult::Execute(action) => self.finish_menu_action(action),
        }
    }

    fn menu_key(&mut self, hwnd: HWND, vk: u32) {
        let result = self
            .menu
            .as_mut()
            .map(|active| active.menu.key(hwnd, vk))
            .unwrap_or(MenuClickResult::None);
        match result {
            MenuClickResult::None => {}
            MenuClickResult::Dismiss => {
                self.close_menu(true);
            }
            MenuClickResult::Execute(action) => self.finish_menu_action(action),
        }
    }

    fn menu_activate(&mut self, hwnd: HWND, active: bool) {
        let should_close = self
            .menu
            .as_mut()
            .is_some_and(|active_menu| active_menu.menu.activation_changed(hwnd, active));
        if should_close {
            self.close_menu(false);
        }
    }

    fn menu_kill_focus(&mut self, hwnd: HWND) {
        let should_close = self
            .menu
            .as_mut()
            .is_some_and(|active_menu| active_menu.menu.activation_changed(hwnd, false));
        if should_close {
            self.close_menu(false);
        }
    }

    fn menu_is_submenu(&self, hwnd: HWND) -> bool {
        self.menu
            .as_ref()
            .is_some_and(|active| active.menu.is_submenu(hwnd))
    }

    fn menu_close_request(&mut self, hwnd: HWND) {
        if self
            .menu
            .as_ref()
            .is_some_and(|active| active.menu.is_submenu(hwnd))
        {
            return;
        }
        self.close_menu(true);
    }

    fn menu_dpi_changed(&mut self) {
        self.close_menu(false);
    }

    fn close_menu(&mut self, restore_focus: bool) -> Option<MenuContext> {
        let ActiveMenu { menu, context } = self.menu.take()?;
        drop(menu);
        if restore_focus {
            restore_target_focus(context.target_raw);
        }
        Some(context)
    }

    fn finish_menu_action(&mut self, action: OverlayMenuAction) {
        let Some(context) = self.close_menu(false) else {
            return;
        };
        if !matches!(action, OverlayMenuAction::RenameAlias) {
            restore_target_focus(context.target_raw);
        }
        self.execute_menu_action(context, action);
    }

    fn maintain_menu(&mut self) {
        let Some(active) = self.menu.as_ref() else {
            return;
        };
        let alive = active.menu.windows_alive();
        let target = active.context.target;
        let overlay_hwnd_raw = active.context.overlay_hwnd_raw;
        let anchor_rect = active.context.target_rect;
        // SAFETY: predicates accept any handle and return false for invalid ones.
        let target_ok = unsafe { IsWindow(Some(target)) }.as_bool()
            && unsafe { IsWindowVisible(target).as_bool() && !IsIconic(target).as_bool() }
            && !is_cloaked(target);
        if !alive || !target_ok {
            self.close_menu(false);
            return;
        }
        if self.editor.is_some() {
            self.close_menu(false);
            return;
        }
        let overlay_ok = self
            .overlay_by_hwnd(overlay_hwnd_raw)
            .is_some_and(|overlay| {
                !overlay.suspended
                    && overlay.placed.is_some()
                    && rect_matches(overlay.target_rect, anchor_rect)
            });
        if !overlay_ok {
            self.close_menu(false);
        }
    }

    fn execute_menu_action(&mut self, context: MenuContext, action: OverlayMenuAction) {
        let MenuContext {
            overlay_hwnd_raw,
            target_raw,
            menu_target,
            entry,
            ..
        } = context;
        match action {
            OverlayMenuAction::RenameAlias => {
                if let ContextMenuTarget::Tab { index } = menu_target {
                    self.start_alias_edit(win::hwnd(overlay_hwnd_raw), index);
                }
            }
            OverlayMenuAction::ResetAlias => {
                let Some(tab) = entry.as_ref() else {
                    return;
                };
                self.apply_tab_alias(overlay_hwnd_raw, tab, None);
            }
            OverlayMenuAction::SetColor(color) => {
                let Some(tab) = entry.as_ref() else {
                    return;
                };
                self.apply_tab_color(overlay_hwnd_raw, tab, color);
            }
            OverlayMenuAction::CopyPath => {
                let Some(tab) = entry.as_ref() else {
                    return;
                };
                let path = tab.location.as_navigate_arg();
                if let Err(error) = crate::clipboard::copy_text(path.as_ref()) {
                    tracing::warn!(
                        %error,
                        window = target_raw,
                        index = tab.tab_index,
                        "tab overlay: copy path failed"
                    );
                }
            }
            OverlayMenuAction::NewTab => self.open_tab(overlay_hwnd_raw, target_raw),
        }
    }

    fn apply_tab_alias(&mut self, overlay_hwnd_raw: isize, tab: &TabEntry, alias: Option<String>) {
        let updated = set_tab_alias(
            &self.tab_index,
            tab.window,
            tab.tab_index,
            &tab.location,
            alias,
        );
        if updated {
            persist_aliases(&self.paths, &self.tab_index);
        } else {
            tracing::warn!(
                window = %tab.window,
                index = tab.tab_index,
                "tab overlay: alias change target tab no longer exists"
            );
        }
        self.invalidate_overlay_hwnd(overlay_hwnd_raw);
    }

    fn apply_tab_color(
        &mut self,
        overlay_hwnd_raw: isize,
        tab: &TabEntry,
        color: Option<TabColor>,
    ) {
        let updated = set_tab_color(
            &self.tab_index,
            tab.window,
            tab.tab_index,
            &tab.location,
            color,
        );
        if updated {
            persist_aliases(&self.paths, &self.tab_index);
        } else {
            tracing::warn!(
                window = %tab.window,
                index = tab.tab_index,
                "tab overlay: color change target tab no longer exists"
            );
        }
        self.invalidate_overlay_hwnd(overlay_hwnd_raw);
    }

    fn invalidate_overlay_hwnd(&self, overlay_hwnd_raw: isize) {
        if let Some(overlay) = self.overlay_by_hwnd(overlay_hwnd_raw) {
            overlay.invalidate();
        }
    }

    fn start_alias_edit(&mut self, overlay_hwnd: HWND, tab_index: u32) {
        if self.menu.is_some() {
            self.close_menu(false);
        }
        if self.editor.is_some() {
            self.finish_editor(false, false);
        }
        let overlay_hwnd_raw = win::raw(overlay_hwnd);
        let Some((placed, target, target_raw, scale, dark, visual_bounds, entry)) =
            self.overlay_by_hwnd(overlay_hwnd_raw).and_then(|overlay| {
                let placed = overlay.placed?;
                let visual = overlay
                    .layout
                    .iter()
                    .find(|visual| visual.tab_index == tab_index)?;
                let entry = overlay
                    .tabs
                    .iter()
                    .find(|tab| tab.tab_index == tab_index)?
                    .clone();
                Some((
                    placed,
                    overlay.target,
                    overlay.target_raw,
                    overlay.scale,
                    overlay.dark,
                    visual.bounds,
                    entry,
                ))
            })
        else {
            return;
        };
        let rect = editor_rect(placed, visual_bounds, scale);
        if let Some(overlay) = self.overlay_by_hwnd_mut(overlay_hwnd_raw) {
            overlay.clear_hover();
            overlay.tracking_mouse = false;
            overlay.last_pointer = None;
            overlay.invalidate();
        }
        publish_overlay_hover(&self.hover, overlay_hwnd_raw, None);
        let class_name = win::wide(ALIAS_EDITOR_CLASS);
        let title = win::wide(ALIAS_EDITOR_TITLE);
        let app_ptr: *mut OverlayApp = self;
        // SAFETY: creates a hidden topmost tool popup owned by this thread; the
        // OverlayApp pointer is stored through WM_NCCREATE before it is used.
        let editor_hwnd = match unsafe {
            CreateWindowExW(
                WS_EX_TOOLWINDOW | WS_EX_TOPMOST,
                PCWSTR(class_name.as_ptr()),
                PCWSTR(title.as_ptr()),
                WS_POPUP,
                rect.x,
                rect.y,
                rect.w,
                rect.h,
                None,
                None,
                Some(self.hinstance),
                Some(app_ptr as *const c_void),
            )
        } {
            Ok(hwnd) => hwnd,
            Err(error) => {
                tracing::warn!(%error, window = target_raw, "tab overlay: cannot create alias editor");
                return;
            }
        };
        let spec = AliasEditorSpec {
            overlay_hwnd: overlay_hwnd_raw,
            window: entry.window,
            target,
            target_raw,
            tab_index,
            location: entry.location.clone(),
            initial_alias: entry.alias.clone().unwrap_or_default(),
            scale,
            dark,
            accent: accent_color(),
            placed: rect,
        };
        let mut editor = AliasEditor::new(editor_hwnd, spec);
        // SAFETY: installs a caret blink timer for our own editor window.
        let timer = unsafe {
            SetTimer(
                Some(editor_hwnd),
                EDITOR_CARET_TIMER_ID,
                EDITOR_CARET_BLINK_MS,
                None,
            )
        };
        editor.caret_timer = timer != 0;
        self.editor = Some(editor);
        // SAFETY: shows/repositions our own editor window as topmost.
        let _ = unsafe {
            SetWindowPos(
                editor_hwnd,
                Some(HWND_TOPMOST),
                rect.x,
                rect.y,
                rect.w,
                rect.h,
                SWP_SHOWWINDOW,
            )
        };
        force_foreground(editor_hwnd);
        if let Some(editor) = self.editor.as_mut() {
            editor.caret_visible = true;
            editor.invalidate();
        }
        tracing::debug!(
            window = target_raw,
            index = tab_index,
            "tab overlay: alias editor opened"
        );
    }

    fn editor_input_char(&mut self, hwnd: HWND, unit: u32) {
        let Some(editor) = self.editor.as_mut().filter(|editor| editor.hwnd == hwnd) else {
            return;
        };
        if unit > u32::from(u16::MAX) {
            return;
        }
        if editor.push_utf16(unit as u16) {
            editor.caret_visible = true;
            editor.invalidate();
        }
    }

    fn editor_key(&mut self, hwnd: HWND, vk: u32) {
        if !self
            .editor
            .as_ref()
            .is_some_and(|editor| editor.hwnd == hwnd)
        {
            return;
        }
        if vk == u32::from(VK_RETURN.0) {
            self.finish_editor(true, true);
        } else if vk == u32::from(VK_ESCAPE.0) {
            self.finish_editor(false, true);
        } else if vk == u32::from(VK_BACK.0) {
            if let Some(editor) = self.editor.as_mut().filter(|editor| editor.hwnd == hwnd) {
                if editor.backspace() {
                    editor.caret_visible = true;
                    editor.invalidate();
                }
            }
        }
    }

    fn finish_editor(&mut self, save: bool, restore_focus: bool) {
        if self.editor.is_none() {
            return;
        }
        let outcome = if save {
            let result = self.editor.as_ref().map(|editor| editor.buffer.commit());
            match result {
                Some(Ok(alias)) => EditorOutcome::Save(alias),
                Some(Err(error)) => {
                    tracing::warn!(%error, "tab overlay: alias rejected");
                    if let Some(editor) = self.editor.as_mut() {
                        editor.caret_visible = true;
                        editor.invalidate();
                    }
                    return;
                }
                None => return,
            }
        } else {
            EditorOutcome::Cancel
        };
        let Some(editor) = self.editor.take() else {
            return;
        };
        let overlay_hwnd_raw = editor.overlay_hwnd;
        let window = editor.window;
        let tab_index = editor.tab_index;
        let location = editor.location.clone();
        let target_raw = editor.target_raw;
        drop(editor);
        if let EditorOutcome::Save(alias) = outcome {
            let updated = set_tab_alias(&self.tab_index, window, tab_index, &location, alias);
            if updated {
                persist_aliases(&self.paths, &self.tab_index);
            } else {
                tracing::warn!(
                    window = %window,
                    index = tab_index,
                    "tab overlay: alias target tab no longer exists"
                );
            }
            self.invalidate_overlay_hwnd(overlay_hwnd_raw);
        }
        if restore_focus {
            restore_target_focus(target_raw);
        }
    }

    fn maintain_editor(&mut self) {
        let Some(editor) = self.editor.as_ref() else {
            return;
        };
        let hwnd = editor.hwnd;
        let target = editor.target;
        let overlay_hwnd_raw = editor.overlay_hwnd;
        let tab_index = editor.tab_index;
        // SAFETY: predicates accept any handle and return false for invalid ones.
        let alive = unsafe { IsWindow(Some(hwnd)) }.as_bool();
        if !alive {
            self.editor = None;
            return;
        }
        if editor.focus_lost {
            self.finish_editor(false, false);
            return;
        }
        // SAFETY: visibility predicates accept any handle; target was live when
        // the editor opened and is revalidated every tick.
        let target_ok = unsafe { IsWindow(Some(target)) }.as_bool()
            && unsafe { IsWindowVisible(target).as_bool() && !IsIconic(target).as_bool() }
            && !is_cloaked(target);
        if !target_ok || self.overlay_by_hwnd(overlay_hwnd_raw).is_none() {
            self.finish_editor(false, false);
            return;
        }
        let Some(desired) = self.editor_rect_for(overlay_hwnd_raw, tab_index) else {
            self.finish_editor(false, false);
            return;
        };
        if let Some(editor) = self.editor.as_mut() {
            if editor.placed == Some(desired) {
                return;
            }
            // SAFETY: repositions our own topmost editor window without activating it.
            let _ = unsafe {
                SetWindowPos(
                    editor.hwnd,
                    Some(HWND_TOPMOST),
                    desired.x,
                    desired.y,
                    desired.w,
                    desired.h,
                    SWP_NOACTIVATE | SWP_SHOWWINDOW,
                )
            };
            editor.placed = Some(desired);
        }
    }

    fn editor_rect_for(&self, overlay_hwnd_raw: isize, tab_index: u32) -> Option<PixelRect> {
        let overlay = self.overlay_by_hwnd(overlay_hwnd_raw)?;
        let placed = overlay.placed?;
        let visual = overlay
            .layout
            .iter()
            .find(|visual| visual.tab_index == tab_index)?;
        Some(editor_rect(placed, visual.bounds, overlay.scale))
    }

    fn handle_mouse_move(&mut self, hwnd: HWND, x: i32, y: i32) {
        if self.menu.is_some() {
            return;
        }
        let registry = Arc::clone(&self.hover);
        let Some(overlay) = self.overlay_by_hwnd_mut(win::raw(hwnd)) else {
            return;
        };
        overlay.last_pointer = Some((x, y));
        let changed = overlay.update_hover_at(x, y);
        if !overlay.tracking_mouse {
            let mut track = TRACKMOUSEEVENT {
                cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
                dwFlags: TME_LEAVE,
                hwndTrack: hwnd,
                dwHoverTime: 0,
            };
            // SAFETY: registers a one-shot WM_MOUSELEAVE for our overlay window.
            let _ = unsafe { TrackMouseEvent(&mut track) };
            overlay.tracking_mouse = true;
        }
        if changed {
            overlay.invalidate();
        }
        publish_overlay_hover(&registry, win::raw(hwnd), overlay.hover_info());
    }

    fn handle_mouse_leave(&mut self, hwnd: HWND) {
        let registry = Arc::clone(&self.hover);
        let Some(overlay) = self.overlay_by_hwnd_mut(win::raw(hwnd)) else {
            return;
        };
        overlay.tracking_mouse = false;
        overlay.last_pointer = None;
        if overlay.hover_tab.is_some()
            || overlay.hover_close.is_some()
            || overlay.hover_plus
            || overlay.hover_scroll.is_some()
        {
            overlay.clear_hover();
            overlay.invalidate();
        }
        publish_overlay_hover(&registry, win::raw(hwnd), None);
    }

    fn handle_left_down(&mut self, hwnd: HWND, x: i32, y: i32) {
        if self.menu.is_some() {
            self.close_menu(false);
            return;
        }
        if self.editor.is_some() {
            self.finish_editor(false, false);
        }
        let Some(overlay) = self.overlay_by_hwnd_mut(win::raw(hwnd)) else {
            return;
        };
        let hit = overlay.hit_test(x, y);
        let target_raw = overlay.target_raw;
        let target = overlay.target;
        let overlay_hwnd_raw = win::raw(hwnd);
        let active = match hit {
            Hit::Tab {
                index,
                close: false,
            } => overlay
                .tabs
                .iter()
                .find(|tab| tab.tab_index == index)
                .is_some_and(|tab| tab.active),
            _ => false,
        };
        match hit {
            Hit::Tab { index, close: true } => self.close_tab(target_raw, index),
            Hit::Tab {
                index,
                close: false,
            } => {
                if active {
                    // Clicking the already active tab only focuses Explorer.
                    let _ = win::focus(win::hwnd(target_raw));
                } else {
                    self.select_tab(target_raw, index);
                }
            }
            Hit::Plus => self.open_tab(overlay_hwnd_raw, target_raw),
            Hit::Scroll(direction) => self.scroll_overlay(overlay_hwnd_raw, direction),
            Hit::Empty => {
                // Clicking the empty tab-strip area behaves like the native
                // caption: activate Explorer first so its modal move loop gets
                // live mouse updates even while another window (for example
                // our own palette) currently owns the foreground.
                restore_target_focus(target_raw);
                let mut cursor = POINT::default();
                // SAFETY: valid out pointer.
                if unsafe { GetCursorPos(&mut cursor) }.is_err() {
                    return;
                }
                let lparam = LPARAM(
                    ((((cursor.y as u16 as u32) << 16) | (cursor.x as u16 as u32)) as i32) as isize,
                );
                // SAFETY: forwards a caption drag to the live Explorer window
                // without blocking our overlay thread.
                let _ = unsafe {
                    PostMessageW(
                        Some(target),
                        WM_NCLBUTTONDOWN,
                        WPARAM(HTCAPTION as usize),
                        lparam,
                    )
                };
            }
        }
    }

    fn scroll_overlay(&mut self, overlay_hwnd_raw: isize, direction: i32) {
        let now = Instant::now();
        let registry = Arc::clone(&self.hover);
        if let Some(overlay) = self.overlay_by_hwnd_mut(overlay_hwnd_raw) {
            let scale = overlay.scale;
            overlay.scroll_by(direction as f32 * SCROLL_BUTTON_STEP_DIP * scale, now);
            if let Some((x, y)) = overlay.last_pointer {
                if overlay.update_hover_at_target(x, y) {
                    overlay.invalidate();
                }
            }
            overlay.invalidate();
            publish_overlay_hover(&registry, overlay_hwnd_raw, overlay.hover_info());
        }
    }

    fn handle_mouse_wheel(&mut self, hwnd: HWND, delta: i16) {
        if self.menu.is_some() {
            return;
        }
        let now = Instant::now();
        let registry = Arc::clone(&self.hover);
        let Some(overlay) = self.overlay_by_hwnd_mut(win::raw(hwnd)) else {
            return;
        };
        if !overlay.overflow || delta == 0 {
            return;
        }
        let steps = -(delta as f32 / 120.0).clamp(-3.0, 3.0);
        let scale = overlay.scale;
        overlay.scroll_by(steps * WHEEL_STEP_DIP * scale, now);
        if let Some((x, y)) = overlay.last_pointer {
            if overlay.update_hover_at_target(x, y) {
                overlay.invalidate();
            }
        }
        publish_overlay_hover(&registry, win::raw(hwnd), overlay.hover_info());
    }

    fn handle_middle_down(&mut self, hwnd: HWND, x: i32, y: i32) {
        if self.menu.is_some() {
            self.close_menu(false);
            return;
        }
        if self.editor.is_some() {
            self.finish_editor(false, false);
        }
        let Some(overlay) = self.overlay_by_hwnd_mut(win::raw(hwnd)) else {
            return;
        };
        let hit = overlay.hit_test(x, y);
        let target_raw = overlay.target_raw;
        if let Hit::Tab { index, .. } = hit {
            self.close_tab(target_raw, index);
        }
    }

    fn handle_left_double_click(&mut self, hwnd: HWND, x: i32, y: i32) {
        if self.menu.is_some() {
            self.close_menu(false);
            return;
        }
        let Some((hit, target, target_raw)) = self
            .overlay_by_hwnd(win::raw(hwnd))
            .map(|overlay| (overlay.hit_test(x, y), overlay.target, overlay.target_raw))
        else {
            return;
        };
        match hit {
            Hit::Tab {
                index,
                close: false,
            } => self.start_alias_edit(hwnd, index),
            Hit::Empty => {
                restore_target_focus(target_raw);
                // SAFETY: queries/toggles the live Explorer window asynchronously.
                let zoomed = unsafe { IsZoomed(target).as_bool() };
                let command = if zoomed { SC_RESTORE } else { SC_MAXIMIZE };
                let _ = unsafe {
                    PostMessageW(
                        Some(target),
                        WM_SYSCOMMAND,
                        WPARAM(command as usize),
                        LPARAM(0),
                    )
                };
            }
            Hit::Tab { .. } | Hit::Plus | Hit::Scroll(_) => {}
        }
    }

    fn select_tab(&mut self, target_raw: isize, tab_index: u32) {
        let client = Arc::clone(&self.client);
        let tab_index_cache = Arc::clone(&self.tab_index);
        let tx = self.events_tx.clone();
        if let Some(window) = WindowHandle::new(target_raw) {
            // Optimistically move the highlight before UIA confirms it.
            let _ = set_active_tab(&tab_index_cache, window, tab_index);
        }
        thread::spawn(move || {
            let Some(window) = WindowHandle::new(target_raw) else {
                return;
            };
            let slot = TabSlot {
                window,
                index: tab_index,
            };
            match client.activate(slot) {
                Ok(()) => {
                    // Focus is restored on the overlay thread after activation
                    // so a newly opened inline alias editor is not defocused.
                    tx.send(OverlayEvent::FocusTarget { target_raw });
                }
                Err(error) => {
                    tracing::warn!(%error, window = %window, index = tab_index, "tab overlay: activate failed");
                    let _ = refresh_index(client.as_ref(), &tab_index_cache);
                }
            }
            tx.send(OverlayEvent::Refresh { overlay_hwnd: None });
        });
    }

    fn close_tab(&mut self, target_raw: isize, tab_index: u32) {
        let client = Arc::clone(&self.client);
        let tab_index_cache = Arc::clone(&self.tab_index);
        let paths = self.paths.clone();
        let tx = self.events_tx.clone();
        thread::spawn(move || {
            let Some(window) = WindowHandle::new(target_raw) else {
                return;
            };
            let slot = TabSlot {
                window,
                index: tab_index,
            };
            match client.close(slot) {
                Ok(()) => {
                    remove_tab(&tab_index_cache, window, tab_index);
                    persist_aliases(&paths, &tab_index_cache);
                }
                Err(error) => {
                    tracing::warn!(%error, window = %window, index = tab_index, "tab overlay: close failed");
                }
            }
            tx.send(OverlayEvent::Refresh { overlay_hwnd: None });
        });
    }

    fn open_tab(&mut self, overlay_hwnd_raw: isize, target_raw: isize) {
        let Some(overlay) = self.overlay_by_hwnd_mut(overlay_hwnd_raw) else {
            return;
        };
        if overlay.pending_add {
            return;
        }
        overlay.pending_add = true;
        overlay.invalidate();
        let client = Arc::clone(&self.client);
        let tab_index = Arc::clone(&self.tab_index);
        let tx = self.events_tx.clone();
        thread::spawn(move || {
            let Some(window) = WindowHandle::new(target_raw) else {
                tx.send(OverlayEvent::Refresh {
                    overlay_hwnd: Some(overlay_hwnd_raw),
                });
                return;
            };
            match client.open_tab(window) {
                Ok(_) => {
                    let _ = refresh_index(client.as_ref(), &tab_index);
                }
                Err(error) => {
                    tracing::warn!(%error, window = %window, "tab overlay: open tab failed");
                }
            }
            tx.send(OverlayEvent::Refresh {
                overlay_hwnd: Some(overlay_hwnd_raw),
            });
        });
    }
}

struct HiResTimer {
    handle: Option<HANDLE>,
}

impl HiResTimer {
    fn new() -> Self {
        // SAFETY: creates an unnamed high-resolution waitable timer; if the
        // system rejects the high-resolution flag we fall back to `sleep`.
        let handle = unsafe {
            CreateWaitableTimerExW(
                None,
                PCWSTR::null(),
                CREATE_WAITABLE_TIMER_HIGH_RESOLUTION,
                TIMER_ALL_ACCESS.0,
            )
        }
        .ok();
        Self { handle }
    }

    fn sleep(&self, duration: Duration) {
        let Some(handle) = self.handle else {
            let ms = u32::try_from(duration.as_millis()).unwrap_or(u32::MAX);
            // SAFETY: waits for any queued message on this thread up to `ms`,
            // without handles; `ms` is clamped to at least 1.
            let _ = unsafe { MsgWaitForMultipleObjects(None, false, ms.max(1), QS_ALLINPUT) };
            return;
        };
        let ticks = (duration.as_nanos() / 100).clamp(1, i64::MAX as u128 / 2) as i64;
        let due = -ticks;
        // SAFETY: `handle` is our live waitable timer; `due` outlives the call.
        let armed = unsafe { SetWaitableTimer(handle, &due, 0, None, None, false) };
        if armed.is_ok() {
            // SAFETY: waits for the timer we armed or for any queued window
            // message (including WinEvent wakeups) on this thread.
            let _ =
                unsafe { MsgWaitForMultipleObjects(Some(&[handle]), false, u32::MAX, QS_ALLINPUT) };
        } else {
            thread::sleep(duration);
        }
    }
}

/// WinEvent ranges that wake the overlay thread for tracked Explorer windows:
/// show/hide/destroy, minimize start/end, move/resize, virtual-desktop
/// cloaking and foreground Z-order changes.
const WINDOW_EVENT_RANGES: [(u32, u32); 5] = [
    (EVENT_SYSTEM_FOREGROUND, EVENT_SYSTEM_FOREGROUND),
    (EVENT_SYSTEM_MINIMIZESTART, EVENT_SYSTEM_MINIMIZEEND),
    (EVENT_OBJECT_DESTROY, EVENT_OBJECT_HIDE),
    (EVENT_OBJECT_LOCATIONCHANGE, EVENT_OBJECT_LOCATIONCHANGE),
    (EVENT_OBJECT_CLOAKED, EVENT_OBJECT_UNCLOAKED),
];

struct WindowHooks {
    hooks: Vec<HWINEVENTHOOK>,
}

impl WindowHooks {
    fn install() -> Option<Self> {
        let mut hooks = Vec::with_capacity(WINDOW_EVENT_RANGES.len());
        for (event_min, event_max) in WINDOW_EVENT_RANGES {
            // SAFETY: installs an out-of-context hook whose callback only reads
            // the wake-window atomic and posts a message to our own thread.
            let hook = unsafe {
                SetWinEventHook(
                    event_min,
                    event_max,
                    None,
                    Some(window_event_proc),
                    0,
                    0,
                    WINEVENT_OUTOFCONTEXT,
                )
            };
            if hook.0.is_null() {
                tracing::warn!(
                    event_min,
                    event_max,
                    "tab overlay: SetWinEventHook failed for event range"
                );
            } else {
                hooks.push(hook);
            }
        }
        (!hooks.is_empty()).then_some(Self { hooks })
    }
}

impl Drop for WindowHooks {
    fn drop(&mut self) {
        for hook in self.hooks.drain(..) {
            // SAFETY: unhooks a live hook created in `install` exactly once.
            let _ = unsafe { UnhookWinEvent(hook) };
        }
    }
}

/// Out-of-context WinEvent callback (runs on the overlay thread during its
/// message pump). Posts the event's window handle to the wake window instead
/// of calling `update()` directly; the wake window filters unrelated windows.
unsafe extern "system" fn window_event_proc(
    _hook: HWINEVENTHOOK,
    _event: u32,
    hwnd: HWND,
    id_object: i32,
    id_child: i32,
    _event_thread: u32,
    _event_time: u32,
) {
    if id_object != OBJID_WINDOW.0 || id_child != CHILDID_SELF as i32 || hwnd.0.is_null() {
        return;
    }
    let wake_raw = WAKE_HWND.load(Ordering::Acquire);
    if wake_raw == 0 {
        return;
    }
    // SAFETY: the wake window belongs to this thread and is destroyed only
    // after these hooks are unhooked; `hwnd` comes from the event callback.
    let _ = unsafe {
        PostMessageW(
            Some(win::hwnd(wake_raw)),
            win::OVERLAY_WAKE_MESSAGE,
            WPARAM(0),
            LPARAM(win::raw(hwnd)),
        )
    };
}

impl Drop for HiResTimer {
    fn drop(&mut self) {
        if let Some(handle) = self.handle {
            // SAFETY: closes our own waitable timer handle.
            let _ = unsafe { CloseHandle(handle) };
        }
    }
}

/// Registers the window class used by the overlay context menu popup.
///
/// Called once on the overlay thread before any menu window is created; tests
/// call it directly to exercise the real menu window lifecycle.
pub(crate) fn register_overlay_menu_class(hinstance: HINSTANCE) -> anyhow::Result<()> {
    let menu_class_name = win::wide(OVERLAY_MENU_CLASS);
    let menu_wc = WNDCLASSEXW {
        cbSize: size_of::<WNDCLASSEXW>() as u32,
        style: WNDCLASS_STYLES(0),
        lpfnWndProc: Some(overlay_menu_wnd_proc),
        cbClsExtra: 0,
        cbWndExtra: 0,
        hInstance: hinstance,
        hIcon: crate::app_icon::large(),
        // SAFETY: IDC_ARROW is a shared system cursor.
        hCursor: unsafe { LoadCursorW(None, IDC_ARROW) }.unwrap_or_default(),
        hbrBackground: Default::default(),
        lpszMenuName: PCWSTR::null(),
        lpszClassName: PCWSTR(menu_class_name.as_ptr()),
        hIconSm: crate::app_icon::small(),
    };
    // SAFETY: `menu_wc` is fully initialized with cbSize and a valid class name.
    let menu_atom = unsafe { RegisterClassExW(&menu_wc) };
    if menu_atom == 0 && unsafe { GetLastError() } != ERROR_CLASS_ALREADY_EXISTS {
        anyhow::bail!("RegisterClassExW(context menu) failed");
    }
    Ok(())
}

/// Delay from the current update to the next scheduled tick: animation frames
/// only while `update()` reported motion/animation, otherwise the rare
/// fallback safety-net poll (cheaper before any overlay window exists).
fn poll_interval(busy: bool, has_windows: bool) -> Duration {
    if busy {
        ANIMATION_POLL_INTERVAL
    } else if has_windows {
        FALLBACK_POLL_INTERVAL
    } else {
        EMPTY_FALLBACK_POLL_INTERVAL
    }
}

/// Whether this loop iteration must run the full overlay `update()` pass:
/// an explicit wake, a handled worker event, or the scheduled deadline.
fn update_due(wake: bool, handled_event: bool, now: Instant, next_tick: Instant) -> bool {
    wake || handled_event || now >= next_tick
}

fn run(
    client: Arc<ExplorerClient>,
    tab_index: TabIndex,
    paths: Paths,
    hover: OverlayHoverRegistry,
    shutdown: &AtomicBool,
) {
    // SAFETY: GetModuleHandleW(NULL) returns this executable's module handle.
    let Ok(module) = (unsafe { GetModuleHandleW(PCWSTR::null()) }) else {
        tracing::warn!("tab overlay: GetModuleHandleW failed");
        return;
    };
    let hinstance = HINSTANCE(module.0);
    let class_name = win::wide(OVERLAY_CLASS);
    let wc = WNDCLASSEXW {
        cbSize: size_of::<WNDCLASSEXW>() as u32,
        style: CS_DBLCLKS,
        lpfnWndProc: Some(overlay_wnd_proc),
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
    // SAFETY: `wc` is fully initialized with cbSize and a valid class name.
    let atom = unsafe { RegisterClassExW(&wc) };
    if atom == 0 && unsafe { GetLastError() } != ERROR_CLASS_ALREADY_EXISTS {
        tracing::warn!("tab overlay: RegisterClassExW failed");
        return;
    }
    let editor_class_name = win::wide(ALIAS_EDITOR_CLASS);
    let editor_wc = WNDCLASSEXW {
        cbSize: size_of::<WNDCLASSEXW>() as u32,
        style: WNDCLASS_STYLES(0),
        lpfnWndProc: Some(alias_editor_wnd_proc),
        cbClsExtra: 0,
        cbWndExtra: 0,
        hInstance: hinstance,
        hIcon: crate::app_icon::large(),
        // SAFETY: IDC_IBEAM is a shared system cursor.
        hCursor: unsafe { LoadCursorW(None, IDC_IBEAM) }.unwrap_or_default(),
        hbrBackground: Default::default(),
        lpszMenuName: PCWSTR::null(),
        lpszClassName: PCWSTR(editor_class_name.as_ptr()),
        hIconSm: crate::app_icon::small(),
    };
    // SAFETY: `editor_wc` is fully initialized with cbSize and a valid class name.
    let editor_atom = unsafe { RegisterClassExW(&editor_wc) };
    if editor_atom == 0 && unsafe { GetLastError() } != ERROR_CLASS_ALREADY_EXISTS {
        tracing::warn!("tab overlay: RegisterClassExW(alias editor) failed");
        return;
    }
    if let Err(error) = register_overlay_menu_class(hinstance) {
        tracing::warn!(%error, "tab overlay: failed to register context menu class");
        return;
    }
    let wake_class_name = win::wide(WAKE_CLASS);
    let wake_wc = WNDCLASSEXW {
        cbSize: size_of::<WNDCLASSEXW>() as u32,
        style: WNDCLASS_STYLES(0),
        lpfnWndProc: Some(overlay_wake_wnd_proc),
        cbClsExtra: 0,
        cbWndExtra: 0,
        hInstance: hinstance,
        hIcon: crate::app_icon::large(),
        // SAFETY: IDC_ARROW is a shared system cursor.
        hCursor: unsafe { LoadCursorW(None, IDC_ARROW) }.unwrap_or_default(),
        hbrBackground: Default::default(),
        lpszMenuName: PCWSTR::null(),
        lpszClassName: PCWSTR(wake_class_name.as_ptr()),
        hIconSm: crate::app_icon::small(),
    };
    // SAFETY: `wake_wc` is fully initialized with cbSize and a valid class name.
    let wake_atom = unsafe { RegisterClassExW(&wake_wc) };
    if wake_atom == 0 && unsafe { GetLastError() } != ERROR_CLASS_ALREADY_EXISTS {
        tracing::warn!("tab overlay: RegisterClassExW(wake) failed");
        return;
    }
    // SAFETY: creates the single-threaded D2D factory.
    let factory = match unsafe { D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None) } {
        Ok(factory) => factory,
        Err(error) => {
            tracing::warn!(%error, "tab overlay: D2D1CreateFactory failed");
            return;
        }
    };
    // SAFETY: creates the shared DirectWrite factory.
    let write_factory = match unsafe { DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED) } {
        Ok(factory) => factory,
        Err(error) => {
            tracing::warn!(%error, "tab overlay: DWriteCreateFactory failed");
            return;
        }
    };

    let (events_tx, events_rx) = mpsc::channel();
    let now = Instant::now();
    let folder_icons = FolderIcons::load();
    if folder_icons.is_none() {
        tracing::warn!("tab overlay: stock folder icon unavailable; using glyph fallback");
    }
    let mut app = Box::new(OverlayApp {
        factory,
        write_factory,
        client,
        tab_index: Arc::clone(&tab_index),
        paths,
        windows: HashMap::new(),
        desired: HashMap::new(),
        editor: None,
        menu: None,
        hinstance,
        events_tx: EventSender(events_tx),
        hover,
        theme_dark: system_uses_dark_theme(),
        last_theme_check: now,
        cache_revision: u64::MAX,
        folder_icons,
        wake: false,
    });
    let app_ptr: *mut OverlayApp = &mut *app;
    let wake_title = win::wide(WAKE_TITLE);
    // SAFETY: creates a hidden top-level wake window on this thread; the
    // OverlayApp pointer is stored through WM_NCCREATE.
    let wake_hwnd = match unsafe {
        CreateWindowExW(
            WINDOW_EX_STYLE(0),
            PCWSTR(wake_class_name.as_ptr()),
            PCWSTR(wake_title.as_ptr()),
            WS_POPUP,
            0,
            0,
            0,
            0,
            None,
            None,
            Some(hinstance),
            Some(app_ptr as *const c_void),
        )
    } {
        Ok(hwnd) => hwnd,
        Err(error) => {
            tracing::warn!(%error, "tab overlay: cannot create wake window");
            return;
        }
    };
    let wake_raw = win::raw(wake_hwnd);
    WAKE_HWND.store(wake_raw, Ordering::Release);
    {
        let cache = tab_index
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        cache.set_overlay_wake(wake_raw);
    }
    let window_hooks = WindowHooks::install();
    if window_hooks.is_none() {
        tracing::warn!("tab overlay: SetWinEventHook failed; using fallback polling only");
    }
    let timer = HiResTimer::new();
    let mut message = MSG::default();
    let mut next_tick = Instant::now();
    loop {
        // SAFETY: standard non-blocking pump of messages for this thread's overlay windows.
        unsafe {
            while PeekMessageW(&mut message, None, 0, 0, PM_REMOVE).as_bool() {
                let _ = TranslateMessage(&message);
                DispatchMessageW(&message);
            }
        }
        if shutdown.load(Ordering::SeqCst) {
            break;
        }
        let mut handled_event = false;
        while let Ok(event) = events_rx.try_recv() {
            // SAFETY: `app_ptr` points to the live Box<OverlayApp> owned by this thread.
            unsafe {
                (&mut *app_ptr).handle_event(event, Instant::now());
            }
            handled_event = true;
        }
        let now = Instant::now();
        // SAFETY: `app_ptr` points to the live Box<OverlayApp> owned by this thread.
        let (due, busy, has_windows) = unsafe {
            let app = &mut *app_ptr;
            let wake = std::mem::take(&mut app.wake);
            let due = update_due(wake, handled_event, now, next_tick);
            let busy = if due { app.update(now) } else { false };
            (due, busy, !app.windows.is_empty())
        };
        if due {
            next_tick = now + poll_interval(busy, has_windows);
        }
        if shutdown.load(Ordering::SeqCst) {
            break;
        }
        let delay = next_tick.saturating_duration_since(Instant::now());
        if !delay.is_zero() {
            timer.sleep(delay);
        }
    }
    drop(window_hooks);
    WAKE_HWND.store(0, Ordering::Release);
    {
        let cache = tab_index
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        cache.set_overlay_wake(0);
    }
    // SAFETY: destroys our own hidden wake window while `app` is still alive.
    let _ = unsafe { DestroyWindow(wake_hwnd) };
    // Destroying the menu, editor and overlays while `app` is still alive keeps
    // their window procedures from observing a dangling pointer.
    app.menu = None;
    app.menu = None;
    app.editor = None;
    app.windows.clear();
}

/// A window on another virtual desktop is cloaked by DWM while still
/// reporting `IsWindowVisible == true`, so it must not produce an overlay on
/// the current desktop.
fn is_cloaked(window: HWND) -> bool {
    let mut cloaked = 0u32;
    // SAFETY: `cloaked` is a valid 4-byte output buffer for a live handle.
    let queried = unsafe {
        DwmGetWindowAttribute(
            window,
            DWMWA_CLOAKED,
            (&mut cloaked as *mut u32).cast::<c_void>(),
            size_of::<u32>() as u32,
        )
    }
    .is_ok();
    queried && cloaked != 0
}

fn overlay_allowed(alive: bool, visible: bool, iconic: bool, cloaked: bool) -> bool {
    alive && visible && !iconic && !cloaked
}

fn target_is_overlayable(window: HWND) -> bool {
    // SAFETY: Win32 visibility predicates accept any handle and return false
    // for invalid ones.
    let alive = unsafe { IsWindow(Some(window)) }.as_bool();
    if !alive {
        return false;
    }
    // SAFETY: `window` is a live handle checked above.
    let visible = unsafe { IsWindowVisible(window) }.as_bool();
    // SAFETY: same as above.
    let iconic = unsafe { IsIconic(window) }.as_bool();
    overlay_allowed(true, visible, iconic, is_cloaked(window))
}

fn disable_target_transitions(target: HWND) -> bool {
    let mut current = 0i32;
    // SAFETY: `current` is a valid 4-byte output buffer for our live target window.
    let known = unsafe {
        DwmGetWindowAttribute(
            target,
            DWMWA_TRANSITIONS_FORCEDISABLED,
            (&mut current as *mut i32).cast::<c_void>(),
            size_of::<i32>() as u32,
        )
    }
    .is_ok();
    if known && current != 0 {
        // Already disabled by someone else; don't take ownership of restoring it.
        return false;
    }
    let disabled: i32 = 1;
    // SAFETY: `disabled` is a valid BOOL-sized value for the live target window.
    let set = unsafe {
        DwmSetWindowAttribute(
            target,
            DWMWA_TRANSITIONS_FORCEDISABLED,
            (&disabled as *const i32).cast::<c_void>(),
            size_of::<i32>() as u32,
        )
    }
    .is_ok();
    if !set {
        tracing::debug!("tab overlay: cannot disable DWM transitions for target");
    }
    set
}

fn restore_target_transitions(target: HWND) {
    let enabled: i32 = 0;
    // SAFETY: `enabled` is a valid BOOL-sized value for the live target window.
    let _ = unsafe {
        DwmSetWindowAttribute(
            target,
            DWMWA_TRANSITIONS_FORCEDISABLED,
            (&enabled as *const i32).cast::<c_void>(),
            size_of::<i32>() as u32,
        )
    };
}

fn apply_dwm_attributes(hwnd: HWND, dark: bool) {
    // The overlay paints its own opaque titlebar-matched background, so it
    // deliberately skips the DWM system backdrop / frame extension: resizing
    // a Mica-backed popup every frame is expensive and made live resize trail.
    // SAFETY: all pointers refer to initialized values valid for the calls.
    unsafe {
        let dark_flag: i32 = i32::from(dark);
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_USE_IMMERSIVE_DARK_MODE,
            &dark_flag as *const _ as *const c_void,
            size_of_val(&dark_flag) as u32,
        );
        let corner = DWMWCP_DONOTROUND;
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_WINDOW_CORNER_PREFERENCE,
            &corner as *const _ as *const c_void,
            size_of_val(&corner) as u32,
        );
        let border = DWMWA_COLOR_NONE;
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_BORDER_COLOR,
            &border as *const _ as *const c_void,
            size_of_val(&border) as u32,
        );
    }
}

/// Places `overlay` directly above `target` in the Z order without making it
/// topmost over other applications. Used only when cross-process ownership
/// was not accepted by the system.
fn place_above_target(target: HWND, overlay: HWND) {
    // SAFETY: both handles are live top-level windows owned by our process/Explorer.
    let previous = unsafe { GetWindow(target, GW_HWNDPREV) }.ok();
    if previous == Some(overlay) {
        return;
    }
    let insert_after = match previous {
        Some(previous) if !previous.0.is_null() => previous,
        _ => HWND_TOP,
    };
    // SAFETY: inserts our overlay right above the target in Z order.
    let _ = unsafe {
        SetWindowPos(
            overlay,
            Some(insert_after),
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
        )
    };
}

fn restore_target_focus(target_raw: isize) {
    let Some(window) = WindowHandle::new(target_raw) else {
        return;
    };
    let target = win::hwnd(window.get());
    // SAFETY: predicates accept any handle and return false for invalid ones.
    let usable = unsafe { IsWindow(Some(target)) }.as_bool()
        && unsafe { IsWindowVisible(target).as_bool() && !IsIconic(target).as_bool() }
        && !is_cloaked(target);
    if !usable {
        return;
    }
    if !win::focus(target) {
        force_foreground(target);
    }
}

/// Reads back the `OverlayApp` pointer stored on an editor/menu window during
/// `WM_NCCREATE`.
fn editor_app_pointer(hwnd: HWND) -> *mut OverlayApp {
    // SAFETY: reads the user-data slot Windows stored for our own window.
    unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut OverlayApp }
}

/// Window procedure of the hidden wake window that forwards WinEvent
/// location notifications from the hook callback to the overlay thread state.
///
/// # Safety
/// Called by Windows with a valid window handle.
unsafe extern "system" fn overlay_wake_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if msg == WM_NCCREATE {
        let create = lparam.0 as *const CREATESTRUCTW;
        if !create.is_null() {
            // SAFETY: lpCreateParams is the OverlayApp pointer passed by run().
            let app_ptr = unsafe { (*create).lpCreateParams };
            // SAFETY: stores the pointer for the lifetime of this wake window.
            unsafe {
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, app_ptr as isize);
            }
        }
        // SAFETY: default handling for WM_NCCREATE.
        return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) };
    }
    if msg == win::OVERLAY_WAKE_MESSAGE {
        let app_ptr = editor_app_pointer(hwnd);
        if !app_ptr.is_null() {
            // SAFETY: `app_ptr` points to the live Box<OverlayApp> owned by the
            // overlay thread (this callback runs on that same thread).
            let app = unsafe { &mut *app_ptr };
            app.note_wake(lparam.0);
        }
        return LRESULT(0);
    }
    // SAFETY: default handling for the wake window.
    unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
}

/// Window procedure of the custom context menu popup (main card and submenu).
///
/// # Safety
/// Called by Windows with a valid window handle.
unsafe extern "system" fn overlay_menu_wnd_proc(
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
    if msg == WM_ERASEBKGND {
        return LRESULT(1);
    }
    if msg == WM_NCCREATE {
        let create = lparam.0 as *const CREATESTRUCTW;
        if !create.is_null() {
            // SAFETY: lpCreateParams is the OverlayApp pointer passed by show_context_menu.
            let app_ptr = unsafe { (*create).lpCreateParams };
            // SAFETY: stores the pointer for the lifetime of this menu window.
            unsafe {
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, app_ptr as isize);
            }
        }
        // SAFETY: default handling for WM_NCCREATE.
        return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) };
    }

    let app_ptr = editor_app_pointer(hwnd);
    if app_ptr.is_null() {
        // SAFETY: default handling before the pointer is installed or after clearing.
        return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) };
    }
    // SAFETY: `app_ptr` points to the live Box<OverlayApp> owned by the overlay thread.
    let app = unsafe { &mut *app_ptr };
    match msg {
        WM_PAINT => {
            let mut paint = PAINTSTRUCT::default();
            // SAFETY: BeginPaint/EndPaint bracket our Direct2D drawing.
            unsafe {
                let _ = BeginPaint(hwnd, &mut paint);
            }
            app.render_menu(hwnd);
            // SAFETY: pairs with BeginPaint above.
            unsafe {
                let _ = EndPaint(hwnd, &paint);
            }
            LRESULT(0)
        }
        WM_MOUSEMOVE => {
            let x = (lparam.0 & 0xFFFF) as i16 as i32;
            let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
            app.menu_mouse_move(hwnd, x, y);
            LRESULT(0)
        }
        WM_LBUTTONUP => {
            let x = (lparam.0 & 0xFFFF) as i16 as i32;
            let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
            app.wake = true;
            app.menu_left_up(hwnd, x, y);
            LRESULT(0)
        }
        WM_KEYDOWN => {
            app.wake = true;
            app.menu_key(hwnd, wparam.0 as u32);
            LRESULT(0)
        }
        WM_ACTIVATE => {
            let active = (wparam.0 & 0xFFFF) as u32 != WA_INACTIVE;
            app.wake = true;
            app.menu_activate(hwnd, active);
            LRESULT(0)
        }
        WM_KILLFOCUS => {
            app.wake = true;
            app.menu_kill_focus(hwnd);
            LRESULT(0)
        }
        WM_CLOSE => {
            app.wake = true;
            app.menu_close_request(hwnd);
            LRESULT(0)
        }
        WM_DPICHANGED => {
            app.wake = true;
            app.menu_dpi_changed();
            LRESULT(0)
        }
        WM_MOUSEACTIVATE => {
            if app.menu_is_submenu(hwnd) {
                LRESULT(MA_NOACTIVATE as isize)
            } else {
                // SAFETY: default handling activates the main menu on click.
                unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
            }
        }
        // SAFETY: default handling for all other messages.
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

/// Window procedure of the temporary inline alias editor.
///
/// # Safety
/// Called by Windows with a valid window handle.
unsafe extern "system" fn alias_editor_wnd_proc(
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
    if msg == WM_ERASEBKGND {
        return LRESULT(1);
    }
    if msg == WM_NCCREATE {
        let create = lparam.0 as *const CREATESTRUCTW;
        if !create.is_null() {
            // SAFETY: lpCreateParams is the OverlayApp pointer passed by start_alias_edit.
            let app_ptr = unsafe { (*create).lpCreateParams };
            // SAFETY: stores the pointer for the lifetime of this editor window.
            unsafe {
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, app_ptr as isize);
            }
        }
        // SAFETY: default handling for WM_NCCREATE.
        return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) };
    }

    let app_ptr = editor_app_pointer(hwnd);
    match msg {
        WM_PAINT => {
            if !app_ptr.is_null() {
                let mut paint = PAINTSTRUCT::default();
                // SAFETY: BeginPaint/EndPaint bracket our Direct2D drawing.
                unsafe {
                    let _ = BeginPaint(hwnd, &mut paint);
                }
                // SAFETY: `app_ptr` points to the live Box<OverlayApp> owned by the overlay thread.
                unsafe {
                    (&mut *app_ptr).render_editor(hwnd);
                }
                // SAFETY: pairs with BeginPaint above.
                unsafe {
                    let _ = EndPaint(hwnd, &paint);
                }
            }
            LRESULT(0)
        }
        WM_CHAR => {
            if !app_ptr.is_null() {
                // SAFETY: `app_ptr` points to the live Box<OverlayApp> owned by the overlay thread.
                unsafe {
                    let app = &mut *app_ptr;
                    app.editor_input_char(hwnd, wparam.0 as u32);
                    app.wake = true;
                }
            }
            LRESULT(0)
        }
        WM_KEYDOWN => {
            if !app_ptr.is_null() {
                // SAFETY: `app_ptr` points to the live Box<OverlayApp> owned by the overlay thread.
                unsafe {
                    let app = &mut *app_ptr;
                    app.editor_key(hwnd, wparam.0 as u32);
                    app.wake = true;
                }
            }
            LRESULT(0)
        }
        WM_TIMER => {
            if !app_ptr.is_null() && wparam.0 == EDITOR_CARET_TIMER_ID {
                // SAFETY: `app_ptr` points to the live Box<OverlayApp> owned by the overlay thread.
                let app = unsafe { &mut *app_ptr };
                if let Some(editor) = app.editor.as_mut().filter(|editor| editor.hwnd == hwnd) {
                    editor.caret_visible = !editor.caret_visible;
                    editor.invalidate();
                }
            }
            LRESULT(0)
        }
        WM_SETFOCUS => {
            if !app_ptr.is_null() {
                // SAFETY: `app_ptr` points to the live Box<OverlayApp> owned by the overlay thread.
                let app = unsafe { &mut *app_ptr };
                if let Some(editor) = app.editor.as_mut().filter(|editor| editor.hwnd == hwnd) {
                    editor.focus_acquired = true;
                    editor.focus_lost = false;
                }
                app.wake = true;
            }
            LRESULT(0)
        }
        WM_KILLFOCUS | WM_ACTIVATE => {
            let inactive = msg != WM_ACTIVATE || (wparam.0 & 0xFFFF) as u32 == WA_INACTIVE;
            if inactive && !app_ptr.is_null() {
                // SAFETY: `app_ptr` points to the live Box<OverlayApp> owned by the overlay thread.
                let app = unsafe { &mut *app_ptr };
                if let Some(editor) = app.editor.as_mut().filter(|editor| editor.hwnd == hwnd) {
                    if editor.focus_acquired {
                        editor.focus_lost = true;
                    }
                }
                app.wake = true;
            }
            LRESULT(0)
        }
        WM_CLOSE => {
            if !app_ptr.is_null() {
                // SAFETY: `app_ptr` points to the live Box<OverlayApp> owned by the overlay thread.
                let app = unsafe { &mut *app_ptr };
                if let Some(editor) = app.editor.as_mut().filter(|editor| editor.hwnd == hwnd) {
                    editor.focus_lost = true;
                }
                app.wake = true;
            }
            LRESULT(0)
        }
        // SAFETY: default handling for all other messages.
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

/// # Safety
/// Called by Windows with a valid window handle.
unsafe extern "system" fn overlay_wnd_proc(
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
            // SAFETY: lpCreateParams is the OverlayApp pointer passed by create_overlay.
            let app_ptr = unsafe { (*create).lpCreateParams };
            // SAFETY: stores the pointer for the lifetime of this overlay window.
            unsafe {
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, app_ptr as isize);
            }
        }
        // SAFETY: default handling for WM_NCCREATE.
        return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) };
    }
    // SAFETY: reads back the OverlayApp pointer stored in WM_NCCREATE.
    let app_ptr = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *mut OverlayApp;
    if app_ptr.is_null() {
        // SAFETY: default handling before the pointer is installed or after clearing.
        return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) };
    }
    // SAFETY: `app_ptr` points to the live Box<OverlayApp> owned by the overlay thread.
    let app = unsafe { &mut *app_ptr };

    match msg {
        WM_PAINT => {
            let mut paint = PAINTSTRUCT::default();
            // SAFETY: BeginPaint/EndPaint bracket our Direct2D drawing.
            unsafe {
                let _ = BeginPaint(hwnd, &mut paint);
            }
            app.render(hwnd);
            // SAFETY: pairs with BeginPaint above.
            unsafe {
                let _ = EndPaint(hwnd, &paint);
            }
            LRESULT(0)
        }
        WM_MOUSEMOVE => {
            let x = (lparam.0 & 0xFFFF) as i16 as i32;
            let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
            app.wake = true;
            app.handle_mouse_move(hwnd, x, y);
            LRESULT(0)
        }
        WM_MOUSELEAVE => {
            app.wake = true;
            app.handle_mouse_leave(hwnd);
            LRESULT(0)
        }
        WM_LBUTTONDOWN => {
            let x = (lparam.0 & 0xFFFF) as i16 as i32;
            let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
            app.wake = true;
            app.handle_left_down(hwnd, x, y);
            LRESULT(0)
        }
        WM_LBUTTONUP => LRESULT(0),
        WM_LBUTTONDBLCLK => {
            let x = (lparam.0 & 0xFFFF) as i16 as i32;
            let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
            app.wake = true;
            app.handle_left_double_click(hwnd, x, y);
            LRESULT(0)
        }
        WM_MBUTTONDOWN => {
            let x = (lparam.0 & 0xFFFF) as i16 as i32;
            let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
            app.wake = true;
            app.handle_middle_down(hwnd, x, y);
            LRESULT(0)
        }
        WM_MOUSEWHEEL => {
            let delta = ((wparam.0 >> 16) & 0xFFFF) as i16;
            app.wake = true;
            app.handle_mouse_wheel(hwnd, delta);
            LRESULT(0)
        }
        WM_RBUTTONUP => {
            let x = (lparam.0 & 0xFFFF) as i16 as i32;
            let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
            app.wake = true;
            app.handle_right_click(hwnd, x, y);
            LRESULT(0)
        }
        WM_CONTEXTMENU => {
            let point = if lparam.0 == -1 {
                let mut cursor = POINT::default();
                // SAFETY: valid out pointer.
                if unsafe { GetCursorPos(&mut cursor) }.is_err() {
                    return LRESULT(0);
                }
                cursor
            } else {
                POINT {
                    x: (lparam.0 & 0xFFFF) as i16 as i32,
                    y: ((lparam.0 >> 16) & 0xFFFF) as i16 as i32,
                }
            };
            app.wake = true;
            app.handle_context_menu(hwnd, point);
            LRESULT(0)
        }
        // SAFETY: default handling for all other messages.
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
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

fn paint_pill(
    target: &ID2D1HwndRenderTarget,
    brush: &ID2D1SolidColorBrush,
    rect: FloatRect,
    radius: f32,
    color: D2D1_COLOR_F,
    opacity: f32,
) {
    if opacity <= 0.004 || rect.w <= 0.0 || rect.h <= 0.0 {
        return;
    }
    // SAFETY: brush and render target belong to this render pass.
    unsafe {
        brush.SetColor(&color);
        brush.SetOpacity(opacity.clamp(0.0, 1.0));
        let pill = rounded_rect(
            rect.x,
            rect.y,
            rect.right(),
            rect.bottom(),
            radius.min(rect.h / 2.0).min(rect.w / 2.0),
        );
        target.FillRoundedRectangle(&pill, brush);
    }
}

fn paint_rect(
    target: &ID2D1HwndRenderTarget,
    brush: &ID2D1SolidColorBrush,
    rect: FloatRect,
    radius: f32,
    color: D2D1_COLOR_F,
    opacity: f32,
) {
    paint_pill(target, brush, rect, radius, color, opacity);
}

fn solid(
    target: &ID2D1HwndRenderTarget,
    color: D2D1_COLOR_F,
) -> windows::core::Result<ID2D1SolidColorBrush> {
    // SAFETY: creates a solid color brush on our live render target.
    unsafe { target.CreateSolidColorBrush(&color, None) }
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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Hit {
    Tab { index: u32, close: bool },
    Plus,
    Scroll(i32),
    Empty,
}

/// Handle to the overlay thread. Dropping it stops and joins the thread.
pub struct TabOverlayHandle {
    shutdown: Arc<AtomicBool>,
    active: Arc<AtomicBool>,
    join: Option<JoinHandle<()>>,
}

impl TabOverlayHandle {
    pub(crate) fn start(
        client: Arc<ExplorerClient>,
        tab_index: TabIndex,
        paths: Paths,
        active: Arc<AtomicBool>,
        hover: OverlayHoverRegistry,
    ) -> Self {
        let shutdown = Arc::new(AtomicBool::new(false));
        let thread_shutdown = Arc::clone(&shutdown);
        let thread_active = Arc::clone(&active);
        active.store(true, Ordering::SeqCst);
        let join = thread::Builder::new()
            .name("wxp-tab-overlay".to_owned())
            .spawn(move || {
                run(client, tab_index, paths, hover, &thread_shutdown);
                thread_active.store(false, Ordering::SeqCst);
            })
            .ok();
        if join.is_none() {
            active.store(false, Ordering::SeqCst);
        }
        Self {
            shutdown,
            active,
            join,
        }
    }

    pub(crate) fn stop(mut self) {
        self.stop_inner();
    }

    fn stop_inner(&mut self) {
        self.shutdown.store(true, Ordering::SeqCst);
        self.active.store(false, Ordering::SeqCst);
        // Wake the loop out of its fallback/event wait so stop() joins quickly.
        win::post_overlay_wake(WAKE_HWND.load(Ordering::Acquire), 0);
        if let Some(join) = self.join.take() {
            let _ = join.join();
        }
    }
}

impl Drop for TabOverlayHandle {
    fn drop(&mut self) {
        self.stop_inner();
    }
}

fn rgb((r, g, b): (f32, f32, f32)) -> D2D1_COLOR_F {
    D2D1_COLOR_F { r, g, b, a: 1.0 }
}

fn rgba(r: f32, g: f32, b: f32, a: f32) -> D2D1_COLOR_F {
    D2D1_COLOR_F { r, g, b, a }
}

#[cfg(test)]
mod tests {
    use super::*;
    use wxp_core::{Location, TabColor};

    fn rect(x: i32, y: i32, w: i32, h: i32) -> PixelRect {
        PixelRect::new(x, y, w, h).expect("rect")
    }

    fn entry(index: u32, title: &str, active: bool) -> TabEntry {
        TabEntry {
            window: WindowHandle::new(0x100).expect("window"),
            tab_index: index,
            title: title.to_owned(),
            location: Location::parse(r"C:\Windows").expect("location"),
            alias: None,
            color: Some(TabColor::Blue),
            active,
        }
    }

    fn tabs(count: usize, active: usize) -> Vec<TabEntry> {
        (0..count)
            .map(|index| {
                entry(
                    index as u32,
                    &format!("Folder number {index}"),
                    index == active,
                )
            })
            .collect()
    }

    #[test]
    fn overlay_allowed_rejects_cloaked_hidden_and_minimized_windows() {
        assert!(overlay_allowed(true, true, false, false));
        assert!(!overlay_allowed(false, true, false, false));
        assert!(!overlay_allowed(true, false, false, false));
        assert!(!overlay_allowed(true, true, true, false));
        assert!(!overlay_allowed(true, true, false, true));
    }

    #[test]
    fn overlay_bounds_reserves_caption_buttons() {
        let view = rect(100, 50, 900, 40);
        assert_eq!(overlay_bounds(view, 1.0), rect(100, 50, 760, 40));
        assert_eq!(overlay_bounds(view, 1.5), rect(100, 50, 690, 40));
        // A very narrow strip never produces a zero/negative width.
        assert_eq!(overlay_bounds(rect(0, 0, 80, 30), 1.0).w, 1);
    }

    #[test]
    fn plus_button_follows_tabs_and_shifts_left_after_close() {
        let three = plan_strip(&tabs(3, 0), 764, 38, 1.0, 0.0, true);
        let two = plan_strip(&tabs(2, 0), 764, 38, 1.0, 0.0, true);
        assert!(!three.overflow);
        assert!(!two.overflow);
        let last_three = three.tabs[2];
        assert!((three.plus.x - (last_three.right() + STRIP_ITEM_GAP_DIP)).abs() < 0.05);
        let last_two = two.tabs[1];
        assert!(two.plus.x < three.plus.x);
        assert!((two.plus.x - (last_two.right() + STRIP_ITEM_GAP_DIP)).abs() < 0.05);
    }

    #[test]
    fn many_tabs_fit_then_switch_to_scrollable_compact_strip() {
        // Six long tabs shrink proportionally but stay fully visible.
        let six = plan_strip(&tabs(6, 5), 764, 38, 1.0, 0.0, true);
        assert!(!six.overflow);
        assert_eq!(six.tabs.len(), 6);
        assert!(six.scroll_left.is_none());
        for pair in six.tabs.windows(2) {
            assert!(pair[1].x >= pair[0].right());
        }
        assert!(six.plus.x > six.tabs[5].right() - 0.01);
        assert!(six.tabs[5].w >= TAB_FIT_MIN_DIP);

        // Twenty tabs overflow: pinned "+", chevrons, active tab revealed.
        let twenty = plan_strip(&tabs(20, 18), 764, 38, 1.0, 0.0, true);
        assert!(twenty.overflow);
        assert!(twenty.scroll_left.is_some());
        assert!(twenty.scroll_right.is_some());
        assert!(twenty.scroll_pos > 0.0);
        assert_eq!(
            twenty.plus.x.round() as i32,
            764 - STRIP_SIDE_PADDING_DIP as i32 - PLUS_SIZE_DIP as i32
        );
        let active = twenty.tabs[18];
        assert!(active.x >= STRIP_SIDE_PADDING_DIP);
        assert!(active.right() <= twenty.tabs_clip_right + 0.05);
        assert!(
            twenty
                .tabs
                .iter()
                .all(|tab| { tab.w >= TAB_OVERFLOW_MIN_DIP && tab.w <= TAB_OVERFLOW_MAX_DIP })
        );
    }

    #[test]
    fn scroll_pos_is_clamped_and_manual_scroll_does_not_snap_to_active() {
        let tabs = tabs(20, 2);
        let start = plan_strip(&tabs, 764, 38, 1.0, 0.0, true);
        assert_eq!(start.scroll_pos, 0.0);
        let scrolled = plan_strip(&tabs, 764, 38, 1.0, 10_000.0, false);
        assert!((scrolled.scroll_pos - scrolled.max_scroll).abs() < 0.01);
        let clamped = plan_strip(&tabs, 764, 38, 1.0, -50.0, false);
        assert_eq!(clamped.scroll_pos, 0.0);
    }

    #[test]
    fn hit_test_uses_layout_and_visible_controls() {
        let mut overlay = OverlayWindow::new(HWND::default(), HWND::default());
        overlay.tab_view = Some(rect(0, 0, 900, 38));
        overlay.tabs = vec![
            entry(0, "Alpha", true),
            entry(1, "Beta", false),
            entry(2, "Gamma", false),
        ];
        let now = Instant::now();
        overlay.rebuild_layout(now, false, true);
        assert_eq!(overlay.layout.len(), 3);

        let first = overlay.layout[0].bounds;
        let close0 = OverlayWindow::close_rect_for(first, overlay.scale).expect("close");
        assert_eq!(
            overlay.hit_test(
                (close0.x + close0.w / 2.0) as i32,
                (close0.y + close0.h / 2.0) as i32
            ),
            Hit::Tab {
                index: 0,
                close: true
            }
        );
        assert_eq!(
            overlay.hit_test((first.x + 20.0) as i32, (first.y + 10.0) as i32),
            Hit::Tab {
                index: 0,
                close: false
            }
        );

        let second = overlay.layout[1].bounds;
        let close1 = OverlayWindow::close_rect_for(second, overlay.scale).expect("close");
        let close1_x = (close1.x + close1.w / 2.0) as i32;
        let close1_y = (close1.y + close1.h / 2.0) as i32;
        // The inactive tab only shows its close button while hovered.
        assert_eq!(
            overlay.hit_test(close1_x, close1_y),
            Hit::Tab {
                index: 1,
                close: false
            }
        );
        overlay.hover_tab = Some(1);
        assert_eq!(
            overlay.hit_test(close1_x, close1_y),
            Hit::Tab {
                index: 1,
                close: true
            }
        );

        let plus = overlay.add_rect.expect("plus");
        assert_eq!(
            overlay.hit_test(
                (plus.x + plus.w / 2.0) as i32,
                (plus.y + plus.h / 2.0) as i32
            ),
            Hit::Plus
        );
        assert_eq!(overlay.hit_test(700, 19), Hit::Empty);
    }

    #[test]
    fn overflow_hit_test_exposes_scroll_buttons() {
        let mut overlay = OverlayWindow::new(HWND::default(), HWND::default());
        overlay.tab_view = Some(rect(0, 0, 900, 38));
        overlay.tabs = tabs(20, 2);
        overlay.rebuild_layout(Instant::now(), false, true);
        let right = overlay.scroll_right.expect("scroll right");
        assert_eq!(
            overlay.hit_test(
                (right.x + right.w / 2.0) as i32,
                (right.y + right.h / 2.0) as i32
            ),
            Hit::Scroll(1)
        );
        let left = overlay.scroll_left.expect("scroll left");
        assert_eq!(
            overlay.hit_test(
                (left.x + left.w / 2.0) as i32,
                (left.y + left.h / 2.0) as i32
            ),
            Hit::Scroll(-1)
        );
        overlay.scroll_by(SCROLL_BUTTON_STEP_DIP, Instant::now());
        assert!(overlay.scroll_pos > 0.0);
        assert!(
            overlay
                .layout
                .iter()
                .any(|visual| visual.target.x < visual.bounds.x + 0.01)
        );
    }

    #[test]
    fn hover_info_covers_aliases_and_truncated_tabs_only() {
        let mut overlay = OverlayWindow::new(HWND::default(), HWND::default());
        overlay.target_raw = 0x100;
        overlay.tab_view = Some(rect(50, 60, 400, 38));
        overlay.placed = Some(rect(50, 60, 260, 38));
        let mut labelled = entry(0, "Windows", true);
        labelled.alias = Some("Win Docs".to_owned());
        overlay.tabs = vec![labelled];
        let now = Instant::now();
        overlay.rebuild_layout(now, false, true);
        overlay.hover_tab = Some(0);
        let info = overlay.hover_info().expect("alias hover");
        assert_eq!(info.text, "Win Docs");
        assert_eq!(info.tab_index, 0);
        assert_eq!(info.bounds.x, 54);
        assert_eq!(info.bounds.y, 62);
        // Hovering the close glyph suppresses the tooltip.
        overlay.hover_close = Some(0);
        assert!(overlay.hover_info().is_none());
        overlay.hover_close = None;
        // The tooltip hit area matches the tab, not the whole strip height.
        assert_eq!(info.bounds.h, 34);

        // A plain, fully visible title has no tooltip.
        overlay.tabs = vec![entry(0, "Ivan", true)];
        overlay.rebuild_layout(now, false, true);
        assert!(overlay.hover_info().is_none());

        // A long title in a shrunk tab is truncated and gets a tooltip.
        overlay.tab_view = Some(rect(50, 60, 340, 38));
        overlay.placed = Some(rect(50, 60, 200, 38));
        let long = "A very long folder title that cannot fit in one tab";
        overlay.tabs = vec![entry(0, long, true)];
        overlay.rebuild_layout(now, false, true);
        assert!(overlay.layout[0].truncated);
        let info = overlay.hover_info().expect("truncated hover");
        assert_eq!(info.text, long);
    }

    #[test]
    fn hover_recomputes_against_target_layout_after_scroll() {
        let mut overlay = OverlayWindow::new(HWND::default(), HWND::default());
        overlay.tab_view = Some(rect(0, 0, 900, 38));
        overlay.tabs = tabs(20, 0);
        let now = Instant::now();
        overlay.rebuild_layout(now, false, true);
        let first = overlay.layout[0].bounds;
        let x = (first.x + 10.0) as i32;
        let y = (first.y + first.h / 2.0) as i32;
        overlay.last_pointer = Some((x, y));
        assert!(overlay.update_hover_at(x, y));
        assert_eq!(overlay.hover_tab, Some(0));
        overlay.scroll_by(SCROLL_BUTTON_STEP_DIP, now);
        assert!(overlay.update_hover_at_target(x, y));
        assert_ne!(overlay.hover_tab, Some(0));
    }

    #[test]
    fn strip_insets_track_maximize_and_restore_without_stale_rects() {
        let normal = RECT {
            left: 570,
            top: 276,
            right: 1470,
            bottom: 856,
        };
        let maximized = RECT {
            left: -8,
            top: -8,
            right: 1928,
            bottom: 1040,
        };
        let normal_view = rect(578, 278, 884, 38);
        let insets = StripInsets::from_rects(normal_view, normal, 1.0).expect("normal insets");
        assert_eq!(
            insets,
            StripInsets {
                left: 8.0,
                right: 8.0,
                top: 2.0,
                height: 38.0,
            }
        );
        assert_eq!(insets.apply(maximized, 1.0), rect(0, -6, 1920, 38));
        assert_eq!(insets.apply(normal, 1.0), normal_view);

        // A stale width from the opposite maximize state is implausible and
        // must not overwrite the derived rect.
        assert!(StripInsets::from_rects(rect(0, -6, 884, 38), maximized, 1.0).is_none());
        assert!(StripInsets::from_rects(rect(578, 278, 1920, 38), normal, 1.0).is_none());
        // A fresh maximized rect maps back to the same insets.
        let fresh_max =
            StripInsets::from_rects(rect(0, -6, 1920, 38), maximized, 1.0).expect("max insets");
        assert!(insets.consistent_with(fresh_max));
    }

    #[test]
    fn approach_snaps_and_reports_movement() {
        let mut value = 0.0;
        assert!(approach_f32(&mut value, 100.0, 0.2));
        assert!(value > 0.0 && value < 100.0);
        let mut near = 100.0 - 0.001;
        assert!(approach_f32(&mut near, 100.0, 0.2));
        assert_eq!(near, 100.0);
        assert!(!approach_f32(&mut near, 100.0, 0.2));
    }

    #[test]
    fn context_menu_target_maps_tab_and_general_hits() {
        assert_eq!(
            ContextMenuTarget::from_hit(Hit::Tab {
                index: 3,
                close: false
            }),
            ContextMenuTarget::Tab { index: 3 }
        );
        assert_eq!(
            ContextMenuTarget::from_hit(Hit::Tab {
                index: 7,
                close: true
            }),
            ContextMenuTarget::Tab { index: 7 }
        );
        for hit in [Hit::Plus, Hit::Scroll(-1), Hit::Scroll(1), Hit::Empty] {
            assert_eq!(ContextMenuTarget::from_hit(hit), ContextMenuTarget::General);
        }
    }

    #[test]
    fn overlay_lookup_by_hwnd_does_not_confuse_target_map_key() {
        let target_raw = 0x100isize;
        let overlay_raw = 0x200isize;
        let overlay = OverlayWindow::new(win::hwnd(overlay_raw), win::hwnd(target_raw));
        let mut windows = HashMap::new();
        windows.insert(target_raw, overlay);
        assert_eq!(
            overlay_by_hwnd_in(&windows, overlay_raw).map(|item| win::raw(item.hwnd)),
            Some(overlay_raw)
        );
        assert!(overlay_by_hwnd_in_mut(&mut windows, overlay_raw).is_some());
        // Looking up by the target map key must not find the overlay.
        assert!(overlay_by_hwnd_in(&windows, target_raw).is_none());
        assert!(overlay_by_hwnd_in_mut(&mut windows, target_raw).is_none());
    }

    #[test]
    fn alias_edit_commit_trims_and_clears_whitespace() {
        assert_eq!(
            AliasEditBuffer::new("  Work  ")
                .commit()
                .expect("valid alias"),
            Some("Work".to_owned())
        );
        assert_eq!(
            AliasEditBuffer::new("").commit().expect("empty alias"),
            None
        );
        assert_eq!(
            AliasEditBuffer::new("   ").commit().expect("blank alias"),
            None
        );
    }

    #[test]
    fn alias_edit_rejects_control_chars_and_overlong_text() {
        let mut buffer = AliasEditBuffer::new("");
        assert!(!buffer.push_char('\n'));
        assert!(!buffer.push_char('\u{7f}'));
        assert!(buffer.text().is_empty());
        assert!(buffer.push_char('П'));
        assert!(buffer.push_char('р'));
        assert_eq!(
            buffer.commit().expect("cyrillic alias"),
            Some("Пр".to_owned())
        );

        let overlong = "x".repeat(MAX_ALIAS_CHARS + 1);
        assert!(AliasEditBuffer::new(overlong).commit().is_err());
        assert!(AliasEditBuffer::new("bad\nlabel").commit().is_err());

        let mut capped = AliasEditBuffer::new("");
        for _ in 0..MAX_ALIAS_CHARS {
            assert!(capped.push_char('a'));
        }
        assert!(!capped.push_char('b'));
        assert_eq!(
            capped
                .commit()
                .expect("max length")
                .map(|value| value.chars().count()),
            Some(MAX_ALIAS_CHARS)
        );
    }

    #[test]
    fn alias_edit_backspace_removes_last_unicode_char() {
        let mut buffer = AliasEditBuffer::new("Пр");
        assert!(buffer.backspace());
        assert_eq!(buffer.text(), "П");
        assert!(buffer.backspace());
        assert!(!buffer.backspace());
        assert!(buffer.text().is_empty());
    }

    #[test]
    fn editor_rect_tracks_tab_bounds_and_dpi_scale() {
        let placed = rect(100, 50, 760, 38);
        let tab = FloatRect {
            x: 4.0,
            y: 2.0,
            w: 110.0,
            h: 34.0,
        };
        let normal = editor_rect(placed, tab, 1.0);
        assert_eq!(normal, rect(104, 50, 148, 38));

        let scaled = editor_rect(placed, tab, 1.5);
        assert_eq!(scaled.w, 222);
        assert_eq!(scaled.h, 38);

        let wide = FloatRect {
            x: 10.0,
            y: 2.0,
            w: 200.0,
            h: 34.0,
        };
        assert_eq!(editor_rect(placed, wide, 1.0).w, 200);

        let edge = FloatRect {
            x: 700.0,
            y: 2.0,
            w: 56.0,
            h: 34.0,
        };
        let clamped = editor_rect(placed, edge, 1.0);
        assert_eq!(clamped.x + clamped.w, placed.x + placed.w);
        assert_eq!(clamped.x, placed.x + placed.w - clamped.w);
    }

    #[test]
    fn loop_updates_only_on_wake_event_or_deadline() {
        let base = Instant::now();
        let deadline = base + FALLBACK_POLL_INTERVAL;
        let before = base + Duration::from_millis(999);
        let cases = [
            (false, false, before, false),
            (true, false, before, true),
            (false, true, before, true),
            (false, false, deadline, true),
        ];
        for (wake, event, now, expected) in cases {
            assert_eq!(
                update_due(wake, event, now, deadline),
                expected,
                "wake={wake} event={event} now={now:?}"
            );
        }
    }

    #[test]
    fn idle_poll_is_rare_and_animation_poll_runs_only_while_busy() {
        let animation = poll_interval(true, true);
        let idle = poll_interval(false, true);
        let empty = poll_interval(false, false);
        assert!(animation < Duration::from_millis(20));
        assert!(idle >= Duration::from_secs(1));
        assert!(empty >= idle);
        assert_eq!(poll_interval(true, false), animation);
    }
}
