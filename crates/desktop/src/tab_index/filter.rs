//! Palette query model and pure filtering for tabs and `>` commands.

use uuid::Uuid;

use super::TabEntry;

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
    use wxp_core::{Location, WindowHandle};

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
}
