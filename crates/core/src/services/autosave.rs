use std::time::{Duration, Instant};

use crate::domain::{SessionSnapshot, WindowSnapshot};

/// What a background monitor should do after observing a snapshot.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AutosaveDecision {
    /// The snapshot equals the last saved state, or it is empty and must not
    /// overwrite the saved session (for example while Explorer is restarting).
    Unchanged,
    /// A change was observed and is waiting for the debounce interval.
    Waiting,
    /// The change has been stable for the debounce interval; save it now.
    Save,
}

/// Debounces session changes: a snapshot is saved only after its windows have
/// stayed unchanged for the configured debounce interval.
///
/// Pure state machine: time is passed in by the caller, so it is fully
/// testable without sleeping.
#[derive(Clone, Debug)]
pub struct AutosaveTracker {
    debounce: Duration,
    last_saved: Option<Vec<WindowSnapshot>>,
    pending: Option<(Instant, Vec<WindowSnapshot>)>,
}

impl AutosaveTracker {
    /// `last_saved` is the session currently stored on disk (if any); the
    /// initial state equal to it produces no autosave.
    pub fn new(debounce: Duration, last_saved: Option<&SessionSnapshot>) -> Self {
        Self {
            debounce,
            last_saved: last_saved.map(|session| session.windows.clone()),
            pending: None,
        }
    }

    pub fn observe(&mut self, snapshot: &SessionSnapshot, now: Instant) -> AutosaveDecision {
        if snapshot.windows.is_empty() {
            self.pending = None;
            return AutosaveDecision::Unchanged;
        }
        if self.last_saved.as_ref() == Some(&snapshot.windows) {
            self.pending = None;
            return AutosaveDecision::Unchanged;
        }

        match &mut self.pending {
            Some((since, windows)) if *windows == snapshot.windows => {
                if now.saturating_duration_since(*since) >= self.debounce {
                    self.last_saved = Some(snapshot.windows.clone());
                    self.pending = None;
                    AutosaveDecision::Save
                } else {
                    AutosaveDecision::Waiting
                }
            }
            _ => {
                self.pending = Some((now, snapshot.windows.clone()));
                AutosaveDecision::Waiting
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::{Location, SessionSource, TabSnapshot};
    use std::time::Duration;

    fn snapshot(tabs: usize) -> SessionSnapshot {
        let tabs = (0..tabs)
            .map(|index| {
                let path = format!(r"C:\Folder{index}");
                TabSnapshot::new(Location::parse(&path).expect("location"), "tab")
            })
            .collect();
        let window = WindowSnapshot::new(tabs, 0).expect("window");
        SessionSnapshot::new(SessionSource::Auto, vec![window], 1).expect("snapshot")
    }

    const DEBOUNCE: Duration = Duration::from_millis(500);

    #[test]
    fn identical_to_last_saved_is_unchanged() {
        let saved = snapshot(2);
        let mut tracker = AutosaveTracker::new(DEBOUNCE, Some(&saved));
        let now = Instant::now();

        assert_eq!(tracker.observe(&saved, now), AutosaveDecision::Unchanged);
        assert_eq!(
            tracker.observe(&saved, now + DEBOUNCE),
            AutosaveDecision::Unchanged
        );
    }

    #[test]
    fn empty_snapshot_never_overwrites() {
        let saved = snapshot(2);
        let mut tracker = AutosaveTracker::new(DEBOUNCE, Some(&saved));
        let now = Instant::now();
        let empty = SessionSnapshot::new(SessionSource::Auto, Vec::new(), 2).expect("empty");

        assert_eq!(tracker.observe(&empty, now), AutosaveDecision::Unchanged);
        assert_eq!(
            tracker.observe(&empty, now + DEBOUNCE * 2),
            AutosaveDecision::Unchanged
        );
    }

    #[test]
    fn change_is_saved_only_after_debounce() {
        let mut tracker = AutosaveTracker::new(DEBOUNCE, None);
        let now = Instant::now();
        let changed = snapshot(2);

        assert_eq!(tracker.observe(&changed, now), AutosaveDecision::Waiting);
        assert_eq!(
            tracker.observe(&changed, now + Duration::from_millis(499)),
            AutosaveDecision::Waiting
        );
        assert_eq!(
            tracker.observe(&changed, now + Duration::from_millis(500)),
            AutosaveDecision::Save
        );
        assert_eq!(
            tracker.observe(&changed, now + Duration::from_millis(900)),
            AutosaveDecision::Unchanged
        );
    }

    #[test]
    fn another_change_restarts_the_debounce_timer() {
        let mut tracker = AutosaveTracker::new(DEBOUNCE, None);
        let now = Instant::now();
        let first = snapshot(2);
        let second = snapshot(3);

        assert_eq!(tracker.observe(&first, now), AutosaveDecision::Waiting);
        assert_eq!(
            tracker.observe(&second, now + Duration::from_millis(300)),
            AutosaveDecision::Waiting
        );
        assert_eq!(
            tracker.observe(&second, now + Duration::from_millis(600)),
            AutosaveDecision::Waiting
        );
        assert_eq!(
            tracker.observe(&second, now + Duration::from_millis(800)),
            AutosaveDecision::Save
        );
    }

    #[test]
    fn new_change_after_save_is_detected_again() {
        let saved = snapshot(2);
        let mut tracker = AutosaveTracker::new(DEBOUNCE, Some(&saved));
        let now = Instant::now();
        let changed = snapshot(3);

        assert_eq!(tracker.observe(&changed, now), AutosaveDecision::Waiting);
        assert_eq!(
            tracker.observe(&changed, now + DEBOUNCE),
            AutosaveDecision::Save
        );

        let later = snapshot(4);
        let after = now + DEBOUNCE * 2;
        assert_eq!(tracker.observe(&later, after), AutosaveDecision::Waiting);
        assert_eq!(
            tracker.observe(&later, after + DEBOUNCE),
            AutosaveDecision::Save
        );
    }
}
