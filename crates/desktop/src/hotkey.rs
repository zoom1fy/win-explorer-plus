//! Win32 glue for the configurable global hotkey.
//!
//! Maps the platform-independent [`Hotkey`] model from `wxp-core` to virtual-key
//! codes, reads held modifiers for the settings capture UI and wraps
//! `RegisterHotKey`/`UnregisterHotKey`.

use windows::Win32::Foundation::HWND;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetKeyState, MOD_ALT, MOD_CONTROL, MOD_NOREPEAT, MOD_SHIFT, MOD_WIN, RegisterHotKey,
    UnregisterHotKey, VIRTUAL_KEY, VK_BACK, VK_CONTROL, VK_DELETE, VK_DOWN, VK_END, VK_HOME,
    VK_INSERT, VK_LCONTROL, VK_LEFT, VK_LMENU, VK_LSHIFT, VK_LWIN, VK_MENU, VK_NEXT, VK_PRIOR,
    VK_RCONTROL, VK_RETURN, VK_RIGHT, VK_RMENU, VK_RSHIFT, VK_RWIN, VK_SHIFT, VK_SPACE, VK_TAB,
    VK_UP,
};
use wxp_core::{Hotkey, HotkeyKey};

/// Modifier state sampled from the keyboard for a `WM_KEYDOWN` event.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct HeldModifiers {
    pub(crate) ctrl: bool,
    pub(crate) alt: bool,
    pub(crate) shift: bool,
    pub(crate) win: bool,
}

/// Reads currently pressed modifier keys on this thread's input queue.
pub(crate) fn held_modifiers() -> HeldModifiers {
    // SAFETY: GetKeyState reads this thread's keyboard state; no pointers involved.
    unsafe {
        HeldModifiers {
            ctrl: GetKeyState(i32::from(VK_CONTROL.0)) < 0,
            alt: GetKeyState(i32::from(VK_MENU.0)) < 0,
            shift: GetKeyState(i32::from(VK_SHIFT.0)) < 0,
            win: GetKeyState(i32::from(VK_LWIN.0)) < 0 || GetKeyState(i32::from(VK_RWIN.0)) < 0,
        }
    }
}

/// Returns whether `vk` is a modifier key that should not finish hotkey capture.
pub(crate) fn is_modifier_vk(vk: u32) -> bool {
    let modifier = |key: VIRTUAL_KEY| vk == u32::from(key.0);
    modifier(VK_CONTROL)
        || modifier(VK_SHIFT)
        || modifier(VK_MENU)
        || modifier(VK_LWIN)
        || modifier(VK_RWIN)
        || modifier(VK_LCONTROL)
        || modifier(VK_RCONTROL)
        || modifier(VK_LSHIFT)
        || modifier(VK_RSHIFT)
        || modifier(VK_LMENU)
        || modifier(VK_RMENU)
}

/// Maps a virtual-key code to the canonical hotkey key name.
pub(crate) fn key_from_vk(vk: u32) -> Option<HotkeyKey> {
    let name = match vk {
        0x41..=0x5A | 0x30..=0x39 => char::from_u32(vk)?.to_string(),
        0x70..=0x87 => format!("F{}", vk - 0x70 + 1),
        _ if vk == u32::from(VK_SPACE.0) => "Space".to_owned(),
        _ if vk == u32::from(VK_TAB.0) => "Tab".to_owned(),
        _ if vk == u32::from(VK_RETURN.0) => "Enter".to_owned(),
        _ if vk == u32::from(VK_BACK.0) => "Backspace".to_owned(),
        _ if vk == u32::from(VK_INSERT.0) => "Insert".to_owned(),
        _ if vk == u32::from(VK_DELETE.0) => "Delete".to_owned(),
        _ if vk == u32::from(VK_HOME.0) => "Home".to_owned(),
        _ if vk == u32::from(VK_END.0) => "End".to_owned(),
        _ if vk == u32::from(VK_PRIOR.0) => "PageUp".to_owned(),
        _ if vk == u32::from(VK_NEXT.0) => "PageDown".to_owned(),
        _ if vk == u32::from(VK_UP.0) => "Up".to_owned(),
        _ if vk == u32::from(VK_DOWN.0) => "Down".to_owned(),
        _ if vk == u32::from(VK_LEFT.0) => "Left".to_owned(),
        _ if vk == u32::from(VK_RIGHT.0) => "Right".to_owned(),
        _ => return None,
    };
    HotkeyKey::parse(&name)
}

