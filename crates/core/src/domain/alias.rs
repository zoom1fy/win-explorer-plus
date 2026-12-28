use std::collections::HashSet;

use serde::{Deserialize, Serialize};

use super::session::{MAX_ALIAS_CHARS, validate_label};
use super::{DomainError, Location, TabSlot, TabSnapshot, WindowHandle};

/// Version of the persisted `aliases.json` format (v2 adds optional colors and
/// optional aliases; v1 files with a required alias still load).
pub const ALIAS_SCHEMA_VERSION: u32 = 2;

/// Built-in tab color tags (RGB values live in the desktop UI layer).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TabColor {
    Red,
    Orange,
    Yellow,
    Green,
    Teal,
    Blue,
    Purple,
    Gray,
}

impl TabColor {
    pub const ALL: [Self; 8] = [
        Self::Red,
        Self::Orange,
        Self::Yellow,
        Self::Green,
        Self::Teal,
        Self::Blue,
        Self::Purple,
        Self::Gray,
    ];

    /// Cycles `None -> Red -> ... -> Gray -> None`.
    pub fn after(current: Option<Self>) -> Option<Self> {
        match current {
            None => Some(Self::ALL[0]),
            Some(color) => {
                let index = Self::ALL
                    .iter()
                    .position(|item| *item == color)
                    .unwrap_or(Self::ALL.len() - 1);
                Self::ALL.get(index + 1).copied()
            }
        }
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Red => "red",
            Self::Orange => "orange",
            Self::Yellow => "yellow",
            Self::Green => "green",
            Self::Teal => "teal",
            Self::Blue => "blue",
            Self::Purple => "purple",
            Self::Gray => "gray",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        let lowered = value.trim().to_lowercase();
        Self::ALL
            .into_iter()
            .find(|color| color.as_str() == lowered)
    }
}

/// Trims and validates a user-visible tab alias.
pub fn validate_alias(value: &str) -> Result<String, DomainError> {
    validate_label(value, DomainError::InvalidAlias, MAX_ALIAS_CHARS)
}

/// Optional alias and color shared by snapshots, `aliases.json` and the live cache.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TabLabel {
    pub alias: Option<String>,
    pub color: Option<TabColor>,
}

impl TabLabel {
    pub fn new(alias: Option<&str>, color: Option<TabColor>) -> Result<Self, DomainError> {
        Ok(Self {
            alias: alias.map(validate_alias).transpose()?,
            color,
        })
    }

    pub fn is_empty(&self) -> bool {
        self.alias.is_none() && self.color.is_none()
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct TabLabelEntry {
    slot: TabSlot,
    location: Location,
    label: TabLabel,
}

/// Label lookup keyed by slot and validated against location.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TabLabels {
    entries: Vec<TabLabelEntry>,
}

impl TabLabels {
    pub fn insert(&mut self, slot: TabSlot, location: Location, label: TabLabel) {
        if label.is_empty() {
            return;
        }
        self.entries.push(TabLabelEntry {
            slot,
            location,
            label,
        });
    }

    pub fn get(&self, slot: TabSlot, location: &Location) -> Option<&TabLabel> {
        self.entries
            .iter()
            .rev()
            .find(|entry| entry.slot == slot && entry.location.same_target(location))
            .map(|entry| &entry.label)
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn from_records(records: &[TabAliasRecord]) -> Self {
        let mut labels = Self::default();
        for record in records {
            labels.insert(record.slot(), record.location.clone(), record.label());
        }
        labels
    }
}

/// One live tab slot together with its current label.
///
/// Used by [`reconcile_live_labels`] to transfer labels from the previous cache
/// snapshot to a freshly observed one. `label` may be empty.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LabeledTab {
    pub window: WindowHandle,
    pub index: u32,
    pub location: Location,
    pub label: TabLabel,
}

/// Reconciles labels between two refreshes of the live tab cache.
///
/// For every window present in both `old` and `fresh`, labels are transferred
/// by LCS on locations; when the strip keeps its size, a tab that navigated in
/// place keeps the label of its slot. Then persisted `pending` records are
/// attached to matching unlabeled tabs of observed windows; records for absent
/// windows stay in `pending`.
pub fn reconcile_live_labels(
    old: &[LabeledTab],
    fresh: &mut [LabeledTab],
    pending: &mut Vec<TabAliasRecord>,
) {
    let mut windows: Vec<WindowHandle> = Vec::new();
    for entry in fresh.iter() {
        if !windows.contains(&entry.window) {
            windows.push(entry.window);
        }
    }

    for window in &windows {
        let mut old_entries: Vec<&LabeledTab> =
            old.iter().filter(|entry| entry.window == *window).collect();
        old_entries.sort_by_key(|entry| entry.index);
        let mut new_positions: Vec<usize> = fresh
            .iter()
            .enumerate()
            .filter(|(_, entry)| entry.window == *window)
            .map(|(position, _)| position)
            .collect();
        new_positions.sort_by_key(|position| fresh[*position].index);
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
                fresh[*position].label = source.label.clone();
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
            entry.label.is_empty()
                && entry.window == record.window
                && entry.index == record.index
                && entry.location.same_target(&record.location)
        });
        let position = exact.or_else(|| {
            fresh.iter().position(|entry| {
                entry.label.is_empty()
                    && entry.window == record.window
                    && entry.location.same_target(&record.location)
            })
        });
        if let Some(position) = position {
            fresh[position].label = record.label();
        }
    }
    *pending = remaining;
}

