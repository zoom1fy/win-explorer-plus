//! Tray menu, its commands and preset management actions.

use super::*;

impl App {
    // ----- tray menu -------------------------------------------------------

    pub(super) fn show_menu(&mut self) {
        // SAFETY: menu handles are created, used and destroyed within this function;
        // every string buffer passed to AppendMenuW outlives the call.
        unsafe {
            let Ok(menu) = CreatePopupMenu() else {
                return;
            };
            let has_session = FileSessionStore::new(self.paths.clone())
                .load()
                .ok()
                .flatten()
                .is_some_and(|session| !session.windows.is_empty());
            let presets = FilePresetStore::new(self.paths.clone())
                .list()
                .unwrap_or_default();
            let busy = self.busy.load(Ordering::SeqCst);
            let enabled = |available: bool| {
                if available && !busy {
                    MF_STRING
                } else {
                    MF_STRING | MF_GRAYED
                }
            };

            append_item(
                menu,
                MF_STRING,
                MENU_PALETTE,
                "Open palette  (Ctrl+Shift+E)",
            );
            append_item(menu, MF_SEPARATOR, 0, "");
            append_item(
                menu,
                enabled(has_session),
                MENU_RESTORE_LAST,
                "Restore last session",
            );
            append_item(
                menu,
                enabled(true),
                MENU_SAVE_SESSION,
                "Save current session",
            );
            append_item(
                menu,
                enabled(true),
                MENU_SAVE_PRESET,
                "Save current window as preset",
            );
            append_item(menu, MF_SEPARATOR, 0, "");
            append_item(menu, MF_STRING | MF_GRAYED, 0, "Presets:");
            if presets.is_empty() {
                append_item(menu, MF_STRING | MF_GRAYED, 0, "  (none)");
            } else {
                for (index, meta) in presets.iter().enumerate() {
                    let Ok(submenu) = CreatePopupMenu() else {
                        continue;
                    };
                    let base = MENU_PRESET_BASE + index * MENU_PRESET_ACTIONS;
                    append_item(
                        submenu,
                        enabled(true),
                        base + MENU_PRESET_RESTORE,
                        "Restore",
                    );
                    append_item(submenu, enabled(true), base + MENU_PRESET_RENAME, "Rename…");
                    append_item(submenu, enabled(true), base + MENU_PRESET_DELETE, "Delete…");
                    let label = format!("  {}  ({})", meta.name, preset_brief(meta));
                    append_item(menu, MF_POPUP, submenu.0 as usize, &label);
                }
            }
            append_item(menu, MF_SEPARATOR, 0, "");
            let update_flags = if self.update_checking.load(Ordering::SeqCst) {
                MF_STRING | MF_GRAYED
            } else {
                MF_STRING
            };
            append_item(menu, update_flags, MENU_CHECK_UPDATES, "Check for updates");
            if let Some(ready) = &self.ready_update {
                let label = format!("Install update v{}", ready.version);
                append_item(menu, MF_STRING, MENU_INSTALL_UPDATE, &label);
            }
            append_item(menu, MF_SEPARATOR, 0, "");
            append_item(menu, MF_STRING, MENU_SETTINGS, "Settings…");
            append_item(menu, MF_STRING, MENU_EXIT, "Exit");
            append_item(menu, MF_SEPARATOR, 0, "");
            let footer = match &self.ready_update {
                Some(ready) => format!(
                    "WinExplorer+ v{} — update v{} available",
                    env!("CARGO_PKG_VERSION"),
                    ready.version
                ),
                None => format!("WinExplorer+ v{}", env!("CARGO_PKG_VERSION")),
            };
            append_item(menu, MF_STRING | MF_GRAYED, 0, &footer);

            let mut point = POINT::default();
            let _ = GetCursorPos(&mut point);
            let _ = SetForegroundWindow(self.hwnd);
            let flags = (TPM_RIGHTBUTTON | TPM_RETURNCMD | TPM_NONOTIFY).0;
            let command = TrackPopupMenuEx(menu, flags, point.x, point.y, self.hwnd, None);
            let _ = DestroyMenu(menu);
            // Required by TrackPopupMenuEx documentation to dismiss the menu cleanly.
            let _ = PostMessageW(Some(self.hwnd), WM_NULL, WPARAM(0), LPARAM(0));

            let command_id = command.0 as usize;
            if command_id != 0 {
                self.handle_command(command_id);
            }
        }
    }

    pub(super) fn handle_command(&mut self, command: usize) {
        match command {
            MENU_PALETTE => self.open_palette(),
            MENU_RESTORE_LAST => self.restore_last_session(),
            MENU_SAVE_SESSION => self.start_save_session(),
            MENU_SAVE_PRESET => self.start_save_preset(),
            MENU_CHECK_UPDATES => self.start_update_check(),
            MENU_INSTALL_UPDATE => self.install_ready_update(),
            MENU_SETTINGS => self.open_settings(),
            MENU_EXIT => {
                // SAFETY: posting WM_CLOSE to our own tray window; handled by tray_wnd_proc.
                let _ = unsafe { PostMessageW(Some(self.hwnd), WM_CLOSE, WPARAM(0), LPARAM(0)) };
            }
            id if id >= MENU_PRESET_BASE => {
                let offset = id - MENU_PRESET_BASE;
                let index = offset / MENU_PRESET_ACTIONS;
                match offset % MENU_PRESET_ACTIONS {
                    MENU_PRESET_RESTORE => self.restore_preset(index),
                    MENU_PRESET_RENAME => self.rename_preset_at(index),
                    MENU_PRESET_DELETE => self.delete_preset_at(index),
                    _ => {}
                }
            }
            _ => {}
        }
    }

