//! Hover tooltip that shows the live alias of the Explorer tab under the
//! mouse cursor.
//!
//! The work runs on its own small thread with a message pump: it polls the
//! cursor with cheap Win32 calls, waits until the cursor rests over the top
//! strip of an Explorer window, and only then asks the Explorer worker for the
//! tab rectangles and alias. The tooltip is a tiny topmost no-activate popup
//! painted with GDI in the Win11 style (rounded corners, dark/light colors)
//! because the legacy `tooltips_class32` control in a non-manifested process
//! is ANSI-only and cannot display arbitrary Unicode aliases.

use std::ffi::c_void;
use std::mem::size_of;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{
    COLORREF, ERROR_CLASS_ALREADY_EXISTS, GetLastError, HINSTANCE, HWND, LPARAM, LRESULT, POINT,
    RECT, WPARAM,
};
use windows::Win32::Graphics::Dwm::{
    DWMWA_USE_IMMERSIVE_DARK_MODE, DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND,
    DwmSetWindowAttribute,
};
use windows::Win32::Graphics::Gdi::{
    BeginPaint, CLEARTYPE_QUALITY, CLIP_DEFAULT_PRECIS, CreateFontW, CreateSolidBrush,
    DEFAULT_CHARSET, DEFAULT_PITCH, DT_CALCRECT, DT_CENTER, DT_NOPREFIX, DT_SINGLELINE, DT_VCENTER,
    DeleteObject, DrawTextW, EndPaint, FF_DONTCARE, FW_NORMAL, FillRect, GetDC, GetMonitorInfoW,
    HDC, HFONT, HGDIOBJ, InvalidateRect, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromPoint,
    OUT_DEFAULT_PRECIS, PAINTSTRUCT, ReleaseDC, SelectObject, SetBkMode, SetTextColor, TRANSPARENT,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::WindowsAndMessaging::{
    CREATESTRUCTW, CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GA_ROOT,
    GWLP_USERDATA, GetAncestor, GetClassNameW, GetClientRect, GetCursorPos, GetSystemMetrics,
    GetWindowLongPtrW, GetWindowRect, HTCLIENT, HWND_TOPMOST, IDC_ARROW, LoadCursorW,
    MA_NOACTIVATE, MSG, PM_REMOVE, PeekMessageW, RegisterClassExW, SM_CXSCREEN, SM_CYSCREEN,
    SW_HIDE, SW_SHOWNOACTIVATE, SWP_NOACTIVATE, SWP_SHOWWINDOW, SetWindowLongPtrW, SetWindowPos,
    ShowWindow, TranslateMessage, WM_ERASEBKGND, WM_MOUSEACTIVATE, WM_NCCALCSIZE, WM_NCCREATE,
    WM_NCHITTEST, WM_PAINT, WNDCLASSEXW, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST,
    WS_POPUP, WS_THICKFRAME, WindowFromPoint,
};
use windows::core::PCWSTR;
use wxp_core::{PixelRect, WindowHandle};
use wxp_explorer::ExplorerClient;

use crate::tab_index::{TabIndex, refresh_index};
use crate::tab_overlay::{OverlayHoverInfo, OverlayHoverRegistry};
use crate::win;

const POLL_INTERVAL: Duration = Duration::from_millis(120);
const HOVER_DELAY: Duration = Duration::from_millis(350);

/// Handle to the alias tooltip thread. Dropping it stops and joins the thread.
pub struct AliasTooltipHandle {
    shutdown: Arc<AtomicBool>,
    join: Option<JoinHandle<()>>,
}

impl AliasTooltipHandle {
    pub fn start(
        client: Arc<ExplorerClient>,
        tab_index: TabIndex,
        palette_open: Arc<AtomicBool>,
        overlay_hover: OverlayHoverRegistry,
    ) -> Self {
        let shutdown = Arc::new(AtomicBool::new(false));
        let thread_shutdown = Arc::clone(&shutdown);
        let join = thread::Builder::new()
            .name("wxp-alias-tip".to_owned())
            .spawn(move || {
                run(
                    client,
                    &tab_index,
                    &palette_open,
                    &overlay_hover,
                    &thread_shutdown,
                )
            })
            .ok();
        Self { shutdown, join }
    }

    pub fn stop(mut self) {
        self.stop_inner();
    }

    fn stop_inner(&mut self) {
        self.shutdown.store(true, Ordering::SeqCst);
        if let Some(join) = self.join.take() {
            let _ = join.join();
        }
    }
}

impl Drop for AliasTooltipHandle {
    fn drop(&mut self) {
        self.stop_inner();
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TipSource {
    Explorer(isize),
    Overlay(isize),
}

struct ShownTip {
    source: TipSource,
    bounds: PixelRect,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum RootClass {
    Explorer,
    Overlay,
}

struct RootWindow {
    raw: isize,
    class: RootClass,
    rect: RECT,
}

/// Heap state shared with the tooltip window procedure.
struct TipState {
    text: Vec<u16>,
    dark: bool,
    font: HFONT,
}

struct TipWindow {
    hwnd: HWND,
    state: Box<TipState>,
    visible: bool,
}

impl TipWindow {
    fn create() -> anyhow::Result<Self> {
        // SAFETY: GetModuleHandleW(NULL) returns this executable's module handle.
        let module = unsafe { GetModuleHandleW(PCWSTR::null()) }
            .map_err(|error| anyhow::anyhow!("GetModuleHandleW: {error}"))?;
        let hinstance = HINSTANCE(module.0);

        let mut state = Box::new(TipState {
            text: Vec::new(),
            dark: crate::palette::system_uses_dark_theme(),
            font: HFONT::default(),
        });

        let class_name = win::wide(TIP_CLASS);
        let wc = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            style: Default::default(),
            lpfnWndProc: Some(tip_wnd_proc),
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
            return Err(anyhow::anyhow!(
                "RegisterClassExW failed for the alias tooltip window"
            ));
        }

        let title = win::wide(TIP_TITLE);
        // SAFETY: creates a hidden borderless topmost tool window; the class is registered
        // and `state` is passed to WM_NCCREATE for GWLP_USERDATA.
        let hwnd = unsafe {
            CreateWindowExW(
                WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
                PCWSTR(class_name.as_ptr()),
                PCWSTR(title.as_ptr()),
                WS_POPUP | WS_THICKFRAME,
                0,
                0,
                10,
                10,
                None,
                None,
                Some(hinstance),
                Some(&mut *state as *mut TipState as *const c_void),
            )
        }
        .map_err(|error| anyhow::anyhow!("CreateWindowExW(alias tooltip): {error}"))?;

        // SAFETY: `hwnd` is live; the DPI query falls back to 96.
        let dpi = unsafe { GetDpiForWindow(hwnd) }.max(96) as i32;
        let font_height = -(((13 * dpi) + 48) / 96).max(11);
        let face = win::wide("Segoe UI Variable Text");
        // SAFETY: creates a GDI font owned by the tooltip state; the face name is NUL-terminated.
        let font = unsafe {
            CreateFontW(
                font_height,
                0,
                0,
                0,
                FW_NORMAL.0 as i32,
                0,
                0,
                0,
                DEFAULT_CHARSET,
                OUT_DEFAULT_PRECIS,
                CLIP_DEFAULT_PRECIS,
                CLEARTYPE_QUALITY,
                (DEFAULT_PITCH.0 | FF_DONTCARE.0) as u32,
                PCWSTR(face.as_ptr()),
            )
        };
        state.font = font;
        Ok(Self {
            hwnd,
            state,
            visible: false,
        })
    }

    fn show(&mut self, alias: &str, anchor_x: i32, anchor_y: i32) {
        self.state.dark = crate::palette::system_uses_dark_theme();
        self.state.text = alias.encode_utf16().collect();
        // SAFETY: queries the DPI of our live window; falls back to 96.
        let dpi = unsafe { GetDpiForWindow(self.hwnd) }.max(96) as i32;
        let pad_x = ((10 * dpi) + 48) / 96;
        let pad_y = ((6 * dpi) + 48) / 96;

        let mut measured = RECT::default();
        // SAFETY: DC and font are valid; DrawTextW measures into `measured`.
        unsafe {
            let hdc = GetDC(Some(self.hwnd));
            let old = SelectObject(hdc, HGDIOBJ(self.state.font.0));
            let _ = DrawTextW(
                hdc,
                &mut self.state.text,
                &mut measured,
                DT_CALCRECT | DT_SINGLELINE | DT_NOPREFIX,
            );
            let _ = SelectObject(hdc, old);
            let _ = ReleaseDC(Some(self.hwnd), hdc);
        }
        let width = (measured.right - measured.left).max(1) + 2 * pad_x;
        let height = (measured.bottom - measured.top).max(1) + 2 * pad_y;

        let mut x = anchor_x - width / 2;
        let mut y = anchor_y;
        let mut area = RECT {
            left: 0,
            top: 0,
            // SAFETY: reads primary screen metrics.
            right: unsafe { GetSystemMetrics(SM_CXSCREEN) },
            bottom: unsafe { GetSystemMetrics(SM_CYSCREEN) },
        };
        // SAFETY: monitor lookup never fails (falls back to the nearest monitor).
        let monitor = unsafe {
            MonitorFromPoint(
                POINT {
                    x: anchor_x,
                    y: anchor_y,
                },
                MONITOR_DEFAULTTONEAREST,
            )
        };
        let mut info = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..MONITORINFO::default()
        };
        // SAFETY: `info.cbSize` is set and the pointer is valid.
        if unsafe { GetMonitorInfoW(monitor, &mut info) }.as_bool() {
            area = info.rcWork;
        }
        let min_x = area.left + 4;
        let max_x = (area.right - width - 4).max(min_x);
        let min_y = area.top + 4;
        let max_y = (area.bottom - height - 4).max(min_y);
        x = x.clamp(min_x, max_x);
        y = y.clamp(min_y, max_y);

        apply_dwm_attributes(self.hwnd, self.state.dark);
        // SAFETY: shows and positions our topmost tooltip without activating it.
        unsafe {
            let _ = SetWindowPos(
                self.hwnd,
                Some(HWND_TOPMOST),
                x,
                y,
                width,
                height,
                SWP_NOACTIVATE | SWP_SHOWWINDOW,
            );
            let _ = ShowWindow(self.hwnd, SW_SHOWNOACTIVATE);
            let _ = InvalidateRect(Some(self.hwnd), None, false);
        }
        self.visible = true;
    }

    fn hide(&mut self) {
        if !self.visible {
            return;
        }
        // SAFETY: hides our own tooltip window.
        unsafe {
            let _ = ShowWindow(self.hwnd, SW_HIDE);
        }
        self.visible = false;
    }
}

impl Drop for TipWindow {
    fn drop(&mut self) {
        self.hide();
        // SAFETY: destroys the window and GDI font created on this thread.
        unsafe {
            let _ = DestroyWindow(self.hwnd);
            if !self.state.font.0.is_null() {
                let _ = DeleteObject(HGDIOBJ(self.state.font.0));
            }
        }
    }
}

const TIP_CLASS: &str = "WxpAliasTip";
const TIP_TITLE: &str = "WinExplorer+ Alias";

fn apply_dwm_attributes(hwnd: HWND, dark: bool) {
    // SAFETY: both pointers refer to initialized values that live for the calls.
    unsafe {
        let corner = DWMWCP_ROUND;
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_WINDOW_CORNER_PREFERENCE,
            &corner as *const _ as *const c_void,
            size_of_val(&corner) as u32,
        );
        let dark_flag: i32 = i32::from(dark);
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_USE_IMMERSIVE_DARK_MODE,
            &dark_flag as *const _ as *const c_void,
            size_of_val(&dark_flag) as u32,
        );
    }
}

