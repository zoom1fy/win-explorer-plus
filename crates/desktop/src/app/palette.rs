//! Command palette bridge: cached data, input, actions and inline edits.

use super::*;

impl App {
    // ----- command palette -------------------------------------------------

    pub(super) fn palette_data(&self) -> PaletteData {
        let tabs = self
            .tab_index
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .entries()
            .to_vec();

        let mut commands = Vec::new();
        let has_session = FileSessionStore::new(self.paths.clone())
            .load()
            .ok()
            .flatten()
            .is_some_and(|session| !session.windows.is_empty());
        if has_session {
            commands.push(CommandEntry {
                label: "Restore last session".to_owned(),
                action: PaletteCommand::RestoreLast,
            });
        }
        commands.push(CommandEntry {
            label: "Save current session".to_owned(),
            action: PaletteCommand::SaveSession,
        });
        commands.push(CommandEntry {
            label: "Save current window as preset".to_owned(),
            action: PaletteCommand::SavePreset,
        });
        let presets = FilePresetStore::new(self.paths.clone())
            .list()
            .unwrap_or_default();
        for meta in &presets {
            commands.push(CommandEntry {
                label: format!("Preset: {} ({})", meta.name, preset_brief(meta)),
                action: PaletteCommand::RestorePreset {
                    id: meta.id,
                    name: meta.name.clone(),
                },
            });
        }
        commands.push(CommandEntry {
            label: "Open settings".to_owned(),
            action: PaletteCommand::OpenSettings,
        });

        PaletteData { tabs, commands }
    }

    pub(crate) fn open_palette(&mut self) {
        if self.palette.is_none() {
            self.tray
                .notify(APP_TITLE, "The palette is unavailable.", true);
            return;
        }
        let started = Instant::now();
        let data = self.palette_data();
        if let Some(palette) = self.palette.as_mut() {
            palette.open(data);
        }
        self.palette_open.store(true, Ordering::SeqCst);
        self.spawn_index_refresh(Duration::ZERO);
        tracing::debug!(
            elapsed_ms = started.elapsed().as_millis() as u64,
            "palette opened"
        );
    }

    pub(crate) fn hide_palette(&mut self) {
        let was_open = self
            .palette
            .as_ref()
            .is_some_and(|palette| palette.is_open());
        if let Some(palette) = self.palette.as_mut() {
            palette.hide();
        }
        self.palette_open.store(false, Ordering::SeqCst);
        if was_open {
            self.persist_aliases();
        }
    }

    /// Writes the current live aliases/colors to `aliases.json`.
    pub(super) fn persist_aliases(&self) {
        persist_aliases(&self.paths, &self.tab_index);
    }

    pub(crate) fn toggle_palette(&mut self) {
        let is_open = self
            .palette
            .as_ref()
            .is_some_and(|palette| palette.is_open());
        if is_open {
            self.hide_palette();
        } else {
            self.open_palette();
        }
    }

    pub(super) fn spawn_index_refresh(&self, delay: Duration) {
        let Some(palette) = self.palette.as_ref() else {
            return;
        };
        let client = Arc::clone(&self.client);
        let index = Arc::clone(&self.tab_index);
        let hwnd_raw = win::raw(palette.hwnd());
        thread::spawn(move || {
            if !delay.is_zero() {
                thread::sleep(delay);
            }
            match refresh_index(client.as_ref(), &index) {
                Ok(()) => {
                    // SAFETY: posts to our own palette window; ignored if it was destroyed.
                    let _ = unsafe {
                        PostMessageW(
                            Some(win::hwnd(hwnd_raw)),
                            WM_APP_PALETTE_REFRESH,
                            WPARAM(0),
                            LPARAM(0),
                        )
                    };
                }
                Err(error) => tracing::debug!(%error, "palette: tab index refresh failed"),
            }
        });
    }

    pub(crate) fn refresh_palette_data(&mut self) {
        if !self
            .palette
            .as_ref()
            .is_some_and(|palette| palette.is_open())
        {
            return;
        }
        let tabs = self
            .tab_index
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .entries()
            .to_vec();
        if let Some(palette) = self.palette.as_mut() {
            palette.set_tabs(tabs);
        }
    }

    pub(crate) fn palette_render(&mut self) {
        if let Some(palette) = self.palette.as_mut() {
            palette.render();
        }
    }

    pub(crate) fn palette_set_active(&mut self) {
        if let Some(palette) = self.palette.as_mut() {
            palette.set_active();
        }
    }

    pub(crate) fn palette_is_activating(&self) -> bool {
        self.palette
            .as_ref()
            .is_some_and(|palette| palette.is_activating())
    }

    /// Returns `true` when the palette had focus and just lost it.
    pub(crate) fn palette_deactivate(&mut self) -> bool {
        self.palette
            .as_mut()
            .is_some_and(|palette| palette.deactivate())
    }

    pub(crate) fn palette_input_char(&mut self, ch: char) {
        if let Some(palette) = self.palette.as_mut() {
            palette.push_char(ch);
        }
    }

