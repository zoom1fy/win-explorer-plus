use serde::{Deserialize, Serialize};

use super::{DomainError, Location, MonitorId, PixelRect, Placement, TabSlot, WindowHandle};

/// Seconds since the Unix epoch.
pub type UnixSeconds = i64;

/// Version of the persisted session/preset format.
pub const SCHEMA_VERSION: u32 = 1;

/// Maximum length of a preset name.
pub const MAX_LABEL_CHARS: usize = 120;
/// Maximum length of a tab alias shown in the overlay and palette.
pub const MAX_ALIAS_CHARS: usize = 20;

/// One tab captured from Explorer.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TabSnapshot {
    pub location: Location,
    /// Display name observed in Explorer. Localized and unstable: never use it
    /// as an identity, only for diagnostics and UI hints.
    #[serde(default)]
    pub title: String,
    /// User-defined name shown by WinExplorer+.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub alias: Option<String>,
}

impl TabSnapshot {
    pub fn new(location: Location, title: impl Into<String>) -> Self {
        Self {
            location,
            title: title.into(),
            alias: None,
        }
    }

    /// Sets or clears the alias. An empty or whitespace-only alias is rejected;
    /// use `None` to clear.
    pub fn set_alias(&mut self, alias: Option<&str>) -> Result<(), DomainError> {
        self.alias = match alias {
            None => None,
            Some(value) => Some(validate_label(
                value,
                DomainError::InvalidAlias,
                MAX_ALIAS_CHARS,
            )?),
        };
        Ok(())
    }
}

/// One Explorer window captured from the system.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct WindowSnapshot {
    /// Normal (restored) bounds in physical pixels.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bounds: Option<PixelRect>,
    #[serde(default)]
    pub placement: Placement,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub monitor: Option<MonitorId>,
    #[serde(default)]
    pub active_tab: usize,
    pub tabs: Vec<TabSnapshot>,
}

impl WindowSnapshot {
    pub fn new(tabs: Vec<TabSnapshot>, active_tab: usize) -> Result<Self, DomainError> {
        let snapshot = Self {
            bounds: None,
            placement: Placement::Normal,
            monitor: None,
            active_tab,
            tabs,
        };
        snapshot.validate()?;
        Ok(snapshot)
    }

    pub fn with_geometry(
        mut self,
        bounds: Option<PixelRect>,
        placement: Placement,
        monitor: Option<MonitorId>,
    ) -> Self {
        self.bounds = bounds;
        self.placement = placement;
        self.monitor = monitor;
        self
    }

    pub fn validate(&self) -> Result<(), DomainError> {
        if self.tabs.is_empty() {
            return Err(DomainError::EmptyTabList);
        }
        if self.active_tab >= self.tabs.len() {
            return Err(DomainError::ActiveTabOutOfRange {
                index: self.active_tab,
                tabs: self.tabs.len(),
            });
        }
        for tab in &self.tabs {
            if let Some(alias) = &tab.alias {
                validate_label(alias, DomainError::InvalidAlias, MAX_ALIAS_CHARS)?;
            }
        }
        Ok(())
    }

    pub fn tab_count(&self) -> usize {
        self.tabs.len()
    }
}

/// Full session: every Explorer window with every tab.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionSnapshot {
    #[serde(default = "default_schema")]
    pub schema: u32,
    pub captured_at: UnixSeconds,
    #[serde(default)]
    pub source: SessionSource,
    #[serde(default)]
    pub windows: Vec<WindowSnapshot>,
}

impl SessionSnapshot {
    pub fn new(
        source: SessionSource,
        windows: Vec<WindowSnapshot>,
        captured_at: UnixSeconds,
    ) -> Result<Self, DomainError> {
        let snapshot = Self {
            schema: SCHEMA_VERSION,
            captured_at,
            source,
            windows,
        };
        snapshot.validate()?;
        Ok(snapshot)
    }

    pub fn validate(&self) -> Result<(), DomainError> {
        if self.schema > SCHEMA_VERSION {
            return Err(DomainError::SchemaTooNew {
                found: self.schema,
                supported: SCHEMA_VERSION,
            });
        }
        for window in &self.windows {
            window.validate()?;
        }
        Ok(())
    }

    pub fn tab_count(&self) -> usize {
        self.windows.iter().map(WindowSnapshot::tab_count).sum()
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SessionSource {
    #[default]
    Manual,
    Auto,
}

/// A tab as observed right now (not persisted).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ObservedTab {
    pub slot: TabSlot,
    pub location: Location,
    pub title: String,
}

/// A window as observed right now (not persisted).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WindowInfo {
    pub handle: WindowHandle,
    pub bounds: PixelRect,
    pub placement: Placement,
    pub monitor: Option<MonitorId>,
    pub title: String,
}

fn default_schema() -> u32 {
    SCHEMA_VERSION
}

pub(crate) fn validate_label(
    value: &str,
    error: fn(&'static str) -> DomainError,
    max_chars: usize,
) -> Result<String, DomainError> {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return Err(error("must not be empty"));
    }
    if trimmed.chars().count() > max_chars {
        let message = match max_chars {
            MAX_ALIAS_CHARS => "must be at most 20 characters",
            MAX_LABEL_CHARS => "must be at most 120 characters",
            _ => "is too long",
        };
        return Err(error(message));
    }
    if trimmed.chars().any(char::is_control) {
        return Err(error("must not contain control characters"));
    }
    Ok(trimmed.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tab(path: &str) -> TabSnapshot {
        TabSnapshot::new(Location::parse(path).expect("location"), "title")
    }

    #[test]
    fn rejects_empty_window() {
        assert!(WindowSnapshot::new(Vec::new(), 0).is_err());
    }

    #[test]
    fn rejects_out_of_range_active_tab() {
        let window = WindowSnapshot::new(vec![tab(r"C:\")], 1);
        assert!(matches!(
            window,
            Err(DomainError::ActiveTabOutOfRange { index: 1, tabs: 1 })
        ));
    }

    #[test]
    fn validates_alias() {
        let mut item = tab(r"C:\");
        assert!(item.set_alias(Some("   ")).is_err());
        assert!(item.set_alias(Some("Проект")).is_ok());
        assert_eq!(item.alias.as_deref(), Some("Проект"));
        assert!(
            item.set_alias(Some(&"x".repeat(MAX_ALIAS_CHARS + 1)))
                .is_err()
        );
        assert!(item.set_alias(None).is_ok());
        assert_eq!(item.alias, None);
    }

    #[test]
    fn round_trips_session() {
        let mut second = tab(r"C:\Users");
        second.set_alias(Some("Дом")).expect("alias");
        let window = WindowSnapshot::new(vec![tab(r"C:\Windows"), second], 1)
            .expect("window")
            .with_geometry(
                Some(PixelRect::new(100, 100, 1200, 800).expect("rect")),
                Placement::Maximized,
                Some(MonitorId::new(r"\\.\DISPLAY1")),
            );
        let session = SessionSnapshot::new(SessionSource::Manual, vec![window], 1_700_000_000)
            .expect("session");

        let json = serde_json::to_string_pretty(&session).expect("serialize");
        let back: SessionSnapshot = serde_json::from_str(&json).expect("deserialize");
        assert_eq!(session, back);
        assert_eq!(back.tab_count(), 2);
    }

    #[test]
    fn rejects_newer_schema() {
        let mut session =
            SessionSnapshot::new(SessionSource::Auto, Vec::new(), 0).expect("session");
        session.schema = SCHEMA_VERSION + 1;
        assert!(matches!(
            session.validate(),
            Err(DomainError::SchemaTooNew { .. })
        ));
    }
}
