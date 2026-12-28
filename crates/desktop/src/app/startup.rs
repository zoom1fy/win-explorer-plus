//! Startup restore prompt and the pure prompt decision.

use super::*;

/// Computes whether the startup prompt should be shown.
///
/// Prompts only when the saved session is non-empty, prompting is enabled, and
/// the snapshot was captured before the current boot (i.e. it survived a reboot).
pub(crate) fn should_prompt_restore(
    session: Option<&SessionSnapshot>,
    settings: &Settings,
    now_unix: i64,
    uptime_secs: u64,
) -> bool {
    let Some(session) = session else {
        return false;
    };
    if !settings.startup.prompt_restore || session.windows.is_empty() {
        return false;
    }
    let uptime = i64::try_from(uptime_secs).unwrap_or(i64::MAX);
    let boot_time = now_unix.saturating_sub(uptime);
    session.captured_at < boot_time
}

impl App {
    // ----- startup restore prompt -----------------------------------------

    pub fn maybe_prompt_restore(&mut self) {
        let store = FileSessionStore::new(self.paths.clone());
        let session = match store.load() {
            Ok(session) => session,
            Err(error) => {
                tracing::warn!(%error, "startup: cannot load session.json");
                None
            }
        };

        // SAFETY: GetTickCount64 has no preconditions.
        let uptime_secs = unsafe { GetTickCount64() } / 1000;
        let now = unix_now();
        if !should_prompt_restore(session.as_ref(), &self.settings, now, uptime_secs) {
            return;
        }
        let Some(session) = session else {
            return;
        };

        let text = format!(
            "WinExplorer+ found a session with {} window(s) and {} tab(s) from before the last restart.",
            session.windows.len(),
            session.tab_count()
        );
        if message_dialog::confirm(
            Some(self.hwnd),
            "Restore previous session?",
            &text,
            "Restore",
            "Not now",
        ) {
            self.start_restore(session.windows, "Previous session");
        }
    }
}

fn unix_now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_secs() as i64)
        .unwrap_or(0)
}
