use std::collections::HashMap;
use std::collections::hash_map::Entry;
use std::time::{Duration, Instant};

use windows::Win32::System::Com::{CLSCTX_ALL, CLSCTX_INPROC_SERVER, CoCreateInstance};
use windows::Win32::System::Variant::VARIANT;
use windows::Win32::UI::Accessibility::{CUIAutomation, IUIAutomation};
use windows::Win32::UI::Shell::{IShellWindows, IWebBrowser2, ShellWindows};
use windows::core::Interface;
use wxp_core::{ExplorerError, WindowHandle};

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
    let entries = shell_entries()?;
    let shell_elapsed = started.elapsed();

    let windows = group_entries(entries)
        .into_iter()
        .filter_map(|(handle, tabs, title)| {
            Some(ProbeWindow {
                handle: WindowHandle::new(handle)?,
                title,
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

struct ShellEntry {
    handle: isize,
    title: String,
}

fn shell_entries() -> Result<Vec<ShellEntry>, ExplorerError> {
    // SAFETY: COM is initialized by the caller; `ShellWindows` is an in-process
    // coclass and every returned interface is released by the local bindings.
    let windows: IShellWindows = unsafe { CoCreateInstance(&ShellWindows, None, CLSCTX_ALL) }
        .map_err(|error| ExplorerError::com("CoCreateInstance(ShellWindows)", error.code().0))?;

    // SAFETY: `windows` is a valid interface pointer.
    let count = unsafe { windows.Count() }
        .map_err(|error| ExplorerError::com("IShellWindows::Count", error.code().0))?;

    let mut entries = Vec::with_capacity(count.max(0) as usize);
    for index in 0..count {
        let item = VARIANT::from(index);
        // SAFETY: `index` is within `0..count`.
        let dispatch = unsafe { windows.Item(&item) }
            .map_err(|error| ExplorerError::com("IShellWindows::Item", error.code().0))?;
        let browser: IWebBrowser2 = dispatch
            .cast()
            .map_err(|error| ExplorerError::com("IDispatch::cast(IWebBrowser2)", error.code().0))?;
        // SAFETY: `browser` is a valid interface pointer.
        let handle = unsafe { browser.HWND() }
            .map_err(|error| ExplorerError::com("IWebBrowser2::HWND", error.code().0))?;
        let handle = handle.0;
        if handle == 0 {
            continue;
        }
        entries.push(ShellEntry {
            handle,
            title: win32::window_title(handle),
        });
    }
    Ok(entries)
}

/// Groups shell-browser entries by top-level window, preserving first-seen order.
fn group_entries(entries: Vec<ShellEntry>) -> Vec<(isize, usize, String)> {
    let mut order = Vec::new();
    let mut grouped: HashMap<isize, (usize, String)> = HashMap::new();

    for entry in entries {
        match grouped.entry(entry.handle) {
            Entry::Occupied(mut occupied) => occupied.get_mut().0 += 1,
            Entry::Vacant(vacant) => {
                vacant.insert((1, entry.title));
                order.push(entry.handle);
            }
        }
    }

    order
        .into_iter()
        .filter_map(|handle| {
            grouped
                .remove(&handle)
                .map(|(tabs, title)| (handle, tabs, title))
        })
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

    fn entry(handle: isize, title: &str) -> ShellEntry {
        ShellEntry {
            handle,
            title: title.to_owned(),
        }
    }

    #[test]
    fn groups_tabs_by_window_and_keeps_order() {
        let grouped = group_entries(vec![
            entry(2, "second"),
            entry(1, "first"),
            entry(2, "second"),
            entry(2, "second"),
        ]);
        assert_eq!(
            grouped,
            vec![(2, 3, "second".to_owned()), (1, 1, "first".to_owned())]
        );
    }

    #[test]
    fn empty_input_produces_no_windows() {
        assert!(group_entries(Vec::new()).is_empty());
    }
}
