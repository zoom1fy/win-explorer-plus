//! Numeric semver-like version parsing and comparison.
//!
//! Versions are `major.minor.patch` with optional leading `v` (as used in Git
//! tags). Every component must be a decimal number without signs; malformed
//! values are rejected instead of being coerced to zero.

use std::fmt;

use anyhow::{Context, Result, bail};

/// A parsed numeric version (`major.minor.patch`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Version {
    major: u64,
    minor: u64,
    patch: u64,
}

impl Version {
    /// Creates a version from its numeric components.
    pub const fn new(major: u64, minor: u64, patch: u64) -> Self {
        Self {
            major,
            minor,
            patch,
        }
    }

    /// Parses `major.minor.patch`, accepting an optional leading `v`/`V`.
    ///
    /// Rejects empty input, missing or extra components, non-digit characters,
    /// leading zeros in multi-digit components and values that overflow
    /// `u64`.
    pub fn parse(input: &str) -> Result<Self> {
        let stripped = input.strip_prefix(['v', 'V']).unwrap_or(input);
        if stripped.is_empty() {
            bail!("version {input:?} has no numeric components");
        }
        let mut parts = stripped.split('.');
        let major = parse_component(parts.next(), input)?;
        let minor = parse_component(parts.next(), input)?;
        let patch = parse_component(parts.next(), input)?;
        if parts.next().is_some() {
            bail!("version {input:?} has too many components (expected major.minor.patch)");
        }
        Ok(Self {
            major,
            minor,
            patch,
        })
    }

    /// Parses a release tag such as `v1.2.3`.
    pub fn parse_tag(tag: &str) -> Result<Self> {
        Self::parse(tag).with_context(|| format!("parse release tag {tag:?}"))
    }

    /// Major component.
    pub const fn major(self) -> u64 {
        self.major
    }

    /// Minor component.
    pub const fn minor(self) -> u64 {
        self.minor
    }

    /// Patch component.
    pub const fn patch(self) -> u64 {
        self.patch
    }
}

impl fmt::Display for Version {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{}.{}.{}", self.major, self.minor, self.patch)
    }
}

/// Returns the version of this crate (and the workspace) at compile time.
pub fn current_version() -> Result<Version> {
    Version::parse(env!("CARGO_PKG_VERSION")).context("parse the compiled package version")
}

fn parse_component(part: Option<&str>, input: &str) -> Result<u64> {
    let Some(part) = part else {
        bail!("version {input:?} must have three components (major.minor.patch)");
    };
    if part.is_empty() || !part.bytes().all(|byte| byte.is_ascii_digit()) {
        bail!("version {input:?} has a non-numeric component {part:?}");
    }
    if part.len() > 1 && part.starts_with('0') {
        bail!("version {input:?} has a leading zero in component {part:?}");
    }
    part.parse::<u64>()
        .with_context(|| format!("version {input:?} has an overflowing component {part:?}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_numeric_versions_with_optional_v_prefix() {
        let table = [
            ("0.1.0", Version::new(0, 1, 0)),
            ("v0.10.0", Version::new(0, 10, 0)),
            ("V12.34.56", Version::new(12, 34, 56)),
            ("9.9.9", Version::new(9, 9, 9)),
            ("0.0.0", Version::new(0, 0, 0)),
        ];
        for (input, expected) in table {
            let parsed = Version::parse(input).expect("valid version");
            assert_eq!(parsed, expected, "{input}");
            assert_eq!(parsed.to_string(), expected.to_string());
        }
        assert_eq!(
            Version::parse("v0.10.0").expect("v prefix").to_string(),
            "0.10.0"
        );
    }

    #[test]
    fn rejects_malformed_versions() {
        for input in [
            "",
            "v",
            "1",
            "1.2",
            "1.2.3.4",
            "a.b.c",
            "1.2.x",
            "1.-2.3",
            "1.2.3-beta",
            " 1.2.3 ",
            "01.2.3",
            "1.02.3",
            "1.2.03",
            "18446744073709551616.0.0",
        ] {
            assert!(Version::parse(input).is_err(), "{input:?} must be rejected");
        }
    }

    #[test]
    fn compares_components_numerically_not_lexicographically() {
        let older = Version::parse("0.9.9").expect("old");
        let newer = Version::parse("0.10.0").expect("new");
        assert!(newer > older);
        assert!(Version::parse("1.0.0").expect("1.0") > Version::parse("0.99.99").expect("0.99"));
        assert!(Version::parse("0.10.1").expect("patch") > newer);
        assert_eq!(Version::parse("v0.10.0").expect("tag"), newer);
    }

    #[test]
    fn current_version_matches_the_workspace_package() {
        let current = current_version().expect("current version");
        assert_eq!(current.to_string(), env!("CARGO_PKG_VERSION"));
    }
}
