//! Shared tab cache, live alias/color reconciliation and mutations.
//!
//! Label reconciliation itself is pure domain logic in `wxp-core`; this module
//! owns the shared runtime cache and its UI wake-up notification. Palette query
//! filtering lives in the `filter` submodule.

use std::sync::Mutex;
use std::sync::atomic::{AtomicIsize, Ordering};

use wxp_core::{
    ExplorerError, LabelService, LabeledTab, Location, TabAliasRecord, TabColor, TabLabel,
    TabLabels, TabSlot, TabSnapshot, WindowHandle, reconcile_live_labels,
};
use wxp_explorer::ExplorerClient;
use wxp_store::{FileAliasStore, Paths};

use crate::win;

mod filter;
pub(crate) use filter::{CommandEntry, PaletteCommand, PaletteData, PaletteItem, filter_items};

/// One tab as shown in the palette and the overlay strip.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct TabEntry {
    pub window: WindowHandle,
    pub tab_index: u32,
    pub title: String,
    pub location: Location,
    pub alias: Option<String>,
    pub color: Option<TabColor>,
    pub active: bool,
}

impl TabEntry {
    /// Name shown in the UI: the user alias when set, otherwise the title
    /// reported by Explorer.
    pub(crate) fn display_title(&self) -> &str {
        self.alias.as_deref().unwrap_or(&self.title)
    }

    pub(crate) fn has_label(&self) -> bool {
        self.alias.is_some() || self.color.is_some()
    }
}

/// Cache of Explorer tabs plus persisted labels waiting to be re-attached
/// after an application restart.
///
/// Shared between the monitor thread, overlay thread, refresh threads and the
/// palette UI. The list is replaced as a whole, so the UI never observes a
/// partial refresh. `revision` changes on every mutation so consumers such as
/// the overlay can cheaply detect updates.
#[derive(Default)]
pub(crate) struct TabCache {
    tabs: Vec<TabEntry>,
    pending_aliases: Vec<TabAliasRecord>,
    revision: u64,
    /// Raw handle of the overlay thread's hidden wake window (`0` when the
    /// overlay thread is not running). Mutations post a wake there so the
    /// overlay updates immediately instead of waiting for the fallback poll.
    overlay_wake: AtomicIsize,
}

impl TabCache {
    pub(crate) fn entries(&self) -> &[TabEntry] {
        &self.tabs
    }

    pub(crate) fn revision(&self) -> u64 {
        self.revision
    }

    /// Registers the overlay thread's wake window; `0` clears it on shutdown.
    pub(crate) fn set_overlay_wake(&self, wake_hwnd_raw: isize) {
        self.overlay_wake.store(wake_hwnd_raw, Ordering::Release);
    }

    fn touch(&mut self) {
        self.revision = self.revision.wrapping_add(1);
        win::post_overlay_wake(self.overlay_wake.load(Ordering::Acquire), 0);
    }

    pub(crate) fn set_pending_aliases(&mut self, aliases: Vec<TabAliasRecord>) {
        self.pending_aliases = aliases;
        self.touch();
    }

    /// Live labels keyed by slot and location.
    pub(crate) fn labels(&self) -> TabLabels {
        let mut labels = TabLabels::default();
        for tab in &self.tabs {
            if tab.has_label() {
                labels.insert(
                    TabSlot {
                        window: tab.window,
                        index: tab.tab_index,
                    },
                    tab.location.clone(),
                    TabLabel {
                        alias: tab.alias.clone(),
                        color: tab.color,
                    },
                );
            }
        }
        labels
    }

    /// Labels (alias and/or color) of the cached tabs, ready to be persisted
    /// to `aliases.json`.
    pub(crate) fn alias_records(&self) -> Vec<TabAliasRecord> {
        self.tabs
            .iter()
            .filter(|tab| tab.has_label())
            .filter_map(|tab| {
                TabAliasRecord::new(
                    tab.window,
                    tab.tab_index,
                    tab.location.clone(),
                    tab.alias.as_deref(),
                    tab.color,
                )
                .ok()
            })
            .collect()
    }
}

/// Shared cache handle.
pub(crate) type TabIndex = std::sync::Arc<Mutex<TabCache>>;

/// Reads all Explorer tabs into `index`, keeping live aliases/colors attached
/// to their tabs and re-applying persisted labels loaded at startup.
///
/// Windows that disappear mid-refresh are skipped; the cache is replaced only
/// when the whole pass succeeds, so a transient failure keeps the previous list.
pub(crate) fn refresh_index(
    client: &ExplorerClient,
    index: &Mutex<TabCache>,
) -> Result<(), ExplorerError> {
    let mut entries: Vec<TabEntry> = client
        .tab_index_entries()?
        .into_iter()
        .map(|entry| TabEntry {
            window: entry.window,
            tab_index: entry.index,
            title: entry.title,
            location: entry.location,
            alias: None,
            color: None,
            active: entry.active,
        })
        .collect();

    let mut cache = index
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let mut pending = std::mem::take(&mut cache.pending_aliases);
    merge_aliases(&cache.tabs, &mut entries, &mut pending);
    cache.pending_aliases = pending;
    if cache.tabs != entries {
        cache.tabs = entries;
        cache.touch();
    }
    Ok(())
}

