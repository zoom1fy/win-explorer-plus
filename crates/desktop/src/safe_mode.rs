//! Launch-time safe mode for the experimental overlay features.
//!
//! Safe mode disables the tab-strip overlay and its hover tooltip while
//! keeping the tray, palette, sessions, presets and settings available. It can
//! be requested with `--safe-mode` or by setting `WXP_SAFE_MODE` to `1`,
//! `true`, `yes` or `on`.

use std::ffi::{OsStr, OsString};

/// Command-line flag that requests safe mode.
pub const ARG: &str = "--safe-mode";

/// Environment variable that requests safe mode.
pub const ENV_VAR: &str = "WXP_SAFE_MODE";

/// Returns `true` when safe mode is requested by command-line arguments or
/// the environment.
pub fn requested<I>(args: I, env: Option<OsString>) -> bool
where
    I: IntoIterator<Item = OsString>,
{
    args.into_iter()
        .any(|arg| arg.as_os_str() == OsStr::new(ARG))
        || env.as_deref().is_some_and(env_enabled)
}

/// Reads safe mode from the current process arguments and environment.
pub fn from_process() -> bool {
    requested(std::env::args_os().skip(1), std::env::var_os(ENV_VAR))
}

fn env_enabled(value: &OsStr) -> bool {
    let Some(value) = value.to_str() else {
        return false;
    };
    matches!(
        value.trim().to_ascii_lowercase().as_str(),
        "1" | "true" | "yes" | "on"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(values: &[&str]) -> Vec<OsString> {
        values.iter().map(OsString::from).collect()
    }

    #[test]
    fn detects_the_safe_mode_argument() {
        assert!(requested(args(&["--safe-mode"]), None));
        assert!(requested(args(&["--other", "--safe-mode"]), None));
        assert!(!requested(args(&["--other"]), None));
        assert!(!requested(args(&[]), None));
    }

    #[test]
    fn detects_truthy_environment_values() {
        for value in ["1", "true", "TRUE", " yes ", "On"] {
            assert!(
                requested(args(&[]), Some(OsString::from(value))),
                "{value:?} must enable safe mode"
            );
        }
        for value in ["", "0", "false", "no", "off", "maybe"] {
            assert!(
                !requested(args(&[]), Some(OsString::from(value))),
                "{value:?} must not enable safe mode"
            );
        }
        assert!(!requested(args(&[]), None));
    }
}
