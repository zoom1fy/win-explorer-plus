//! GitHub release JSON parsing, asset selection and update checks.

use anyhow::{Context, Result, bail};
use serde::Deserialize;

use crate::config::UpdateConfig;
use crate::http;
use crate::version::Version;

/// Name of the checksums asset published with every release.
pub const CHECKSUMS_ASSET: &str = "SHA256SUMS.txt";

/// Maximum accepted release JSON response size (2 MiB).
const MAX_RELEASE_JSON_BYTES: usize = 2 * 1024 * 1024;

/// Details of an available update.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UpdateInfo {
    /// Numeric version parsed from the release tag (without the `v` prefix).
    pub version: Version,
    /// Original release tag, e.g. `v0.2.0`.
    pub tag: String,
    /// GitHub release page URL (`html_url`).
    pub release_url: String,
    /// Exact installer asset name (`WinExplorerPlus-<version>-x64-setup.exe`).
    pub installer_name: String,
    /// Installer download URL.
    pub installer_url: String,
    /// Checksums asset name (`SHA256SUMS.txt`).
    pub checksums_name: String,
    /// Checksums download URL.
    pub checksums_url: String,
}

#[derive(Debug, Deserialize)]
struct ReleaseJson {
    tag_name: String,
    html_url: String,
    #[serde(default)]
    assets: Vec<AssetJson>,
}

#[derive(Debug, Deserialize)]
struct AssetJson {
    name: String,
    browser_download_url: String,
}

/// Parses a GitHub "latest release" JSON document and returns update details
/// only when the release version is newer than `current`.
///
/// The exact installer asset for the release version and `SHA256SUMS.txt`
/// must both be present; missing assets are reported as errors. Returns
/// `Ok(None)` when `current` is greater than or equal to the latest version.
pub fn parse_latest_release(json: &str, current: &Version) -> Result<Option<UpdateInfo>> {
    let release: ReleaseJson =
        serde_json::from_str(json).context("parse the GitHub release JSON")?;
    let tag = release.tag_name.trim();
    if tag.is_empty() {
        bail!("release JSON has an empty tag_name");
    }
    let version = Version::parse_tag(tag)?;
    let release_url = release.html_url.trim();
    if release_url.is_empty() {
        bail!("release {tag} has an empty html_url");
    }

    let installer_name = format!("WinExplorerPlus-{version}-x64-setup.exe");
    let installer_url = find_asset(&release.assets, &installer_name)
        .with_context(|| format!("release {tag} is missing asset {installer_name}"))?;
    let checksums_url = find_asset(&release.assets, CHECKSUMS_ASSET)
        .with_context(|| format!("release {tag} is missing asset {CHECKSUMS_ASSET}"))?;

    let info = UpdateInfo {
        version,
        tag: tag.to_owned(),
        release_url: release_url.to_owned(),
        installer_name,
        installer_url,
        checksums_name: CHECKSUMS_ASSET.to_owned(),
        checksums_url,
    };
    if version > *current {
        Ok(Some(info))
    } else {
        Ok(None)
    }
}

fn find_asset(assets: &[AssetJson], name: &str) -> Option<String> {
    assets
        .iter()
        .find(|asset| asset.name == name)
        .map(|asset| asset.browser_download_url.trim().to_owned())
        .filter(|url| !url.is_empty())
}

