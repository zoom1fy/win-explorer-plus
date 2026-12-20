use std::ffi::c_void;
use std::mem::size_of;
use std::path::Path;

use windows::Win32::Foundation::{CloseHandle, HWND, LPARAM, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    EnumDisplayMonitors, GetMonitorInfoW, HDC, HMONITOR, MONITOR_DEFAULTTONEAREST, MONITORINFOEXW,
    MonitorFromWindow,
};
use windows::Win32::System::Threading::{
    OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
};
use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
use windows::Win32::UI::Shell::{
    SHGSI_FLAGS, SHGSI_ICON, SHGSI_LARGEICON, SHGSI_SMALLICON, SHGetStockIconInfo, SHSTOCKICONINFO,
    SIID_FOLDER,
};
use windows::Win32::UI::WindowsAndMessaging::{
    DestroyIcon, EnumWindows, GetClassNameW, GetWindowPlacement, GetWindowRect, GetWindowTextW,
    GetWindowThreadProcessId, HICON, ICON_BIG, ICON_SMALL, IsIconic, IsWindow, IsWindowVisible,
    SW_MAXIMIZE, SW_MINIMIZE, SW_SHOWMAXIMIZED, SW_SHOWMINIMIZED, SW_SHOWMINNOACTIVE,
    SW_SHOWNOACTIVATE, SWP_NOACTIVATE, SWP_NOZORDER, SendMessageW, SetForegroundWindow,
    SetWindowPos, ShowWindow, WINDOWPLACEMENT, WM_SETICON,
};
use windows::core::{BOOL, PWSTR};
use wxp_core::{Environment, ExplorerError, MonitorId, MonitorInfo, PixelRect, Placement};

const CABINET_CLASS: &str = "CabinetWClass";
const EXPLORER_EXE: &str = "explorer.exe";
/// `MONITORINFOF_PRIMARY` from `winuser.h`.
const MONITORINFOF_PRIMARY: u32 = 1;

fn hwnd(handle: isize) -> HWND {
    HWND(handle as *mut c_void)
}

pub(crate) fn is_window(handle: isize) -> bool {
    // SAFETY: `IsWindow` accepts any handle and returns FALSE for invalid ones.
    unsafe { IsWindow(Some(hwnd(handle))).as_bool() }
}

pub(crate) fn is_minimized(handle: isize) -> bool {
    // SAFETY: `IsIconic` accepts any handle and returns FALSE for invalid ones.
    unsafe { IsIconic(hwnd(handle)).as_bool() }
}

/// Restores a minimized window without activating it.
///
/// Minimized Explorer windows do not expose their XAML tab strip to UI
/// Automation, so tab actions temporarily restore them first.
pub(crate) fn restore_without_activation(handle: isize) {
    // SAFETY: `ShowWindow` on a live window; SW_SHOWNOACTIVATE restores minimized
    // windows without changing the foreground window.
    unsafe {
        let _ = ShowWindow(hwnd(handle), SW_SHOWNOACTIVATE);
    }
}

pub(crate) fn window_title(handle: isize) -> String {
    let window = hwnd(handle);
    let mut buffer = [0u16; 512];
    // SAFETY: `buffer` is a valid writable slice; an invalid handle returns zero.
    let length = unsafe { GetWindowTextW(window, &mut buffer) };
    if length <= 0 {
        return String::new();
    }
    String::from_utf16_lossy(&buffer[..length as usize])
}

pub(crate) fn is_visible(handle: isize) -> bool {
    // SAFETY: `IsWindowVisible` only reads the window state.
    unsafe { IsWindowVisible(hwnd(handle)).as_bool() }
}

pub(crate) fn window_rect(handle: isize) -> Option<PixelRect> {
    let mut rect = RECT::default();
    // SAFETY: `rect` is a valid out pointer.
    unsafe { GetWindowRect(hwnd(handle), &mut rect) }.ok()?;
    PixelRect::new(
        rect.left,
        rect.top,
        rect.right - rect.left,
        rect.bottom - rect.top,
    )
    .ok()
}

fn window_placement(handle: isize) -> Option<WINDOWPLACEMENT> {
    let mut placement = WINDOWPLACEMENT {
        length: size_of::<WINDOWPLACEMENT>() as u32,
        ..WINDOWPLACEMENT::default()
    };
    // SAFETY: `placement.length` is set and the pointer is valid.
    unsafe { GetWindowPlacement(hwnd(handle), &mut placement) }.ok()?;
    Some(placement)
}

pub(crate) fn placement(handle: isize) -> Placement {
    match window_placement(handle).map(|placement| placement.showCmd) {
        Some(command) if command == SW_SHOWMAXIMIZED.0 as u32 => Placement::Maximized,
        Some(command)
            if command == SW_SHOWMINIMIZED.0 as u32 || command == SW_SHOWMINNOACTIVE.0 as u32 =>
        {
            Placement::Minimized
        }
        _ => Placement::Normal,
    }
}