/// # Safety
/// Called by Windows with a valid window handle.
unsafe extern "system" fn tip_wnd_proc(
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
            // SAFETY: lpCreateParams is the TipState pointer passed by TipWindow::create.
            let state_ptr = unsafe { (*create).lpCreateParams };
            // SAFETY: stores the TipState pointer for the lifetime of this window.
            unsafe {
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, state_ptr as isize);
            }
        }
        // SAFETY: default handling for WM_NCCREATE.
        return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) };
    }
    // SAFETY: reads back the TipState pointer stored in WM_NCCREATE.
    let state_ptr = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *mut TipState;
    if state_ptr.is_null() {
        // SAFETY: default handling before the pointer is installed or after it is cleared.
        return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) };
    }
    // SAFETY: `state_ptr` points to the boxed TipState owned by the thread for this window's life.
    let state = unsafe { &mut *state_ptr };

    match msg {
        WM_PAINT => {
            let mut paint = PAINTSTRUCT::default();
            // SAFETY: BeginPaint/EndPaint bracket GDI drawing for this window.
            unsafe {
                let hdc = BeginPaint(hwnd, &mut paint);
                let mut rect = RECT::default();
                let _ = GetClientRect(hwnd, &mut rect);
                let (background, foreground) = if state.dark {
                    (COLORREF(0x002B2B2B), COLORREF(0x00F3F3F3))
                } else {
                    (COLORREF(0x00F7F7F7), COLORREF(0x001A1A1A))
                };
                let brush = CreateSolidBrush(background);
                let _ = FillRect(hdc, &rect, brush);
                let _ = DeleteObject(HGDIOBJ(brush.0));
                if !state.font.0.is_null() {
                    paint_text(hdc, state, foreground, &mut rect);
                }
                let _ = EndPaint(hwnd, &paint);
            }
            LRESULT(0)
        }
        // SAFETY: default handling for all other messages.
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

fn paint_text(hdc: HDC, state: &mut TipState, foreground: COLORREF, rect: &mut RECT) {
    // SAFETY: GDI calls target the paint DC with live font/text buffers.
    unsafe {
        let old = SelectObject(hdc, HGDIOBJ(state.font.0));
        let _ = SetBkMode(hdc, TRANSPARENT);
        let _ = SetTextColor(hdc, foreground);
        let _ = DrawTextW(
            hdc,
            &mut state.text,
            rect,
            DT_SINGLELINE | DT_VCENTER | DT_CENTER | DT_NOPREFIX,
        );
        let _ = SelectObject(hdc, old);
    }
}

fn run(
    client: Arc<ExplorerClient>,
    tab_index: &TabIndex,
    palette_open: &AtomicBool,
    overlay_hover: &OverlayHoverRegistry,
    shutdown: &AtomicBool,
) {
    let mut tip = match TipWindow::create() {
        Ok(tip) => tip,
        Err(error) => {
            tracing::warn!(%error, "alias tooltip is unavailable");
            return;
        }
    };

    let mut shown: Option<ShownTip> = None;
    let mut last_point: Option<POINT> = None;
    let mut last_window: isize = 0;
    let mut still_since: Option<Instant> = None;
    let mut triggered = false;
    let mut message = MSG::default();

    loop {
        // Pump the tooltip window's paint messages while we poll.
        // SAFETY: standard non-blocking peek/dispatch for messages of this thread.
        unsafe {
            while PeekMessageW(&mut message, None, 0, 0, PM_REMOVE).as_bool() {
                let _ = TranslateMessage(&message);
                DispatchMessageW(&message);
            }
        }
        if shutdown.load(Ordering::SeqCst) {
            break;
        }

        if palette_open.load(Ordering::SeqCst) {
            tip.hide();
            shown = None;
            reset(
                &mut last_point,
                &mut last_window,
                &mut still_since,
                &mut triggered,
            );
            thread::sleep(POLL_INTERVAL);
            continue;
        }

        let mut point = POINT::default();
        // SAFETY: valid out pointer; failure leaves the default point.
        if unsafe { GetCursorPos(&mut point) }.is_err() {
            tip.hide();
            shown = None;
            reset(
                &mut last_point,
                &mut last_window,
                &mut still_since,
                &mut triggered,
            );
            thread::sleep(POLL_INTERVAL);
            continue;
        }

        let root = root_at(point);
        if let Some(active) = &shown {
            let same_window = match (&active.source, &root) {
                (TipSource::Explorer(raw), Some(root)) if root.class == RootClass::Explorer => {
                    root.raw == *raw
                }
                (TipSource::Overlay(raw), Some(root)) if root.class == RootClass::Overlay => {
                    root.raw == *raw && overlay_tooltip_at(*raw, point, overlay_hover).is_some()
                }
                _ => false,
            };
            if !same_window || !contains(active.bounds, point) {
                tip.hide();
                shown = None;
                reset(
                    &mut last_point,
                    &mut last_window,
                    &mut still_since,
                    &mut triggered,
                );
            }
            thread::sleep(POLL_INTERVAL);
            continue;
        }

        let Some(root) = root else {
            reset(
                &mut last_point,
                &mut last_window,
                &mut still_since,
                &mut triggered,
            );
            thread::sleep(POLL_INTERVAL);
            continue;
        };
        let overlay_info = if root.class == RootClass::Overlay {
            match overlay_tooltip_at(root.raw, point, overlay_hover) {
                Some(info) => Some(info),
                None => {
                    // Cursor is over the overlay but not over a tab that has
                    // a tooltip (empty strip, controls, or an untruncated tab).
                    reset(
                        &mut last_point,
                        &mut last_window,
                        &mut still_since,
                        &mut triggered,
                    );
                    thread::sleep(POLL_INTERVAL);
                    continue;
                }
            }
        } else if !top_strip(point, root.rect, root.raw) {
            reset(
                &mut last_point,
                &mut last_window,
                &mut still_since,
                &mut triggered,
            );
            thread::sleep(POLL_INTERVAL);
            continue;
        } else {
            None
        };

        let moved =
            last_point.is_none_or(|previous| previous.x != point.x || previous.y != point.y);
        if moved || last_window != root.raw {
            last_point = Some(point);
            last_window = root.raw;
            still_since = Some(Instant::now());
            triggered = false;
        } else if !triggered && still_since.is_some_and(|start| start.elapsed() >= HOVER_DELAY) {
            triggered = true;
            if let Some(info) = overlay_info {
                let anchor_x = info.bounds.x + info.bounds.w / 2;
                let anchor_y = info.bounds.bottom() + 8;
                tip.show(&info.text, anchor_x, anchor_y);
                tracing::debug!(
                    window = %info.window,
                    index = info.tab_index,
                    text = %info.text,
                    "showing overlay tab tooltip"
                );
                shown = Some(ShownTip {
                    source: TipSource::Overlay(info.overlay),
                    bounds: info.bounds,
                });
                thread::sleep(POLL_INTERVAL);
                continue;
            }
            let Some(window) = WindowHandle::new(root.raw) else {
                continue;
            };
            let has_aliases = {
                let cache = tab_index
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                cache.entries().iter().any(|entry| entry.alias.is_some())
            };
            if !has_aliases {
                continue;
            }
            // Reconcile live aliases with the current tabs on the worker and
            // fetch the tab rectangles needed for hit testing.
            if let Err(error) = refresh_index(client.as_ref(), tab_index) {
                tracing::debug!(%error, "alias tooltip: refresh failed");
                continue;
            }
            let bounds = match client.tab_bounds(window) {
                Ok(bounds) => bounds,
                Err(error) => {
                    tracing::debug!(%error, "alias tooltip: tab bounds failed");
                    continue;
                }
            };
            let Some(hit) = bounds.iter().find(|entry| contains(entry.bounds, point)) else {
                continue;
            };
            let alias = {
                let cache = tab_index
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                cache
                    .entries()
                    .iter()
                    .find(|entry| entry.window == window && entry.tab_index == hit.slot.index)
                    .and_then(|entry| entry.alias.clone())
            };
            if let Some(alias) = alias {
                let anchor_x = hit.bounds.x + hit.bounds.w / 2;
                let anchor_y = hit.bounds.bottom() + 8;
                tip.show(&alias, anchor_x, anchor_y);
                tracing::debug!(
                    window = %window,
                    index = hit.slot.index,
                    alias = %alias,
                    "showing alias tooltip"
                );
                shown = Some(ShownTip {
                    source: TipSource::Explorer(window.get()),
                    bounds: hit.bounds,
                });
            }
        }

        thread::sleep(POLL_INTERVAL);
    }
    tip.hide();
}

fn overlay_tooltip_at(
    overlay_raw: isize,
    point: POINT,
    registry: &OverlayHoverRegistry,
) -> Option<OverlayHoverInfo> {
    let map = registry
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let info = map.get(&overlay_raw)?.clone();
    if contains(info.bounds, point) {
        Some(info)
    } else {
        None
    }
}

fn reset(
    last_point: &mut Option<POINT>,
    last_window: &mut isize,
    still_since: &mut Option<Instant>,
    triggered: &mut bool,
) {
    *last_point = None;
    *last_window = 0;
    *still_since = None;
    *triggered = false;
}

/// Top-level Explorer or overlay window under `point`, with its screen rectangle.
fn root_at(point: POINT) -> Option<RootWindow> {
    // SAFETY: WindowFromPoint accepts any screen point and returns a weak handle.
    let hit = unsafe { WindowFromPoint(point) };
    if hit.0.is_null() {
        return None;
    }
    // SAFETY: resolves the root ancestor of a window handle.
    let root = unsafe { GetAncestor(hit, GA_ROOT) };
    if root.0.is_null() {
        return None;
    }
    let mut class = [0u16; 64];
    // SAFETY: writes at most `class.len()` UTF-16 units and returns the length.
    let length = unsafe { GetClassNameW(root, &mut class) };
    if length <= 0 {
        return None;
    }
    let class = match &class[..length as usize] {
        raw if raw.iter().copied().eq("CabinetWClass".encode_utf16()) => RootClass::Explorer,
        raw if raw.iter().copied().eq("WxpTabOverlay".encode_utf16()) => RootClass::Overlay,
        _ => return None,
    };
    let mut rect = RECT::default();
    // SAFETY: valid window handle and out pointer.
    if unsafe { GetWindowRect(root, &mut rect) }.is_err() {
        return None;
    }
    Some(RootWindow {
        raw: win::raw(root),
        class,
        rect,
    })
}

/// Restricts hover lookups to the top band of the Explorer window where the
/// tab strip and title bar live, scaled for the window's DPI.
fn top_strip(point: POINT, rect: RECT, raw_window: isize) -> bool {
    if point.x < rect.left || point.x >= rect.right || point.y < rect.top || point.y >= rect.bottom
    {
        return false;
    }
    // SAFETY: `raw_window` was just resolved as a live top-level Explorer window.
    let dpi = unsafe { GetDpiForWindow(win::hwnd(raw_window)) }.max(96);
    let height = (rect.bottom - rect.top).max(1) as u64;
    // Title bar plus tab strip is ~40 DIP at 100%; 90 DIP covers high DPI and
    // leaves the content area (file list) outside the hover lookups.
    let band = ((90u64 * u64::from(dpi)) / 96).min(height) as i32;
    point.y - rect.top <= band
}

fn contains(bounds: PixelRect, point: POINT) -> bool {
    point.x >= bounds.x
        && point.x < bounds.right()
        && point.y >= bounds.y
        && point.y < bounds.bottom()
}
