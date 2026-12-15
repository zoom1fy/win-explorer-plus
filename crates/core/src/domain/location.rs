use std::borrow::Cow;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use super::DomainError;

/// A restorable location of a tab.
///
/// Explorer reports locations in three shapes, all of which must survive a
/// save/restore round trip:
///
/// * a file-system path (`C:\Windows`, `\\server\share`);
/// * a shell namespace item (`::{20D04FE0-3AEA-1069-A2D8-08002B30309D}`);
/// * a shell moniker (`shell:Downloads`).
///
/// Anything that looks like a URL (`https://`, `file://`, ...) is rejected on
/// purpose: a preset is data, and data must not be able to launch a browser.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "kind", content = "value", rename_all = "snake_case")]
pub enum Location {
    Path(PathBuf),
    ShellItem(String),
    Raw(String),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LocationKind {
    Path,
    ShellItem,
    Raw,
}

impl Location {
    /// Parses and validates a raw location string.
    pub fn parse(raw: &str) -> Result<Self, DomainError> {
        let value = raw.trim();
        if value.is_empty() {
            return Err(DomainError::EmptyLocation);
        }
        if value.chars().any(char::is_control) {
            return Err(DomainError::InvalidLocation(
                "contains control characters".to_owned(),
            ));
        }
        if let Some(scheme) = url_scheme(value) {
            return Err(DomainError::UnsupportedScheme(scheme.to_owned()));
        }
        if let Some(guid) = exact_shell_guid(value) {
            return if is_guid(guid) {
                Ok(Self::ShellItem(value.to_owned()))
            } else {
                Err(DomainError::InvalidLocation(
                    "malformed shell namespace GUID".to_owned(),
                ))
            };
        }
        if is_shell_moniker(value) || is_namespace_path(value) {
            return Ok(Self::Raw(value.to_owned()));
        }
        if is_absolute_path(value) {
            return Ok(Self::Path(PathBuf::from(value)));
        }
        if is_drive_relative(value) {
            return Err(DomainError::InvalidLocation(format!(
                "drive-relative path is not allowed: {value}"
            )));
        }
        Err(DomainError::InvalidLocation(format!(
            "not a path or shell location: {value}"
        )))
    }

    /// Value to pass to `IWebBrowser2::Navigate2`.
    ///
    /// Shell namespace items must be prefixed with `shell:` — `Navigate2`
    /// rejects a bare `::{CLSID}` with `E_INVALIDARG`.
    pub fn as_navigate_arg(&self) -> Cow<'_, str> {
        match self {
            Self::Path(path) => Cow::Owned(path.to_string_lossy().into_owned()),
            Self::ShellItem(value) => Cow::Owned(format!("shell:{value}")),
            Self::Raw(value) if value.starts_with("::{") => Cow::Owned(format!("shell:{value}")),
            Self::Raw(value) => Cow::Borrowed(value.as_str()),
        }
    }

    pub fn kind(&self) -> LocationKind {
        match self {
            Self::Path(_) => LocationKind::Path,
            Self::ShellItem(_) => LocationKind::ShellItem,
            Self::Raw(_) => LocationKind::Raw,
        }
    }

    /// Case-insensitive comparison of the target, ignoring a trailing separator.
    pub fn same_target(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Path(left), Self::Path(right)) => normalize_path(left) == normalize_path(right),
            (Self::ShellItem(left), Self::ShellItem(right))
            | (Self::Raw(left), Self::Raw(right)) => left.eq_ignore_ascii_case(right),
            _ => false,
        }
    }
}

fn url_scheme(value: &str) -> Option<&str> {
    let pos = value.find("://")?;
    let scheme = &value[..pos];
    let mut chars = scheme.chars();
    let first = chars.next()?;
    if !first.is_ascii_alphabetic() {
        return None;
    }
    if chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.')) {
        Some(scheme)
    } else {
        None
    }
}

fn exact_shell_guid(value: &str) -> Option<&str> {
    value.strip_prefix("::{")?.strip_suffix('}')
}

fn is_namespace_path(value: &str) -> bool {
    value.starts_with("::{")
}

fn is_shell_moniker(value: &str) -> bool {
    let bytes = value.as_bytes();
    bytes.len() > 6 && bytes[..6].eq_ignore_ascii_case(b"shell:")
}

fn is_absolute_path(value: &str) -> bool {
    let bytes = value.as_bytes();
    if bytes.len() >= 3
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && (bytes[2] == b'\\' || bytes[2] == b'/')
    {
        return true;
    }
    value.starts_with(r"\\") || value.starts_with("//")
}