/// Restored (normal) bounds of a window, useful for minimized windows whose
/// current rectangle is off-screen.
pub(crate) fn normal_bounds(handle: isize) -> Option<PixelRect> {
    let placement = window_placement(handle)?;
    let rect = placement.rcNormalPosition;
    PixelRect::new(
        rect.left,
        rect.top,
        rect.right - rect.left,
        rect.bottom - rect.top,
    )
    .ok()
}

pub(crate) fn set_bounds(
    handle: isize,
    rect: PixelRect,
    placement: Placement,
) -> Result<(), ExplorerError> {
    let window = hwnd(handle);
    // SAFETY: `handle` is a live Explorer window; coordinates are physical pixels.
    unsafe {
        match placement {
            Placement::Normal => {
                // Make sure the window is visible and not left minimized by the
                // launch state, without activating it.
                let _ = ShowWindow(window, SW_SHOWNOACTIVATE);
                SetWindowPos(
                    window,
                    None,
                    rect.x,
                    rect.y,
                    rect.w,
                    rect.h,
                    SWP_NOZORDER | SWP_NOACTIVATE,
                )
                .map_err(|error| ExplorerError::com("SetWindowPos", error.code().0))?;
            }
            Placement::Maximized => {
                SetWindowPos(
                    window,
                    None,
                    rect.x,
                    rect.y,
                    rect.w,
                    rect.h,
                    SWP_NOZORDER | SWP_NOACTIVATE,
                )
                .map_err(|error| ExplorerError::com("SetWindowPos", error.code().0))?;
                let _ = ShowWindow(window, SW_MAXIMIZE);
            }
            Placement::Minimized => {
                let _ = ShowWindow(window, SW_MINIMIZE);
            }
        }
    }
    Ok(())
}

/// Owned stock folder icons temporarily assigned to fresh Explorer windows
/// while their process is still initializing its own icons.
pub(crate) struct WindowIcons {
    small: HICON,
    large: HICON,
}

impl WindowIcons {
    /// Loads small and large stock folder icons, or returns `None` if either
    /// is unavailable.
    pub(crate) fn load_folder() -> Option<Self> {
        let small = stock_folder_icon(SHGSI_SMALLICON);
        let large = stock_folder_icon(SHGSI_LARGEICON);
        match (small, large) {
            (Some(small), Some(large)) => Some(Self { small, large }),
            (Some(small), None) => {
                // SAFETY: `small` was returned by SHGetStockIconInfo and is not
                // used anywhere else.
                let _ = unsafe { DestroyIcon(small) };
                None
            }
            (None, Some(large)) => {
                // SAFETY: `large` was returned by SHGetStockIconInfo and is not
                // used anywhere else.
                let _ = unsafe { DestroyIcon(large) };
                None
            }
            (None, None) => None,
        }
    }

    /// Places the folder icons on `handle` immediately so taskbar/Alt+Tab do
    /// not display a blank icon while Explorer loads its own one.
    pub(crate) fn apply_to(&self, handle: isize) {
        let window = hwnd(handle);
        // SAFETY: `window` is a live Explorer window checked by the caller and
        // both icon handles stay alive for the lifetime of this value.
        unsafe {
            SendMessageW(
                window,
                WM_SETICON,
                Some(WPARAM(ICON_SMALL as usize)),
                Some(LPARAM(self.small.0 as isize)),
            );
            SendMessageW(
                window,
                WM_SETICON,
                Some(WPARAM(ICON_BIG as usize)),
                Some(LPARAM(self.large.0 as isize)),
            );
        }
    }
}

impl Drop for WindowIcons {
    fn drop(&mut self) {
        // SAFETY: both icons were returned by SHGetStockIconInfo and are owned
        // by this value; they are destroyed exactly once.
        unsafe {
            let _ = DestroyIcon(self.small);
            let _ = DestroyIcon(self.large);
        }
    }
}

fn stock_folder_icon(flags: SHGSI_FLAGS) -> Option<HICON> {
    let mut info = SHSTOCKICONINFO {
        cbSize: size_of::<SHSTOCKICONINFO>() as u32,
        ..SHSTOCKICONINFO::default()
    };
    // SAFETY: `info` is initialized with its size and receives an owned icon
    // handle from the shell stock icon store.
    unsafe { SHGetStockIconInfo(SIID_FOLDER, SHGSI_ICON | flags, &mut info) }.ok()?;
    (!info.hIcon.0.is_null()).then_some(info.hIcon)
}

pub(crate) fn focus(handle: isize) -> Result<(), ExplorerError> {
    if !is_window(handle) {
        return Err(ExplorerError::WindowGone);
    }
    // SAFETY: the handle was checked above. Focus stealing prevention may make
    // this a no-op, which is acceptable: focusing is cosmetic.
    unsafe {
        let _ = SetForegroundWindow(hwnd(handle));
    }
    Ok(())
}

