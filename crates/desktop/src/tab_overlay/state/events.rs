//! Overlay worker events, wake sender and the shared hover registry.

use std::collections::HashMap;
use std::sync::atomic::Ordering;
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex};

use wxp_core::{PixelRect, WindowHandle};

use crate::win;

use super::super::window::WAKE_HWND;

pub(in crate::tab_overlay) enum OverlayEvent {
    Geometry {
        window_raw: isize,
        request_rect: windows::Win32::Foundation::RECT,
        result: Result<PixelRect, String>,
        titlebar_rgb: Option<(u8, u8, u8)>,
    },
    Refresh {
        overlay_hwnd: Option<isize>,
    },
    FocusTarget {
        target_raw: isize,
    },
}

/// Sends `OverlayEvent`s from worker threads and wakes the overlay thread
/// immediately, so completion does not wait for the fallback poll.
#[derive(Clone)]
pub(in crate::tab_overlay) struct EventSender(pub(in crate::tab_overlay) Sender<OverlayEvent>);

impl EventSender {
    pub(in crate::tab_overlay) fn send(&self, event: OverlayEvent) {
        if self.0.send(event).is_ok() {
            win::post_overlay_wake(WAKE_HWND.load(Ordering::Acquire), 0);
        }
    }
}

/// Hovered overlay tab worth showing in the shared native tooltip: a tab with
/// an alias, or a tab whose title is truncated in the current layout.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct OverlayHoverInfo {
    pub overlay: isize,
    pub window: WindowHandle,
    pub tab_index: u32,
    pub text: String,
    pub bounds: PixelRect,
}

/// Overlay hover snapshots keyed by overlay window handle, shared with the
/// alias tooltip thread.
pub(crate) type OverlayHoverRegistry = Arc<Mutex<HashMap<isize, OverlayHoverInfo>>>;

pub(crate) fn publish_overlay_hover(
    registry: &OverlayHoverRegistry,
    overlay_raw: isize,
    info: Option<OverlayHoverInfo>,
) {
    let mut map = registry
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if let Some(info) = info {
        map.insert(overlay_raw, info);
    } else {
        map.remove(&overlay_raw);
    }
}
