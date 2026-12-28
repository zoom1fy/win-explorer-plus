//! Alias/color lookup helpers for CLI capture and restore.

use std::collections::HashMap;

use wxp_core::{LabelService, TabLabels, WindowHandle, WindowSnapshot};
use wxp_store::{FileAliasStore, Paths};

/// Loads live labels from `aliases.json`; missing or invalid files yield none.
pub(crate) fn live_labels(paths: &Paths) -> TabLabels {
    let store = FileAliasStore::new(paths.clone());
    match LabelService::new(&store).labels() {
        Ok(labels) => labels,
        Err(error) => {
            tracing::warn!(%error, "cannot load aliases.json for capture");
            TabLabels::default()
        }
    }
}

/// Writes restored labels into `aliases.json` for the newly opened windows.
pub(crate) fn persist_restored_labels(
    paths: &Paths,
    windows: &[WindowSnapshot],
    opened: &HashMap<usize, WindowHandle>,
) {
    let store = FileAliasStore::new(paths.clone());
    if let Err(error) = LabelService::new(&store).apply_restored(windows, opened) {
        tracing::warn!(%error, "cannot merge restored labels into aliases.json");
    }
}
