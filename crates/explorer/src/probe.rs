use std::collections::HashMap;
use std::collections::hash_map::Entry;
use std::time::{Duration, Instant};

use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance};
use windows::Win32::UI::Accessibility::{CUIAutomation, IUIAutomation};
use wxp_core::{ExplorerError, WindowHandle};

use crate::com::{self, ShellEntry};
use crate::win32;

/// One Explorer window as seen by the diagnostic probe.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProbeWindow {
    pub handle: WindowHandle,
    pub title: String,
    pub tabs: usize,
    pub visible: bool,
}

/// Result of the UI Automation availability check.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UiaProbe {
    pub available: bool,
    pub elapsed: Duration,
    pub error: Option<String>,
}

/// Diagnostics collected from the live system.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Probe {
    pub windows: Vec<ProbeWindow>,
    pub shell_elapsed: Duration,
    pub uia: UiaProbe,
}

impl Probe {
    pub fn window_count(&self) -> usize {
        self.windows.len()
    }

    pub fn tab_count(&self) -> usize {
        self.windows.iter().map(|window| window.tabs).sum()
    }
}

/// Enumerates Explorer windows and checks that UI Automation is available.
///
/// COM must already be initialized on the calling thread (see
/// [`crate::ComGuard`]). This is a read-only operation: it never creates,
/// closes or navigates anything.
pub fn probe() -> Result<Probe, ExplorerError> {
    let started = Instant::now();
    let entries = com::shell_entries()?;
    let shell_elapsed = started.elapsed();

    let windows = group_entries(entries)
        .into_iter()
        .filter_map(|(handle, tabs)| {
            Some(ProbeWindow {
                handle: WindowHandle::new(handle)?,
                title: win32::window_title(handle),
                tabs,
                visible: win32::is_visible(handle),
            })
        })
        .collect();

    Ok(Probe {
        windows,
        shell_elapsed,
        uia: uia_probe(),
    })
}

/// Groups shell-browser entries by top-level window, preserving first-seen order.
fn group_entries(entries: Vec<ShellEntry>) -> Vec<(isize, usize)> {
    let mut order = Vec::new();
    let mut counts: HashMap<isize, usize> = HashMap::new();

    for entry in entries {
        match counts.entry(entry.handle) {
            Entry::Occupied(mut occupied) => *occupied.get_mut() += 1,
            Entry::Vacant(vacant) => {
                vacant.insert(1);
                order.push(entry.handle);
            }
        }
    }

    order
        .into_iter()
        .filter_map(|handle| counts.remove(&handle).map(|tabs| (handle, tabs)))
        .collect()
}

fn uia_probe() -> UiaProbe {
    let started = Instant::now();
    // SAFETY: COM is initialized by the caller. The returned interface is
    // dropped immediately; we only check that the class can be created.
    let result: windows::core::Result<IUIAutomation> =
        unsafe { CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER) };
    let elapsed = started.elapsed();
    match result {
        Ok(_) => UiaProbe {
            available: true,
            elapsed,
            error: None,
        },
        Err(error) => UiaProbe {
            available: false,
            elapsed,
            error: Some(format!("{error}")),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(handle: isize) -> ShellEntry {
        ShellEntry {
            handle,
            name: String::new(),
            location: None,
        }
    }

    #[test]
    fn groups_tabs_by_window_and_keeps_order() {
        let grouped = group_entries(vec![entry(2), entry(1), entry(2), entry(2)]);
        assert_eq!(grouped, vec![(2, 3), (1, 1)]);
    }

    #[test]
    fn empty_input_produces_no_windows() {
        assert!(group_entries(Vec::new()).is_empty());
    }
}
