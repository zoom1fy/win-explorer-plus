use std::collections::HashMap;
use windows::Win32::System::Com::{
    CLSCTX_ALL, CoCreateInstance, CoInitializeEx, CoUninitialize, IDispatch,
};
use windows::Win32::System::Variant::VARIANT;
use windows::Win32::UI::Shell::{
    Folder2, IShellFolderViewDual, IShellWindows, IWebBrowser2, ShellWindows,
};
use windows::core::Interface;
use wxp_core::{ExplorerError, Location};

/// Keeps COM initialized for the lifetime of the guard.
pub struct ComGuard {
    active: bool,
}

impl ComGuard {
    /// Initializes COM as a single-threaded apartment (CLI diagnostics thread).
    pub fn init_sta() -> Result<Self, ExplorerError> {
        Self::init(
            windows::Win32::System::Com::COINIT_APARTMENTTHREADED,
            "CoInitializeEx(STA)",
        )
    }

    /// Initializes COM as a multi-threaded apartment (Explorer worker thread).
    pub fn init_mta() -> Result<Self, ExplorerError> {
        Self::init(
            windows::Win32::System::Com::COINIT_MULTITHREADED,
            "CoInitializeEx(MTA)",
        )
    }

    fn init(
        mode: windows::Win32::System::Com::COINIT,
        op: &'static str,
    ) -> Result<Self, ExplorerError> {
        // SAFETY: `CoInitializeEx` is safe to call with a null reserved pointer.
        let result = unsafe { CoInitializeEx(None, mode) };
        if result.is_err() {
            return Err(ExplorerError::com(op, result.0));
        }
        Ok(Self { active: true })
    }
}

impl Drop for ComGuard {
    fn drop(&mut self) {
        if self.active {
            // SAFETY: balances the successful `CoInitializeEx` in `init`.
            unsafe { CoUninitialize() };
        }
    }
}

/// One shell browser entry as reported by `IShellWindows`.
///
/// Every Explorer tab is a separate shell browser with the same top-level
/// window handle, in tab order.
#[derive(Clone, Debug)]
pub(crate) struct ShellEntry {
    pub handle: isize,
    pub name: String,
    pub location: Option<Location>,
}

fn shell_windows() -> Result<(IShellWindows, i32), ExplorerError> {
    // SAFETY: COM is initialized by the calling thread; `ShellWindows` is an
    // in-process coclass and every interface is released by the bindings.
    let windows: IShellWindows = unsafe { CoCreateInstance(&ShellWindows, None, CLSCTX_ALL) }
        .map_err(|error| ExplorerError::com("CoCreateInstance(ShellWindows)", error.code().0))?;
    // SAFETY: `windows` is a valid interface pointer.
    let count = unsafe { windows.Count() }
        .map_err(|error| ExplorerError::com("IShellWindows::Count", error.code().0))?;
    Ok((windows, count))
}

fn browser_at(windows: &IShellWindows, index: i32) -> Result<IWebBrowser2, ExplorerError> {
    let item = VARIANT::from(index);
    // SAFETY: `index` is within `0..count`.
    let dispatch = unsafe { windows.Item(&item) }
        .map_err(|error| ExplorerError::com("IShellWindows::Item", error.code().0))?;
    dispatch
        .cast()
        .map_err(|error| ExplorerError::com("IDispatch::cast(IWebBrowser2)", error.code().0))
}

/// Lightweight enumeration: only the top-level window handle of every shell
/// browser. Used while polling for new windows and tabs.
pub(crate) fn shell_handles() -> Result<Vec<isize>, ExplorerError> {
    let (windows, count) = shell_windows()?;
    let mut handles = Vec::with_capacity(count.max(0) as usize);
    for index in 0..count {
        let browser = browser_at(&windows, index)?;
        // SAFETY: `browser` is a valid interface pointer.
        let handle = unsafe { browser.HWND() }
            .map_err(|error| ExplorerError::com("IWebBrowser2::HWND", error.code().0))?
            .0;
        if handle != 0 {
            handles.push(handle);
        }
    }
    Ok(handles)
}

/// Enumerates all shell browsers with their names and canonical locations.
///
/// `previous` holds entries from the previous refresh. Resolving a virtual
/// folder's canonical `::{CLSID}` path through the browser DOM is expensive
/// (several cross-process COM calls), so it is reused while the same window
/// slot keeps the same display name and still reports an empty `LocationURL`.
pub(crate) fn shell_entries_reusing(
    previous: Option<&[ShellEntry]>,
) -> Result<Vec<ShellEntry>, ExplorerError> {
    let (windows, count) = shell_windows()?;
    let mut entries = Vec::with_capacity(count.max(0) as usize);
    let mut ordinals: HashMap<isize, usize> = HashMap::new();
    for index in 0..count {
        let browser = browser_at(&windows, index)?;
        // SAFETY: `browser` is a valid interface pointer.
        let handle = unsafe { browser.HWND() }
            .map_err(|error| ExplorerError::com("IWebBrowser2::HWND", error.code().0))?
            .0;
        let ordinal = ordinals.entry(handle).or_insert(0);
        let slot = *ordinal;
        *ordinal += 1;
        let reusable = previous.and_then(|entries| {
            entries
                .iter()
                .filter(|entry| entry.handle == handle)
                .nth(slot)
        });
        entries.push(describe_browser(&browser, handle, reusable)?);
    }
    Ok(entries)
}

