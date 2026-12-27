//! Alias/color lookup helpers for CLI capture and restore.

use std::collections::{HashMap, HashSet};

use wxp_core::{AliasSnapshot, TabAliasRecord, TabLabels, WindowHandle, WindowSnapshot};
use wxp_store::{FileAliasStore, Paths};

/// Loads live labels from `aliases.json`; missing or invalid files yield none.
pub(crate) fn live_labels(paths: &Paths) -> TabLabels {
    match FileAliasStore::new(paths.clone()).load() {
        Ok(Some(snapshot)) => TabLabels::from_records(&snapshot.aliases),
        Ok(None) => TabLabels::default(),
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
    if opened.is_empty() {
        return;
    }
    let store = FileAliasStore::new(paths.clone());
    let mut records = match store.load() {
        Ok(Some(snapshot)) => snapshot.aliases,
        Ok(None) => Vec::new(),
        Err(error) => {
            tracing::warn!(%error, "cannot merge restored labels into aliases.json");
            return;
        }
    };
    let handles: HashSet<WindowHandle> = opened.values().copied().collect();
    records.retain(|record| !handles.contains(&record.window));
    for (window_index, handle) in opened {
        let Some(window) = windows.get(*window_index) else {
            continue;
        };
        for (tab_index, tab) in window.tabs.iter().enumerate() {
            if !tab.has_label() {
                continue;
            }
            let Ok(tab_index) = u32::try_from(tab_index) else {
                continue;
            };
            match TabAliasRecord::new(
                *handle,
                tab_index,
                tab.location.clone(),
                tab.alias.as_deref(),
                tab.color,
            ) {
                Ok(record) => records.push(record),
                Err(error) => tracing::warn!(%error, "skipping invalid restored tab label"),
            }
        }
    }
    let snapshot = match AliasSnapshot::new(records) {
        Ok(snapshot) => snapshot,
        Err(error) => {
            tracing::warn!(%error, "restored aliases are invalid; not saved");
            return;
        }
    };
    if let Err(error) = store.save(&snapshot) {
        tracing::warn!(%error, "failed to save restored labels");
    }
}
