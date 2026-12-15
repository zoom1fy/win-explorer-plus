use serde::{Deserialize, Serialize};

use super::session::validate_label;
use super::{DomainError, Location, TabSnapshot, WindowHandle};

/// Version of the persisted `aliases.json` format.
pub const ALIAS_SCHEMA_VERSION: u32 = 1;

/// Trims and validates a user-visible tab alias.
pub fn validate_alias(value: &str) -> Result<String, DomainError> {
    validate_label(value, DomainError::InvalidAlias)
}

/// Persisted alias of one live Explorer tab, keyed by its window and position.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TabAliasRecord {
    pub window: WindowHandle,
    pub index: u32,
    pub location: Location,
    pub alias: String,
}

impl TabAliasRecord {
    pub fn new(
        window: WindowHandle,
        index: u32,
        location: Location,
        alias: &str,
    ) -> Result<Self, DomainError> {
        let record = Self {
            window,
            index,
            location,
            alias: validate_alias(alias)?,
        };
        record.validate()?;
        Ok(record)
    }

    pub fn validate(&self) -> Result<(), DomainError> {
        validate_alias(&self.alias)?;
        Ok(())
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
    fn validates_aliases_and_snapshot() {
        assert_eq!(validate_alias("  Work  ").expect("alias"), "Work");
        assert!(validate_alias("   ").is_err());
        assert!(validate_alias("line\nbreak").is_err());

        let handle = WindowHandle::new(0x10).expect("handle");
        let record =
            TabAliasRecord::new(handle, 1, location(r"C:\Windows"), "System").expect("record");
        let snapshot = AliasSnapshot::new(vec![record]).expect("snapshot");
        let json = serde_json::to_string_pretty(&snapshot).expect("serialize");
        let back: AliasSnapshot = serde_json::from_str(&json).expect("deserialize");
        assert_eq!(snapshot, back);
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