    pub(super) fn restore_last_session(&mut self) {
        match FileSessionStore::new(self.paths.clone()).load() {
            Ok(Some(session)) if !session.windows.is_empty() => {
                self.start_restore(session.windows, "Session");
            }
            Ok(_) => self.tray.notify(APP_TITLE, "No saved session yet.", false),
            Err(error) => {
                tracing::warn!(%error, "failed to load session.json");
                self.tray.notify(
                    APP_TITLE,
                    &format!("Could not load the session: {error}"),
                    true,
                );
            }
        }
    }

    pub(super) fn preset_meta_at(&self, index: usize) -> Option<PresetMeta> {
        let store = FilePresetStore::new(self.paths.clone());
        let metas = match store.list() {
            Ok(metas) => metas,
            Err(error) => {
                tracing::warn!(%error, "failed to list presets");
                self.tray
                    .notify(APP_TITLE, &format!("Could not list presets: {error}"), true);
                return None;
            }
        };
        let meta = metas.get(index).cloned();
        if meta.is_none() {
            self.tray
                .notify(APP_TITLE, "The preset no longer exists.", true);
        }
        meta
    }

    pub(super) fn restore_preset(&mut self, index: usize) {
        let Some(meta) = self.preset_meta_at(index) else {
            return;
        };
        let store = FilePresetStore::new(self.paths.clone());
        match store.load(meta.id) {
            Ok(Some(preset)) => {
                self.start_restore(preset.windows, &format!("Preset \"{}\"", meta.name));
            }
            Ok(None) => self
                .tray
                .notify(APP_TITLE, "The preset no longer exists.", true),
            Err(error) => {
                tracing::warn!(%error, preset = %meta.name, "failed to load a preset");
                self.tray.notify(
                    APP_TITLE,
                    &format!("Could not load the preset: {error}"),
                    true,
                );
            }
        }
    }

    pub(super) fn rename_preset_at(&mut self, index: usize) {
        let Some(meta) = self.preset_meta_at(index) else {
            return;
        };
        self.open_preset_rename(meta.id, &meta.name);
    }

    pub(super) fn delete_preset_at(&mut self, index: usize) {
        let Some(meta) = self.preset_meta_at(index) else {
            return;
        };
        self.delete_preset(meta.id, &meta.name);
    }

    pub(crate) fn open_preset_rename(&mut self, id: Uuid, current_name: &str) {
        if self.palette.is_none() {
            self.tray
                .notify(APP_TITLE, "The palette is unavailable.", true);
            return;
        }
        let data = self.palette_data();
        if let Some(palette) = self.palette.as_mut() {
            palette.open(data);
            palette.begin_preset_rename(id, current_name);
        }
        self.palette_open.store(true, Ordering::SeqCst);
    }

    pub(crate) fn palette_commit_preset_rename(&mut self) {
        let Some((id, raw_name)) = self
            .palette
            .as_ref()
            .and_then(|palette| palette.preset_rename_request())
        else {
            return;
        };
        if raw_name.is_empty() {
            self.tray
                .notify(APP_TITLE, "Preset name cannot be empty.", true);
            return;
        }
        let store = FilePresetStore::new(self.paths.clone());
        let service = PresetService::new(&store);
        match service.rename(&id.to_string(), &raw_name) {
            Ok(preset) => {
                self.hide_palette();
                self.tray.notify(
                    APP_TITLE,
                    &format!("Preset renamed to \"{}\"", preset.name),
                    false,
                );
            }
            Err(PresetError::NameTaken(name)) => {
                self.tray.notify(
                    APP_TITLE,
                    &format!("A preset named \"{name}\" already exists."),
                    true,
                );
            }
            Err(error) => {
                tracing::warn!(%error, preset = %id, "failed to rename preset");
                self.tray.notify(
                    APP_TITLE,
                    &format!("Could not rename the preset: {error}"),
                    true,
                );
            }
        }
    }

    pub(super) fn delete_preset(&mut self, id: Uuid, name: &str) {
        if !self.confirm_delete_preset(name) {
            return;
        }
        let store = FilePresetStore::new(self.paths.clone());
        let service = PresetService::new(&store);
        match service.delete(&id.to_string()) {
            Ok(meta) => {
                self.refresh_palette_data();
                self.tray.notify(
                    APP_TITLE,
                    &format!("Preset deleted: \"{}\"", meta.name),
                    false,
                );
            }
            Err(error) => {
                tracing::warn!(%error, preset = %name, "failed to delete preset");
                self.tray.notify(
                    APP_TITLE,
                    &format!("Could not delete the preset: {error}"),
                    true,
                );
            }
        }
    }

    pub(super) fn confirm_delete_preset(&self, name: &str) -> bool {
        message_dialog::destructive_confirm(
            Some(self.hwnd),
            "Delete preset?",
            &format!("Preset \"{name}\" will be permanently removed. This cannot be undone."),
            "Delete",
            "Cancel",
        )
    }
}

// SAFETY: `menu` is a valid HMENU and `label` is copied before the call returns.
unsafe fn append_item(
    menu: windows::Win32::UI::WindowsAndMessaging::HMENU,
    flags: MENU_ITEM_FLAGS,
    id: usize,
    label: &str,
) {
    let wide = win::wide(label);
    // SAFETY: `wide` is NUL-terminated and lives for the call; `menu` is valid.
    let _ = unsafe { AppendMenuW(menu, flags, id, PCWSTR(wide.as_ptr())) };
}