    pub(crate) fn palette_toggle_caret(&mut self) {
        if let Some(palette) = self.palette.as_mut() {
            palette.toggle_caret();
        }
    }

    pub(crate) fn palette_click(&mut self, x: i32, y: i32) {
        if self
            .palette
            .as_ref()
            .is_some_and(|palette| palette.is_editing())
        {
            return;
        }
        let Some(row) = self
            .palette
            .as_ref()
            .and_then(|palette| palette.row_at(x, y))
        else {
            return;
        };
        if let Some(palette) = self.palette.as_mut() {
            palette.select_row(row);
        }
        self.palette_activate_selected();
    }

    pub(crate) fn palette_wheel(&mut self, delta: i32) {
        if let Some(palette) = self.palette.as_mut() {
            if palette.is_editing() {
                return;
            }
            palette.move_selection(if delta > 0 { -3 } else { 3 });
        }
    }

    pub(crate) fn palette_key(&mut self, vk: u32) {
        // Inline alias/preset editing intercepts keys so Ctrl+Del etc. cannot
        // act on the list while the search field holds an editable value.
        let editing = self
            .palette
            .as_ref()
            .is_some_and(|palette| palette.is_editing());
        if editing {
            let editing_preset = self
                .palette
                .as_ref()
                .is_some_and(|palette| palette.is_editing_preset());
            if vk == u32::from(VK_ESCAPE.0) {
                if editing_preset {
                    if let Some(palette) = self.palette.as_mut() {
                        palette.cancel_preset_rename();
                    }
                } else if let Some(palette) = self.palette.as_mut() {
                    palette.cancel_alias_edit();
                }
            } else if vk == u32::from(VK_RETURN.0) {
                if editing_preset {
                    self.palette_commit_preset_rename();
                } else {
                    self.palette_commit_alias_edit();
                }
            } else if vk == u32::from(VK_BACK.0) {
                if let Some(palette) = self.palette.as_mut() {
                    palette.backspace();
                }
            }
            return;
        }

        // SAFETY: GetKeyState reads the calling thread's keyboard state; high bit = pressed.
        let ctrl = unsafe { GetKeyState(i32::from(VK_CONTROL.0)) } < 0;

        enum KeyAction {
            None,
            Hide,
            Activate,
            CloseSelected,
            DeletePreset,
            Rename,
            CycleColor,
            Move(isize),
            First,
            Last,
            Backspace,
        }

        let action = {
            let Some(palette) = self.palette.as_mut() else {
                return;
            };
            if !palette.is_open() {
                return;
            }
            match vk {
                v if v == u32::from(VK_ESCAPE.0) => KeyAction::Hide,
                v if v == u32::from(VK_RETURN.0) => KeyAction::Activate,
                v if v == u32::from(VK_UP.0) => KeyAction::Move(-1),
                v if v == u32::from(VK_DOWN.0) => KeyAction::Move(1),
                v if v == u32::from(VK_PRIOR.0) => KeyAction::Move(-(palette.page_size() as isize)),
                v if v == u32::from(VK_NEXT.0) => KeyAction::Move(palette.page_size() as isize),
                v if v == u32::from(VK_HOME.0) => KeyAction::First,
                v if v == u32::from(VK_END.0) => KeyAction::Last,
                v if v == u32::from(VK_BACK.0) => KeyAction::Backspace,
                v if v == u32::from(VK_F2.0) => KeyAction::Rename,
                v if v == u32::from(VK_F3.0) => KeyAction::CycleColor,
                v if v == u32::from(VK_DELETE.0) && ctrl => KeyAction::CloseSelected,
                v if v == u32::from(VK_DELETE.0) => KeyAction::DeletePreset,
                _ => KeyAction::None,
            }
        };

        match action {
            KeyAction::None => {}
            KeyAction::Hide => self.hide_palette(),
            KeyAction::Activate => self.palette_activate_selected(),
            KeyAction::CloseSelected => self.palette_close_selected(),
            KeyAction::DeletePreset => self.palette_delete_selected_preset(),
            KeyAction::Rename => {
                if let Some((id, name)) = self.selected_preset() {
                    if let Some(palette) = self.palette.as_mut() {
                        palette.begin_preset_rename(id, &name);
                    }
                } else if let Some(palette) = self.palette.as_mut() {
                    palette.begin_alias_edit();
                }
            }
            KeyAction::CycleColor => self.palette_cycle_color(),
            KeyAction::Move(delta) => {
                if let Some(palette) = self.palette.as_mut() {
                    palette.move_selection(delta);
                }
            }
            KeyAction::First => {
                if let Some(palette) = self.palette.as_mut() {
                    palette.select_first();
                }
            }
            KeyAction::Last => {
                if let Some(palette) = self.palette.as_mut() {
                    palette.select_last();
                }
            }
            KeyAction::Backspace => {
                if let Some(palette) = self.palette.as_mut() {
                    palette.backspace();
                }
            }
        }
    }

