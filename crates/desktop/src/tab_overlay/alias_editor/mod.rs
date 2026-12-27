//! Inline alias editor buffer, popup state and input handling.

mod render;

use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Direct2D::{ID2D1HwndRenderTarget, ID2D1SolidColorBrush};
use windows::Win32::Graphics::DirectWrite::IDWriteTextFormat;
use windows::Win32::Graphics::Gdi::InvalidateRect;
use windows::Win32::UI::WindowsAndMessaging::{DestroyWindow, IsWindow, KillTimer};
use wxp_core::{DomainError, Location, MAX_ALIAS_CHARS, PixelRect, WindowHandle, validate_alias};

const EDITOR_PLACEHOLDER: &str = "Alias (empty clears)";
pub(super) const EDITOR_CARET_BLINK_MS: u32 = 530;
pub(super) const EDITOR_CARET_TIMER_ID: usize = 1;

/// Inline alias editing buffer. Input is appended at the end and capped at
/// `MAX_ALIAS_CHARS`; control characters are rejected as they are typed.
#[derive(Debug, Default, PartialEq, Eq)]
pub(super) struct AliasEditBuffer {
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
    pub(super) fn commit(&self) -> Result<Option<String>, DomainError> {
        let trimmed = self.text.trim();
        if trimmed.is_empty() {
            Ok(None)
        } else {
            validate_alias(trimmed).map(Some)
        }
    }
}

pub(super) enum EditorOutcome {
    Cancel,
    Save(Option<String>),
}

/// Everything needed to create a temporary inline alias editor for one tab.
pub(super) struct AliasEditorSpec {
    pub(super) overlay_hwnd: isize,
    pub(super) window: WindowHandle,
    pub(super) target: HWND,
    pub(super) target_raw: isize,
    pub(super) tab_index: u32,
    pub(super) location: Location,
    pub(super) initial_alias: String,
    pub(super) scale: f32,
    pub(super) dark: bool,
    pub(super) accent: (f32, f32, f32),
    pub(super) placed: PixelRect,
}

/// A small topmost popup that temporarily takes keyboard focus to edit a tab
/// alias in place. It is the only overlay-related window that activates; its
/// D2D surface and input handling live on the overlay thread.
pub(super) struct AliasEditor {
    pub(super) hwnd: HWND,
    pub(super) overlay_hwnd: isize,
    pub(super) window: WindowHandle,
    pub(super) target: HWND,
    pub(super) target_raw: isize,
    pub(super) tab_index: u32,
    pub(super) location: Location,
    pub(super) buffer: AliasEditBuffer,
    pub(super) pending_high: Option<u16>,
    pub(super) focus_acquired: bool,
    pub(super) focus_lost: bool,
    pub(super) caret_visible: bool,
    pub(super) caret_timer: bool,
    pub(super) scale: f32,
    pub(super) dark: bool,
    pub(super) accent: (f32, f32, f32),
    pub(super) placed: Option<PixelRect>,
    pub(super) target_size: (u32, u32),
    pub(super) text_format: Option<IDWriteTextFormat>,
    pub(super) render_target: Option<ID2D1HwndRenderTarget>,
    pub(super) brush: Option<ID2D1SolidColorBrush>,
}

impl AliasEditor {
    pub(super) fn new(hwnd: HWND, spec: AliasEditorSpec) -> Self {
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

    pub(super) fn invalidate(&self) {
        // SAFETY: repaints our own live editor window.
        let _ = unsafe { InvalidateRect(Some(self.hwnd), None, false) };
    }

    /// Feeds one UTF-16 code unit from WM_CHAR, combining surrogate pairs so
    /// non-BMP characters are accepted as a single `char`.
    pub(super) fn push_utf16(&mut self, unit: u16) -> bool {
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

    pub(super) fn backspace(&mut self) -> bool {
        self.pending_high = None;
        self.buffer.backspace()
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

#[cfg(test)]
mod tests {
    use super::*;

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
}
