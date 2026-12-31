//! Settings window bridge: open/save actions and settings-only commands.

use super::*;

impl App {
    // ----- settings window -------------------------------------------------

    pub fn open_settings(&mut self) {
        if let Some(window) = &self.settings_window {
            // SAFETY: the handle belongs to the live settings window owned by this App.
            unsafe {
                let _ = ShowWindow(window.hwnd, SW_RESTORE);
                let _ = SetForegroundWindow(window.hwnd);
            }
            return;
        }

        let app_ptr: *mut App = self;
        match SettingsWindow::create(self, app_ptr) {
            Ok(mut window) => {
                window.set_available_update(
                    self.ready_update
                        .as_ref()
                        .map(|ready| ready.version.clone()),
                );
                let settings_hwnd = window.hwnd;
                self.settings_window = Some(window);
                // SAFETY: the window was just created and is owned by this App.
                unsafe {
                    let _ = ShowWindow(settings_hwnd, SW_SHOW);
                    let _ = SetForegroundWindow(settings_hwnd);
                }
            }
            Err(error) => {
                tracing::warn!(%error, "failed to open the settings window");
                self.tray.notify(
                    APP_TITLE,
                    &format!("Could not open settings: {error}"),
                    true,
                );
            }
        }
    }

    pub fn apply_settings_from_window(&mut self) {
        let Some(window) = &self.settings_window else {
            return;
        };
        let autostart_wanted = window.autostart_checked();
        let start_minimized_wanted = window.start_minimized_checked();
        let prompt_restore_wanted = window.prompt_restore_checked();
        let autosave_wanted = window.autosave_checked();
        let autosave_interval_wanted = window.autosave_interval_ms();
        let history_limit_wanted = window.history_limit();
        let hotkey_wanted = window.hotkey();

        let autostart_changed = autostart_wanted != autostart::is_enabled();
        let startup_command_changed =
            autostart_wanted && start_minimized_wanted != self.settings.startup.start_minimized;
        if autostart_changed || startup_command_changed {
            let executable = match std::env::current_exe() {
                Ok(executable) => executable,
                Err(error) => {
                    self.show_error_dialog(&format!(
                        "Cannot determine the executable path: {error}"
                    ));
                    return;
                }
            };
            if let Err(error) =
                autostart::set_enabled(autostart_wanted, &executable, start_minimized_wanted)
            {
                self.show_error_dialog(&format!("Cannot update autostart: {error}"));
                return;
            }
        }

        let mut settings = self.settings.clone();
        settings.startup.prompt_restore = prompt_restore_wanted;
        settings.startup.start_minimized = start_minimized_wanted;
        settings.autosave.enabled = autosave_wanted;
        settings.autosave.poll_interval_ms = autosave_interval_wanted;
        settings.autosave.history_limit = history_limit_wanted;
        settings.hotkey = hotkey_wanted.clone();

        let hotkey_changed = hotkey_wanted != self.settings.hotkey;
        if hotkey_changed {
            if let Err(error) = self.transition_hotkey(&hotkey_wanted) {
                tracing::warn!(%error, hotkey = %hotkey_wanted, "failed to register global hotkey");
                self.show_error_dialog(&crate::hotkey::conflict_message(&hotkey_wanted));
                return;
            }
        } else if !self.hotkey_registered {
            // Best-effort retry of the unchanged shortcut (for example if the
            // conflicting application has released it since startup).
            if let Err(error) = self.transition_hotkey(&hotkey_wanted) {
                tracing::debug!(%error, hotkey = %hotkey_wanted, "global hotkey is still unavailable");
            }
        }

        let store = FileSettingsStore::new(self.paths.clone());
        match store.save(&settings) {
            Ok(saved) => {
                self.autosave_enabled
                    .store(saved.autosave.enabled, Ordering::SeqCst);
                self.autosave_interval_ms
                    .store(saved.autosave.poll_interval_ms, Ordering::SeqCst);
                self.session_history_limit
                    .store(saved.autosave.history_limit, Ordering::SeqCst);
                self.settings = saved;
                self.close_settings_window();
            }
            Err(error) => {
                if hotkey_changed {
                    let previous = self.settings.hotkey.clone();
                    if let Err(rollback) = self.transition_hotkey(&previous) {
                        tracing::warn!(
                            %rollback,
                            hotkey = %previous,
                            "failed to roll back global hotkey after a settings save error"
                        );
                    }
                }
                self.show_error_dialog(&format!("Cannot save settings: {error}"));
            }
        }
    }

