//! Background restore/save actions and their payloads.

use super::*;

/// Data sent from a worker thread to the tray window to show a notification.
pub(super) struct NotifyPayload {
    pub(super) title: String,
    pub(super) text: String,
    pub(super) warning: bool,
}

impl NotifyPayload {
    fn post(self, hwnd_raw: isize) {
        let raw = Box::into_raw(Box::new(self));
        // SAFETY: ownership of the boxed payload moves to the window procedure via
        // WM_APP_NOTIFY and is reclaimed there; on failure we reclaim it here.
        let posted = unsafe {
            PostMessageW(
                Some(win::hwnd(hwnd_raw)),
                WM_APP_NOTIFY,
                WPARAM(0),
                LPARAM(raw as isize),
            )
        };
        if posted.is_err() {
            // SAFETY: the message was not queued, so the allocation is still ours.
            unsafe {
                drop(Box::from_raw(raw));
            }
        }
    }
}

fn notify(hwnd_raw: isize, title: &str, text: &str, warning: bool) {
    NotifyPayload {
        title: title.to_owned(),
        text: text.to_owned(),
        warning,
    }
    .post(hwnd_raw);
}

/// Releases the busy flag when an action thread finishes (including on unwind).
pub(super) struct BusyGuard(pub(super) Arc<AtomicBool>);

impl Drop for BusyGuard {
    fn drop(&mut self) {
        self.0.store(false, Ordering::SeqCst);
    }
}

/// Candidate window list sent from the gather thread back to the tray window.
///
/// The busy guard travels with the payload so the flag stays set while the
/// modal picker is open and is released if the user cancels or gathering
/// fails.
pub(super) struct SavePresetCandidates {
    result: Result<Vec<WindowCandidate>, ExplorerError>,
    guard: BusyGuard,
}

impl SavePresetCandidates {
    fn post(self, hwnd_raw: isize) {
        let raw = Box::into_raw(Box::new(self));
        // SAFETY: ownership of the boxed payload moves to the window procedure
        // via WM_APP_SAVE_PRESET_CANDIDATES and is reclaimed there; on failure
        // it is reclaimed here (dropping the guard releases the busy flag).
        let posted = unsafe {
            PostMessageW(
                Some(win::hwnd(hwnd_raw)),
                WM_APP_SAVE_PRESET_CANDIDATES,
                WPARAM(0),
                LPARAM(raw as isize),
            )
        };
        if posted.is_err() {
            // SAFETY: the message was not queued, so the allocation is still ours.
            unsafe {
                drop(Box::from_raw(raw));
            }
        }
    }
}

/// Reports restore progress into the shared tray status string and refreshes
/// the tab cache after every step so the tab overlay attaches to a restored
/// window immediately instead of waiting for the end of the restore.
struct DesktopSink {
    status: Arc<Mutex<String>>,
    hwnd: isize,
    client: Arc<ExplorerClient>,
    tab_index: TabIndex,
    paths: Paths,
    windows: Vec<WindowSnapshot>,
    opened: Mutex<HashMap<usize, WindowHandle>>,
    label: String,
    total_tabs: usize,
    completed_tabs: AtomicUsize,
}

impl DesktopSink {
    fn refresh_cache(&self) {
        if let Err(error) = refresh_index(self.client.as_ref(), &self.tab_index) {
            tracing::debug!(%error, "restore: tab index refresh failed");
        }
    }

    fn apply_labels_for(&self, window: usize) {
        let Some(handle) = self
            .opened
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .get(&window)
            .copied()
        else {
            return;
        };
        let Some(snapshot) = self.windows.get(window) else {
            return;
        };
        apply_snapshot_labels(&self.tab_index, handle, &snapshot.tabs);
    }

    fn apply_all_labels(&self) {
        let opened = self
            .opened
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone();
        for (window, handle) in opened {
            if let Some(snapshot) = self.windows.get(window) {
                apply_snapshot_labels(&self.tab_index, handle, &snapshot.tabs);
            }
        }
    }

    fn post_progress(&self, detail: String, completed: usize) {
        RestoreProgressEvent::Update {
            title: format!("Restoring {}", self.label),
            detail,
            progress: progress_fraction(completed, self.total_tabs),
        }
        .post(self.hwnd);
    }
}

