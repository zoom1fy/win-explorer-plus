//! Shared tab cache and pure query filtering for the command palette.

use std::sync::Mutex;

use uuid::Uuid;
use wxp_core::{Explorer, ExplorerError, WindowHandle};
use wxp_explorer::ExplorerClient;

/// One tab as shown in the palette.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct TabEntry {
    pub window: WindowHandle,
    pub tab_index: u32,
    pub title: String,
    pub location: String,
    pub active: bool,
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

/// Cache of Explorer tabs shared between the monitor thread, refresh threads
/// and the palette UI. Updated only by replacing the whole vector, so the UI
/// never observes a partially refreshed list.
pub(crate) type TabIndex = std::sync::Arc<Mutex<Vec<TabEntry>>>;

/// Reads all Explorer tabs into `index`.
///
/// Windows that disappear mid-refresh are skipped; the cache is replaced only
/// when the whole pass succeeds, so a transient failure keeps the previous list.
pub(crate) fn refresh_index(
    client: &ExplorerClient,
    index: &Mutex<Vec<TabEntry>>,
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
                location: tab.location.as_navigate_arg().into_owned(),
                active: active == Some(tab.slot.index as usize),
            });
        }
    }
    *index
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner()) = entries;
    Ok(())
}

/// Removes a just-closed tab from the cache and shifts the indices of later
/// tabs in the same window, so the palette updates before the next refresh.
pub(crate) fn remove_tab(index: &Mutex<Vec<TabEntry>>, window: WindowHandle, tab_index: u32) {
    let mut guard = index
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    guard.retain(|entry| !(entry.window == window && entry.tab_index == tab_index));
    for entry in guard.iter_mut() {
        if entry.window == window && entry.tab_index > tab_index {
            entry.tab_index -= 1;
        }
    }
}

/// Filters tabs or commands by a whitespace-separated token query.
///
/// A leading `>` switches to command mode: only commands are searched, by
/// their labels. Matching is case-insensitive substring matching, and every
/// token must match.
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
                let haystack = format!("{} {}", tab.title, tab.location);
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
            location: location.to_owned(),
            active: index == 0,
        }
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
        let index: Mutex<Vec<TabEntry>> = Mutex::new(vec![
            tab(0, "A", r"C:\A"),
            tab(1, "B", r"C:\B"),
            tab(2, "C", r"C:\C"),
            TabEntry {
                window: other,
                tab_index: 0,
                title: "Other".to_owned(),
                location: r"D:\Other".to_owned(),
                active: false,
            },
        ]);

        remove_tab(&index, window, 1);

        let entries = index.lock().expect("lock");
        let summary: Vec<(WindowHandle, u32, &str)> = entries
            .iter()
            .map(|entry| (entry.window, entry.tab_index, entry.title.as_str()))
            .collect();
        assert_eq!(
            summary,
            vec![(window, 0, "A"), (window, 1, "C"), (other, 0, "Other"),]
        );
    }
}