/// Top-level Explorer windows (`CabinetWClass` owned by `explorer.exe`).
pub(crate) fn enum_explorer_windows() -> Vec<isize> {
    // SAFETY: `lparam` points to a `Vec<isize>` that outlives the EnumWindows call.
    unsafe extern "system" fn callback(window: HWND, lparam: LPARAM) -> BOOL {
        let handles = unsafe { &mut *(lparam.0 as *mut Vec<isize>) };
        if is_explorer_frame(window) {
            handles.push(window.0 as isize);
        }
        BOOL(1)
    }

    let mut handles = Vec::new();
    // SAFETY: the callback only dereferences `lparam` as described above.
    unsafe {
        let _ = EnumWindows(
            Some(callback),
            LPARAM(&mut handles as *mut Vec<isize> as isize),
        );
    }
    handles
}

fn class_name(window: HWND) -> String {
    let mut buffer = [0u16; 64];
    // SAFETY: `buffer` is a valid writable slice.
    let length = unsafe { GetClassNameW(window, &mut buffer) };
    if length <= 0 {
        return String::new();
    }
    String::from_utf16_lossy(&buffer[..length as usize])
}

fn is_explorer_frame(window: HWND) -> bool {
    if class_name(window) != CABINET_CLASS {
        return false;
    }
    let mut process_id = 0u32;
    // SAFETY: `process_id` is a valid out pointer.
    unsafe {
        GetWindowThreadProcessId(window, Some(&mut process_id));
    }
    if process_id == 0 {
        return false;
    }
    process_image_name(process_id).is_some_and(|name| name.eq_ignore_ascii_case(EXPLORER_EXE))
}

fn process_image_name(process_id: u32) -> Option<String> {
    // SAFETY: `OpenProcess` returns an owned handle that is closed below.
    let process =
        unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, process_id) }.ok()?;
    let mut buffer = [0u16; 1024];
    let mut length = buffer.len() as u32;
    // SAFETY: the buffer and length pointer are valid for the duration of the call.
    let result = unsafe {
        QueryFullProcessImageNameW(
            process,
            PROCESS_NAME_WIN32,
            PWSTR(buffer.as_mut_ptr()),
            &mut length,
        )
    };
    // SAFETY: `process` is an owned handle from `OpenProcess`.
    unsafe {
        let _ = CloseHandle(process);
    }
    result.ok()?;
    let path = String::from_utf16_lossy(&buffer[..length as usize]);
    Some(Path::new(&path).file_name()?.to_string_lossy().into_owned())
}

fn query_monitor(monitor: HMONITOR) -> Option<MonitorInfo> {
    let mut info = MONITORINFOEXW::default();
    info.monitorInfo.cbSize = size_of::<MONITORINFOEXW>() as u32;
    // SAFETY: `info` is initialized and `cbSize` matches `MONITORINFOEXW`.
    if !unsafe { GetMonitorInfoW(monitor, &mut info.monitorInfo) }.as_bool() {
        return None;
    }
    let device_length = info
        .szDevice
        .iter()
        .position(|&unit| unit == 0)
        .unwrap_or(info.szDevice.len());
    let id = MonitorId::new(String::from_utf16_lossy(&info.szDevice[..device_length]));
    let rect = info.monitorInfo.rcWork;
    let work_area = PixelRect::new(
        rect.left,
        rect.top,
        rect.right - rect.left,
        rect.bottom - rect.top,
    )
    .ok()?;

    let mut dpi_x = 96u32;
    let mut dpi_y = 96u32;
    // SAFETY: both out pointers are valid; a failure leaves the 96 DPI fallback.
    let _ = unsafe { GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dpi_x, &mut dpi_y) };

    Some(MonitorInfo {
        id,
        work_area,
        dpi: dpi_x.max(1),
        primary: (info.monitorInfo.dwFlags & MONITORINFOF_PRIMARY) != 0,
    })
}

pub(crate) fn monitor_id_for_window(handle: isize) -> Option<MonitorId> {
    // SAFETY: `MonitorFromWindow` returns a monitor handle or a fallback.
    let monitor = unsafe { MonitorFromWindow(hwnd(handle), MONITOR_DEFAULTTONEAREST) };
    query_monitor(monitor).map(|info| info.id)
}

pub(crate) fn environment() -> Environment {
    // SAFETY: `lparam` points to a `Vec<MonitorInfo>` that outlives the enumeration.
    unsafe extern "system" fn callback(
        monitor: HMONITOR,
        _hdc: HDC,
        _rect: *mut RECT,
        lparam: LPARAM,
    ) -> BOOL {
        let monitors = unsafe { &mut *(lparam.0 as *mut Vec<MonitorInfo>) };
        if let Some(info) = query_monitor(monitor) {
            monitors.push(info);
        }
        BOOL(1)
    }

    let mut monitors = Vec::new();
    // SAFETY: the callback only dereferences `lparam` as described above.
    unsafe {
        let _ = EnumDisplayMonitors(
            None,
            None,
            Some(callback),
            LPARAM(&mut monitors as *mut Vec<MonitorInfo> as isize),
        );
    }
    Environment { monitors }
}
