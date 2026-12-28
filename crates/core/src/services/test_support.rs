//! Test doubles for core service tests: no Windows, no filesystem.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};

use crate::domain::{
    AliasSnapshot, Environment, Location, MonitorId, MonitorInfo, ObservedTab, PixelRect,
    Placement, Preset, PresetMeta, SessionSnapshot, TabAliasRecord, TabSlot, WindowHandle,
    WindowInfo,
};
use crate::ports::{AliasStore, Explorer, ExplorerError, PresetStore, SessionStore, StoreError};
use uuid::Uuid;

use super::restore::{RestoreReport, RestoreSink, RestoreWarning};

pub(crate) fn loc(path: &str) -> Location {
    Location::parse(path).expect("valid test location")
}

pub(crate) fn monitor(id: &str, work_area: PixelRect, primary: bool) -> MonitorInfo {
    MonitorInfo {
        id: MonitorId::new(id),
        work_area,
        dpi: 96,
        primary,
    }
}

pub(crate) fn primary_only() -> Environment {
    Environment {
        monitors: vec![monitor(
            "PRIMARY",
            PixelRect::new(0, 0, 1920, 1080).expect("rect"),
            true,
        )],
    }
}

#[derive(Default)]
struct FakeState {
    calls: Vec<String>,
    next_handle: isize,
    failed_opens: usize,
    opened_tabs: HashMap<isize, u32>,
}

/// In-memory `Explorer` that records every call.
pub(crate) struct FakeExplorer {
    windows: Vec<WindowInfo>,
    tabs: HashMap<isize, Vec<ObservedTab>>,
    active: HashMap<isize, Option<usize>>,
    environment: Environment,
    open_window_failures: usize,
    failed_locations: HashSet<String>,
    state: RefCell<FakeState>,
}

impl FakeExplorer {
    pub(crate) fn new(environment: Environment) -> Self {
        Self {
            windows: Vec::new(),
            tabs: HashMap::new(),
            active: HashMap::new(),
            environment,
            open_window_failures: 0,
            failed_locations: HashSet::new(),
            state: RefCell::new(FakeState {
                next_handle: 0x1000,
                ..FakeState::default()
            }),
        }
    }

    pub(crate) fn with_window_placement(
        mut self,
        handle: isize,
        locations: &[&str],
        active: Option<usize>,
        bounds: PixelRect,
        placement: Placement,
    ) -> Self {
        let window = WindowHandle::new(handle).expect("handle");
        let tabs = locations
            .iter()
            .enumerate()
            .map(|(index, path)| ObservedTab {
                slot: TabSlot {
                    window,
                    index: index as u32,
                },
                location: loc(path),
                title: format!("tab {index}"),
            })
            .collect();
        self.windows.push(WindowInfo {
            handle: window,
            bounds,
            placement,
            monitor: None,
            title: "test window".to_owned(),
        });
        self.tabs.insert(handle, tabs);
        self.active.insert(handle, active);
        self
    }

    pub(crate) fn with_window(
        self,
        handle: isize,
        locations: &[&str],
        active: Option<usize>,
        bounds: PixelRect,
    ) -> Self {
        self.with_window_placement(handle, locations, active, bounds, Placement::Normal)
    }

    /// Adds a window that is listed by `windows()` but already gone for `tabs()`.
    pub(crate) fn with_vanished_window(mut self, handle: isize, bounds: PixelRect) -> Self {
        let window = WindowHandle::new(handle).expect("handle");
        self.windows.push(WindowInfo {
            handle: window,
            bounds,
            placement: Placement::Normal,
            monitor: None,
            title: "vanished window".to_owned(),
        });
        self
    }

    pub(crate) fn with_open_window_failures(mut self, count: usize) -> Self {
        self.open_window_failures = count;
        self
    }

    pub(crate) fn with_failed_location(mut self, location: &str) -> Self {
        self.failed_locations.insert(location.to_owned());
        self
    }

    pub(crate) fn calls(&self) -> Vec<String> {
        self.state.borrow().calls.clone()
    }
}

impl Explorer for FakeExplorer {
    fn windows(&self) -> Result<Vec<WindowInfo>, ExplorerError> {
        Ok(self.windows.clone())
    }

    fn tabs(&self, window: WindowHandle) -> Result<Vec<ObservedTab>, ExplorerError> {
        self.tabs
            .get(&window.get())
            .cloned()
            .ok_or(ExplorerError::WindowGone)
    }

    fn active_tab(&self, window: WindowHandle) -> Result<Option<usize>, ExplorerError> {
        Ok(self.active.get(&window.get()).copied().flatten())
    }

    fn open_window(&self) -> Result<WindowHandle, ExplorerError> {
        let mut state = self.state.borrow_mut();
        if state.failed_opens < self.open_window_failures {
            state.failed_opens += 1;
            state.calls.push("open_window failed".to_owned());
            return Err(ExplorerError::Other(
                "simulated open_window failure".to_owned(),
            ));
        }
        let raw = state.next_handle;
        state.next_handle += 0x10;
        let handle = WindowHandle::new(raw)
            .ok_or_else(|| ExplorerError::Other("bad test handle".to_owned()))?;
        state.calls.push(format!("open_window -> {handle}"));
        Ok(handle)
    }

    fn open_tab(&self, window: WindowHandle) -> Result<TabSlot, ExplorerError> {
        let mut state = self.state.borrow_mut();
        let entry = state.opened_tabs.entry(window.get()).or_insert(0);
        *entry += 1;
        let index = *entry;
        state.calls.push(format!("open_tab {window}"));
        Ok(TabSlot { window, index })
    }