    pub fn close_settings_window(&mut self) {
        if let Some(window) = self.settings_window.take() {
            window.destroy();
        }
        self.resume_hotkey_after_capture();
    }

    pub(crate) fn settings_render(&mut self) {
        if let Some(window) = self.settings_window.as_mut() {
            window.render();
        }
    }

    pub(crate) fn settings_nchittest(&self, screen_x: i32, screen_y: i32) -> isize {
        self.settings_window
            .as_ref()
            .map(|window| window.nc_hit_test(screen_x, screen_y))
            .unwrap_or(0)
    }

    pub(crate) fn settings_mouse_move(&mut self, x: i32, y: i32) {
        if let Some(window) = self.settings_window.as_mut() {
            window.mouse_move(x, y);
        }
    }

    pub(crate) fn settings_mouse_leave(&mut self) {
        if let Some(window) = self.settings_window.as_mut() {
            window.mouse_leave();
        }
    }

    pub(crate) fn settings_click(&mut self, x: i32, y: i32) {
        let was_capturing = self.settings_is_capturing_hotkey();
        let action = self
            .settings_window
            .as_mut()
            .map(|window| window.click(x, y))
            .unwrap_or(SettingsAction::None);
        self.sync_hotkey_capture(was_capturing);
        match action {
            SettingsAction::Save => self.apply_settings_from_window(),
            SettingsAction::Cancel => self.close_settings_window(),
            SettingsAction::OpenDataFolder => self.open_data_folder(),
            SettingsAction::CopyDataPath => self.copy_data_path(),
            SettingsAction::OpenRepository => self.open_repository(),
            SettingsAction::Update => self.handle_settings_update(),
            SettingsAction::None => {}
        }
    }

    pub(crate) fn settings_key(&mut self, vk: u32) {
        let modifiers = crate::hotkey::held_modifiers();
        let was_capturing = self.settings_is_capturing_hotkey();
        let action = self
            .settings_window
            .as_mut()
            .map(|window| window.key(vk, modifiers))
            .unwrap_or(SettingsKeyAction::None);
        self.sync_hotkey_capture(was_capturing);
        match action {
            SettingsKeyAction::Save => self.apply_settings_from_window(),
            SettingsKeyAction::Cancel => self.close_settings_window(),
            SettingsKeyAction::OpenDataFolder => self.open_data_folder(),
            SettingsKeyAction::CopyDataPath => self.copy_data_path(),
            SettingsKeyAction::OpenRepository => self.open_repository(),
            SettingsKeyAction::Update => self.handle_settings_update(),
            SettingsKeyAction::None => {}
        }
    }

    pub(crate) fn settings_is_capturing_hotkey(&self) -> bool {
        self.settings_window
            .as_ref()
            .is_some_and(SettingsWindow::is_capturing_hotkey)
    }

    pub(crate) fn settings_focus_lost(&mut self) {
        let was_capturing = self.settings_is_capturing_hotkey();
        if let Some(window) = self.settings_window.as_mut() {
            window.focus_lost();
        }
        self.sync_hotkey_capture(was_capturing);
    }

    fn sync_hotkey_capture(&mut self, was_capturing: bool) {
        let now_capturing = self.settings_is_capturing_hotkey();
        if !was_capturing && now_capturing {
            self.suspend_hotkey_for_capture();
        } else if was_capturing && !now_capturing {
            self.resume_hotkey_after_capture();
        }
    }

    pub(super) fn open_data_folder(&mut self) {
        if let Err(error) = self.paths.ensure() {
            self.show_error_dialog(&format!("Cannot open the data folder: {error}"));
            return;
        }
        if let Err(error) = win::open_path(self.paths.root()) {
            self.show_error_dialog(&format!("Cannot open the data folder: {error}"));
        }
    }

    pub(super) fn copy_data_path(&mut self) {
        let path = self.paths.root().display().to_string();
        match clipboard::copy_text(&path) {
            Ok(()) => self
                .tray
                .notify(APP_TITLE, "Data folder path copied.", false),
            Err(error) => {
                self.show_error_dialog(&format!("Cannot copy the data folder path: {error}"))
            }
        }
    }

    pub(super) fn open_repository(&mut self) {
        if let Err(error) = win::open_url(crate::settings_window::REPOSITORY_URL) {
            self.show_error_dialog(&format!("Cannot open the repository: {error}"));
        }
    }

    pub(crate) fn settings_set_dpi(&mut self, dpi: u32) {
        if let Some(window) = self.settings_window.as_mut() {
            window.set_dpi(dpi);
        }
    }
}
