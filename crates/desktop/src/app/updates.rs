//! Update check/install actions and event handling.

use super::*;

impl App {
    // ----- updates ---------------------------------------------------------

    pub(super) fn handle_settings_update(&mut self) {
        if self.ready_update.is_some() {
            self.install_ready_update();
        } else {
            self.start_update_check();
        }
    }

    pub(super) fn start_update_check(&mut self) {
        if self
            .update_checking
            .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
            .is_err()
        {
            self.tray
                .notify(APP_TITLE, "An update check is already in progress.", false);
            return;
        }
        if let Err(error) = spawn_manual_check(
            self.hwnd_raw(),
            self.paths.clone(),
            Arc::clone(&self.update_checking),
        ) {
            self.update_checking.store(false, Ordering::SeqCst);
            tracing::warn!(%error, "failed to start update check thread");
            self.tray.notify(
                APP_TITLE,
                &format!("Could not start the update check: {error:#}"),
                true,
            );
        }
    }

    pub(super) fn apply_update_event(&mut self, event: UpdateEvent) {
        self.update_checking.store(false, Ordering::SeqCst);
        let manual = event.manual;
        match event.result {
            Ok(UpdateOutcome::Ready(ready)) => {
                let version = ready.version.clone();
                let unchanged = self
                    .ready_update
                    .as_ref()
                    .is_some_and(|current| current == &ready);
                self.ready_update = Some(ready);
                if let Some(window) = self.settings_window.as_mut() {
                    window.set_available_update(Some(version.clone()));
                }
                tracing::info!(%version, manual, "update downloaded and verified");
                if manual || !unchanged {
                    self.tray.notify(
                        APP_TITLE,
                        &format!(
                            "Update v{version} is ready. Right-click the tray icon and choose \"Install update v{version}\" to install and relaunch."
                        ),
                        false,
                    );
                }
                self.refresh_tooltip();
            }
            Ok(UpdateOutcome::UpToDate { current }) => {
                tracing::info!(%current, manual, "update check: up to date");
                if manual {
                    self.tray.notify(
                        APP_TITLE,
                        &format!("WinExplorer+ v{current} is up to date."),
                        false,
                    );
                }
            }
            Err(error) => {
                tracing::warn!(%error, manual, "update check failed");
                if manual {
                    self.tray
                        .notify(APP_TITLE, &format!("Update check failed: {error}"), true);
                }
            }
        }
    }

    pub(super) fn install_ready_update(&mut self) {
        let Some(ready) = self.ready_update.clone() else {
            return;
        };
        let message = format!(
            "Install WinExplorer+ v{} now?\n\nWinExplorer+ will close, run the installer silently and relaunch when setup finishes.",
            ready.version
        );
        let owner = self
            .settings_window
            .as_ref()
            .map(|window| window.hwnd)
            .unwrap_or(self.hwnd);
        if !message_dialog::confirm(
            Some(owner),
            "Install update?",
            &message,
            "Install",
            "Cancel",
        ) {
            return;
        }
        if let Err(error) = wxp_update::launch_installer(&ready.installer) {
            tracing::warn!(%error, "failed to launch update installer");
            self.tray.notify(
                APP_TITLE,
                &format!("Could not start the update installer: {error:#}"),
                true,
            );
            return;
        }
        tracing::info!(version = %ready.version, "update installer launched; closing the tray app");
        // SAFETY: posting WM_CLOSE to our own tray window; tray_wnd_proc shuts
        // down background threads and destroys the window.
        let _ = unsafe { PostMessageW(Some(self.hwnd), WM_CLOSE, WPARAM(0), LPARAM(0)) };
    }
}
