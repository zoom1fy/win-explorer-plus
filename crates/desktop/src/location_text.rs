//! Human-readable tab locations for secondary lines in desktop UI.
//!
//! Shell namespace GUIDs (`shell:::{...}` and raw `::{...}`) are intentionally
//! omitted: the localized tab title already describes those locations better
//! than a raw CLSID. Shared by the palette and the preset window picker.

use wxp_core::Location;

/// Returns the text shown next to a tab title, or `None` for shell namespace
/// locations that should be represented by their localized title only.
pub(crate) fn display_location(location: &Location) -> Option<String> {
    match location {
        Location::Path(path) => Some(path.to_string_lossy().into_owned()),
        Location::ShellItem(_) => None,
        Location::Raw(raw) => {
            let bytes = raw.as_bytes();
            if bytes.len() > 6 && bytes[..6].eq_ignore_ascii_case(b"shell:") {
                let rest = raw[6..].trim();
                if rest.is_empty() || rest.starts_with("::{") {
                    None
                } else {
                    Some(rest.to_owned())
                }
            } else if raw.starts_with("::{") {
                None
            } else {
                Some(raw.clone())
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shell_namespace_locations_do_not_show_raw_clsids() {
        let home = Location::parse("shell:::{F874310E-B6B7-47DC-BC84-B9E6B38F5903}")
            .expect("home moniker");
        assert_eq!(display_location(&home), None);

        let this_pc =
            Location::parse("::{20D04FE0-3AEA-1069-A2D8-08002B30309D}").expect("namespace guid");
        assert_eq!(display_location(&this_pc), None);

        let downloads = Location::parse("shell:Downloads").expect("moniker");
        assert_eq!(display_location(&downloads).as_deref(), Some("Downloads"));

        let path = Location::parse(r"C:\Windows").expect("path");
        assert_eq!(display_location(&path).as_deref(), Some(r"C:\Windows"));
    }
}
