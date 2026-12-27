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
mod tests {
    use super::*;
    use crate::domain::{PixelRect, TabSnapshot, WindowSnapshot};
    use crate::ports::PresetStore;
    use crate::services::test_support::{
        FakeExplorer, MemoryPresetStore, RecordingSink, loc, primary_only,
    };

    fn bounds() -> PixelRect {
        PixelRect::new(10, 20, 800, 600).expect("rect")
    }

    fn explorer() -> FakeExplorer {
        FakeExplorer::new(primary_only())
            .with_window(0x100, &[r"C:\Windows", r"C:\Users"], Some(1), bounds())
            .with_window(0x110, &[r"C:\Projects"], Some(0), bounds())
    }

    fn preset(name: &str, id: Uuid) -> Preset {
        let tabs = vec![
            TabSnapshot::new(loc(r"C:\Windows"), "Windows"),
            TabSnapshot::new(loc(r"C:\Users"), "Users"),
        ];
        let window = WindowSnapshot::new(tabs, 1).expect("window");
        Preset::new(name, vec![window], id, 100).expect("preset")
    }

    fn multi_window_preset(name: &str, id: Uuid) -> Preset {
        let first = WindowSnapshot::new(
            vec![
                TabSnapshot::new(loc(r"C:\Windows"), "Windows"),
                TabSnapshot::new(loc(r"C:\Users"), "Users"),
            ],
            0,
        )
        .expect("first");
        let second =
            WindowSnapshot::new(vec![TabSnapshot::new(loc(r"C:\Projects"), "Projects")], 0)
                .expect("second");
        Preset::new(name, vec![first, second], id, 100).expect("preset")
    }

    #[test]
    fn save_current_captures_one_window_with_all_its_tabs() {
        let store = MemoryPresetStore::default();
        let service = PresetService::new(&store);
        let explorer = explorer();

        let saved = service
            .save_current(&explorer, "  Работа  ", &TabLabels::default())
            .expect("save");

        assert_eq!(saved.name, "Работа");
        assert_eq!(saved.windows.len(), 1);
        assert_eq!(saved.tab_count(), 2);
        assert_eq!(saved.windows[0].active_tab, 1);
        assert_eq!(saved.windows[0].tabs[0].location, loc(r"C:\Windows"));
        assert_eq!(store.len(), 1);
        assert_eq!(
            store.load(saved.id).expect("load").map(|p| p.name),
            Some("Работа".to_owned())
        );
        assert!(saved.created_at > 0);
    }

    #[test]
    fn save_current_prefers_topmost_non_minimized_window() {
        let store = MemoryPresetStore::default();
        let service = PresetService::new(&store);
        let explorer = FakeExplorer::new(primary_only())
            .with_window_placement(
                0x100,
                &[r"C:\Minimized"],
                Some(0),
                bounds(),
                Placement::Minimized,
            )
            .with_window_placement(
                0x110,
                &[r"C:\Top", r"C:\Second"],
                Some(1),
                bounds(),
                Placement::Normal,
            )
            .with_window_placement(
                0x120,
                &[r"C:\Back", r"C:\Back2", r"C:\Back3"],
                Some(0),
                bounds(),
                Placement::Normal,
            );

        let saved = service
            .save_current(&explorer, "Work", &TabLabels::default())
            .expect("save");

        assert_eq!(saved.windows.len(), 1);
        assert_eq!(saved.tab_count(), 2);
        assert_eq!(saved.windows[0].tabs[0].location, loc(r"C:\Top"));
        assert_eq!(saved.windows[0].active_tab, 1);
        assert_eq!(saved.windows[0].placement, Placement::Normal);
    }

    #[test]
    fn save_current_falls_back_to_minimized_window_without_active_tab() {
        let store = MemoryPresetStore::default();
        let service = PresetService::new(&store);
        let explorer = FakeExplorer::new(primary_only()).with_window_placement(
            0x100,
            &[r"C:\Minimized"],
            None,
            bounds(),
            Placement::Minimized,
        );

        let saved = service
            .save_current(&explorer, "Work", &TabLabels::default())
            .expect("save");

        assert_eq!(saved.windows.len(), 1);
        assert_eq!(saved.tab_count(), 1);
        assert_eq!(saved.windows[0].placement, Placement::Minimized);
        assert_eq!(saved.windows[0].active_tab, 0);
    }