/// Maps a validated hotkey key name to its virtual-key code.
pub(crate) fn vk_from_key(key: &HotkeyKey) -> Option<u32> {
    let name = key.as_str();
    let bytes = name.as_bytes();
    if bytes.len() == 1 && bytes[0].is_ascii_alphanumeric() {
        return Some(u32::from(bytes[0]));
    }
    if let Some(rest) = name.strip_prefix('F') {
        if let Ok(number) = rest.parse::<u8>() {
            if (1..=24).contains(&number) {
                return Some(0x70 + u32::from(number) - 1);
            }
        }
    }
    let vk = match name {
        "Space" => VK_SPACE.0,
        "Tab" => VK_TAB.0,
        "Enter" => VK_RETURN.0,
        "Backspace" => VK_BACK.0,
        "Insert" => VK_INSERT.0,
        "Delete" => VK_DELETE.0,
        "Home" => VK_HOME.0,
        "End" => VK_END.0,
        "PageUp" => VK_PRIOR.0,
        "PageDown" => VK_NEXT.0,
        "Up" => VK_UP.0,
        "Down" => VK_DOWN.0,
        "Left" => VK_LEFT.0,
        "Right" => VK_RIGHT.0,
        _ => return None,
    };
    Some(u32::from(vk))
}

/// Registers `hotkey` on `hwnd` under `id`.
pub(crate) fn register(hwnd: HWND, id: i32, hotkey: &Hotkey) -> windows::core::Result<()> {
    let Some(vk) = vk_from_key(&hotkey.key) else {
        return Err(windows::core::Error::from(
            windows::Win32::Foundation::E_INVALIDARG,
        ));
    };
    let mut modifiers = MOD_NOREPEAT;
    if hotkey.ctrl {
        modifiers |= MOD_CONTROL;
    }
    if hotkey.alt {
        modifiers |= MOD_ALT;
    }
    if hotkey.shift {
        modifiers |= MOD_SHIFT;
    }
    if hotkey.win {
        modifiers |= MOD_WIN;
    }
    // SAFETY: registers a hotkey on our own live tray window with a static id.
    unsafe { RegisterHotKey(Some(hwnd), id, modifiers, vk) }
}

/// Releases a previously registered hotkey; failures are logged.
pub(crate) fn unregister(hwnd: HWND, id: i32) {
    // SAFETY: releases a hotkey previously registered on this window.
    if let Err(error) = unsafe { UnregisterHotKey(Some(hwnd), id) } {
        tracing::warn!(%error, "failed to unregister global hotkey");
    }
}

/// Human-readable conflict message shared by startup notifications and the
/// settings error dialog.
pub(crate) fn conflict_message(hotkey: &Hotkey) -> String {
    format!(
        "{hotkey} is already in use by another application. Choose another shortcut in Settings."
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn supported_keys_round_trip_through_virtual_keys() {
        for name in [
            "A",
            "Z",
            "0",
            "9",
            "F1",
            "F12",
            "F24",
            "Space",
            "Tab",
            "Enter",
            "Backspace",
            "Insert",
            "Delete",
            "Home",
            "End",
            "PageUp",
            "PageDown",
            "Up",
            "Down",
            "Left",
            "Right",
        ] {
            let key = HotkeyKey::parse(name).expect("key");
            let vk = vk_from_key(&key).expect("virtual key");
            assert_eq!(key_from_vk(vk), Some(key), "{name}");
        }
        assert_eq!(key_from_vk(0x08), HotkeyKey::parse("Backspace"));
        assert_eq!(key_from_vk(0x7B), HotkeyKey::parse("F12"));
    }

    #[test]
    fn unsupported_virtual_keys_are_rejected() {
        assert!(key_from_vk(0x10).is_none()); // Shift itself
        assert!(key_from_vk(0x6F).is_none()); // numpad divide / unmapped
    }

    #[test]
    fn modifier_keys_are_detected() {
        for vk in [
            0x11, 0x10, 0x12, 0x5B, 0x5C, 0xA2, 0xA3, 0xA0, 0xA1, 0xA4, 0xA5,
        ] {
            assert!(is_modifier_vk(vk), "{vk:#x}");
        }
        assert!(!is_modifier_vk(u32::from(b'E')));
    }

    #[test]
    fn conflict_message_names_the_shortcut() {
        let message = conflict_message(&Hotkey::default());
        assert!(message.contains("Ctrl+Shift+E"));
        assert!(message.contains("already in use"));
    }
}
