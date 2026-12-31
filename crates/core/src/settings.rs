//! Application settings model.
//!
//! The settings live in `wxp-core` because they describe application policy
//! shared by every adapter (autosave, startup prompt, snapshot retention, global
//! hotkey and, later, alias rules and language). Persistence belongs to
//! `wxp-store`; this module is pure data with validation and clamping, testable
//! without I/O.

use std::fmt;

use serde::{Deserialize, Serialize};

/// Version of the persisted settings format.
pub const SETTINGS_SCHEMA: u32 = 2;

/// Preset choices for the autosave poll interval: 10 s, 30 s, 60 s and 5 min.
pub const AUTOSAVE_INTERVAL_OPTIONS_MS: [u64; 4] = [10_000, 30_000, 60_000, 300_000];
/// Fastest allowed autosave poll interval (10 seconds).
pub const MIN_POLL_INTERVAL_MS: u64 = AUTOSAVE_INTERVAL_OPTIONS_MS[0];
/// Upper bound for configurable intervals (five minutes).
pub const MAX_INTERVAL_MS: u64 = AUTOSAVE_INTERVAL_OPTIONS_MS[3];
/// Default number of recent snapshots kept in `<data dir>/sessions`.
pub const SESSION_HISTORY_LIMIT: usize = 5;
/// Minimum number of session snapshots kept in `sessions/`.
pub const MIN_SNAPSHOT_LIMIT: usize = 1;
/// Maximum number of session snapshots kept in `sessions/`.
pub const MAX_SNAPSHOT_LIMIT: usize = 20;

/// Snaps an arbitrary poll interval to the nearest preset choice.
pub fn normalize_autosave_interval_ms(value: u64) -> u64 {
    AUTOSAVE_INTERVAL_OPTIONS_MS
        .iter()
        .copied()
        .min_by_key(|option| option.abs_diff(value))
        .unwrap_or(MIN_POLL_INTERVAL_MS)
}

