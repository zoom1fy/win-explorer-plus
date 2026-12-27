//! Shared tab cache, live alias/color reconciliation and pure query filtering
//! for the command palette and the tab overlay.

use std::collections::HashSet;
use std::sync::Mutex;
use std::sync::atomic::{AtomicIsize, Ordering};

use uuid::Uuid;
use wxp_core::{
    AliasSnapshot, ExplorerError, Location, TabAliasRecord, TabColor, TabLabel, TabLabels, TabSlot,
    TabSnapshot, WindowHandle, reconcile_locations,
};
use wxp_explorer::ExplorerClient;
use wxp_store::{FileAliasStore, Paths};

use crate::win;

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

/// Actions available in command mode (`>` prefix in the palette).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum PaletteCommand {
    RestoreLast,
    SaveSession,
    SavePreset,
    RestorePreset { id: Uuid, name: String },
    OpenSettings,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct CommandEntry {
    pub label: String,
    pub action: PaletteCommand,
}

/// Everything the palette can search: live tabs and commands.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct PaletteData {
    pub tabs: Vec<TabEntry>,
    pub commands: Vec<CommandEntry>,
}

/// One row of the filtered palette result list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum PaletteItem {
    Tab(TabEntry),
    Command(CommandEntry),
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
    let mut windows = Vec::new();
    for entry in fresh.iter() {
        if !windows.contains(&entry.window) {
            windows.push(entry.window);
        }
    }

    for window in &windows {
        let mut old_entries: Vec<&TabEntry> =
            old.iter().filter(|entry| entry.window == *window).collect();
        old_entries.sort_by_key(|entry| entry.tab_index);
        let mut new_positions: Vec<usize> = fresh
            .iter()
            .enumerate()
            .filter(|(_, entry)| entry.window == *window)
            .map(|(position, _)| position)
            .collect();
        new_positions.sort_by_key(|position| fresh[*position].tab_index);
        if old_entries.is_empty() || new_positions.is_empty() {
            continue;
        }

        let old_locations: Vec<Location> = old_entries
            .iter()
            .map(|entry| entry.location.clone())
            .collect();
        let new_locations: Vec<Location> = new_positions
            .iter()
            .map(|position| fresh[*position].location.clone())
            .collect();
        let mapping = reconcile_locations(&old_locations, &new_locations);
        let mapped_old: HashSet<usize> = mapping.iter().flatten().copied().collect();
        for (slot, (position, old_match)) in new_positions.iter().zip(mapping).enumerate() {
            let source = if let Some(old_index) = old_match {
                Some(old_entries[old_index])
            } else if old_entries.len() == new_positions.len()
                && old_entries.len() > slot
                && !mapped_old.contains(&slot)
            {
                // Same-size strip and the slot was not matched to another
                // position: the tab kept its position but navigated, so its
                // label stays on the slot.
                Some(old_entries[slot])
            } else {
                None
            };
            if let Some(source) = source {
                fresh[*position].alias = source.alias.clone();
                fresh[*position].color = source.color;
            }
        }
    }

    if pending.is_empty() {
        return;
    }
    let observed: HashSet<WindowHandle> = fresh.iter().map(|entry| entry.window).collect();
    let mut remaining = Vec::new();
    for record in pending.drain(..) {
        if !observed.contains(&record.window) {
            remaining.push(record);
            continue;
        }
        let exact = fresh.iter().position(|entry| {
            !entry.has_label()
                && entry.window == record.window
                && entry.tab_index == record.index
                && entry.location.same_target(&record.location)
        });
        let position = exact.or_else(|| {
            fresh.iter().position(|entry| {
                !entry.has_label()
                    && entry.window == record.window
                    && entry.location.same_target(&record.location)
            })
        });
        if let Some(position) = position {
            fresh[position].alias = record.alias;
            fresh[position].color = record.color;
        }
    }
    *pending = remaining;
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
    let snapshot = match AliasSnapshot::new(records) {
        Ok(snapshot) => snapshot,
        Err(error) => {
            tracing::warn!(%error, "live aliases are invalid; not saved");
            return;
        }
    };
    if snapshot.aliases.is_empty() && !paths.aliases_file().exists() {
        return;
    }
    if let Err(error) = FileAliasStore::new(paths.clone()).save(&snapshot) {
        tracing::warn!(%error, "failed to save live aliases");
    }
}