impl RestoreSink for DesktopSink {
    fn window_started(&self, window: usize, total: usize) {
        set_status(
            &self.status,
            self.hwnd,
            &format!("Restoring: window {}/{}", window + 1, total),
        );
        let completed = self.completed_tabs.load(Ordering::Relaxed);
        self.post_progress(format!("Window {}/{}", window + 1, total), completed);
    }

    fn window_opened(&self, window: usize, handle: WindowHandle) {
        self.opened
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .insert(window, handle);
        self.refresh_cache();
        self.apply_labels_for(window);
    }

    fn tab_opened(&self, window: usize, tab: usize, total: usize) {
        set_status(
            &self.status,
            self.hwnd,
            &format!(
                "Restoring: window {} — tab {}/{}",
                window + 1,
                tab + 1,
                total
            ),
        );
        let completed = self
            .completed_tabs
            .fetch_add(1, Ordering::Relaxed)
            .saturating_add(1);
        self.post_progress(
            format!("Window {} — tab {}/{}", window + 1, tab + 1, total),
            completed,
        );
        self.refresh_cache();
        self.apply_labels_for(window);
    }

    fn warning(&self, warning: &RestoreWarning) {
        tracing::warn!(%warning, "restore warning");
    }

    fn finished(&self, _report: &RestoreReport) {
        self.refresh_cache();
        self.apply_all_labels();
        persist_aliases(&self.paths, &self.tab_index);
    }
}

impl App {
    // ----- background actions ----------------------------------------------

    pub(super) fn start_restore(&mut self, windows: Vec<WindowSnapshot>, label: &str) {
        let Some(guard) = self.try_busy() else {
            self.busy_notification();
            return;
        };
        let total_tabs: usize = windows.iter().map(WindowSnapshot::tab_count).sum();
        self.show_restore_progress(&format!("Restoring {label}"), "Preparing…", 0.0);
        let client = Arc::clone(&self.client);
        let status = Arc::clone(&self.status);
        let tab_index = Arc::clone(&self.tab_index);
        let paths = self.paths.clone();
        let hwnd = self.hwnd_raw();
        let label = label.to_owned();
        let policy = RestorePolicy::default();

        thread::spawn(move || {
            let _guard = guard;
            set_status(&status, hwnd, "Restoring…");
            let sink = DesktopSink {
                status: Arc::clone(&status),
                hwnd,
                client: Arc::clone(&client),
                tab_index,
                paths,
                windows: windows.clone(),
                opened: Mutex::new(HashMap::new()),
                label: label.clone(),
                total_tabs,
                completed_tabs: AtomicUsize::new(0),
            };
            let result = restore_windows(client.as_ref(), &windows, &policy, &sink);
            let (title, text, warning) = match result {
                Ok(report) if !report.has_failures() => (
                    "Restore complete",
                    format!(
                        "{label}: restored {} window(s), {} tab(s)",
                        report.windows_ok, report.tabs_ok
                    ),
                    false,
                ),
                Ok(report) => {
                    for failure in &report.failures {
                        tracing::warn!(
                            window = failure.window_index + 1,
                            tab = ?failure.tab_index,
                            stage = %failure.stage,
                            error = %failure.error,
                            "restore failure"
                        );
                    }
                    (
                        "Restore finished with issues",
                        format!(
                            "{label}: restored {} window(s), {} tab(s) with {} issue(s)",
                            report.windows_ok,
                            report.tabs_ok,
                            report.failures.len()
                        ),
                        true,
                    )
                }
                Err(error) => (
                    "Restore failed",
                    format!("{label}: restore failed: {error}"),
                    true,
                ),
            };
            RestoreProgressEvent::Finished {
                title: title.to_owned(),
                detail: text.clone(),
                warning,
            }
            .post(hwnd);
            notify(hwnd, APP_TITLE, &text, warning);
            set_status(&status, hwnd, &text);
        });
    }