/// Applies old-cache labels to `fresh` (one window at a time, matching tabs
/// by location LCS) and then attaches persisted `pending` records to windows
/// that are currently present. Records of absent windows stay pending.
fn merge_aliases(old: &[TabEntry], fresh: &mut [TabEntry], pending: &mut Vec<TabAliasRecord>) {
    let old_tabs: Vec<LabeledTab> = old.iter().map(entry_to_labeled_tab).collect();
    let mut fresh_tabs: Vec<LabeledTab> = fresh
        .iter()
        .map(|entry| LabeledTab {
            window: entry.window,
            index: entry.tab_index,
            location: entry.location.clone(),
            label: TabLabel::default(),
        })
        .collect();
    reconcile_live_labels(&old_tabs, &mut fresh_tabs, pending);
    for (entry, tab) in fresh.iter_mut().zip(fresh_tabs) {
        entry.alias = tab.label.alias;
        entry.color = tab.label.color;
    }
}

fn entry_to_labeled_tab(entry: &TabEntry) -> LabeledTab {
    LabeledTab {
        window: entry.window,
        index: entry.tab_index,
        location: entry.location.clone(),
        label: TabLabel {
            alias: entry.alias.clone(),
            color: entry.color,
        },
    }
}

/// Sets or clears the alias of one cached tab, preserving its color.
pub(crate) fn set_tab_alias(
    index: &Mutex<TabCache>,
    window: WindowHandle,
    tab_index: u32,
    location: &Location,
    alias: Option<String>,
) -> bool {
    let mut cache = index
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let Some(entry) = find_entry_mut(&mut cache.tabs, window, tab_index, location) else {
        return false;
    };
    if entry.alias == alias {
        return true;
    }
    entry.alias = alias;
    cache.touch();
    true
}

/// Sets or clears the color of one cached tab, preserving its alias.
pub(crate) fn set_tab_color(
    index: &Mutex<TabCache>,
    window: WindowHandle,
    tab_index: u32,
    location: &Location,
    color: Option<TabColor>,
) -> bool {
    let mut cache = index
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let Some(entry) = find_entry_mut(&mut cache.tabs, window, tab_index, location) else {
        return false;
    };
    if entry.color == color {
        return true;
    }
    entry.color = color;
    cache.touch();
    true
}

/// Optimistically marks a tab as active in the cache after a click in the
/// overlay, before the next monitor refresh confirms it.
pub(crate) fn set_active_tab(
    index: &Mutex<TabCache>,
    window: WindowHandle,
    tab_index: u32,
) -> bool {
    let mut cache = index
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let mut changed = false;
    for entry in &mut cache.tabs {
        if entry.window == window {
            let active = entry.tab_index == tab_index;
            if entry.active != active {
                entry.active = active;
                changed = true;
            }
        }
    }
    if changed {
        cache.touch();
    }
    changed
}

fn find_entry_mut<'a>(
    entries: &'a mut [TabEntry],
    window: WindowHandle,
    tab_index: u32,
    location: &Location,
) -> Option<&'a mut TabEntry> {
    let exact = entries.iter().position(|entry| {
        entry.window == window
            && entry.tab_index == tab_index
            && entry.location.same_target(location)
    });
    let position = exact.or_else(|| {
        entries
            .iter()
            .position(|entry| entry.window == window && entry.location.same_target(location))
    })?;
    entries.get_mut(position)
}

/// Applies restored snapshot labels to cached tabs by slot and location.
pub(crate) fn apply_snapshot_labels(
    index: &Mutex<TabCache>,
    window: WindowHandle,
    tabs: &[TabSnapshot],
) {
    let mut cache = index
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let mut changed = false;
    for (position, tab) in tabs.iter().enumerate() {
        let Some(entry) = find_entry_mut(&mut cache.tabs, window, position as u32, &tab.location)
        else {
            continue;
        };
        let alias = tab.alias.clone();
        let color = tab.color;
        if entry.alias != alias || entry.color != color {
            entry.alias = alias;
            entry.color = color;
            changed = true;
        }
    }
    if changed {
        cache.touch();
    }
}

/// Removes a just-closed tab from the cache and shifts the indices of later
/// tabs in the same window, so the palette/overlay update before the next refresh.
pub(crate) fn remove_tab(index: &Mutex<TabCache>, window: WindowHandle, tab_index: u32) {
    let mut cache = index
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    cache
        .tabs
        .retain(|entry| !(entry.window == window && entry.tab_index == tab_index));
    for entry in cache.tabs.iter_mut() {
        if entry.window == window && entry.tab_index > tab_index {
            entry.tab_index -= 1;
        }
    }
    cache.touch();
}

/// Writes the cached live labels (aliases and colors) to `aliases.json`.
pub(crate) fn persist_aliases(paths: &Paths, index: &Mutex<TabCache>) {
    let records = index
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .alias_records();
    if records.is_empty() && !paths.aliases_file().exists() {
        return;
    }
    let store = FileAliasStore::new(paths.clone());
    if let Err(error) = LabelService::new(&store).save_records(records) {
        tracing::warn!(%error, "failed to save live aliases");
    }
}

#[cfg(test)]
mod tests;