/// Enumerates all shell browsers without a previous-pass cache.
pub(crate) fn shell_entries() -> Result<Vec<ShellEntry>, ExplorerError> {
    shell_entries_reusing(None)
}

fn describe_browser(
    browser: &IWebBrowser2,
    handle: isize,
    reusable: Option<&ShellEntry>,
) -> Result<ShellEntry, ExplorerError> {
    let name = unsafe { browser.LocationName() }
        .map(|name| name.display().to_string())
        .unwrap_or_default();
    // `LocationURL` is a cheap single property and is enough for file-system
    // folders; the DOM chain below is only needed for virtual folders
    // (`::{CLSID}`), where `LocationURL` is empty.
    let url = unsafe { browser.LocationURL() }
        .map(|url| url.display().to_string())
        .unwrap_or_default();
    let location = location_from_file_url(&url).or_else(|| {
        if url.is_empty() {
            reusable
                .filter(|entry| entry.name == name)
                .and_then(|entry| entry.location.clone())
                .or_else(|| canonical_location(browser))
        } else {
            canonical_location(browser)
        }
    });
    Ok(ShellEntry {
        handle,
        name,
        location,
    })
}

/// Reads `Document.Folder.Self.Path`, which works for virtual folders
/// (`::{CLSID}`) unlike `LocationURL`.
fn canonical_location(browser: &IWebBrowser2) -> Option<Location> {
    // SAFETY: all objects come from the live shell browser and are released by
    // the local bindings at the end of the block.
    unsafe {
        let document: IDispatch = browser.Document().ok()?;
        let view: IShellFolderViewDual = document.cast().ok()?;
        let folder: Folder2 = view.Folder().ok()?.cast().ok()?;
        let item = folder.Self_().ok()?;
        let path = item.Path().ok()?;
        Location::parse(&path.display().to_string()).ok()
    }
}

fn location_from_file_url(url: &str) -> Option<Location> {
    let rest = url.strip_prefix("file:///")?;
    let decoded = String::from_utf8_lossy(&percent_decode(rest)).replace('/', r"\");
    Location::parse(&decoded).ok()
}

fn percent_decode(input: &str) -> Vec<u8> {
    let bytes = input.as_bytes();
    let mut output = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%' && index + 2 < bytes.len() {
            if let (Some(high), Some(low)) =
                (hex_value(bytes[index + 1]), hex_value(bytes[index + 2]))
            {
                output.push((high << 4) | low);
                index += 3;
                continue;
            }
        }
        output.push(bytes[index]);
        index += 1;
    }
    output
}

fn hex_value(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

/// Navigates the shell browser at `index` of the window `handle`.
pub(crate) fn navigate_tab(
    handle: isize,
    index: u32,
    location: &Location,
) -> Result<(), ExplorerError> {
    let (windows, count) = shell_windows()?;
    let mut current = 0u32;
    for item_index in 0..count {
        let browser = browser_at(&windows, item_index)?;
        let browser_handle = unsafe { browser.HWND() }
            .map_err(|error| ExplorerError::com("IWebBrowser2::HWND", error.code().0))?
            .0;
        if browser_handle != handle {
            continue;
        }
        if current == index {
            let target = location.as_navigate_arg();
            let url = VARIANT::from(target.as_ref());
            // The shell marshals the optional VARIANT pointers through its
            // stub, which rejects null pointers with 0x800706F4, so pass real
            // empty VARIANTs (as the shell's own callers do).
            let empty = VARIANT::default();
            let empty_ptr: *const VARIANT = &empty;
            // SAFETY: `url` and `empty` stay alive for the duration of the call.
            unsafe {
                browser.Navigate2(
                    &url,
                    Some(empty_ptr),
                    Some(empty_ptr),
                    Some(empty_ptr),
                    Some(empty_ptr),
                )
            }
            .map_err(|error| ExplorerError::com("IWebBrowser2::Navigate2", error.code().0))?;
            return Ok(());
        }
        current += 1;
    }

    Err(ExplorerError::Other(format!(
        "tab {index} was not found in window 0x{handle:X}"
    )))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn converts_file_urls() {
        let location =
            location_from_file_url("file:///C:/Program%20Files/Common%20Files").expect("location");
        assert_eq!(
            location,
            Location::Path(std::path::PathBuf::from(r"C:\Program Files\Common Files"))
        );
        assert!(location_from_file_url("https://example.com").is_none());
    }

    #[test]
    fn decodes_percent_sequences_losslessly() {
        assert_eq!(percent_decode("a%20b%2"), b"a b%2");
        assert_eq!(percent_decode("%D0%9F"), "П".as_bytes());
    }
}
