//! SHA-256 helpers and `SHA256SUMS.txt` parsing and verification.

use std::fmt::Write as _;
use std::fs::File;
use std::io::Read;
use std::path::Path;

use anyhow::{Context, Result, anyhow, bail};
use sha2::{Digest, Sha256};

const SHA256_HEX_LEN: usize = 64;

/// Computes the lowercase hexadecimal SHA-256 digest of `bytes`.
#[cfg(test)]
pub(crate) fn sha256_hex(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    hex_lower(&hasher.finalize())
}

/// Streams a file through SHA-256 and returns the lowercase hex digest.
pub(crate) fn sha256_file(path: &Path) -> Result<String> {
    let mut file = File::open(path).with_context(|| format!("open {}", path.display()))?;
    let mut hasher = Sha256::new();
    let mut buffer = [0_u8; 64 * 1024];
    loop {
        let read = file
            .read(&mut buffer)
            .with_context(|| format!("read {}", path.display()))?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
    }
    Ok(hex_lower(&hasher.finalize()))
}

/// Encodes digest bytes as lowercase hexadecimal.
pub(crate) fn hex_lower(bytes: &[u8]) -> String {
    let mut output = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        // Writing to a String is infallible.
        let _ = write!(output, "{byte:02x}");
    }
    output
}

/// Returns the expected lowercase SHA-256 for `filename` from `SHA256SUMS.txt`.
///
/// The accepted line format is `<hex>  <filename>` (whitespace between the
/// digest and filename, with an optional GNU `*` binary marker). Digests must
/// be exactly 64 hexadecimal characters; uppercase input is normalized to
/// lowercase. Missing or malformed entries are errors.
pub(crate) fn expected_sha256(text: &str, filename: &str) -> Result<String> {
    let mut found: Option<String> = None;
    for (index, raw_line) in text.lines().enumerate() {
        let line_number = index + 1;
        let line = raw_line.trim();
        if line.is_empty() {
            continue;
        }
        let (digest, name) = parse_checksum_line(line)
            .with_context(|| format!("parse SHA256SUMS.txt line {line_number}"))?;
        if name == filename {
            if let Some(previous) = &found
                && previous != &digest
            {
                bail!("SHA256SUMS.txt has conflicting checksums for {filename}");
            }
            found = Some(digest);
        }
    }
    found.ok_or_else(|| anyhow!("SHA256SUMS.txt has no checksum for {filename}"))
}

fn parse_checksum_line(line: &str) -> Result<(String, String)> {
    let split_at = line
        .find(char::is_whitespace)
        .ok_or_else(|| anyhow!("line has no filename separator"))?;
    let digest_raw = &line[..split_at];
    let filename_raw = line[split_at..].trim();
    if digest_raw.len() != SHA256_HEX_LEN
        || !digest_raw.bytes().all(|byte| byte.is_ascii_hexdigit())
    {
        bail!("invalid SHA-256 digest {digest_raw:?}");
    }
    let filename = filename_raw.strip_prefix('*').unwrap_or(filename_raw);
    if filename.is_empty() {
        bail!("line has no filename");
    }
    Ok((digest_raw.to_ascii_lowercase(), filename.to_owned()))
}

/// Verifies that `actual` is exactly the expected lowercase SHA-256 digest.
pub(crate) fn verify_checksum(expected: &str, actual: &str) -> Result<()> {
    if expected.len() != SHA256_HEX_LEN
        || !expected
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
    {
        bail!("expected checksum is not a lowercase SHA-256 digest: {expected:?}");
    }
    if actual != expected {
        bail!("SHA-256 mismatch: expected {expected}, got {actual}");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn computes_known_sha256_vectors() {
        assert_eq!(
            sha256_hex(b""),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        assert_eq!(
            sha256_hex(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }

    #[test]
    fn parses_sha256sums_with_crlf_spaces_and_binary_marker() {
        let digest_a = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
        let digest_b = "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855";
        let text = format!(
            "\r\n{digest_a}  WinExplorerPlus-0.2.0-x64-setup.exe\r\n\
             {digest_b} *WinExplorerPlus-0.2.0-x64-portable.zip\r\n"
        );
        assert_eq!(
            expected_sha256(&text, "WinExplorerPlus-0.2.0-x64-setup.exe").expect("digest"),
            digest_a
        );
        assert_eq!(
            expected_sha256(&text, "WinExplorerPlus-0.2.0-x64-portable.zip").expect("binary"),
            digest_b
        );
        assert!(
            expected_sha256(&text, "WinExplorerPlus-0.2.0-x64-setup.exe").expect("digest")
                == digest_a.to_ascii_lowercase()
        );
    }

    #[test]
    fn normalizes_uppercase_digests_to_lowercase() {
        let upper = "BA7816BF8F01CFEA414140DE5DAE2223B00361A396177A9CB410FF61F20015AD";
        let parsed = expected_sha256(&format!("{upper}  setup.exe"), "setup.exe").expect("digest");
        assert_eq!(
            parsed,
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }

    #[test]
    fn rejects_missing_malformed_and_conflicting_entries() {
        let digest_a = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
        let digest_b = "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855";

        let missing = expected_sha256(&format!("{digest_a}  other.exe"), "setup.exe")
            .expect_err("missing checksum");
        assert!(missing.to_string().contains("no checksum"));
        assert!(expected_sha256("", "setup.exe").is_err());
        assert!(expected_sha256("not-a-digest  setup.exe", "setup.exe").is_err());
        assert!(expected_sha256(digest_a, "setup.exe").is_err());
        assert!(expected_sha256(&format!("{digest_a}  "), "setup.exe").is_err());
        let conflict = format!("{digest_a}  setup.exe\n{digest_b}  setup.exe\n");
        assert!(expected_sha256(&conflict, "setup.exe").is_err());
    }

    #[test]
    fn verification_rejects_mismatches_and_non_lowercase_expected_values() {
        let digest = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
        let other = "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855";
        verify_checksum(digest, digest).expect("matching checksum");
        let mismatch = verify_checksum(digest, other).expect_err("mismatch");
        assert!(mismatch.to_string().contains("mismatch"));
        assert!(verify_checksum(&digest.to_ascii_uppercase(), digest).is_err());
        assert!(verify_checksum("short", digest).is_err());
    }

    #[test]
    fn hashes_files_from_disk() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("payload.bin");
        std::fs::write(&path, b"abc").expect("write");
        assert_eq!(
            sha256_file(&path).expect("hash"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }
}
