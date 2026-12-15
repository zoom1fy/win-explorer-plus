use std::path::Path;

use serde::Serialize;
use serde::de::DeserializeOwned;
use wxp_core::StoreError;

use crate::atomic::{read_with_backup, write_atomic};

/// Serializes `value` as pretty JSON and writes it atomically.
pub fn write_json<T: Serialize>(path: &Path, value: &T) -> Result<(), StoreError> {
    let bytes = serde_json::to_vec_pretty(value).map_err(|error| StoreError::Json {
        path: path.display().to_string(),
        message: error.to_string(),
    })?;
    write_atomic(path, &bytes)
}

/// Reads JSON, returning `None` when the file does not exist.
pub fn read_json<T: DeserializeOwned>(path: &Path) -> Result<Option<T>, StoreError> {
    let Some(bytes) = read_with_backup(path)? else {
        return Ok(None);
    };
    let value = serde_json::from_slice(&bytes).map_err(|error| StoreError::Json {
        path: path.display().to_string(),
        message: error.to_string(),
    })?;
    Ok(Some(value))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde::Deserialize;

    #[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
    struct Sample {
        name: String,
        count: usize,
    }

    #[test]
    fn round_trips_json() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("sample.json");
        let sample = Sample {
            name: "тест".to_owned(),
            count: 3,
        };

        write_json(&path, &sample).expect("write");
        let back: Sample = read_json(&path).expect("read").expect("some");
        assert_eq!(sample, back);
    }

    #[test]
    fn reports_invalid_json() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("broken.json");
        std::fs::write(&path, b"{ not json").expect("write");

        let error = read_json::<Sample>(&path).expect_err("must fail");
        assert!(matches!(error, StoreError::Json { .. }));
    }
}