    #[test]
    fn save_current_rejects_duplicate_names_case_insensitively() {
        let store = MemoryPresetStore::default();
        let service = PresetService::new(&store);
        let explorer = explorer();

        service
            .save_current(&explorer, "Работа", &TabLabels::default())
            .expect("first");
        let error = service
            .save_current(&explorer, " работа ", &TabLabels::default())
            .expect_err("duplicate must fail");
        assert!(matches!(error, PresetError::NameTaken(_)));
        assert_eq!(store.len(), 1);
    }

    #[test]
    fn save_current_requires_windows_and_a_valid_name() {
        let store = MemoryPresetStore::default();
        let service = PresetService::new(&store);

        let error = service
            .save_current(
                &FakeExplorer::new(primary_only()),
                "Work",
                &TabLabels::default(),
            )
            .expect_err("no windows");
        assert!(matches!(error, PresetError::NoWindows));

        let error = service
            .save_current(&explorer(), "   ", &TabLabels::default())
            .expect_err("empty name");
        assert!(matches!(
            error,
            PresetError::Domain(DomainError::InvalidName(_))
        ));
    }

    #[test]
    fn save_window_captures_the_requested_handle_even_when_not_topmost() {
        let store = MemoryPresetStore::default();
        let service = PresetService::new(&store);
        let top_bounds = PixelRect::new(10, 20, 800, 600).expect("rect");
        let chosen_bounds = PixelRect::new(50, 60, 700, 500).expect("rect");
        let explorer = FakeExplorer::new(primary_only())
            .with_window_placement(
                0x100,
                &[r"C:\Top", r"C:\TopTwo"],
                Some(1),
                top_bounds,
                Placement::Maximized,
            )
            .with_window_placement(
                0x110,
                &[r"C:\Other", r"C:\OtherTwo", r"C:\OtherThree"],
                Some(2),
                chosen_bounds,
                Placement::Normal,
            )
            .with_window_placement(
                0x120,
                &[r"C:\Minimized"],
                Some(0),
                top_bounds,
                Placement::Minimized,
            );
        let chosen = WindowHandle::new(0x110).expect("handle");

        let saved = service
            .save_window(&explorer, "  Work  ", chosen, &TabLabels::default())
            .expect("save");

        assert_eq!(saved.name, "Work");
        assert_eq!(saved.windows.len(), 1);
        assert_eq!(saved.tab_count(), 3);
        assert_eq!(saved.windows[0].active_tab, 2);
        assert_eq!(saved.windows[0].tabs[0].location, loc(r"C:\Other"));
        assert_eq!(saved.windows[0].tabs[2].location, loc(r"C:\OtherThree"));
        assert_eq!(saved.windows[0].bounds, Some(chosen_bounds));
        assert_eq!(saved.windows[0].placement, Placement::Normal);
        assert_eq!(store.len(), 1);
    }

    #[test]
    fn save_window_rejects_gone_or_tabless_handles() {
        let store = MemoryPresetStore::default();
        let service = PresetService::new(&store);
        let explorer = FakeExplorer::new(primary_only())
            .with_window(0x100, &[r"C:\Windows"], Some(0), bounds())
            .with_window(0x110, &[], Some(0), bounds())
            .with_vanished_window(0x120, bounds());

        let empty = WindowHandle::new(0x110).expect("handle");
        let error = service
            .save_window(&explorer, "Empty", empty, &TabLabels::default())
            .expect_err("tabless window");
        assert!(matches!(
            error,
            PresetError::WindowUnavailable(handle) if handle == empty
        ));

        let vanished = WindowHandle::new(0x120).expect("handle");
        let error = service
            .save_window(&explorer, "Gone", vanished, &TabLabels::default())
            .expect_err("vanished window");
        assert!(matches!(
            error,
            PresetError::WindowUnavailable(handle) if handle == vanished
        ));

        let missing = WindowHandle::new(0x999).expect("handle");
        let error = service
            .save_window(&explorer, "Missing", missing, &TabLabels::default())
            .expect_err("unknown handle");
        assert!(matches!(
            error,
            PresetError::WindowUnavailable(handle) if handle == missing
        ));
        assert_eq!(store.len(), 0);
    }

