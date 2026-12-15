//! Shared tab cache, live alias reconciliation and pure query filtering for
//! the command palette.

use std::collections::HashSet;
use std::sync::Mutex;

use uuid::Uuid;
use wxp_core::{
    Explorer, ExplorerError, Location, TabAliasRecord, WindowHandle, reconcile_locations,
};
use wxp_explorer::ExplorerClient;

/// One tab as shown in the palette.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct TabEntry {
    pub window: WindowHandle,
    pub tab_index: u32,
    pub title: String,
    pub location: Location,
    pub alias: Option<String>,
    pub active: bool,
}

impl TabEntry {
    /// Name shown as the row title: the user alias when set, otherwise the
    /// title reported by Explorer.
    pub(crate) fn display_title(&self) -> &str {
        self.alias.as_deref().unwrap_or(&self.title)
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

/// Cache of Explorer tabs plus persisted aliases waiting to be re-attached
/// after an application restart.
///
/// Shared between the monitor thread, refresh threads and the palette UI.
/// The list is replaced as a whole, so the UI never observes a partial refresh.
#[derive(Default)]
pub(crate) struct TabCache {
    tabs: Vec<TabEntry>,
    pending_aliases: Vec<TabAliasRecord>,
}

impl TabCache {
    pub(crate) fn entries(&self) -> &[TabEntry] {
        &self.tabs
    }

    pub(crate) fn set_pending_aliases(&mut self, aliases: Vec<TabAliasRecord>) {
        self.pending_aliases = aliases;
    }

    /// Aliases of the cached tabs, ready to be persisted to `aliases.json`.
    pub(crate) fn alias_records(&self) -> Vec<TabAliasRecord> {
        self.tabs
            .iter()
            .filter_map(|tab| {
                tab.alias.as_ref().map(|alias| TabAliasRecord {
                    window: tab.window,
                    index: tab.tab_index,
                    location: tab.location.clone(),
                    alias: alias.clone(),
                })
            })
            .collect()
    }
}

/// Shared cache handle.
pub(crate) type TabIndex = std::sync::Arc<Mutex<TabCache>>;

/// Reads all Explorer tabs into `index`, keeping live aliases attached to
/// their tabs and re-applying persisted aliases loaded at startup.
///
/// Windows that disappear mid-refresh are skipped; the cache is replaced only
/// when the whole pass succeeds, so a transient failure keeps the previous list.
pub(crate) fn refresh_index(
    client: &ExplorerClient,
    index: &Mutex<TabCache>,
) -> Result<(), ExplorerError> {
    let windows = client.windows()?;
    let mut entries = Vec::new();
    for window in &windows {
        let tabs = match client.tabs(window.handle) {
            Ok(tabs) => tabs,
            Err(ExplorerError::WindowGone) => continue,
            Err(error) => return Err(error),
        };
        let active = client.active_tab(window.handle).ok().flatten();
        for tab in tabs {
            entries.push(TabEntry {
                window: window.handle,
                tab_index: tab.slot.index,
                title: tab.title,
                location: tab.location,
                alias: None,
                active: active == Some(tab.slot.index as usize),
            });
        }
    }

    let mut cache = index
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let mut pending = std::mem::take(&mut cache.pending_aliases);
    merge_aliases(&cache.tabs, &mut entries, &mut pending);
    cache.pending_aliases = pending;
    cache.tabs = entries;
    Ok(())
}

/// Applies old-cache aliases to `fresh` (one window at a time, matching tabs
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
            let alias = if let Some(old_index) = old_match {
                old_entries[old_index].alias.clone()
            } else if old_entries.len() == new_positions.len()
                && old_entries.len() > slot
                && !mapped_old.contains(&slot)
            {
                // Same-size strip and the slot was not matched to another
                // position: the tab kept its position but navigated, so its
                // alias stays on the slot.
                old_entries[slot].alias.clone()
            } else {
                None
            };
            if let Some(alias) = alias {
                fresh[*position].alias = Some(alias);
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
            entry.window == record.window
                && entry.tab_index == record.index
                && entry.alias.is_none()
                && entry.location.same_target(&record.location)
        });
        let position = exact.or_else(|| {
            fresh.iter().position(|entry| {
                entry.window == record.window
                    && entry.alias.is_none()
                    && entry.location.same_target(&record.location)
            })
        });
        if let Some(position) = position {
            fresh[position].alias = Some(record.alias);
        }
    }
    *pending = remaining;
}

/// Sets or clears the alias of one cached tab. Returns `false` when the tab
/// is no longer present in the cache.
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
    let exact = cache.tabs.iter().position(|entry| {
        entry.window == window
            && entry.tab_index == tab_index
            && entry.location.same_target(location)
    });
    let position = exact.or_else(|| {
        cache
            .tabs
            .iter()
            .position(|entry| entry.window == window && entry.location.same_target(location))
    });
    let Some(position) = position else {
        return false;
    };
    cache.tabs[position].alias = alias;
    true
}

