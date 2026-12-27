//! Win32 overlay windows: classes, procedures, event loop and thread handle.

mod editor;
mod menu;
mod proc;
mod thread;

use std::sync::atomic::AtomicIsize;
use std::time::{Duration, Instant};

pub use self::thread::TabOverlayHandle;

pub(crate) use self::menu::register_overlay_menu_class;

/// Handle of the overlay thread's hidden wake window, read by the WinEvent
/// callback to post window-event wakes.
pub(super) static WAKE_HWND: AtomicIsize = AtomicIsize::new(0);
/// Safety-net poll while overlay windows exist: recovers missed WinEvents,
/// cloak/DPI/theme changes and keeps slow state checks fresh. Theme changes
/// have no dedicated hook, so they are picked up on the next update — within
/// about one second while overlays are open.
const FALLBACK_POLL_INTERVAL: Duration = Duration::from_millis(1000);
/// Cheaper safety-net poll before any overlay window exists.
const EMPTY_FALLBACK_POLL_INTERVAL: Duration = Duration::from_millis(2000);
/// Active animation cadence while `update()` reports motion/animation
/// (~120 Hz). Move/resize itself is driven by WinEvents, so the old 1 ms
/// polling is no longer needed; 8 ms still keeps hover/layout tweens smooth.
const ANIMATION_POLL_INTERVAL: Duration = Duration::from_millis(8);
pub(super) const MOTION_HOLD: Duration = Duration::from_millis(120);
pub(super) const SETTLE_DELAY: Duration = Duration::from_millis(70);
pub(super) const GEOMETRY_FALLBACK: Duration = Duration::from_secs(5);
pub(super) const GEOMETRY_RETRY: Duration = Duration::from_millis(300);
pub(super) const THEME_CHECK_INTERVAL: Duration = Duration::from_millis(500);

/// Delay from the current update to the next scheduled tick: animation frames
/// only while `update()` reported motion/animation, otherwise the rare
/// fallback safety-net poll (cheaper before any overlay window exists).
fn poll_interval(busy: bool, has_windows: bool) -> Duration {
    if busy {
        ANIMATION_POLL_INTERVAL
    } else if has_windows {
        FALLBACK_POLL_INTERVAL
    } else {
        EMPTY_FALLBACK_POLL_INTERVAL
    }
}

/// Whether this loop iteration must run the full overlay `update()` pass:
/// an explicit wake, a handled worker event, or the scheduled deadline.
fn update_due(wake: bool, handled_event: bool, now: Instant, next_tick: Instant) -> bool {
    wake || handled_event || now >= next_tick
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn loop_updates_only_on_wake_event_or_deadline() {
        let base = Instant::now();
        let deadline = base + FALLBACK_POLL_INTERVAL;
        let before = base + Duration::from_millis(999);
        let cases = [
            (false, false, before, false),
            (true, false, before, true),
            (false, true, before, true),
            (false, false, deadline, true),
        ];
        for (wake, event, now, expected) in cases {
            assert_eq!(
                update_due(wake, event, now, deadline),
                expected,
                "wake={wake} event={event} now={now:?}"
            );
        }
    }

    #[test]
    fn idle_poll_is_rare_and_animation_poll_runs_only_while_busy() {
        let animation = poll_interval(true, true);
        let idle = poll_interval(false, true);
        let empty = poll_interval(false, false);
        assert!(animation < Duration::from_millis(20));
        assert!(idle >= Duration::from_secs(1));
        assert!(empty >= idle);
        assert_eq!(poll_interval(true, false), animation);
    }
}
