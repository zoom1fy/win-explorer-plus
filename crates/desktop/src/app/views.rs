//! Restore progress toast bridge.

use super::*;

impl App {
    // ----- restore progress toast ----------------------------------------

    pub(super) fn ensure_restore_progress(&mut self) -> Option<&mut RestoreProgressWindow> {
        if self.restore_progress_unavailable {
            return None;
        }
        if self.restore_progress.is_none() {
            let app_ptr: *mut App = self;
            match RestoreProgressWindow::create(app_ptr) {
                Ok(window) => self.restore_progress = Some(window),
                Err(error) => {
                    tracing::warn!(%error, "failed to create the restore progress window");
                    self.restore_progress_unavailable = true;
                    return None;
                }
            }
        }
        self.restore_progress.as_mut()
    }

    pub(super) fn show_restore_progress(&mut self, title: &str, detail: &str, progress: f32) {
        if let Some(window) = self.ensure_restore_progress() {
            window.update(title, detail, progress);
        }
    }

    pub(crate) fn apply_restore_progress(&mut self, event: RestoreProgressEvent) {
        match event {
            RestoreProgressEvent::Update {
                title,
                detail,
                progress,
            } => {
                if let Some(window) = self.ensure_restore_progress() {
                    window.update(&title, &detail, progress);
                }
            }
            RestoreProgressEvent::Finished {
                title,
                detail,
                warning,
            } => {
                if let Some(window) = self.ensure_restore_progress() {
                    window.finish(&title, &detail, warning);
                }
            }
        }
    }

    pub(crate) fn restore_progress_render(&mut self) {
        if let Some(window) = self.restore_progress.as_mut() {
            window.render();
        }
    }

    pub(crate) fn restore_progress_set_dpi(&mut self, dpi: u32) {
        if let Some(window) = self.restore_progress.as_mut() {
            window.set_dpi(dpi);
        }
    }

    pub(crate) fn hide_restore_progress(&mut self) {
        if let Some(window) = self.restore_progress.as_mut() {
            window.hide();
        }
    }

    pub(crate) fn close_restore_progress(&mut self) {
        if let Some(window) = self.restore_progress.take() {
            window.destroy();
        }
    }

    pub(super) fn show_error_dialog(&self, text: &str) {
        let owner = self
            .settings_window
            .as_ref()
            .map(|window| window.hwnd)
            .unwrap_or(self.hwnd);
        message_dialog::error(Some(owner), "WinExplorer+", text);
    }
}
