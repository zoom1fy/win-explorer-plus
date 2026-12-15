use anyhow::{Context, anyhow};
use windows::Win32::Foundation::HWND;
use windows::Win32::UI::Shell::{
    NIF_ICON, NIF_INFO, NIF_MESSAGE, NIF_TIP, NIIF_INFO, NIIF_WARNING, NIM_ADD, NIM_DELETE,
    NIM_MODIFY, NOTIFY_ICON_DATA_FLAGS, NOTIFYICONDATAW, Shell_NotifyIconW,
};
use windows::Win32::UI::WindowsAndMessaging::{HICON, IDI_APPLICATION, LoadIconW};

use crate::messages::WM_APP_TRAY;

const TRAY_ICON_ID: u32 = 1;

/// Tray icon with tooltip and balloon notifications.
///
/// Uses the stock application icon for now; the tray icon is removed on drop.
pub struct Tray {
    hwnd: HWND,
    icon: HICON,
    added: bool,
    tooltip: String,
}

impl Tray {
    pub fn new(hwnd: HWND) -> anyhow::Result<Self> {
        // SAFETY: IDI_APPLICATION is a shared system icon; a null instance is allowed for it.
        let icon = unsafe { LoadIconW(None, IDI_APPLICATION) }.context("load the tray icon")?;
        let mut tray = Self {
            hwnd,
            icon,
            added: false,
            tooltip: String::new(),
        };
        tray.add()?;
        Ok(tray)
    }

    fn data(&self, flags: NOTIFY_ICON_DATA_FLAGS) -> NOTIFYICONDATAW {
        NOTIFYICONDATAW {
            cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: self.hwnd,
            uID: TRAY_ICON_ID,
            uFlags: flags,
            uCallbackMessage: WM_APP_TRAY,
            hIcon: self.icon,
            ..NOTIFYICONDATAW::default()
        }
    }

    fn add(&mut self) -> anyhow::Result<()> {
        let mut data = self.data(NIF_MESSAGE | NIF_ICON | NIF_TIP);
        write_wide(&mut data.szTip, "WinExplorer+");
        // SAFETY: `data` is a valid NOTIFYICONDATAW with cbSize set and lives for the call.
        let ok = unsafe { Shell_NotifyIconW(NIM_ADD, &data) };
        if !ok.as_bool() {
            return Err(anyhow!("Shell_NotifyIconW(NIM_ADD) failed"));
        }
        self.added = true;
        self.tooltip = "WinExplorer+".to_owned();
        Ok(())
    }

    /// Updates the hover tooltip; no shell call is made when the text is unchanged.
    pub fn set_tooltip(&mut self, text: &str) {
        let truncated: String = text.chars().take(120).collect();
        if truncated == self.tooltip {
            return;
        }
        let mut data = self.data(NIF_TIP);
        write_wide(&mut data.szTip, &truncated);
        // SAFETY: `data` is a valid NOTIFYICONDATAW for the icon we added.
        let _ = unsafe { Shell_NotifyIconW(NIM_MODIFY, &data) };
        self.tooltip = truncated;
    }

    /// Shows a tray balloon/toast notification.
    pub fn notify(&self, title: &str, text: &str, warning: bool) {
        let mut data = self.data(NIF_INFO);
        write_wide(&mut data.szInfoTitle, title);
        write_wide(&mut data.szInfo, text);
        data.dwInfoFlags = if warning { NIIF_WARNING } else { NIIF_INFO };
        // SAFETY: `data` is a valid NOTIFYICONDATAW for the icon we added.
        let _ = unsafe { Shell_NotifyIconW(NIM_MODIFY, &data) };
    }
    /// Removes the icon from the notification area (called on shutdown and on drop).
    pub fn remove(&mut self) {
        if self.added {
            let data = self.data(NOTIFY_ICON_DATA_FLAGS(0));
            // SAFETY: removes the icon added in `add`; ignored if the shell is gone.
            unsafe {
                let _ = Shell_NotifyIconW(NIM_DELETE, &data);
            }
            self.added = false;
        }
    }
}

impl Drop for Tray {
    fn drop(&mut self) {
        self.remove();
        // IDI_APPLICATION is a shared icon and must not be destroyed.
    }
}

fn write_wide<const N: usize>(buffer: &mut [u16; N], text: &str) {
    buffer.fill(0);
    for (slot, unit) in buffer
        .iter_mut()
        .zip(text.encode_utf16().take(N.saturating_sub(1)))
    {
        *slot = unit;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn truncates_long_tooltips_and_terminates_them() {
        let mut buffer = [7u16; 8];
        write_wide(&mut buffer, "abcdefghij");
        assert_eq!(
            buffer,
            [
                b'a' as u16,
                b'b' as u16,
                b'c' as u16,
                b'd' as u16,
                b'e' as u16,
                b'f' as u16,
                b'g' as u16,
                0
            ]
        );

        let mut short = [1u16; 8];
        write_wide(&mut short, "hi");
        assert_eq!(short, [b'h' as u16, b'i' as u16, 0, 0, 0, 0, 0, 0]);
    }
}
