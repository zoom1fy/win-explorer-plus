//! Installer download, checksum verification and silent launch.

use std::fs::{self, File};
use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Context, Result, bail};
use sha2::{Digest, Sha256};

use crate::checksum::{expected_sha256, hex_lower, sha256_file, verify_checksum};
use crate::config::UpdateConfig;
use crate::http;
use crate::release::UpdateInfo;
use crate::url::Url;

/// Maximum accepted installer size (200 MiB).
pub const MAX_INSTALLER_BYTES: u64 = 200 * 1024 * 1024;
/// Maximum accepted `SHA256SUMS.txt` size (1 MiB).
const MAX_CHECKSUMS_BYTES: usize = 1024 * 1024;

/// Arguments passed to the Inno Setup installer for a silent in-place update.
pub const SILENT_INSTALL_ARGS: [&str; 3] = ["/VERYSILENT", "/SUPPRESSMSGBOXES", "/NORESTART"];

/// Removes the temporary `.part` file unless the download completed and was
/// renamed into place.
struct PartGuard {
    path: PathBuf,
    armed: bool,
}

impl PartGuard {
    fn new(path: PathBuf) -> Self {
        Self { path, armed: true }
    }

    fn disarm(&mut self) {
        self.armed = false;
    }
}

impl Drop for PartGuard {
    fn drop(&mut self) {
        if self.armed {
            let _ = fs::remove_file(&self.path);
        }
    }
}

/// Downloads, verifies and stores the installer for `info` in `target_dir`.
///
/// `SHA256SUMS.txt` is fetched first and the exact expected digest for
/// `info.installer_name` is required. An existing final installer is reused
/// when it already matches that digest. Otherwise the installer is streamed to
/// `<name>.part` while its SHA-256 is computed, verified against the expected
/// lowercase digest, and only then atomically renamed to the final filename.
/// On any failure the `.part` file is removed.
pub fn download_and_verify(
    config: &UpdateConfig,
    info: &UpdateInfo,
    target_dir: &Path,
) -> Result<PathBuf> {
    fs::create_dir_all(target_dir)
        .with_context(|| format!("create updates directory {}", target_dir.display()))?;

    let checksums_url = parse_download_url(config, &info.checksums_url)
        .with_context(|| format!("parse checksums URL {}", info.checksums_url))?;
    let installer_url = parse_download_url(config, &info.installer_url)
        .with_context(|| format!("parse installer URL {}", info.installer_url))?;

    let checksums_body = http::fetch_bytes(&checksums_url, MAX_CHECKSUMS_BYTES)
        .with_context(|| format!("download {}", info.checksums_url))?;
    let checksums_text =
        std::str::from_utf8(&checksums_body).context("SHA256SUMS.txt is not valid UTF-8")?;
    let expected = expected_sha256(checksums_text, &info.installer_name)
        .with_context(|| format!("read checksum for {}", info.installer_name))?;

    let final_path = target_dir.join(&info.installer_name);
    if final_path.is_file() {
        let existing = sha256_file(&final_path)
            .with_context(|| format!("hash existing installer {}", final_path.display()))?;
        if verify_checksum(&expected, &existing).is_ok() {
            return Ok(final_path);
        }
        fs::remove_file(&final_path)
            .with_context(|| format!("remove stale installer {}", final_path.display()))?;
    }

    let part_path = target_dir.join(format!("{}.part", info.installer_name));
    if part_path.exists() {
        fs::remove_file(&part_path)
            .with_context(|| format!("remove stale partial download {}", part_path.display()))?;
    }
    let mut guard = PartGuard::new(part_path.clone());

    let mut hasher = Sha256::new();
    {
        let mut file =
            File::create(&part_path).with_context(|| format!("create {}", part_path.display()))?;
        http::fetch_to_writer(&installer_url, &mut file, MAX_INSTALLER_BYTES, |chunk| {
            hasher.update(chunk)
        })
        .with_context(|| format!("download installer {}", info.installer_url))?;
        file.sync_all()
            .with_context(|| format!("flush {}", part_path.display()))?;
    }
    let actual = hex_lower(&hasher.finalize());
    verify_checksum(&expected, &actual).with_context(|| {
        format!(
            "verify checksum of downloaded installer {}",
            info.installer_name
        )
    })?;

    fs::rename(&part_path, &final_path).with_context(|| {
        format!(
            "move verified installer {} to {}",
            part_path.display(),
            final_path.display()
        )
    })?;
    guard.disarm();
    Ok(final_path)
}

fn parse_download_url(config: &UpdateConfig, raw: &str) -> Result<Url> {
    let url = Url::parse(raw)?;
    if !url.is_secure() && !config.allow_insecure_http() {
        bail!("download URL must use https: {raw}");
    }
    Ok(url)
}

/// Launches `installer` silently and starts a detached helper that waits for
/// setup to finish and then relaunches the installed desktop app.
pub fn launch_installer(installer: &Path) -> Result<()> {
    if !installer.is_file() {
        bail!("update installer does not exist: {}", installer.display());
    }
    let original_exe = std::env::current_exe()
        .context("resolve current executable before launching update installer")?;
    let updates_dir = installer.parent().unwrap_or_else(|| Path::new("."));
    let child = Command::new(installer)
        .args(SILENT_INSTALL_ARGS)
        .spawn()
        .with_context(|| {
            format!(
                "launch update installer {} with {}",
                installer.display(),
                SILENT_INSTALL_ARGS.join(" ")
            )
        })?;
    let installer_pid = child.id();
    // The setup process continues independently; the caller now closes the app.
    drop(child);
    if let Err(error) =
        crate::relaunch::spawn_finish_helper(installer_pid, &original_exe, updates_dir)
    {
        tracing::warn!(
            %error,
            installer = %installer.display(),
            "could not start the update relaunch helper"
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn silent_install_arguments_suppress_ui_and_reboot() {
        assert_eq!(
            SILENT_INSTALL_ARGS,
            ["/VERYSILENT", "/SUPPRESSMSGBOXES", "/NORESTART"]
        );
    }

    #[test]
    fn missing_installer_reports_a_clear_error() {
        let dir = tempfile::tempdir().expect("tempdir");
        let error =
            launch_installer(&dir.path().join("missing-setup.exe")).expect_err("missing installer");
        assert!(format!("{error:#}").contains("does not exist"));
    }

    #[test]
    fn part_guard_removes_partial_files() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("installer.part");
        fs::write(&path, b"partial").expect("write");
        {
            let _guard = PartGuard::new(path.clone());
        }
        assert!(!path.exists());

        fs::write(&path, b"kept").expect("write");
        {
            let mut guard = PartGuard::new(path.clone());
            guard.disarm();
        }
        assert!(path.exists());
    }

    #[test]
    fn parses_download_urls_according_to_config() {
        let secure = UpdateConfig::from_url("https://example.test/latest", false).expect("config");
        assert!(parse_download_url(&secure, "https://example.test/a.exe").is_ok());
        assert!(parse_download_url(&secure, "http://example.test/a.exe").is_err());

        let insecure = UpdateConfig::from_url("http://127.0.0.1:1/latest", true).expect("config");
        assert!(parse_download_url(&insecure, "http://127.0.0.1:1/a.exe").is_ok());
    }
}