/// Checks the configured release API for an update newer than `current`.
///
/// Returns `Ok(None)` when the current version is up to date (including when
/// it is newer than the latest published release).
pub fn check_for_update(config: &UpdateConfig, current: &Version) -> Result<Option<UpdateInfo>> {
    let url = config.parse_api_url()?;
    let body = http::fetch_bytes(&url, MAX_RELEASE_JSON_BYTES)
        .with_context(|| format!("check for updates at {}", config.api_url()))?;
    let text = std::str::from_utf8(&body).context("release JSON is not valid UTF-8")?;
    parse_latest_release(text, current)
        .with_context(|| format!("interpret release response from {}", config.api_url()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn release_json(tag: &str, assets: &[(&str, &str)]) -> String {
        let assets: Vec<serde_json::Value> = assets
            .iter()
            .map(|(name, url)| {
                serde_json::json!({
                    "name": name,
                    "browser_download_url": url,
                })
            })
            .collect();
        serde_json::json!({
            "tag_name": tag,
            "html_url": "https://github.com/zoom1fy/win-explorer-plus/releases/tag/test",
            "assets": assets,
        })
        .to_string()
    }

    fn full_assets(version: &str) -> Vec<(String, String)> {
        vec![
            (
                format!("WinExplorerPlus-{version}-x64-setup.exe"),
                format!(
                    "https://github.com/zoom1fy/win-explorer-plus/releases/download/v{version}/WinExplorerPlus-{version}-x64-setup.exe"
                ),
            ),
            (
                "WinExplorerPlus-{version}-x64-portable.zip".replace("{version}", version),
                format!(
                    "https://github.com/zoom1fy/win-explorer-plus/releases/download/v{version}/WinExplorerPlus-{version}-x64-portable.zip"
                ),
            ),
            (
                CHECKSUMS_ASSET.to_owned(),
                format!(
                    "https://github.com/zoom1fy/win-explorer-plus/releases/download/v{version}/SHA256SUMS.txt"
                ),
            ),
        ]
    }

    fn asset_refs(assets: &[(String, String)]) -> Vec<(&str, &str)> {
        assets
            .iter()
            .map(|(name, url)| (name.as_str(), url.as_str()))
            .collect()
    }

    #[test]
    fn parses_release_and_selects_exact_assets() {
        let assets = full_assets("9.9.9");
        let json = release_json("v9.9.9", &asset_refs(&assets));
        let info = parse_latest_release(&json, &Version::new(0, 1, 0))
            .expect("parse")
            .expect("update available");

        assert_eq!(info.version, Version::new(9, 9, 9));
        assert_eq!(info.tag, "v9.9.9");
        assert_eq!(info.installer_name, "WinExplorerPlus-9.9.9-x64-setup.exe");
        assert_eq!(
            info.installer_url,
            "https://github.com/zoom1fy/win-explorer-plus/releases/download/v9.9.9/WinExplorerPlus-9.9.9-x64-setup.exe"
        );
        assert_eq!(info.checksums_name, "SHA256SUMS.txt");
        assert_eq!(
            info.checksums_url,
            "https://github.com/zoom1fy/win-explorer-plus/releases/download/v9.9.9/SHA256SUMS.txt"
        );
        assert_eq!(
            info.release_url,
            "https://github.com/zoom1fy/win-explorer-plus/releases/tag/test"
        );
    }

    #[test]
    fn compares_versions_numerically_including_the_v_prefix() {
        let assets = full_assets("0.10.0");
        let json = release_json("v0.10.0", &asset_refs(&assets));
        assert!(
            parse_latest_release(&json, &Version::new(0, 9, 9))
                .expect("parse")
                .is_some()
        );
        assert!(
            parse_latest_release(&json, &Version::new(0, 10, 0))
                .expect("parse")
                .is_none()
        );
        assert!(
            parse_latest_release(&json, &Version::new(1, 0, 0))
                .expect("parse")
                .is_none()
        );
    }

    #[test]
    fn errors_clearly_when_required_assets_are_missing() {
        let assets = full_assets("2.0.0");
        let without_setup = assets
            .iter()
            .filter(|(name, _)| !name.ends_with("-setup.exe"))
            .cloned()
            .collect::<Vec<_>>();
        let error = parse_latest_release(
            &release_json("v2.0.0", &asset_refs(&without_setup)),
            &Version::new(0, 1, 0),
        )
        .expect_err("missing installer");
        let message = format!("{error:#}");
        assert!(
            message.contains("WinExplorerPlus-2.0.0-x64-setup.exe"),
            "{message}"
        );
        assert!(message.contains("missing asset"), "{message}");

        let without_sums = assets
            .iter()
            .filter(|(name, _)| name != CHECKSUMS_ASSET)
            .cloned()
            .collect::<Vec<_>>();
        let error = parse_latest_release(
            &release_json("v2.0.0", &asset_refs(&without_sums)),
            &Version::new(0, 1, 0),
        )
        .expect_err("missing checksums");
        let message = format!("{error:#}");
        assert!(message.contains(CHECKSUMS_ASSET), "{message}");
        assert!(message.contains("missing asset"), "{message}");
    }

    #[test]
    fn rejects_wrong_installer_version_and_malformed_json_or_tags() {
        let assets = full_assets("2.0.0");
        let wrong_setup = assets
            .iter()
            .map(|(name, url)| {
                if name.ends_with("-setup.exe") {
                    (
                        "WinExplorerPlus-1.0.0-x64-setup.exe".to_owned(),
                        url.clone(),
                    )
                } else {
                    (name.clone(), url.clone())
                }
            })
            .collect::<Vec<_>>();
        assert!(
            parse_latest_release(
                &release_json("v2.0.0", &asset_refs(&wrong_setup)),
                &Version::new(0, 1, 0)
            )
            .is_err()
        );
        assert!(parse_latest_release("not json", &Version::new(0, 1, 0)).is_err());
        assert!(parse_latest_release("{}", &Version::new(0, 1, 0)).is_err());
        assert!(
            parse_latest_release(
                &release_json("nightly", &asset_refs(&assets)),
                &Version::new(0, 1, 0)
            )
            .is_err()
        );
        assert!(
            parse_latest_release(
                &release_json("v", &asset_refs(&assets)),
                &Version::new(0, 1, 0)
            )
            .is_err()
        );
    }
}
