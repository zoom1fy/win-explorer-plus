use std::path::Path;

use winreg::RegKey;
use winreg::enums::{HKEY_CURRENT_USER, KEY_READ, KEY_SET_VALUE};

const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
const VALUE_NAME: &str = "WinExplorerPlus";
const BACKGROUND_FLAG: &str = "--background";

/// Command line written to `HKCU\...\Run`: the quoted executable plus `--background`.
pub fn command_line(executable: &Path) -> String {
    format!("\"{}\" {BACKGROUND_FLAG}", executable.display())
}

/// Whether the autostart value exists in the current user's Run key.
pub fn is_enabled() -> bool {
    let current_user = RegKey::predef(HKEY_CURRENT_USER);
    current_user
        .open_subkey_with_flags(RUN_KEY, KEY_READ)
        .and_then(|key| key.get_value::<String, _>(VALUE_NAME))
        .is_ok()
}

/// Adds or removes the autostart value in the current user's Run key.
pub fn set_enabled(enabled: bool, executable: &Path) -> std::io::Result<()> {
    let current_user = RegKey::predef(HKEY_CURRENT_USER);
    if enabled {
        let (key, _) = current_user.create_subkey(RUN_KEY)?;
        key.set_value(VALUE_NAME, &command_line(executable))
    } else {
        match current_user.open_subkey_with_flags(RUN_KEY, KEY_SET_VALUE) {
            Ok(key) => match key.delete_value(VALUE_NAME) {
                Ok(()) => Ok(()),
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
                Err(error) => Err(error),
            },
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(error) => Err(error),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    #[test]
    fn quotes_the_executable_and_adds_background_flag() {
        let executable = PathBuf::from(r"C:\Program Files\WinExplorer+\wxp-desktop.exe");
        assert_eq!(
            command_line(&executable),
            r#""C:\Program Files\WinExplorer+\wxp-desktop.exe" --background"#
        );
    }
}
