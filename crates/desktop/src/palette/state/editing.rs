//! Inline alias and preset-name editing state and transitions.

use uuid::Uuid;
use wxp_core::{Location, MAX_ALIAS_CHARS, MAX_LABEL_CHARS, WindowHandle};

use crate::tab_index::{PaletteItem, filter_items};

use super::super::AliasEditRequest;
use super::Palette;

pub(in crate::palette) enum EditMode {
    Alias {
        window: WindowHandle,
        tab_index: u32,
        location: Location,
    },
    PresetRename {
        id: Uuid,
    },
}

/// State kept while the user edits an alias or a preset name in place of the
/// search query.
pub(in crate::palette) struct EditState {
    mode: EditMode,
    saved_query: String,
    saved_selected: usize,
    saved_scroll: usize,
}

impl Palette {
    pub fn is_editing(&self) -> bool {
        self.edit.is_some()
    }

    pub fn is_editing_alias(&self) -> bool {
        matches!(
            self.edit.as_ref().map(|edit| &edit.mode),
            Some(EditMode::Alias { .. })
        )
    }

    pub fn is_editing_preset(&self) -> bool {
        matches!(
            self.edit.as_ref().map(|edit| &edit.mode),
            Some(EditMode::PresetRename { .. })
        )
    }

    /// Enters inline alias editing for the selected tab. Returns `false` when
    /// the selected row is not a tab.
    pub fn begin_alias_edit(&mut self) -> bool {
        if !self.open || self.edit.is_some() {
            return false;
        }
        let Some(PaletteItem::Tab(tab)) = self.selected_item().cloned() else {
            return false;
        };
        self.edit = Some(EditState {
            mode: EditMode::Alias {
                window: tab.window,
                tab_index: tab.tab_index,
                location: tab.location,
            },
            saved_query: std::mem::take(&mut self.query),
            saved_selected: self.selected,
            saved_scroll: self.scroll,
        });
        self.query = tab.alias.unwrap_or_default();
        self.caret_visible = true;
        self.invalidate();
        true
    }

    /// Switches an open palette to inline preset renaming: the search field
    /// holds the current preset name and the result list collapses to a hint.
    pub fn begin_preset_rename(&mut self, id: Uuid, current_name: &str) {
        if !self.open || self.edit.is_some() {
            return;
        }
        self.edit = Some(EditState {
            mode: EditMode::PresetRename { id },
            saved_query: std::mem::take(&mut self.query),
            saved_selected: self.selected,
            saved_scroll: self.scroll,
        });
        self.query = current_name.to_owned();
        self.items.clear();
        self.selected = 0;
        self.scroll = 0;
        self.caret_visible = true;
        self.sync_size();
        self.invalidate();
    }

    /// Returns the preset id and trimmed input while renaming a preset.
    pub fn preset_rename_request(&self) -> Option<(Uuid, String)> {
        let edit = self.edit.as_ref()?;
        let EditMode::PresetRename { id } = edit.mode else {
            return None;
        };
        Some((id, self.query.trim().to_owned()))
    }

    /// Leaves alias editing without changing the query or selection.
    pub fn cancel_alias_edit(&mut self) {
        if !self.is_editing_alias() {
            return;
        }
        let Some(edit) = self.edit.take() else {
            return;
        };
        self.query = edit.saved_query;
        self.selected = edit.saved_selected.min(self.items.len().saturating_sub(1));
        self.scroll = edit.saved_scroll;
        self.clamp_scroll();
        self.caret_visible = true;
        self.invalidate();
    }

    /// Leaves preset renaming and restores the previous command/preset list.
    pub fn cancel_preset_rename(&mut self) {
        if !self.is_editing_preset() {
            return;
        }
        let Some(edit) = self.edit.take() else {
            return;
        };
        self.query = edit.saved_query;
        self.items = filter_items(&self.data, &self.query);
        self.selected = edit.saved_selected.min(self.items.len().saturating_sub(1));
        self.scroll = edit.saved_scroll;
        self.clamp_scroll();
        self.caret_visible = true;
        self.sync_size();
        self.invalidate();
    }

    /// Finishes alias editing and returns the requested tab and raw alias
    /// text (trimmed; empty means "clear"). The previous query and selection
    /// are restored; the caller validates and applies the alias.
    pub fn commit_alias_edit(&mut self) -> Option<AliasEditRequest> {
        if !self.is_editing_alias() {
            return None;
        }
        let edit = self.edit.take()?;
        let EditMode::Alias {
            window,
            tab_index,
            location,
        } = edit.mode
        else {
            return None;
        };
        let raw_alias = self.query.trim().to_owned();
        self.query = edit.saved_query;
        self.selected = edit.saved_selected.min(self.items.len().saturating_sub(1));
        self.scroll = edit.saved_scroll;
        self.clamp_scroll();
        self.caret_visible = true;
        self.invalidate();
        Some(AliasEditRequest {
            window,
            tab_index,
            location,
            raw_alias,
        })
    }

    pub fn push_char(&mut self, ch: char) -> bool {
        if !self.open {
            return false;
        }
        let limit = self.edit.as_ref().map(|edit| match &edit.mode {
            EditMode::Alias { .. } => MAX_ALIAS_CHARS,
            EditMode::PresetRename { .. } => MAX_LABEL_CHARS,
        });
        if !append_query_char(&mut self.query, ch, limit) {
            return false;
        }
        if self.edit.is_some() {
            self.invalidate();
        } else {
            self.refilter();
        }
        true
    }

    pub fn backspace(&mut self) -> bool {
        if !self.open || self.query.pop().is_none() {
            return false;
        }
        if self.edit.is_some() {
            self.invalidate();
        } else {
            self.refilter();
        }
        true
    }
}

/// Appends `ch` to `query`, enforcing a character limit when editing labels.
fn append_query_char(query: &mut String, ch: char, limit: Option<usize>) -> bool {
    if limit.is_some_and(|max| query.chars().count() >= max) {
        return false;
    }
    query.push(ch);
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn editing_query_is_capped_at_alias_or_preset_limit_but_search_is_not() {
        let mut alias = "я".repeat(MAX_ALIAS_CHARS - 1);
        assert!(append_query_char(&mut alias, 'x', Some(MAX_ALIAS_CHARS)));
        assert_eq!(alias.chars().count(), MAX_ALIAS_CHARS);
        assert!(!append_query_char(&mut alias, 'y', Some(MAX_ALIAS_CHARS)));
        assert_eq!(alias.chars().count(), MAX_ALIAS_CHARS);

        let mut preset = "p".repeat(MAX_LABEL_CHARS);
        assert!(!append_query_char(&mut preset, 'q', Some(MAX_LABEL_CHARS)));

        let mut search = "a".repeat(MAX_LABEL_CHARS);
        assert!(append_query_char(&mut search, 'b', None));
        assert_eq!(search.chars().count(), MAX_LABEL_CHARS + 1);
    }
}
