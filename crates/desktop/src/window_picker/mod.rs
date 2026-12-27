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

mod hit_test;
mod layout;
mod render;
mod state;
#[cfg(test)]
mod test_support;
mod window;

use windows::Win32::Foundation::HWND;
use windows::Win32::UI::Input::KeyboardAndMouse::{EnableWindow, SetFocus};
use windows::Win32::UI::WindowsAndMessaging::{
    BringWindowToTop, DestroyWindow, DispatchMessageW, GetMessageW, IsWindow, MSG, PostQuitMessage,
    SW_SHOW, SetForegroundWindow, ShowWindow, TranslateMessage, WM_QUIT,
};
use wxp_core::{Explorer, ExplorerError, Placement, WindowHandle};

use crate::location_text::display_location;

use self::state::PickerState;

const PICKER_CLASS: &str = "WxpWindowPicker";
const PICKER_TITLE: &str = "Save window as preset";
const FALLBACK_TITLE: &str = "Explorer window";

/// One Explorer window offered by the picker.
///
/// `title`, `location` and `tab_count` are already cleaned for display; the
/// handle is what `PresetService::save_window` receives after confirmation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct WindowCandidate {
    pub(super) handle: WindowHandle,
    pub(super) title: String,
    pub(super) location: Option<String>,
    pub(super) tab_count: usize,
    pub(super) minimized: bool,
}

impl WindowCandidate {
    pub(super) fn new(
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
    pub(super) fn secondary_line(&self) -> String {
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

#[cfg(test)]
mod tests {
    use windows::Win32::UI::WindowsAndMessaging::{GetWindowRect, HTCAPTION, HTCLIENT};

    use windows::Win32::Foundation::RECT;

    use super::layout::CLOSE_RECT;
    use super::*;

    use super::test_support::candidate;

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
