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
mod tests {
    use super::*;

    fn location(raw: &str) -> Location {
        Location::parse(raw).expect("location")
    }

    fn tab(raw: &str, alias: Option<&str>) -> TabSnapshot {
        let mut tab = TabSnapshot::new(location(raw), "title");
        if let Some(alias) = alias {
            tab.set_alias(Some(alias)).expect("alias");
        }
        tab
    }

    #[test]
    fn color_names_parse_and_format() {
        for color in TabColor::ALL {
            assert_eq!(TabColor::parse(color.as_str()), Some(color));
            assert_eq!(TabColor::parse(&color.as_str().to_uppercase()), Some(color));
        }
        assert_eq!(TabColor::parse("nope"), None);
        assert_eq!(
            serde_json::from_str::<TabColor>("\"teal\"").expect("deserialize"),
            TabColor::Teal
        );
    }

    #[test]
    fn labels_match_slot_and_location_case_insensitively() {
        let window = WindowHandle::new(0x10).expect("handle");
        let slot = TabSlot { window, index: 1 };
        let mut labels = TabLabels::default();
        labels.insert(
            slot,
            location(r"C:\Work"),
            TabLabel::new(Some(" Job "), Some(TabColor::Teal)).expect("label"),
        );
        assert_eq!(
            labels
                .get(slot, &location(r"c:\work"))
                .expect("label")
                .alias
                .as_deref(),
            Some("Job")
        );
        assert!(
            labels
                .get(TabSlot { window, index: 0 }, &location(r"C:\Work"),)
                .is_none()
        );
        assert!(labels.get(slot, &location(r"C:\Other")).is_none());

        let record =
            TabAliasRecord::new(window, 1, location(r"C:\Work"), None, Some(TabColor::Blue))
                .expect("record");
        let from_records = TabLabels::from_records(&[record]);
        assert_eq!(
            from_records
                .get(slot, &location(r"C:\Work"))
                .expect("label")
                .color,
            Some(TabColor::Blue)
        );
    }

    #[test]
    fn validates_aliases_and_snapshot() {
        assert_eq!(validate_alias("  Work  ").expect("alias"), "Work");
        assert!(validate_alias("   ").is_err());
        assert!(validate_alias("line\nbreak").is_err());
        assert!(validate_alias(&"x".repeat(MAX_ALIAS_CHARS)).is_ok());
        assert!(validate_alias(&"x".repeat(MAX_ALIAS_CHARS + 1)).is_err());
        assert!(validate_alias(&"я".repeat(MAX_ALIAS_CHARS + 1)).is_err());

        let handle = WindowHandle::new(0x10).expect("handle");
        let record = TabAliasRecord::new(
            handle,
            1,
            location(r"C:\Windows"),
            Some("System"),
            Some(TabColor::Blue),
        )
        .expect("record");
        let color_only = TabAliasRecord::new(
            handle,
            2,
            location(r"C:\Users"),
            None,
            Some(TabColor::Green),
        )
        .expect("color-only record");
        let snapshot = AliasSnapshot::new(vec![record, color_only]).expect("snapshot");
        let json = serde_json::to_string_pretty(&snapshot).expect("serialize");
        let back: AliasSnapshot = serde_json::from_str(&json).expect("deserialize");
        assert_eq!(snapshot, back);
        assert!(TabAliasRecord::new(handle, 3, location(r"C:\"), None, None).is_err());
    }

    #[test]
    fn loads_schema_v1_alias_records() {
        let json = r#"{
            "schema": 1,
            "aliases": [{
                "window": 4096,
                "index": 0,
                "location": { "kind": "path", "value": "C:\\Windows" },
                "alias": "System"
            }]
        }"#;
        let snapshot: AliasSnapshot = serde_json::from_str(json).expect("v1 snapshot");
        snapshot.validate().expect("v1 stays valid");
        assert_eq!(snapshot.aliases[0].alias.as_deref(), Some("System"));
        assert_eq!(snapshot.aliases[0].color, None);
    }

    #[test]
    fn cycles_tab_colors_and_wraps_to_none() {
        let mut current = None;
        let mut seen = Vec::new();
        for _ in 0..TabColor::ALL.len() {
            current = TabColor::after(current);
            seen.push(current.expect("color"));
        }
        assert_eq!(seen, TabColor::ALL);
        assert_eq!(TabColor::after(current), None);
    }

    #[test]
    fn rejects_newer_alias_schema() {
        let snapshot = AliasSnapshot {
            schema: ALIAS_SCHEMA_VERSION + 1,
            aliases: Vec::new(),
        };
        assert!(matches!(
            snapshot.validate(),
            Err(DomainError::SchemaTooNew { .. })
        ));
    }

    #[test]
    fn reconcile_keeps_aliases_when_tabs_are_inserted_and_removed() {
        let old = vec![
            tab(r"C:\Windows", Some("System")),
            tab(r"C:\Users", None),
            tab(r"D:\Projects", Some("Code")),
        ];
        let new = vec![
            tab(r"C:\Windows", None),
            tab(r"D:\Projects", None),
            tab(r"E:\Music", None),
        ];

        let mapping = reconcile(&old, &new);
        assert_eq!(mapping, vec![Some(0), Some(2), None]);
        assert_eq!(
            mapping[0].and_then(|index| old[index].alias.as_deref()),
            Some("System")
        );
        assert_eq!(
            mapping[1].and_then(|index| old[index].alias.as_deref()),
            Some("Code")
        );

        let inserted = reconcile(
            &old,
            &[old[0].clone(), tab(r"E:\Music", None), old[2].clone()],
        );
        assert_eq!(inserted, vec![Some(0), None, Some(2)]);
    }

    #[test]
    fn reconcile_maps_duplicate_locations_one_to_one_in_order() {
        let old = vec![location(r"C:\A"), location(r"C:\B")];
        let new = vec![location(r"C:\A"), location(r"C:\B"), location(r"C:\B")];

        let mapping = reconcile_locations(&old, &new);
        assert_eq!(mapping, vec![Some(0), Some(1), None]);
    }

    #[test]
    fn reconcile_is_case_insensitive_for_paths_and_handles_empty_lists() {
        let old = vec![tab(r"C:\Windows", Some("System"))];
        let new = vec![tab(r"c:\windows", None)];
        assert_eq!(reconcile(&old, &new), vec![Some(0)]);
        assert!(reconcile_locations(&[], &[]).is_empty());
        let old_locations = vec![location(r"C:\Windows")];
        let new_locations = vec![location(r"C:\Other")];
        assert_eq!(
            reconcile_locations(&old_locations, &new_locations),
            vec![None]
        );
    }
}
