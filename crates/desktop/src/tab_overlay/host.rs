//! Win32 host integration: waitable timer, WinEvent hooks, DWM attributes and target helpers.

use std::ffi::c_void;
use std::mem::size_of;
use std::sync::atomic::Ordering;
use std::thread;
use std::time::Duration;

use windows::Win32::Foundation::{CloseHandle, HANDLE, HWND, LPARAM, WPARAM};
use windows::Win32::Graphics::Dwm::{
    DWMWA_BORDER_COLOR, DWMWA_CLOAKED, DWMWA_COLOR_NONE, DWMWA_TRANSITIONS_FORCEDISABLED,
    DWMWA_USE_IMMERSIVE_DARK_MODE, DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_DONOTROUND,
    DwmGetWindowAttribute, DwmSetWindowAttribute,
};
use windows::Win32::System::Threading::{
    CREATE_WAITABLE_TIMER_HIGH_RESOLUTION, CreateWaitableTimerExW, SetWaitableTimer,
    TIMER_ALL_ACCESS,
};
use windows::Win32::UI::Accessibility::{HWINEVENTHOOK, SetWinEventHook, UnhookWinEvent};
use windows::Win32::UI::WindowsAndMessaging::{
    CHILDID_SELF, EVENT_OBJECT_CLOAKED, EVENT_OBJECT_DESTROY, EVENT_OBJECT_HIDE,
    EVENT_OBJECT_LOCATIONCHANGE, EVENT_OBJECT_UNCLOAKED, EVENT_SYSTEM_FOREGROUND,
    EVENT_SYSTEM_MINIMIZEEND, EVENT_SYSTEM_MINIMIZESTART, GW_HWNDPREV, GetWindow, HWND_TOP,
    IsIconic, IsWindow, IsWindowVisible, MsgWaitForMultipleObjects, OBJID_WINDOW, PostMessageW,
    QS_ALLINPUT, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SetWindowPos, WINEVENT_OUTOFCONTEXT,
};
use windows::core::PCWSTR;
use wxp_core::WindowHandle;

use crate::palette::force_foreground;
use crate::win;

use super::window::WAKE_HWND;

pub(super) struct HiResTimer {
    handle: Option<HANDLE>,
}

impl HiResTimer {
    pub(super) fn new() -> Self {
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

    pub(super) fn sleep(&self, duration: Duration) {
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

pub(super) struct WindowHooks {
    hooks: Vec<HWINEVENTHOOK>,
}

impl WindowHooks {
    pub(super) fn install() -> Option<Self> {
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

/// A window on another virtual desktop is cloaked by DWM while still
/// reporting `IsWindowVisible == true`, so it must not produce an overlay on
/// the current desktop.
pub(super) fn is_cloaked(window: HWND) -> bool {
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

pub(super) fn target_is_overlayable(window: HWND) -> bool {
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

pub(super) fn disable_target_transitions(target: HWND) -> bool {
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

pub(super) fn restore_target_transitions(target: HWND) {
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

pub(super) fn apply_dwm_attributes(hwnd: HWND, dark: bool) {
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
pub(super) fn place_above_target(target: HWND, overlay: HWND) {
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

pub(super) fn restore_target_focus(target_raw: isize) {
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn overlay_allowed_rejects_cloaked_hidden_and_minimized_windows() {
        assert!(overlay_allowed(true, true, false, false));
        assert!(!overlay_allowed(false, true, false, false));
        assert!(!overlay_allowed(true, false, false, false));
        assert!(!overlay_allowed(true, true, true, false));
        assert!(!overlay_allowed(true, true, false, true));
    }
}
