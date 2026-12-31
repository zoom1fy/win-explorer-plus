//! Preset management service: capture, resolve, rename, delete, labels, restore.

use thiserror::Error;
use uuid::Uuid;

use crate::domain::{
    DomainError, ObservedTab, Placement, Preset, PresetMeta, TabColor, TabLabels, WindowHandle,
    WindowInfo, WindowSnapshot, snapshot_tabs,
};
use crate::ports::{Explorer, ExplorerError, PresetStore, StoreError};

use super::restore::{RestorePolicy, RestoreReport, RestoreSink, restore_windows};
use super::session::{SessionError, unix_now};

/// Shortest accepted hex prefix of a preset id.
const MIN_ID_PREFIX_LEN: usize = 4;

/// Errors produced by preset operations.
#[derive(Debug, Error)]
pub enum PresetError {
    #[error(transparent)]
    Explorer(#[from] ExplorerError),

    #[error(transparent)]
    Store(#[from] StoreError),

    #[error(transparent)]
    Domain(#[from] DomainError),

    #[error(transparent)]
    Session(#[from] SessionError),

    #[error("preset not found: {0}")]
    NotFound(String),

    #[error("preset name is already in use: {0}")]
    NameTaken(String),

    #[error("preset reference \"{query}\" is ambiguous")]
    Ambiguous {
        query: String,
        matches: Vec<PresetMeta>,
    },

    #[error("tab index {index} is out of range (the preset has {tabs} tabs)")]
    TabOutOfRange { index: usize, tabs: usize },

    #[error("there are no Explorer windows to save")]
    NoWindows,

    #[error("the Explorer window {0} is no longer available or has no tabs")]
    WindowUnavailable(WindowHandle),
}

/// Named, persisted presets: capture, list, resolve, rename, delete, aliases
/// and restore.
///
/// Only [`PresetService::save_current`], [`PresetService::save_window`] and
/// [`PresetService::restore`] need an [`Explorer`]; the rest works with the
/// store alone (so the CLI can list or rename presets without touching COM).
pub struct PresetService<'a> {
    presets: &'a dyn PresetStore,
}

impl<'a> PresetService<'a> {
    pub fn new(presets: &'a dyn PresetStore) -> Self {
        Self { presets }
    }

    /// Captures the current Explorer window with all of its tabs and stores it
    /// as a new single-window preset with a fresh id.
    ///
    /// Presets model a reusable working window, unlike full session snapshots:
    /// the topmost non-minimized Explorer window is chosen (the order returned
    /// by `Explorer::windows()` follows the window Z-order), with minimized
    /// windows used as a fallback when no visible window exists. Existing
    /// multi-window preset files remain readable and restorable. Interactive
    /// callers that want an explicit choice should use [`Self::save_window`].
    pub fn save_current(
        &self,
        explorer: &dyn Explorer,
        name: &str,
        labels: &TabLabels,
    ) -> Result<Preset, PresetError> {
        let name = self.ensure_name_available(name, None)?;
        let now = unix_now();
        let mut windows = explorer.windows()?;
        windows.sort_by_key(|window| matches!(window.placement, Placement::Minimized));
        for window in windows {
            let observed = match explorer.tabs(window.handle) {
                Ok(tabs) => tabs,
                Err(ExplorerError::WindowGone) => continue,
                Err(error) => return Err(error.into()),
            };
            if observed.is_empty() {
                continue;
            }
            let snapshot = capture_window(explorer, &window, observed, labels)?;
            return self.store_preset(&name, snapshot, now);
        }
        Err(PresetError::NoWindows)
    }

    /// Captures the Explorer window identified by `window` and stores it as a
    /// new single-window preset with a fresh id.
    ///
    /// The handle is revalidated before writing: a window that has closed or
    /// has no tabs is rejected with [`PresetError::WindowUnavailable`], and a
    /// window missing from `Explorer::windows()` is likewise rejected. Geometry
    /// (bounds, placement, monitor) is taken from the matching `WindowInfo`,
    /// while tabs and the active tab are read from the live window.
    pub fn save_window(
        &self,
        explorer: &dyn Explorer,
        name: &str,
        window: WindowHandle,
        labels: &TabLabels,
    ) -> Result<Preset, PresetError> {
        let name = self.ensure_name_available(name, None)?;
        let now = unix_now();
        let observed = match explorer.tabs(window) {
            Ok(tabs) => tabs,
            Err(ExplorerError::WindowGone) => return Err(PresetError::WindowUnavailable(window)),
            Err(error) => return Err(error.into()),
        };
        if observed.is_empty() {
            return Err(PresetError::WindowUnavailable(window));
        }
        let info = explorer
            .windows()?
            .into_iter()
            .find(|info| info.handle == window)
            .ok_or(PresetError::WindowUnavailable(window))?;
        let snapshot = capture_window(explorer, &info, observed, labels)?;
        self.store_preset(&name, snapshot, now)
    }

    fn store_preset(
        &self,
        name: &str,
        snapshot: WindowSnapshot,
        now: i64,
    ) -> Result<Preset, PresetError> {
        let preset = Preset::new(name, vec![snapshot], Uuid::new_v4(), now)?;
        self.presets.save(&preset)?;
        tracing::info!(
            preset = %preset.name,
            windows = preset.windows.len(),
            tabs = preset.tab_count(),
            "preset saved"
        );
        Ok(preset)
    }

    /// Lists preset metadata (sorted by the store, name first).
    pub fn list(&self) -> Result<Vec<PresetMeta>, PresetError> {
        Ok(self.presets.list()?)
    }

    /// Loads and validates a preset by id.
    pub fn get(&self, id: Uuid) -> Result<Preset, PresetError> {
        let preset = self
            .presets
            .load(id)?
            .ok_or_else(|| PresetError::NotFound(id.to_string()))?;
        preset.validate()?;
        Ok(preset)
    }

    /// Resolves `<name | full uuid | uuid prefix>` to a preset id.
    ///
    /// Precedence: exact name (case-insensitive), full UUID, then a hex prefix
    /// of the UUID (hyphens ignored, at least 4 characters). An unknown
    /// reference is [`PresetError::NotFound`]; a prefix matching several
    /// presets is [`PresetError::Ambiguous`].
    pub fn resolve(&self, query: &str) -> Result<Uuid, PresetError> {
        let metas = self.presets.list()?;
        resolve_in(&metas, query)
    }

    /// Restores a preset through the shared restore routine.
    pub fn restore(
        &self,
        explorer: &dyn Explorer,
        query: &str,
        policy: &RestorePolicy,
        sink: &dyn RestoreSink,
    ) -> Result<RestoreReport, PresetError> {
        let id = self.resolve(query)?;
        let preset = self.get(id)?;
        let report = restore_windows(explorer, &preset.windows, policy, sink)?;
        Ok(report)
    }

    /// Renames a preset, keeping its id and creation time.
    pub fn rename(&self, query: &str, new_name: &str) -> Result<Preset, PresetError> {
        let id = self.resolve(query)?;
        let mut preset = self.get(id)?;
        let name = self.ensure_name_available(new_name, Some(id))?;
        preset.rename(&name, unix_now())?;
        self.presets.save(&preset)?;
        tracing::info!(preset = %preset.name, "preset renamed");
        Ok(preset)
    }

    /// Deletes a preset and returns the metadata it had.
    pub fn delete(&self, query: &str) -> Result<PresetMeta, PresetError> {
        let id = self.resolve(query)?;
        let preset = self.get(id)?;
        let meta = preset.meta();
        self.presets.delete(id)?;
        tracing::info!(preset = %meta.name, "preset deleted");
        Ok(meta)
    }

    /// Sets or clears the alias of a tab.
    ///
    /// `tab_index` is zero-based across the whole preset: windows in order,
    /// tabs in order within each window.
    pub fn set_alias(
        &self,
        query: &str,
        tab_index: usize,
        alias: Option<&str>,
    ) -> Result<Preset, PresetError> {
        let id = self.resolve(query)?;
        let mut preset = self.get(id)?;
        let total = preset.tab_count();

        let mut current = 0usize;
        let mut applied = false;
        'outer: for window in &mut preset.windows {
            for tab in &mut window.tabs {
                if current == tab_index {
                    tab.set_alias(alias)?;
                    applied = true;
                    break 'outer;
                }
                current += 1;
            }
        }
        if !applied {
            return Err(PresetError::TabOutOfRange {
                index: tab_index,
                tabs: total,
            });
        }

        preset.updated_at = unix_now();
        preset.validate()?;
        self.presets.save(&preset)?;
        tracing::info!(preset = %preset.name, tab_index, "preset alias updated");
        Ok(preset)
    }

    /// Sets or clears a tab color by flat tab index.
    pub fn set_color(
        &self,
        query: &str,
        tab_index: usize,
        color: Option<TabColor>,
    ) -> Result<Preset, PresetError> {
        let id = self.resolve(query)?;
        let mut preset = self.get(id)?;
        let total = preset.tab_count();
        let mut current = 0usize;
        let mut applied = false;
        'outer: for window in &mut preset.windows {
            for tab in &mut window.tabs {
                if current == tab_index {
                    tab.set_color(color);
                    applied = true;
                    break 'outer;
                }
                current += 1;
            }
        }
        if !applied {
            return Err(PresetError::TabOutOfRange {
                index: tab_index,
                tabs: total,
            });
        }
        preset.updated_at = unix_now();
        preset.validate()?;
        self.presets.save(&preset)?;
        tracing::info!(preset = %preset.name, tab_index, "preset color updated");
        Ok(preset)
    }

    /// Validates `name` and rejects a case-insensitive duplicate of another preset.
    fn ensure_name_available(
        &self,
        name: &str,
        excluding: Option<Uuid>,
    ) -> Result<String, PresetError> {
        let validated = Preset::validate_name(name)?;
        let wanted = validated.to_lowercase();
        for meta in self.presets.list()? {
            if Some(meta.id) == excluding {
                continue;
            }
            if meta.name.trim().to_lowercase() == wanted {
                return Err(PresetError::NameTaken(meta.name));
            }
        }
        Ok(validated)
    }
}

/// Builds the single-window snapshot shared by both save paths. The caller
/// must pass a non-empty `observed` list.
fn capture_window(
    explorer: &dyn Explorer,
    info: &WindowInfo,
    observed: Vec<ObservedTab>,
    labels: &TabLabels,
) -> Result<WindowSnapshot, PresetError> {
    let active = explorer
        .active_tab(info.handle)?
        .unwrap_or(0)
        .min(observed.len().saturating_sub(1));
    let tabs = snapshot_tabs(observed, labels)?;
    Ok(WindowSnapshot::new(tabs, active)?.with_geometry(
        Some(info.bounds),
        info.placement,
        info.monitor.clone(),
    ))
}

fn resolve_in(metas: &[PresetMeta], query: &str) -> Result<Uuid, PresetError> {
    let trimmed = query.trim();
    if trimmed.is_empty() {
        return Err(PresetError::NotFound(query.to_owned()));
    }

    // 1. Exact name, case-insensitive.
    let lowered = trimmed.to_lowercase();
    if let Some(meta) = metas
        .iter()
        .find(|meta| meta.name.trim().to_lowercase() == lowered)
    {
        return Ok(meta.id);
    }

    // 2. Full UUID.
    if let Ok(parsed) = Uuid::parse_str(trimmed) {
        return if metas.iter().any(|meta| meta.id == parsed) {
            Ok(parsed)
        } else {
            Err(PresetError::NotFound(trimmed.to_owned()))
        };
    }

    // 3. Hex prefix of the UUID (hyphens ignored), at least 4 characters.
    let hex = trimmed
        .chars()
        .filter(|character| *character != '-')
        .collect::<String>()
        .to_lowercase();
    let is_hex = hex.chars().all(|character| character.is_ascii_hexdigit());
    if is_hex && hex.len() >= MIN_ID_PREFIX_LEN {
        let matches: Vec<&PresetMeta> = metas
            .iter()
            .filter(|meta| meta.id.simple().to_string().starts_with(&hex))
            .collect();
        return match matches.as_slice() {
            [single] => Ok(single.id),
            [] => Err(PresetError::NotFound(trimmed.to_owned())),
            many => Err(PresetError::Ambiguous {
                query: trimmed.to_owned(),
                matches: many.iter().map(|meta| (*meta).clone()).collect(),
            }),
        };
    }

    Err(PresetError::NotFound(trimmed.to_owned()))
}

#[cfg(test)]
mod tests;