    pub(super) fn start_save_session(&mut self) {
        let Some(guard) = self.try_busy() else {
            self.busy_notification();
            return;
        };
        let client = Arc::clone(&self.client);
        let paths = self.paths.clone();
        let status = Arc::clone(&self.status);
        let resync = Arc::clone(&self.resync);
        let tab_index = Arc::clone(&self.tab_index);
        let history_limit = self.settings.autosave.history_limit;
        let hwnd = self.hwnd_raw();

        set_status(&status, hwnd, "Saving session…");
        thread::spawn(move || {
            let _guard = guard;
            let store = FileSessionStore::with_history_limit(paths, history_limit);
            let service = SessionService::new(client.as_ref(), &store);
            let labels = tab_index
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .labels();
            let (text, warning) = match service.capture(SessionSource::Manual, &labels) {
                Ok(snapshot) => {
                    resync.store(true, Ordering::SeqCst);
                    (
                        format!(
                            "Session saved: {} window(s), {} tab(s)",
                            snapshot.windows.len(),
                            snapshot.tab_count()
                        ),
                        false,
                    )
                }
                Err(error) => (format!("Could not save the session: {error}"), true),
            };
            notify(hwnd, APP_TITLE, &text, warning);
            set_status(&status, hwnd, &text);
        });
    }

    pub(super) fn start_save_preset(&mut self) {
        let Some(guard) = self.try_busy() else {
            self.busy_notification();
            return;
        };
        let client = Arc::clone(&self.client);
        let hwnd = self.hwnd_raw();

        thread::spawn(move || {
            let result = collect_candidates(client.as_ref());
            SavePresetCandidates { result, guard }.post(hwnd);
        });
    }

    pub(super) fn finish_save_preset_gather(&mut self, payload: SavePresetCandidates) {
        let SavePresetCandidates { result, guard } = payload;
        let candidates = match result {
            Ok(candidates) => candidates,
            Err(error) => {
                tracing::warn!(%error, "failed to list Explorer windows for preset save");
                self.tray.notify(
                    APP_TITLE,
                    &format!("Could not save the preset: {error}"),
                    true,
                );
                return;
            }
        };

        match candidates.as_slice() {
            [] => {
                let error = PresetError::NoWindows;
                self.tray.notify(
                    APP_TITLE,
                    &format!("Could not save the preset: {error}"),
                    true,
                );
            }
            [single] => self.save_preset_window(single.handle(), guard),
            many => {
                if let Some(handle) = pick(Some(self.hwnd), many) {
                    self.save_preset_window(handle, guard);
                }
            }
        }
    }

    pub(super) fn save_preset_window(&self, handle: WindowHandle, guard: BusyGuard) {
        let client = Arc::clone(&self.client);
        let paths = self.paths.clone();
        let tab_index = Arc::clone(&self.tab_index);
        let hwnd = self.hwnd_raw();

        thread::spawn(move || {
            let _guard = guard;
            let store = FilePresetStore::new(paths);
            let service = PresetService::new(&store);
            let labels = tab_index
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .labels();
            let base = auto_preset_name();
            let mut saved = None;
            let mut failure = None;
            for attempt in 1..=10 {
                let name = if attempt == 1 {
                    base.clone()
                } else {
                    format!("{base} ({attempt})")
                };
                match service.save_window(client.as_ref(), &name, handle, &labels) {
                    Ok(preset) => {
                        saved = Some(preset);
                        break;
                    }
                    Err(PresetError::NameTaken(_)) => continue,
                    Err(error) => {
                        failure = Some(error.to_string());
                        break;
                    }
                }
            }
            let (text, warning) = match (saved, failure) {
                (Some(preset), _) => (
                    format!(
                        "Preset saved: \"{}\" ({} tab(s) in one window)",
                        preset.name,
                        preset.tab_count()
                    ),
                    false,
                ),
                (None, Some(error)) => (format!("Could not save the preset: {error}"), true),
                (None, None) => (
                    "Could not save the preset: the name is already in use.".to_owned(),
                    true,
                ),
            };
            notify(hwnd, APP_TITLE, &text, warning);
        });
    }
}

/// Builds the auto-generated name for a quick-saved preset from local time.
fn auto_preset_name() -> String {
    // SAFETY: GetLocalTime has no preconditions and returns the current local time.
    let time: SYSTEMTIME = unsafe { windows::Win32::System::SystemInformation::GetLocalTime() };
    format!(
        "Preset {:04}-{:02}-{:02} {:02}-{:02}-{:02}",
        time.wYear, time.wMonth, time.wDay, time.wHour, time.wMinute, time.wSecond
    )
}
