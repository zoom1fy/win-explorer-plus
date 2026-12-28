//! Window procedure of the hidden tray window.

use super::actions::{NotifyPayload, SavePresetCandidates};
use super::*;

/// Window procedure of the hidden tray window.
///
/// # Safety
/// Called by Windows with a valid window handle.
pub unsafe extern "system" fn tray_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    // SAFETY: reads the App pointer stored by main after creating the window.
    let app_ptr = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *mut App;
    if app_ptr.is_null() {
        // SAFETY: default handling before the App pointer is installed or after it is cleared.
        return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) };
    }
    // SAFETY: `app_ptr` is the live Box<App> owned by main for the duration of the message loop.
    let app = unsafe { &mut *app_ptr };

    match msg {
        WM_APP_TRAY => {
            let event = (lparam.0 & 0xFFFF) as u32;
            if event == WM_RBUTTONUP || event == WM_CONTEXTMENU {
                app.show_menu();
            } else if event == WM_LBUTTONUP {
                app.open_settings();
            }
            LRESULT(0)
        }
        WM_APP_STATUS => {
            app.refresh_tooltip();
            LRESULT(0)
        }
        WM_APP_NOTIFY => {
            // SAFETY: lParam is the pointer produced by `Box::into_raw(NotifyPayload::post)`.
            let payload = unsafe { Box::from_raw(lparam.0 as *mut NotifyPayload) };
            app.tray
                .notify(&payload.title, &payload.text, payload.warning);
            LRESULT(0)
        }
        WM_APP_RESTORE_PROGRESS => {
            // SAFETY: lParam is the pointer produced by `Box::into_raw(RestoreProgressEvent::post)`.
            let event = unsafe { Box::from_raw(lparam.0 as *mut RestoreProgressEvent) };
            app.apply_restore_progress(*event);
            LRESULT(0)
        }
        WM_APP_SAVE_PRESET_CANDIDATES => {
            // SAFETY: lParam is the pointer produced by `Box::into_raw(SavePresetCandidates::post)`.
            let payload = unsafe { Box::from_raw(lparam.0 as *mut SavePresetCandidates) };
            app.finish_save_preset_gather(*payload);
            LRESULT(0)
        }
        WM_APP_UPDATE => {
            // SAFETY: lParam is the pointer produced by `Box::into_raw(UpdateEvent::post)`.
            let event = unsafe { Box::from_raw(lparam.0 as *mut UpdateEvent) };
            app.apply_update_event(*event);
            LRESULT(0)
        }
        WM_APP_PROMPT_RESTORE => {
            app.maybe_prompt_restore();
            LRESULT(0)
        }
        m if m == app.show_settings_message => {
            app.open_settings();
            LRESULT(0)
        }
        WM_HOTKEY => {
            if wparam.0 == HOTKEY_ID as usize {
                app.toggle_palette();
            }
            LRESULT(0)
        }
        WM_CLOSE => {
            app.close_restore_progress();
            app.close_settings_window();
            app.shutdown();
            // SAFETY: destroys our tray window; WM_DESTROY posts WM_QUIT.
            let _ = unsafe { DestroyWindow(hwnd) };
            LRESULT(0)
        }
        WM_DESTROY => {
            // SAFETY: asks the message loop in main to exit.
            unsafe { PostQuitMessage(0) };
            LRESULT(0)
        }
        // SAFETY: default handling for all other messages.
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}