/// Persisted label (alias and/or color) of one live Explorer tab, keyed by its
/// window and position.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TabAliasRecord {
    pub window: WindowHandle,
    pub index: u32,
    pub location: Location,
    #[serde(default)]
    pub alias: Option<String>,
    #[serde(default)]
    pub color: Option<TabColor>,
}

impl TabAliasRecord {
    pub fn new(
        window: WindowHandle,
        index: u32,
        location: Location,
        alias: Option<&str>,
        color: Option<TabColor>,
    ) -> Result<Self, DomainError> {
        let alias = alias.map(validate_alias).transpose()?;
        let record = Self {
            window,
            index,
            location,
            alias,
            color,
        };
        record.validate()?;
        Ok(record)
    }

    pub fn validate(&self) -> Result<(), DomainError> {
        if self.alias.is_none() && self.color.is_none() {
            return Err(DomainError::InvalidAlias(
                "either an alias or a color is required",
            ));
        }
        if let Some(alias) = &self.alias {
            validate_alias(alias)?;
        }
        Ok(())
    }

    pub fn slot(&self) -> TabSlot {
        TabSlot {
            window: self.window,
            index: self.index,
        }
    }

    pub fn label(&self) -> TabLabel {
        TabLabel {
            alias: self.alias.clone(),
            color: self.color,
        }
    }
}

/// Persisted live tab aliases (`aliases.json`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AliasSnapshot {
    #[serde(default = "default_alias_schema")]
    pub schema: u32,
    #[serde(default)]
    pub aliases: Vec<TabAliasRecord>,
}

impl Default for AliasSnapshot {
    fn default() -> Self {
        Self {
            schema: ALIAS_SCHEMA_VERSION,
            aliases: Vec::new(),
        }
    }
}

impl AliasSnapshot {
    pub fn new(aliases: Vec<TabAliasRecord>) -> Result<Self, DomainError> {
        let snapshot = Self {
            schema: ALIAS_SCHEMA_VERSION,
            aliases,
        };
        snapshot.validate()?;
        Ok(snapshot)
    }

    pub fn validate(&self) -> Result<(), DomainError> {
        if self.schema > ALIAS_SCHEMA_VERSION {
            return Err(DomainError::SchemaTooNew {
                found: self.schema,
                supported: ALIAS_SCHEMA_VERSION,
            });
        }
        for record in &self.aliases {
            record.validate()?;
        }
        Ok(())
    }
}

/// For each item of `new`, returns the index of the matching item in `old`
/// (or `None`) using a longest-common-subsequence match on locations.
///
/// Locations are compared with [`Location::same_target`] (case-insensitive for
/// paths), so inserted, removed or reordered tabs keep their aliases attached
/// to the tab they belong to.
pub fn reconcile_locations(old: &[Location], new: &[Location]) -> Vec<Option<usize>> {
    let old_len = old.len();
    let new_len = new.len();
    let mut lengths = vec![vec![0usize; new_len + 1]; old_len + 1];
    for i in (0..old_len).rev() {
        for j in (0..new_len).rev() {
            lengths[i][j] = if old[i].same_target(&new[j]) {
                lengths[i + 1][j + 1] + 1
            } else {
                lengths[i + 1][j].max(lengths[i][j + 1])
            };
        }
    }

    let mut mapping = vec![None; new_len];
    let (mut old_index, mut new_index) = (0, 0);
    while old_index < old_len && new_index < new_len {
        if old[old_index].same_target(&new[new_index]) {
            mapping[new_index] = Some(old_index);
            old_index += 1;
            new_index += 1;
        } else if lengths[old_index + 1][new_index] >= lengths[old_index][new_index + 1] {
            old_index += 1;
        } else {
            new_index += 1;
        }
    }
    mapping
}

/// Same as [`reconcile_locations`] for tab snapshots.
pub fn reconcile(old: &[TabSnapshot], new: &[TabSnapshot]) -> Vec<Option<usize>> {
    let old_locations: Vec<Location> = old.iter().map(|tab| tab.location.clone()).collect();
    let new_locations: Vec<Location> = new.iter().map(|tab| tab.location.clone()).collect();
    reconcile_locations(&old_locations, &new_locations)
}

fn default_alias_schema() -> u32 {
    ALIAS_SCHEMA_VERSION
}

#[cfg(test)]
mod tests;