    pub(crate) fn palette_cycle_color(&mut self) {
        let Some(PaletteItem::Tab(tab)) = self
            .palette
            .as_ref()
            .and_then(|palette| palette.selected_item().cloned())
        else {
            return;
        };
        let next = TabColor::after(tab.color);
        if set_tab_color(
            &self.tab_index,
            tab.window,
            tab.tab_index,
            &tab.location,
            next,
        ) {
            self.persist_aliases();
        }
        self.refresh_palette_data();
    }

    pub(crate) fn palette_commit_alias_edit(&mut self) {
        let Some(request) = self
            .palette
            .as_mut()
            .and_then(|palette| palette.commit_alias_edit())
        else {
            return;
        };
        let alias = if request.raw_alias.is_empty() {
            None
        } else {
            match validate_alias(&request.raw_alias) {
                Ok(value) => Some(value),
                Err(error) => {
                    self.tray.notify(
                        APP_TITLE,
                        &format!("Could not rename the tab: {error}"),
                        true,
                    );
                    self.refresh_palette_data();
                    return;
                }
            }
        };
        let updated = set_tab_alias(
            &self.tab_index,
            request.window,
            request.tab_index,
            &request.location,
            alias,
        );
        if updated {
            self.persist_aliases();
        } else {
            self.tray
                .notify(APP_TITLE, "The tab is no longer open.", true);
        }
        self.refresh_palette_data();
    }

    pub(crate) fn palette_activate_selected(&mut self) {
        let Some(item) = self
            .palette
            .as_ref()
            .and_then(|palette| palette.selected_item().cloned())
        else {
            self.hide_palette();
            return;
        };
        match item {
            PaletteItem::Tab(entry) => {
                let slot = TabSlot {
                    window: entry.window,
                    index: entry.tab_index,
                };
                match self.client.activate(slot) {
                    Ok(()) => {
                        // The palette currently owns the foreground, so our process is
                        // allowed to hand it to the target Explorer window.
                        let _ = win::focus(win::hwnd(entry.window.get()));
                        self.hide_palette();
                    }
                    Err(error) => {
                        tracing::warn!(%error, "palette: cannot switch to the tab");
                        self.hide_palette();
                        self.tray.notify(
                            APP_TITLE,
                            &format!("Could not switch to the tab: {error}"),
                            true,
                        );
                    }
                }
            }
            PaletteItem::Command(command) => {
                self.hide_palette();
                self.run_palette_command(command.action);
            }
        }
    }

    pub(super) fn run_palette_command(&mut self, command: PaletteCommand) {
        match command {
            PaletteCommand::RestoreLast => self.restore_last_session(),
            PaletteCommand::SaveSession => self.start_save_session(),
            PaletteCommand::SavePreset => self.start_save_preset(),
            PaletteCommand::RestorePreset { id, name } => {
                let store = FilePresetStore::new(self.paths.clone());
                match store.load(id) {
                    Ok(Some(preset)) => {
                        self.start_restore(preset.windows, &format!("Preset \"{name}\""));
                    }
                    Ok(None) => self
                        .tray
                        .notify(APP_TITLE, "The preset no longer exists.", true),
                    Err(error) => {
                        tracing::warn!(%error, preset = %name, "palette: cannot load a preset");
                        self.tray.notify(
                            APP_TITLE,
                            &format!("Could not load the preset: {error}"),
                            true,
                        );
                    }
                }
            }
            PaletteCommand::OpenSettings => self.open_settings(),
        }
    }

    pub(super) fn selected_preset(&self) -> Option<(Uuid, String)> {
        let palette = self.palette.as_ref()?;
        match palette.selected_item()? {
            PaletteItem::Command(command) => match &command.action {
                PaletteCommand::RestorePreset { id, name } => Some((*id, name.clone())),
                _ => None,
            },
            PaletteItem::Tab(_) => None,
        }
    }

    pub(crate) fn palette_delete_selected_preset(&mut self) {
        let Some((id, name)) = self.selected_preset() else {
            return;
        };
        self.hide_palette();
        self.delete_preset(id, &name);
    }

    pub(crate) fn palette_close_selected(&mut self) {
        let Some(item) = self
            .palette
            .as_ref()
            .and_then(|palette| palette.selected_item().cloned())
        else {
            return;
        };
        let PaletteItem::Tab(entry) = item else {
            let Some((id, name)) = self.selected_preset() else {
                return;
            };
            self.hide_palette();
            self.delete_preset(id, &name);
            return;
        };
        let slot = TabSlot {
            window: entry.window,
            index: entry.tab_index,
        };
        match self.client.close(slot) {
            Ok(()) => {
                remove_tab(&self.tab_index, entry.window, entry.tab_index);
                self.persist_aliases();
                self.refresh_palette_data();
                self.spawn_index_refresh(Duration::from_millis(300));
            }
            Err(error) => {
                tracing::warn!(%error, "palette: cannot close the tab");
                self.tray.notify(
                    APP_TITLE,
                    &format!("Could not close the tab: {error}"),
                    true,
                );
            }
        }
    }
}
