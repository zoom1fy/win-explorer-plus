use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::session::{MAX_LABEL_CHARS, UnixSeconds};
use super::{DomainError, SCHEMA_VERSION, WindowSnapshot};

/// A named, persisted set of windows and tabs.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Preset {
    #[serde(default = "default_schema")]
    pub schema: u32,
    pub id: Uuid,
    pub name: String,
    pub created_at: UnixSeconds,
    pub updated_at: UnixSeconds,
    pub windows: Vec<WindowSnapshot>,
}

impl Preset {
    pub fn new(
        name: &str,
        windows: Vec<WindowSnapshot>,
        id: Uuid,
        now: UnixSeconds,
    ) -> Result<Self, DomainError> {
        let name = Self::validate_name(name)?;
        if windows.is_empty() {
            return Err(DomainError::InvalidName(
                "a preset must contain at least one window",
            ));
        }
        let preset = Self {
            schema: SCHEMA_VERSION,
            id,
            name,
            created_at: now,
            updated_at: now,
            windows,
        };
        preset.validate()?;
        Ok(preset)
    }

    /// Trims and validates a user-visible preset name.
    pub fn validate_name(name: &str) -> Result<String, DomainError> {
        let trimmed = name.trim();
        if trimmed.is_empty() {
            return Err(DomainError::InvalidName("name must not be empty"));
        }
        if trimmed.chars().count() > MAX_LABEL_CHARS {
            return Err(DomainError::InvalidName(
                "name must be at most 120 characters",
            ));
        }
        if trimmed.chars().any(char::is_control) {
            return Err(DomainError::InvalidName(
                "name must not contain control characters",
            ));
        }
        Ok(trimmed.to_owned())
    }

    pub fn rename(&mut self, name: &str, now: UnixSeconds) -> Result<(), DomainError> {
        self.name = Self::validate_name(name)?;
        self.updated_at = now;
        Ok(())
    }

    pub fn validate(&self) -> Result<(), DomainError> {
        if self.schema > SCHEMA_VERSION {
            return Err(DomainError::SchemaTooNew {
                found: self.schema,
                supported: SCHEMA_VERSION,
            });
        }
        Self::validate_name(&self.name)?;
        if self.windows.is_empty() {
            return Err(DomainError::InvalidName(
                "a preset must contain at least one window",
            ));
        }
        for window in &self.windows {
            window.validate()?;
        }
        Ok(())
    }

    pub fn tab_count(&self) -> usize {
        self.windows.iter().map(WindowSnapshot::tab_count).sum()
    }

    pub fn meta(&self) -> PresetMeta {
        PresetMeta {
            id: self.id,
            name: self.name.clone(),
            windows: self.windows.len(),
            tabs: self.tab_count(),
            updated_at: self.updated_at,
        }
    }
}

/// Lightweight preset description used by list views.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PresetMeta {
    pub id: Uuid,
    pub name: String,
    pub windows: usize,
    pub tabs: usize,
    pub updated_at: UnixSeconds,
}

fn default_schema() -> u32 {
    SCHEMA_VERSION
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::{Location, TabSnapshot, WindowSnapshot};

    fn sample_window() -> WindowSnapshot {
        let tab = TabSnapshot::new(Location::parse(r"C:\Windows").expect("location"), "Windows");
        WindowSnapshot::new(vec![tab], 0).expect("window")
    }

    #[test]
    fn trims_name() {
        let preset =
            Preset::new("  Работа  ", vec![sample_window()], Uuid::new_v4(), 0).expect("preset");
        assert_eq!(preset.name, "Работа");
    }

    #[test]
    fn rejects_bad_names() {
        assert!(Preset::validate_name("").is_err());
        assert!(Preset::validate_name("   ").is_err());
        assert!(Preset::validate_name(&"x".repeat(121)).is_err());
        assert!(Preset::validate_name("bad\nname").is_err());
    }

    #[test]
    fn rejects_empty_windows() {
        let result = Preset::new("Empty", Vec::new(), Uuid::new_v4(), 0);
        assert!(matches!(result, Err(DomainError::InvalidName(_))));
    }

    #[test]
    fn round_trips_through_json() {
        let preset =
            Preset::new("Работа", vec![sample_window()], Uuid::new_v4(), 42).expect("preset");
        let json = serde_json::to_string(&preset).expect("serialize");
        let back: Preset = serde_json::from_str(&json).expect("deserialize");
        assert_eq!(preset, back);
        assert_eq!(back.meta().tabs, 1);
    }
}
