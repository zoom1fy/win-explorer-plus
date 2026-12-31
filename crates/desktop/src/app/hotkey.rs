//! Global hotkey registration, capture suspension and live rebinding.

use wxp_core::Hotkey;

use super::*;

impl App {
    /// Registers the configured hotkey at startup and notifies the user when
    /// another application already owns it.
    pub(super) fn register_startup_hotkey(&mut self) {
        let hotkey = self.settings.hotkey.clone();
        match crate::hotkey::register(self.hwnd, HOTKEY_ID, &hotkey) {
            Ok(()) => {
                self.hotkey_registered = true;
                tracing::info!(hotkey = %hotkey, "global hotkey registered");
            }
            Err(error) => {
                self.hotkey_registered = false;
                tracing::warn!(%error, hotkey = %hotkey, "failed to register global hotkey");
                self.tray
                    .notify(APP_TITLE, &crate::hotkey::conflict_message(&hotkey), true);
            }
        }
    }

    /// Releases the hotkey on shutdown.
    pub(super) fn unregister_hotkey(&mut self) {
        if self.hotkey_registered {
            crate::hotkey::unregister(self.hwnd, HOTKEY_ID);
            self.hotkey_registered = false;
        }
        self.hotkey_suspended_for_capture = false;
    }

    /// Temporarily releases the hotkey while the settings window captures a new one.
    pub(super) fn suspend_hotkey_for_capture(&mut self) {
        if self.hotkey_registered {
            crate::hotkey::unregister(self.hwnd, HOTKEY_ID);
            self.hotkey_registered = false;
            self.hotkey_suspended_for_capture = true;
        }
    }

    /// Re-registers the configured hotkey after capture ends or is cancelled.
    pub(super) fn resume_hotkey_after_capture(&mut self) {
        if !self.hotkey_suspended_for_capture {
            return;
        }
        self.hotkey_suspended_for_capture = false;
        let hotkey = self.settings.hotkey.clone();
        match crate::hotkey::register(self.hwnd, HOTKEY_ID, &hotkey) {
            Ok(()) => self.hotkey_registered = true,
            Err(error) => {
                self.hotkey_registered = false;
                tracing::warn!(
                    %error,
                    hotkey = %hotkey,
                    "failed to restore global hotkey after capture"
                );
                self.tray
                    .notify(APP_TITLE, &crate::hotkey::conflict_message(&hotkey), true);
            }
        }
    }

    /// Switches the registered hotkey to `new_hotkey`, restoring the previous
    /// combination if the new one cannot be registered.
    pub(super) fn transition_hotkey(&mut self, new_hotkey: &Hotkey) -> windows::core::Result<()> {
        let old_hotkey = self.settings.hotkey.clone();
        let old_registered = self.hotkey_registered;
        if old_registered {
            crate::hotkey::unregister(self.hwnd, HOTKEY_ID);
            self.hotkey_registered = false;
        }
        match crate::hotkey::register(self.hwnd, HOTKEY_ID, new_hotkey) {
            Ok(()) => {
                self.hotkey_registered = true;
                Ok(())
            }
            Err(error) => {
                if old_registered {
                    match crate::hotkey::register(self.hwnd, HOTKEY_ID, &old_hotkey) {
                        Ok(()) => self.hotkey_registered = true,
                        Err(restore_error) => {
                            tracing::warn!(
                                %restore_error,
                                hotkey = %old_hotkey,
                                "failed to restore previous global hotkey"
                            );
                            self.hotkey_registered = false;
                        }
                    }
                }
                Err(error)
            }
        }
    }
}
