//! Custom modal confirmation and alert dialogs.
//!
//! These replace native `MessageBoxW` dialogs with the same borderless
//! Direct2D/DirectWrite visual language as the settings window and palette:
//! DWM rounded backdrop, themed cards/buttons, hover/focus states and
//! keyboard support (`Tab`, `Space`, `Enter`, `Esc`). Each `show_*` call runs
//! a small modal message loop, disables its owner while open, and returns
//! the user's choice. A native message box is kept only as a failure fallback.

mod hit_test;
mod layout;
mod render;
mod state;
mod window;

use windows::Win32::Foundation::HWND;
use windows::Win32::UI::Input::KeyboardAndMouse::{EnableWindow, SetFocus};
use windows::Win32::UI::WindowsAndMessaging::{
    BringWindowToTop, DestroyWindow, DispatchMessageW, GetMessageW, IsWindow, MB_ICONERROR,
    MB_ICONQUESTION, MB_OK, MB_SETFOREGROUND, MB_TOPMOST, MB_YESNO, MSG, MessageBoxW,
    PostQuitMessage, SW_SHOW, SetForegroundWindow, TranslateMessage, WM_QUIT,
};
use windows::core::PCWSTR;

use crate::win;

use self::state::DialogState;

const DIALOG_CLASS: &str = "WxpMessageDialog";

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

#[cfg(test)]
mod tests {
    use windows::Win32::Foundation::RECT;
    use windows::Win32::UI::WindowsAndMessaging::{GetWindowRect, HTCAPTION, HTCLIENT};

    use super::layout::CLOSE_RECT;
    use super::*;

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