    #[test]
    fn save_window_rejects_duplicate_names_case_insensitively() {
        let store = MemoryPresetStore::default();
        let service = PresetService::new(&store);
        let explorer = explorer();
        let first = WindowHandle::new(0x110).expect("handle");
        let second = WindowHandle::new(0x100).expect("handle");

        service
            .save_window(&explorer, "Work", first, &TabLabels::default())
            .expect("save");
        let error = service
            .save_window(&explorer, " work ", second, &TabLabels::default())
            .expect_err("duplicate must fail");
        assert!(matches!(error, PresetError::NameTaken(_)));
        assert_eq!(store.len(), 1);
    }

    #[test]
    fn resolves_by_name_uuid_and_prefix() {
        let store = MemoryPresetStore::default();
        let alpha = preset(
            "Alpha",
            Uuid::from_u128(0x1111_2222_3333_4444_5555_6666_7777_8888),
        );
        let beta = preset(
            "Beta",
            Uuid::from_u128(0x1111_9999_3333_4444_5555_6666_7777_8888),
        );
        store.save(&alpha).expect("save alpha");
        store.save(&beta).expect("save beta");
        let service = PresetService::new(&store);

        assert_eq!(service.resolve("alpha").expect("name"), alpha.id);
        assert_eq!(service.resolve("  ALPHA ").expect("name trimmed"), alpha.id);
        assert_eq!(
            service.resolve(&alpha.id.to_string()).expect("uuid"),
            alpha.id
        );
        assert_eq!(service.resolve("11112222").expect("prefix"), alpha.id);
        assert_eq!(
            service.resolve("1111-2222").expect("prefix with hyphen"),
            alpha.id
        );

        match service.resolve("1111").expect_err("ambiguous") {
            PresetError::Ambiguous { matches, .. } => assert_eq!(matches.len(), 2),
            other => panic!("unexpected error: {other:?}"),
        }
        assert!(matches!(
            service.resolve("deadbeef"),
            Err(PresetError::NotFound(_))
        ));
        assert!(matches!(
            service.resolve("ab"),
            Err(PresetError::NotFound(_))
        ));
        assert!(matches!(service.resolve(""), Err(PresetError::NotFound(_))));
    }

    #[test]
    fn rename_keeps_id_and_rejects_duplicates() {
        let store = MemoryPresetStore::default();
        let alpha = preset("Alpha", Uuid::from_u128(1));
        let beta = preset("Beta", Uuid::from_u128(2));
        store.save(&alpha).expect("save alpha");
        store.save(&beta).expect("save beta");
        let service = PresetService::new(&store);

        let error = service.rename("alpha", " beta ").expect_err("duplicate");
        assert!(matches!(error, PresetError::NameTaken(_)));

        let renamed = service.rename("alpha", "Gamma").expect("rename");
        assert_eq!(renamed.name, "Gamma");
        assert_eq!(renamed.id, alpha.id);
        assert_eq!(renamed.created_at, alpha.created_at);
        assert!(renamed.updated_at > alpha.updated_at);
        assert_eq!(service.resolve("gamma").expect("resolve"), alpha.id);

        // Renaming to the same name (different case) is allowed for the same preset.
        let same = service.rename("gamma", "GAMMA").expect("self rename");
        assert_eq!(same.name, "GAMMA");
    }

    #[test]
    fn delete_removes_the_preset() {
        let store = MemoryPresetStore::default();
        store
            .save(&preset("Alpha", Uuid::from_u128(1)))
            .expect("save");
        let service = PresetService::new(&store);

        let removed = service.delete("alpha").expect("delete");
        assert_eq!(removed.name, "Alpha");
        assert_eq!(store.len(), 0);
        assert!(matches!(
            service.delete("alpha"),
            Err(PresetError::NotFound(_))
        ));
    }

