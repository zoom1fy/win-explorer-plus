//! Shared alias/color resolution and persistence for CLI and desktop.
//!
//! The service depends only on the [`AliasStore`] port, so both adapters load,
//! merge and save `aliases.json` through one implementation.

use std::collections::{HashMap, HashSet};

use thiserror::Error;

use crate::domain::{
    AliasSnapshot, DomainError, TabAliasRecord, TabLabels, WindowHandle, WindowSnapshot,
};
use crate::ports::{AliasStore, StoreError};

/// Errors from [`LabelService`].
#[derive(Debug, Error)]
pub enum LabelError {
    #[error(transparent)]
    Domain(#[from] DomainError),

    #[error(transparent)]
    Store(#[from] StoreError),
}

/// Loads and persists live tab labels (aliases and colors).
pub struct LabelService<'a> {
    store: &'a dyn AliasStore,
}

impl<'a> LabelService<'a> {
    pub fn new(store: &'a dyn AliasStore) -> Self {
        Self { store }
    }

    /// Live labels keyed by slot and location; a missing file yields none.
    pub fn labels(&self) -> Result<TabLabels, LabelError> {
        Ok(match self.store.load()? {
            Some(snapshot) => TabLabels::from_records(&snapshot.aliases),
            None => TabLabels::default(),
        })
    }

    /// Raw persisted records, used to re-attach labels after a restart.
    pub fn records(&self) -> Result<Vec<TabAliasRecord>, LabelError> {
        Ok(self
            .store
            .load()?
            .map(|snapshot| snapshot.aliases)
            .unwrap_or_default())
    }

    /// Validates and replaces the persisted label set.
    pub fn save_records(&self, records: Vec<TabAliasRecord>) -> Result<(), LabelError> {
        let snapshot = AliasSnapshot::new(records)?;
        self.store.save(&snapshot)?;
        Ok(())
    }

    /// Writes restored snapshot labels for newly opened windows into the store,
    /// replacing existing records of those windows and keeping all others.
    pub fn apply_restored(
        &self,
        windows: &[WindowSnapshot],
        opened: &HashMap<usize, WindowHandle>,
    ) -> Result<(), LabelError> {
        if opened.is_empty() {
            return Ok(());
        }
        let mut records = self.records()?;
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
        self.save_records(records)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::{Location, TabColor, TabSnapshot, WindowSnapshot};
    use crate::services::test_support::MemoryAliasStore;

    fn handle(raw: isize) -> WindowHandle {
        WindowHandle::new(raw).expect("handle")
    }

    fn record(window: WindowHandle, index: u32, path: &str, alias: &str) -> TabAliasRecord {
        TabAliasRecord::new(
            window,
            index,
            Location::parse(path).expect("location"),
            Some(alias),
            None,
        )
        .expect("record")
    }

    #[test]
    fn missing_alias_file_yields_empty_labels() {
        let store = MemoryAliasStore::default();
        let service = LabelService::new(&store);
        assert!(service.labels().expect("labels").is_empty());
        assert!(service.records().expect("records").is_empty());
    }

    #[test]
    fn save_records_validates_and_persists() {
        let store = MemoryAliasStore::default();
        let service = LabelService::new(&store);
        let records = vec![record(handle(0x10), 0, r"C:\Windows", "System")];
        service.save_records(records.clone()).expect("save");
        assert_eq!(service.records().expect("records"), records);
        assert_eq!(service.labels().expect("labels").len(), 1);

        let invalid = vec![TabAliasRecord {
            window: handle(0x10),
            index: 0,
            location: Location::parse(r"C:\Windows").expect("location"),
            alias: Some("  ".to_owned()),
            color: None,
        }];
        assert!(matches!(
            service.save_records(invalid),
            Err(LabelError::Domain(_))
        ));
    }

    #[test]
    fn apply_restored_replaces_opened_windows_and_keeps_other_records() {
        let store = MemoryAliasStore::default();
        let old_window = handle(0x10);
        let reopened_window = handle(0x20);
        let untouched_window = handle(0x30);
        store
            .save(
                &AliasSnapshot::new(vec![
                    record(old_window, 0, r"C:\Old", "Old"),
                    record(untouched_window, 1, r"C:\Keep", "Keep"),
                ])
                .expect("snapshot"),
            )
            .expect("seed");

        let mut labeled = TabSnapshot::new(Location::parse(r"C:\Work").expect("location"), "Work");
        labeled.set_alias(Some("Job")).expect("alias");
        labeled.set_color(Some(TabColor::Blue));
        let reopened = WindowSnapshot::new(
            vec![
                labeled,
                TabSnapshot::new(Location::parse(r"C:\Temp").expect("location"), "Temp"),
            ],
            1,
        )
        .expect("window");
        let mut opened = HashMap::new();
        opened.insert(0, reopened_window);
        opened.insert(1, old_window);
        let windows = vec![
            reopened,
            WindowSnapshot::new(
                vec![TabSnapshot::new(
                    Location::parse(r"C:\Other").expect("location"),
                    "Other",
                )],
                0,
            )
            .expect("window"),
        ];

        LabelService::new(&store)
            .apply_restored(&windows, &opened)
            .expect("apply");

        let records = store.records();
        assert_eq!(records.len(), 2);
        assert!(records.iter().all(|record| record.window != old_window));
        assert!(records.iter().any(|record| {
            record.window == reopened_window
                && record.index == 0
                && record.alias.as_deref() == Some("Job")
                && record.color == Some(TabColor::Blue)
        }));
        assert!(records.iter().any(|record| {
            record.window == reopened_window
                && record.index == 0
                && record
                    .location
                    .same_target(&Location::parse(r"C:\Work").expect("location"))
        }));
        assert!(
            records
                .iter()
                .any(|record| record.window == untouched_window)
        );
    }

    #[test]
    fn apply_restored_with_no_opened_windows_does_not_touch_the_store() {
        let store = MemoryAliasStore::default();
        LabelService::new(&store)
            .apply_restored(&[], &HashMap::new())
            .expect("no-op");
        assert!(store.records().is_empty());
    }
}