/// Application settings stored in `<data dir>/settings.json`.
///
/// Unknown fields are ignored and missing fields fall back to defaults, so the
/// file stays forward/backward compatible.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub schema: u32,
    pub autosave: AutosaveSettings,
    pub startup: StartupSettings,
    pub hotkey: Hotkey,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            schema: SETTINGS_SCHEMA,
            autosave: AutosaveSettings::default(),
            startup: StartupSettings::default(),
            hotkey: Hotkey::default(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct AutosaveSettings {
    /// Capture Explorer windows in the background and keep `session.json` fresh.
    pub enabled: bool,
    /// How often the monitor polls Explorer (milliseconds).
    pub poll_interval_ms: u64,
    /// How long the window set must stay unchanged before saving (milliseconds).
    pub debounce_ms: u64,
    /// How many recent snapshots are kept in `sessions/`.
    pub history_limit: usize,
}

impl Default for AutosaveSettings {
    fn default() -> Self {
        Self {
            enabled: true,
            poll_interval_ms: 30_000,
            debounce_ms: 500,
            history_limit: SESSION_HISTORY_LIMIT,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct StartupSettings {
    /// After a reboot, ask before restoring the session saved in the previous boot.
    pub prompt_restore: bool,
    /// Start in the tray without opening the settings window.
    pub start_minimized: bool,
}

impl Default for StartupSettings {
    fn default() -> Self {
        Self {
            prompt_restore: true,
            start_minimized: true,
        }
    }
}

/// A validated key name accepted by the global hotkey.
///
/// The canonical form is used for display and persisted in `settings.json`;
/// parsing is case-insensitive and accepts letters, digits, `F1`–`F24` and
/// common named keys.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct HotkeyKey(String);

impl HotkeyKey {
    /// Parses and normalizes a key name, returning `None` for unsupported keys.
    pub fn parse(input: &str) -> Option<Self> {
        let upper = input.trim().to_ascii_uppercase();
        if upper.is_empty() {
            return None;
        }
        let canonical = match upper.as_str() {
            "SPACE" => "Space",
            "TAB" => "Tab",
            "ENTER" => "Enter",
            "BACKSPACE" => "Backspace",
            "INSERT" => "Insert",
            "DELETE" => "Delete",
            "HOME" => "Home",
            "END" => "End",
            "PAGEUP" => "PageUp",
            "PAGEDOWN" => "PageDown",
            "UP" => "Up",
            "DOWN" => "Down",
            "LEFT" => "Left",
            "RIGHT" => "Right",
            _ => {
                let bytes = upper.as_bytes();
                if bytes.len() == 1 && (bytes[0].is_ascii_uppercase() || bytes[0].is_ascii_digit())
                {
                    return Some(Self(upper));
                }
                if let Some(rest) = upper.strip_prefix('F') {
                    if !rest.starts_with('0') {
                        if let Ok(number) = rest.parse::<u8>() {
                            if (1..=24).contains(&number) {
                                return Some(Self(format!("F{number}")));
                            }
                        }
                    }
                }
                return None;
            }
        };
        Some(Self(canonical.to_owned()))
    }

    /// Canonical key name (for example `E`, `F5` or `PageDown`).
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for HotkeyKey {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.0)
    }
}

/// Global hotkey that opens the command palette.
///
/// A hotkey needs at least one modifier (`ctrl`, `alt`, `shift` or `win`) so
/// plain typing is never captured globally. The default is `Ctrl+Shift+E`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Hotkey {
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
    pub win: bool,
    pub key: HotkeyKey,
}

impl Default for Hotkey {
    fn default() -> Self {
        Self {
            ctrl: true,
            alt: false,
            shift: true,
            win: false,
            key: HotkeyKey("E".to_owned()),
        }
    }
}

impl Hotkey {
    /// Builds a hotkey from modifiers and a validated key.
    ///
    /// Returns `None` when no modifier is selected.
    pub fn new(ctrl: bool, alt: bool, shift: bool, win: bool, key: HotkeyKey) -> Option<Self> {
        (ctrl || alt || shift || win).then_some(Self {
            ctrl,
            alt,
            shift,
            win,
            key,
        })
    }

    /// Returns a valid hotkey, falling back to the default for hand-edited or
    /// unsupported values.
    pub fn sanitized(self) -> Self {
        let Some(key) = HotkeyKey::parse(self.key.as_str()) else {
            return Self::default();
        };
        let has_modifier = self.ctrl || self.alt || self.shift || self.win;
        if !has_modifier {
            return Self::default();
        }
        Self { key, ..self }
    }
}

impl fmt::Display for Hotkey {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut first = true;
        for (enabled, label) in [
            (self.ctrl, "Ctrl"),
            (self.alt, "Alt"),
            (self.shift, "Shift"),
            (self.win, "Win"),
        ] {
            if enabled {
                if !first {
                    formatter.write_str("+")?;
                }
                formatter.write_str(label)?;
                first = false;
            }
        }
        if !first {
            formatter.write_str("+")?;
        }
        write!(formatter, "{}", self.key)
    }
}

impl Settings {
    /// Clamps hand-edited values to sane bounds.
    pub fn sanitized(self) -> Self {
        Self {
            schema: SETTINGS_SCHEMA,
            autosave: AutosaveSettings {
                enabled: self.autosave.enabled,
                poll_interval_ms: normalize_autosave_interval_ms(self.autosave.poll_interval_ms),
                debounce_ms: self.autosave.debounce_ms.min(MAX_INTERVAL_MS),
                history_limit: self
                    .autosave
                    .history_limit
                    .clamp(MIN_SNAPSHOT_LIMIT, MAX_SNAPSHOT_LIMIT),
            },
            startup: self.startup,
            hotkey: self.hotkey.sanitized(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_poll_interval_to_the_preset_choices() {
        for option in AUTOSAVE_INTERVAL_OPTIONS_MS {
            assert_eq!(normalize_autosave_interval_ms(option), option);
        }
        assert_eq!(normalize_autosave_interval_ms(0), 10_000);
        assert_eq!(normalize_autosave_interval_ms(1_000), 10_000);
        assert_eq!(normalize_autosave_interval_ms(25_000), 30_000);
        assert_eq!(normalize_autosave_interval_ms(90_000), 60_000);
        assert_eq!(normalize_autosave_interval_ms(1_000_000), 300_000);
    }

    #[test]
    fn sanitized_clamps_values_and_restores_the_current_schema() {
        let settings = Settings {
            schema: 0,
            autosave: AutosaveSettings {
                enabled: false,
                poll_interval_ms: 1,
                debounce_ms: 999_999,
                history_limit: 999,
            },
            startup: StartupSettings {
                prompt_restore: false,
                start_minimized: false,
            },
            hotkey: Hotkey {
                ctrl: true,
                alt: false,
                shift: false,
                win: false,
                key: HotkeyKey("k".to_owned()),
            },
        };
        let sanitized = settings.sanitized();
        assert_eq!(sanitized.schema, SETTINGS_SCHEMA);
        assert!(!sanitized.autosave.enabled);
        assert_eq!(sanitized.autosave.poll_interval_ms, MIN_POLL_INTERVAL_MS);
        assert_eq!(sanitized.autosave.debounce_ms, MAX_INTERVAL_MS);
        assert_eq!(sanitized.autosave.history_limit, MAX_SNAPSHOT_LIMIT);
        assert!(!sanitized.startup.prompt_restore);
        assert!(!sanitized.startup.start_minimized);
        assert_eq!(sanitized.hotkey.to_string(), "Ctrl+K");
    }

    #[test]
    fn hotkey_keys_normalize_and_reject_unknown_names() {
        for (input, expected) in [
            ("e", "E"),
            (" f5 ", "F5"),
            ("space", "Space"),
            ("pagedown", "PageDown"),
            ("f24", "F24"),
            ("0", "0"),
        ] {
            let key = HotkeyKey::parse(input).expect("supported key");
            assert_eq!(key.as_str(), expected);
        }
        for invalid in ["", "F0", "F25", "F01", "Escape", "!", "ab", "Ctrl"] {
            assert!(HotkeyKey::parse(invalid).is_none(), "{invalid}");
        }
    }

    #[test]
    fn hotkey_formats_modifiers_and_sanitizes_invalid_values() {
        assert_eq!(Hotkey::default().to_string(), "Ctrl+Shift+E");
        let custom = Hotkey::new(
            true,
            true,
            false,
            true,
            HotkeyKey::parse("left").expect("key"),
        )
        .expect("hotkey");
        assert_eq!(custom.to_string(), "Ctrl+Alt+Win+Left");
        assert!(
            Hotkey::new(
                false,
                false,
                false,
                false,
                HotkeyKey::parse("K").expect("key")
            )
            .is_none()
        );

        let no_modifier = Hotkey {
            ctrl: false,
            alt: false,
            shift: false,
            win: false,
            key: HotkeyKey("K".to_owned()),
        };
        assert_eq!(no_modifier.sanitized(), Hotkey::default());
        let unknown = Hotkey {
            ctrl: true,
            alt: false,
            shift: false,
            win: false,
            key: HotkeyKey("Bogus".to_owned()),
        };
        assert_eq!(unknown.sanitized(), Hotkey::default());
    }
}