/// Filters tabs or commands by a whitespace-separated token query.
///
/// A leading `>` switches to command mode: only commands are searched, by
/// their labels. Matching is case-insensitive substring matching, and every
/// token must match. Tabs are matched by alias, title and location; commands
/// ignore the alias.
pub(crate) fn filter_items(data: &PaletteData, query: &str) -> Vec<PaletteItem> {
    if let Some(command_query) = query.strip_prefix('>') {
        let tokens = tokens(command_query);
        data.commands
            .iter()
            .filter(|command| matches_tokens(&command.label, &tokens))
            .cloned()
            .map(PaletteItem::Command)
            .collect()
    } else {
        let tokens = tokens(query);
        data.tabs
            .iter()
            .filter(|tab| {
                let haystack = format!(
                    "{} {} {}",
                    tab.alias.as_deref().unwrap_or(""),
                    tab.title,
                    tab.location.as_navigate_arg()
                );
                matches_tokens(&haystack, &tokens)
            })
            .cloned()
            .map(PaletteItem::Tab)
            .collect()
    }
}

fn tokens(query: &str) -> Vec<String> {
    query
        .split_whitespace()
        .map(|token| token.to_lowercase())
        .collect()
}

fn matches_tokens(haystack: &str, tokens: &[String]) -> bool {
    if tokens.is_empty() {
        return true;
    }
    let haystack = haystack.to_lowercase();
    tokens.iter().all(|token| haystack.contains(token))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tab(index: u32, title: &str, location: &str) -> TabEntry {
        TabEntry {
            window: WindowHandle::new(0x100).expect("handle"),
            tab_index: index,
            title: title.to_owned(),
            location: Location::parse(location).expect("location"),
            alias: None,
            color: None,
            active: index == 0,
        }
    }

    fn aliased(mut entry: TabEntry, alias: &str) -> TabEntry {
        entry.alias = Some(alias.to_owned());
        entry
    }

    fn colored(mut entry: TabEntry, color: TabColor) -> TabEntry {
        entry.color = Some(color);
        entry
    }

    fn record(
        window: WindowHandle,
        index: u32,
        location: &str,
        alias: Option<&str>,
        color: Option<TabColor>,
    ) -> TabAliasRecord {
        TabAliasRecord::new(
            window,
            index,
            Location::parse(location).expect("location"),
            alias,
            color,
        )
        .expect("record")
    }

    fn data() -> PaletteData {
        PaletteData {
            tabs: vec![
                tab(0, "Windows", r"C:\Windows"),
                tab(1, "Projects", r"C:\Users\Ivan\Projects"),
                tab(2, "Документы", r"C:\Users\Ivan\Documents"),
            ],
            commands: vec![
                CommandEntry {
                    label: "Restore last session".to_owned(),
                    action: PaletteCommand::RestoreLast,
                },
                CommandEntry {
                    label: "Save current window as preset".to_owned(),
                    action: PaletteCommand::SavePreset,
                },
                CommandEntry {
                    label: "Preset: Work (5t)".to_owned(),
                    action: PaletteCommand::RestorePreset {
                        id: Uuid::from_u128(1),
                        name: "Work".to_owned(),
                    },
                },
            ],
        }
    }

    #[test]
    fn empty_query_returns_every_tab_in_order() {
        let items = filter_items(&data(), "");
        assert_eq!(items.len(), 3);
        assert!(matches!(&items[0], PaletteItem::Tab(tab) if tab.title == "Windows"));
        assert!(matches!(&items[2], PaletteItem::Tab(tab) if tab.title == "Документы"));
    }

    #[test]
    fn tokens_match_title_and_location_case_insensitively() {
        let items = filter_items(&data(), "PROJECTS");
        assert_eq!(items.len(), 1);
        assert!(matches!(&items[0], PaletteItem::Tab(tab) if tab.title == "Projects"));

        let items = filter_items(&data(), "users докум");
        assert_eq!(items.len(), 1);
        assert!(matches!(&items[0], PaletteItem::Tab(tab) if tab.title == "Документы"));

        assert!(filter_items(&data(), "windows projects").is_empty());
    }

    #[test]
    fn aliases_are_searchable_and_used_as_display_title() {
        let mut palette = data();
        palette.tabs[1] = aliased(palette.tabs[1].clone(), "Work");
        let items = filter_items(&palette, "work");
        assert_eq!(items.len(), 1);
        match &items[0] {
            PaletteItem::Tab(tab) => {
                assert_eq!(tab.title, "Projects");
                assert_eq!(tab.display_title(), "Work");
            }
            PaletteItem::Command(_) => panic!("expected a tab"),
        }
        assert_eq!(filter_items(&palette, "projects").len(), 1);
        assert_eq!(palette.tabs[0].display_title(), "Windows");
    }

    #[test]
    fn greater_than_switches_to_command_mode() {
        let items = filter_items(&data(), ">");
        assert_eq!(items.len(), 3);
        assert!(
            items
                .iter()
                .all(|item| matches!(item, PaletteItem::Command(_)))
        );

        let labels = |query: &str| -> Vec<String> {
            filter_items(&data(), query)
                .into_iter()
                .filter_map(|item| match item {
                    PaletteItem::Command(command) => Some(command.label),
                    PaletteItem::Tab(_) => None,
                })
                .collect()
        };
        assert_eq!(labels("> restore"), vec!["Restore last session"]);
        assert_eq!(
            labels("> preset"),
            vec!["Save current window as preset", "Preset: Work (5t)"]
        );
        assert_eq!(labels("> work"), vec!["Preset: Work (5t)"]);
        assert!(labels("> rename").is_empty());

        assert!(filter_items(&data(), "> windows").is_empty());
    }

    #[test]
    fn removes_tab_and_shifts_later_indices_in_the_same_window() {
        let window = WindowHandle::new(0x100).expect("handle");
        let other = WindowHandle::new(0x200).expect("handle");
        let mut other_tab = tab(0, "Other", r"D:\Other");
        other_tab.window = other;
        let cache = Mutex::new(TabCache {
            tabs: vec![
                colored(aliased(tab(0, "A", r"C:\A"), "First"), TabColor::Red),
                tab(1, "B", r"C:\B"),
                aliased(tab(2, "C", r"C:\C"), "Third"),
                other_tab,
            ],
            pending_aliases: Vec::new(),
            revision: 0,
            ..TabCache::default()
        });

        remove_tab(&cache, window, 1);

        let guard = cache.lock().expect("lock");
        type SummaryRow<'a> = (
            WindowHandle,
            u32,
            &'a str,
            Option<&'a str>,
            Option<TabColor>,
        );
        let summary: Vec<SummaryRow<'_>> = guard
            .tabs
            .iter()
            .map(|entry| {
                (
                    entry.window,
                    entry.tab_index,
                    entry.title.as_str(),
                    entry.alias.as_deref(),
                    entry.color,
                )
            })
            .collect();
        assert_eq!(
            summary,
            vec![
                (window, 0, "A", Some("First"), Some(TabColor::Red)),
                (window, 1, "C", Some("Third"), None),
                (other, 0, "Other", None, None),
            ]
        );
        assert_eq!(guard.revision(), 1);
    }

    #[test]
    fn merge_aliases_reconciles_changed_tabs_and_applies_pending_records() {
        let window = WindowHandle::new(0x100).expect("handle");
        let absent = WindowHandle::new(0x900).expect("handle");
        let old = vec![
            colored(
                aliased(tab(0, "Windows", r"C:\Windows"), "System"),
                TabColor::Blue,
            ),
            tab(1, "Users", r"C:\Users"),
            aliased(tab(2, "Projects", r"D:\Projects"), "Code"),
        ];
        let mut fresh = vec![
            tab(0, "Windows", r"C:\Windows"),
            tab(1, "Music", r"E:\Music"),
            tab(2, "Projects", r"D:\Projects"),
        ];
        let mut pending = vec![
            record(
                window,
                1,
                r"E:\Music",
                Some("Tunes"),
                Some(TabColor::Orange),
            ),
            record(absent, 0, r"D:\Other", Some("Later"), None),
        ];

        merge_aliases(&old, &mut fresh, &mut pending);

        assert_eq!(fresh[0].alias.as_deref(), Some("System"));
        assert_eq!(fresh[0].color, Some(TabColor::Blue));
        assert_eq!(fresh[1].alias.as_deref(), Some("Tunes"));
        assert_eq!(fresh[1].color, Some(TabColor::Orange));
        assert_eq!(fresh[2].alias.as_deref(), Some("Code"));
        assert_eq!(pending.len(), 1);
        assert_eq!(pending[0].window, absent);
    }

    #[test]
    fn alias_follows_a_tab_that_navigated_in_place() {
        let old = vec![
            colored(
                aliased(tab(0, "Windows", r"C:\Windows"), "System"),
                TabColor::Red,
            ),
            aliased(tab(1, "Users", r"C:\Users"), "Home"),
        ];
        let mut fresh = vec![
            tab(0, "Windows", r"C:\Windows"),
            tab(1, "Downloads", r"C:\Users\Ivan\Downloads"),
        ];
        let mut pending = Vec::new();

        merge_aliases(&old, &mut fresh, &mut pending);

        assert_eq!(fresh[0].alias.as_deref(), Some("System"));
        assert_eq!(fresh[0].color, Some(TabColor::Red));
        assert_eq!(fresh[1].alias.as_deref(), Some("Home"));
    }

    #[test]
    fn persisted_aliases_match_current_tabs_by_window_and_location() {
        let window = WindowHandle::new(0x100).expect("handle");
        let mut fresh = vec![
            tab(0, "Windows", r"C:\Windows"),
            tab(1, "Projects", r"C:\Users\Ivan\Projects"),
        ];
        let mut pending = vec![record(
            window,
            0,
            r"c:\users\ivan\projects",
            None,
            Some(TabColor::Teal),
        )];

        merge_aliases(&[], &mut fresh, &mut pending);

        assert_eq!(fresh[0].color, None);
        assert_eq!(fresh[1].color, Some(TabColor::Teal));
        assert!(fresh[1].alias.is_none());
        assert!(pending.is_empty());
    }

    #[test]
    fn setting_alias_and_color_preserves_the_other_field() {
        let window = WindowHandle::new(0x100).expect("handle");
        let location = Location::parse(r"C:\A").expect("location");
        let cache = Mutex::new(TabCache {
            tabs: vec![tab(0, "A", r"C:\A")],
            pending_aliases: Vec::new(),
            revision: 0,
            ..TabCache::default()
        });

        assert!(set_tab_color(
            &cache,
            window,
            0,
            &location,
            Some(TabColor::Green)
        ));
        assert!(set_tab_alias(
            &cache,
            window,
            0,
            &location,
            Some("Alpha".to_owned())
        ));
        {
            let guard = cache.lock().expect("lock");
            assert_eq!(guard.tabs[0].alias.as_deref(), Some("Alpha"));
            assert_eq!(guard.tabs[0].color, Some(TabColor::Green));
            assert_eq!(guard.alias_records().len(), 1);
        }
        assert!(set_tab_alias(&cache, window, 0, &location, None));
        {
            let guard = cache.lock().expect("lock");
            assert_eq!(guard.tabs[0].alias, None);
            assert_eq!(guard.tabs[0].color, Some(TabColor::Green));
            assert_eq!(guard.alias_records()[0].color, Some(TabColor::Green));
        }
        assert!(set_tab_color(&cache, window, 0, &location, None));
        {
            let guard = cache.lock().expect("lock");
            assert!(guard.alias_records().is_empty());
            assert_eq!(guard.revision(), 4);
        }
    }

    #[test]
    fn alias_records_cover_only_cached_tabs_with_labels() {
        let window = WindowHandle::new(0x100).expect("handle");
        let cache = TabCache {
            tabs: vec![
                aliased(tab(0, "A", r"C:\A"), "Alpha"),
                tab(1, "B", r"C:\B"),
                colored(tab(2, "C", r"C:\C"), TabColor::Purple),
            ],
            pending_aliases: Vec::new(),
            revision: 0,
            ..TabCache::default()
        };
        let records = cache.alias_records();
        assert_eq!(records.len(), 2);
        assert_eq!(records[0].window, window);
        assert_eq!(records[0].index, 0);
        assert_eq!(records[0].alias.as_deref(), Some("Alpha"));
        assert_eq!(records[0].color, None);
        assert_eq!(records[1].index, 2);
        assert_eq!(records[1].alias, None);
        assert_eq!(records[1].color, Some(TabColor::Purple));
    }

    #[test]
    fn labels_map_and_apply_snapshot_labels_work_by_slot_and_location() {
        let window = WindowHandle::new(0x100).expect("handle");
        let cache = TabCache {
            tabs: vec![
                aliased(colored(tab(0, "A", r"C:\A"), TabColor::Blue), "Alpha"),
                tab(1, "B", r"C:\B"),
            ],
            pending_aliases: Vec::new(),
            revision: 0,
            ..TabCache::default()
        };
        let labels = cache.labels();
        assert_eq!(labels.len(), 1);
        let slot = TabSlot { window, index: 0 };
        let location = Location::parse(r"C:\A").expect("location");
        let label = labels.get(slot, &location).expect("label");
        assert_eq!(label.alias.as_deref(), Some("Alpha"));
        assert_eq!(label.color, Some(TabColor::Blue));

        let index = Mutex::new(cache);
        let mut first = TabSnapshot::new(Location::parse(r"C:\A").expect("location"), "A");
        first.set_alias(Some("Restored")).expect("alias");
        first.set_color(Some(TabColor::Green));
        let second = TabSnapshot::new(Location::parse(r"C:\B").expect("location"), "B");
        apply_snapshot_labels(&index, window, &[first, second]);
        let guard = index.lock().expect("lock");
        assert_eq!(guard.tabs[0].alias.as_deref(), Some("Restored"));
        assert_eq!(guard.tabs[0].color, Some(TabColor::Green));
        assert_eq!(guard.tabs[1].alias, None);
        assert_eq!(guard.revision(), 1);
    }

    #[test]
    fn cache_mutation_wakes_the_registered_overlay_window() {
        use windows::Win32::Foundation::{
            ERROR_CLASS_ALREADY_EXISTS, GetLastError, HINSTANCE, HWND, LPARAM, LRESULT, WPARAM,
        };
        use windows::Win32::System::LibraryLoader::GetModuleHandleW;
        use windows::Win32::UI::WindowsAndMessaging::{
            CreateWindowExW, DefWindowProcW, DestroyWindow, HWND_MESSAGE, MSG, PM_REMOVE,
            PeekMessageW, RegisterClassExW, WINDOW_EX_STYLE, WNDCLASS_STYLES, WNDCLASSEXW,
            WS_POPUP,
        };
        use windows::core::PCWSTR;

        unsafe extern "system" fn wake_proc(
            hwnd: HWND,
            msg: u32,
            wparam: WPARAM,
            lparam: LPARAM,
        ) -> LRESULT {
            // SAFETY: default handling for our message-only test window.
            unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
        }

        let class_name: Vec<u16> = "WxpTabCacheWakeTest\0".encode_utf16().collect();
        let title: Vec<u16> = "WinExplorer+ cache wake test\0".encode_utf16().collect();
        // SAFETY: a null module name requests this executable's module handle.
        let module = unsafe { GetModuleHandleW(PCWSTR::null()) }.expect("module handle");
        let hinstance = HINSTANCE(module.0);
        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            style: WNDCLASS_STYLES(0),
            lpfnWndProc: Some(wake_proc),
            hInstance: hinstance,
            lpszClassName: PCWSTR(class_name.as_ptr()),
            ..Default::default()
        };
        // SAFETY: `wc` is fully initialized with cbSize and a valid class name.
        let atom = unsafe { RegisterClassExW(&wc) };
        assert!(atom != 0 || unsafe { GetLastError() } == ERROR_CLASS_ALREADY_EXISTS);
        // SAFETY: creates a hidden message-only window that is never shown.
        let hwnd = unsafe {
            CreateWindowExW(
                WINDOW_EX_STYLE(0),
                PCWSTR(class_name.as_ptr()),
                PCWSTR(title.as_ptr()),
                WS_POPUP,
                0,
                0,
                0,
                0,
                Some(HWND_MESSAGE),
                None,
                Some(hinstance),
                None,
            )
        }
        .expect("message-only window");

        let cache = Mutex::new(TabCache::default());
        cache.lock().expect("lock").set_overlay_wake(win::raw(hwnd));
        cache.lock().expect("lock").set_pending_aliases(Vec::new());

        let mut message = MSG::default();
        // SAFETY: `message` is a valid out pointer; peeks only this test window.
        let received = unsafe { PeekMessageW(&mut message, Some(hwnd), 0, 0, PM_REMOVE) };
        assert!(received.as_bool());
        assert_eq!(message.message, win::OVERLAY_WAKE_MESSAGE);
        assert_eq!(message.lParam, LPARAM(0));

        cache.lock().expect("lock").set_overlay_wake(0);
        cache.lock().expect("lock").set_pending_aliases(Vec::new());
        // SAFETY: `message` is a valid out pointer; peeks only this test window.
        assert!(!unsafe { PeekMessageW(&mut message, Some(hwnd), 0, 0, PM_REMOVE) }.as_bool());
        // SAFETY: destroys our own test window.
        let _ = unsafe { DestroyWindow(hwnd) };
    }
}