    fn navigate(&self, slot: TabSlot, to: &Location) -> Result<(), ExplorerError> {
        let target = to.as_navigate_arg().into_owned();
        self.state
            .borrow_mut()
            .calls
            .push(format!("navigate {}:{} {target}", slot.window, slot.index));
        if self.failed_locations.contains(&target) {
            return Err(ExplorerError::Other(format!(
                "simulated navigate failure: {target}"
            )));
        }
        Ok(())
    }

    fn activate(&self, slot: TabSlot) -> Result<(), ExplorerError> {
        self.state
            .borrow_mut()
            .calls
            .push(format!("activate {}:{}", slot.window, slot.index));
        Ok(())
    }

    fn close(&self, slot: TabSlot) -> Result<(), ExplorerError> {
        self.state
            .borrow_mut()
            .calls
            .push(format!("close {}:{}", slot.window, slot.index));
        Ok(())
    }

    fn set_bounds(
        &self,
        window: WindowHandle,
        rect: PixelRect,
        placement: Placement,
    ) -> Result<(), ExplorerError> {
        self.state
            .borrow_mut()
            .calls
            .push(format!("set_bounds {window} {rect:?} {placement:?}"));
        Ok(())
    }

    fn focus_window(&self, window: WindowHandle) -> Result<(), ExplorerError> {
        self.state
            .borrow_mut()
            .calls
            .push(format!("focus {window}"));
        Ok(())
    }

    fn environment(&self) -> Result<Environment, ExplorerError> {
        Ok(self.environment.clone())
    }
}

#[derive(Default)]
pub(crate) struct RecordingSink {
    events: RefCell<Vec<String>>,
}

impl RecordingSink {
    pub(crate) fn events(&self) -> Vec<String> {
        self.events.borrow().clone()
    }
}

impl RestoreSink for RecordingSink {
    fn window_started(&self, window: usize, total: usize) {
        self.events
            .borrow_mut()
            .push(format!("window_started {window}/{total}"));
    }

    fn window_opened(&self, window: usize, handle: WindowHandle) {
        self.events
            .borrow_mut()
            .push(format!("window_opened {window}/{handle}"));
    }

    fn tab_opened(&self, window: usize, tab: usize, total: usize) {
        self.events
            .borrow_mut()
            .push(format!("tab_opened {window}/{tab}/{total}"));
    }

    fn warning(&self, warning: &RestoreWarning) {
        self.events.borrow_mut().push(format!("warning {warning}"));
    }

    fn finished(&self, _report: &RestoreReport) {
        self.events.borrow_mut().push("finished".to_owned());
    }
}

#[derive(Default)]
pub(crate) struct MemoryStore {
    saved: RefCell<Option<SessionSnapshot>>,
    pub(crate) fail_save: bool,
}

impl MemoryStore {
    pub(crate) fn saved(&self) -> Option<SessionSnapshot> {
        self.saved.borrow().clone()
    }
}

impl SessionStore for MemoryStore {
    fn load(&self) -> Result<Option<SessionSnapshot>, StoreError> {
        Ok(self.saved.borrow().clone())
    }

    fn save(&self, session: &SessionSnapshot) -> Result<(), StoreError> {
        if self.fail_save {
            return Err(StoreError::Other("simulated save failure".to_owned()));
        }
        *self.saved.borrow_mut() = Some(session.clone());
        Ok(())
    }

    fn clear(&self) -> Result<(), StoreError> {
        *self.saved.borrow_mut() = None;
        Ok(())
    }
}

/// In-memory `AliasStore` that validates snapshots on save.
#[derive(Default)]
pub(crate) struct MemoryAliasStore {
    saved: RefCell<Option<AliasSnapshot>>,
}

impl MemoryAliasStore {
    pub(crate) fn records(&self) -> Vec<TabAliasRecord> {
        self.saved
            .borrow()
            .as_ref()
            .map(|snapshot| snapshot.aliases.clone())
            .unwrap_or_default()
    }
}

impl AliasStore for MemoryAliasStore {
    fn load(&self) -> Result<Option<AliasSnapshot>, StoreError> {
        Ok(self.saved.borrow().clone())
    }

    fn save(&self, snapshot: &AliasSnapshot) -> Result<(), StoreError> {
        snapshot.validate().map_err(|error| StoreError::Corrupt {
            path: "memory".to_owned(),
            message: error.to_string(),
        })?;
        *self.saved.borrow_mut() = Some(snapshot.clone());
        Ok(())
    }
}

/// In-memory `PresetStore` with the same ordering as the file-backed store.
#[derive(Default)]
pub(crate) struct MemoryPresetStore {
    presets: RefCell<HashMap<Uuid, Preset>>,
}

impl MemoryPresetStore {
    pub(crate) fn len(&self) -> usize {
        self.presets.borrow().len()
    }
}

impl PresetStore for MemoryPresetStore {
    fn list(&self) -> Result<Vec<PresetMeta>, StoreError> {
        let mut metas: Vec<PresetMeta> = self.presets.borrow().values().map(Preset::meta).collect();
        metas.sort_by(|left, right| {
            left.name
                .to_lowercase()
                .cmp(&right.name.to_lowercase())
                .then_with(|| left.id.cmp(&right.id))
        });
        Ok(metas)
    }

    fn load(&self, id: Uuid) -> Result<Option<Preset>, StoreError> {
        Ok(self.presets.borrow().get(&id).cloned())
    }

    fn save(&self, preset: &Preset) -> Result<(), StoreError> {
        self.presets.borrow_mut().insert(preset.id, preset.clone());
        Ok(())
    }

    fn delete(&self, id: Uuid) -> Result<(), StoreError> {
        self.presets.borrow_mut().remove(&id);
        Ok(())
    }
}