/// Removes a just-closed tab from the cache and shifts the indices of later
/// tabs in the same window, so the palette updates before the next refresh.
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
            active: index == 0,
        }
    }

    fn aliased(mut entry: TabEntry, alias: &str) -> TabEntry {
        entry.alias = Some(alias.to_owned());
        entry
    }

    fn record(window: WindowHandle, index: u32, location: &str, alias: &str) -> TabAliasRecord {
        TabAliasRecord::new(
            window,
            index,
            Location::parse(location).expect("location"),
            alias,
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
                    label: "Save current as preset".to_owned(),
                    action: PaletteCommand::SavePreset,
                },
                CommandEntry {
                    label: "Restore preset: Work (2w/5t)".to_owned(),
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

        let items = filter_items(&data(), "> restore");
        let labels: Vec<&str> = items
            .iter()
            .filter_map(|item| match item {
                PaletteItem::Command(command) => Some(command.label.as_str()),
                PaletteItem::Tab(_) => None,
            })
            .collect();
        assert_eq!(
            labels,
            vec!["Restore last session", "Restore preset: Work (2w/5t)"]
        );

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
                aliased(tab(0, "A", r"C:\A"), "First"),
                tab(1, "B", r"C:\B"),
                aliased(tab(2, "C", r"C:\C"), "Third"),
                other_tab,
            ],
            pending_aliases: Vec::new(),
        });

        remove_tab(&cache, window, 1);

        let guard = cache.lock().expect("lock");
        let summary: Vec<(WindowHandle, u32, &str, Option<&str>)> = guard
            .tabs
            .iter()
            .map(|entry| {
                (
                    entry.window,
                    entry.tab_index,
                    entry.title.as_str(),
                    entry.alias.as_deref(),
                )
            })
            .collect();
        assert_eq!(
            summary,
            vec![
                (window, 0, "A", Some("First")),
                (window, 1, "C", Some("Third")),
                (other, 0, "Other", None),
            ]
        );
    }

    #[test]
    fn merge_aliases_reconciles_changed_tabs_and_applies_pending_records() {
        let window = WindowHandle::new(0x100).expect("handle");
        let absent = WindowHandle::new(0x900).expect("handle");
        let old = vec![
            aliased(tab(0, "Windows", r"C:\Windows"), "System"),
            tab(1, "Users", r"C:\Users"),
            aliased(tab(2, "Projects", r"D:\Projects"), "Code"),
        ];
        let mut fresh = vec![
            tab(0, "Windows", r"C:\Windows"),
            tab(1, "Music", r"E:\Music"),
            tab(2, "Projects", r"D:\Projects"),
        ];
        let mut pending = vec![
            record(window, 1, r"E:\Music", "Tunes"),
            record(absent, 0, r"D:\Other", "Later"),
        ];

        merge_aliases(&old, &mut fresh, &mut pending);

        assert_eq!(fresh[0].alias.as_deref(), Some("System"));
        assert_eq!(fresh[1].alias.as_deref(), Some("Tunes"));
        assert_eq!(fresh[2].alias.as_deref(), Some("Code"));
        assert_eq!(pending.len(), 1);
        assert_eq!(pending[0].window, absent);
    }

    #[test]
    fn alias_follows_a_tab_that_navigated_in_place() {
        let old = vec![
            aliased(tab(0, "Windows", r"C:\Windows"), "System"),
            aliased(tab(1, "Users", r"C:\Users"), "Home"),
        ];
        let mut fresh = vec![
            tab(0, "Windows", r"C:\Windows"),
            tab(1, "Downloads", r"C:\Users\Ivan\Downloads"),
        ];
        let mut pending = Vec::new();

        merge_aliases(&old, &mut fresh, &mut pending);

        assert_eq!(fresh[0].alias.as_deref(), Some("System"));
        assert_eq!(fresh[1].alias.as_deref(), Some("Home"));
    }

    #[test]
    fn persisted_aliases_match_current_tabs_by_window_and_location() {
        let window = WindowHandle::new(0x100).expect("handle");
        let mut fresh = vec![
            tab(0, "Windows", r"C:\Windows"),
            tab(1, "Projects", r"C:\Users\Ivan\Projects"),
        ];
        let mut pending = vec![record(window, 0, r"c:\users\ivan\projects", "Work")];

        merge_aliases(&[], &mut fresh, &mut pending);

        assert_eq!(fresh[0].alias, None);
        assert_eq!(fresh[1].alias.as_deref(), Some("Work"));
        assert!(pending.is_empty());
    }

    #[test]
    fn alias_records_cover_only_cached_tabs_with_aliases() {
        let window = WindowHandle::new(0x100).expect("handle");
        let cache = TabCache {
            tabs: vec![aliased(tab(0, "A", r"C:\A"), "Alpha"), tab(1, "B", r"C:\B")],
            pending_aliases: Vec::new(),
        };
        let records = cache.alias_records();
        assert_eq!(records.len(), 1);
        assert_eq!(records[0].window, window);
        assert_eq!(records[0].index, 0);
        assert_eq!(records[0].alias, "Alpha");
    }
}