    #[test]
    fn set_alias_uses_flat_tab_index_and_validates() {
        let store = MemoryPresetStore::default();
        let id = Uuid::from_u128(1);
        store.save(&multi_window_preset("Work", id)).expect("save");
        let service = PresetService::new(&store);

        // Tab 2 is the only tab of the second window.
        let updated = service
            .set_alias("work", 2, Some("Проекты"))
            .expect("alias");
        assert_eq!(updated.windows[1].tabs[0].alias.as_deref(), Some("Проекты"));
        assert_eq!(updated.windows[0].tabs[0].alias, None);

        let cleared = service.set_alias("work", 2, None).expect("clear");
        assert_eq!(cleared.windows[1].tabs[0].alias, None);

        let error = service
            .set_alias("work", 3, Some("x"))
            .expect_err("out of range");
        assert!(matches!(
            error,
            PresetError::TabOutOfRange { index: 3, tabs: 3 }
        ));

        let error = service
            .set_alias("work", 0, Some("   "))
            .expect_err("blank");
        assert!(matches!(
            error,
            PresetError::Domain(DomainError::InvalidAlias(_))
        ));
    }

    #[test]
    fn save_window_attaches_live_labels_and_set_color_preserves_alias() {
        let store = MemoryPresetStore::default();
        let service = PresetService::new(&store);
        let explorer = explorer();
        let window = WindowHandle::new(0x100).expect("handle");
        let tab = crate::domain::TabSlot { window, index: 0 };
        let mut labels = TabLabels::default();
        labels.insert(
            tab,
            crate::domain::Location::parse(r"C:\Windows").expect("location"),
            crate::domain::TabLabel::new(Some("System"), Some(TabColor::Blue)).expect("label"),
        );

        let saved = service
            .save_window(&explorer, "Work", window, &labels)
            .expect("save");
        assert_eq!(saved.windows[0].tabs[0].alias.as_deref(), Some("System"));
        assert_eq!(saved.windows[0].tabs[0].color, Some(TabColor::Blue));

        let colored = service
            .set_color("work", 0, Some(TabColor::Purple))
            .expect("color");
        assert_eq!(colored.windows[0].tabs[0].color, Some(TabColor::Purple));
        assert_eq!(colored.windows[0].tabs[0].alias.as_deref(), Some("System"));

        let cleared = service.set_color("work", 0, None).expect("clear");
        assert_eq!(cleared.windows[0].tabs[0].color, None);
        assert_eq!(cleared.windows[0].tabs[0].alias.as_deref(), Some("System"));

        let error = service
            .set_color("work", 9, Some(TabColor::Red))
            .expect_err("out of range");
        assert!(matches!(error, PresetError::TabOutOfRange { index: 9, .. }));
    }

    #[test]
    fn restore_uses_the_shared_routine() {
        let store = MemoryPresetStore::default();
        store
            .save(&preset("Work", Uuid::from_u128(1)))
            .expect("save");
        let service = PresetService::new(&store);
        let explorer = FakeExplorer::new(primary_only());

        let report = service
            .restore(
                &explorer,
                "work",
                &RestorePolicy::default(),
                &RecordingSink::default(),
            )
            .expect("restore");

        assert_eq!(report.windows_ok, 1);
        assert_eq!(report.tabs_ok, 2);
        assert!(!report.has_failures());
        let calls = explorer.calls();
        assert!(calls.contains(&"open_window -> 0x1000".to_owned()));
        assert!(calls.contains(&"navigate 0x1000:0 C:\\Windows".to_owned()));
        assert!(calls.contains(&"navigate 0x1000:1 C:\\Users".to_owned()));
        assert!(calls.contains(&"activate 0x1000:1".to_owned()));
    }

    #[test]
    fn load_rejects_missing_presets() {
        let store = MemoryPresetStore::default();
        let service = PresetService::new(&store);
        assert!(matches!(
            service.get(Uuid::from_u128(7)),
            Err(PresetError::NotFound(_))
        ));
    }
}