fn is_drive_relative(value: &str) -> bool {
    let bytes = value.as_bytes();
    bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':'
}

fn is_guid(value: &str) -> bool {
    let bytes = value.as_bytes();
    if bytes.len() != 36 {
        return false;
    }
    bytes.iter().enumerate().all(|(index, byte)| match index {
        8 | 13 | 18 | 23 => *byte == b'-',
        _ => byte.is_ascii_hexdigit(),
    })
}

fn normalize_path(path: &Path) -> String {
    let normalized = path.to_string_lossy().replace('/', r"\");
    normalized.trim_end_matches('\\').to_lowercase()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_file_system_paths() {
        assert_eq!(
            Location::parse(r"C:\Windows").expect("path"),
            Location::Path(PathBuf::from(r"C:\Windows"))
        );
        assert_eq!(
            Location::parse(r"\\server\share").expect("unc"),
            Location::Path(PathBuf::from(r"\\server\share"))
        );
        assert_eq!(
            Location::parse(r"\\?\C:\very\long").expect("long path"),
            Location::Path(PathBuf::from(r"\\?\C:\very\long"))
        );
    }

    #[test]
    fn accepts_shell_locations() {
        let clsid = "::{20D04FE0-3AEA-1069-A2D8-08002B30309D}";
        assert_eq!(
            Location::parse(clsid).expect("guid"),
            Location::ShellItem(clsid.to_owned())
        );
        assert_eq!(
            Location::parse("shell:Downloads").expect("moniker"),
            Location::Raw("shell:Downloads".to_owned())
        );
        let nested = "::{20D04FE0-3AEA-1069-A2D8-08002B30309D}\\Documents";
        assert_eq!(
            Location::parse(nested).expect("nested"),
            Location::Raw(nested.to_owned())
        );
    }

    #[test]
    fn rejects_urls() {
        for value in [
            "https://example.com",
            "file:///C:/Windows",
            "ftp://host/file",
        ] {
            assert!(
                matches!(
                    Location::parse(value),
                    Err(DomainError::UnsupportedScheme(_))
                ),
                "{value} must be rejected"
            );
        }
    }

    #[test]
    fn rejects_invalid_values() {
        assert!(matches!(
            Location::parse(""),
            Err(DomainError::EmptyLocation)
        ));
        assert!(matches!(
            Location::parse("   "),
            Err(DomainError::EmptyLocation)
        ));
        assert!(matches!(
            Location::parse("C:relative"),
            Err(DomainError::InvalidLocation(_))
        ));
        assert!(matches!(
            Location::parse("relative\\path"),
            Err(DomainError::InvalidLocation(_))
        ));
        assert!(matches!(
            Location::parse("::{not-a-guid}"),
            Err(DomainError::InvalidLocation(_))
        ));
        assert!(matches!(
            Location::parse("C:\\with\u{0}control"),
            Err(DomainError::InvalidLocation(_))
        ));
    }

    #[test]
    fn compares_targets() {
        let left = Location::parse(r"C:\Users\Ivan").expect("path");
        let right = Location::parse(r"c:\users\ivan\").expect("path");
        assert!(left.same_target(&right));

        let a = Location::parse("::{20D04FE0-3AEA-1069-A2D8-08002B30309D}").expect("guid");
        let b = Location::parse("::{20d04fe0-3aea-1069-a2d8-08002b30309d}").expect("guid");
        assert!(a.same_target(&b));

        assert!(!left.same_target(&a));
    }

    #[test]
    fn builds_navigate_arguments() {
        let clsid = "::{20D04FE0-3AEA-1069-A2D8-08002B30309D}";
        let shell_item = Location::parse(clsid).expect("guid");
        assert_eq!(shell_item.as_navigate_arg(), format!("shell:{clsid}"));

        let moniker = Location::parse("shell:Downloads").expect("moniker");
        assert_eq!(moniker.as_navigate_arg(), "shell:Downloads");

        let path = Location::parse(r"C:\Windows").expect("path");
        assert_eq!(path.as_navigate_arg(), r"C:\Windows");
    }

    #[test]
    fn round_trips_through_json() {
        let location = Location::parse("shell:Downloads").expect("location");
        let json = serde_json::to_string(&location).expect("serialize");
        let back: Location = serde_json::from_str(&json).expect("deserialize");
        assert_eq!(location, back);
    }
}
