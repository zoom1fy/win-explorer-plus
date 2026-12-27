//! Overlay hover queries, tooltip info and Z-order placement.

use windows::Win32::UI::WindowsAndMessaging::{
    SWP_NOACTIVATE, SWP_NOSIZE, SWP_NOZORDER, SWP_SHOWWINDOW, SetWindowPos,
};
use wxp_core::{PixelRect, WindowHandle};

use crate::win;

use super::super::host::place_above_target;
use super::super::layout::overlay_bounds;
use super::OverlayWindow;
use super::events::OverlayHoverInfo;

impl OverlayWindow {
    pub(in crate::tab_overlay) fn clear_hover(&mut self) {
        self.hover_tab = None;
        self.hover_close = None;
        self.hover_plus = false;
        self.hover_scroll = None;
    }

    pub(in crate::tab_overlay) fn hover_info(&self) -> Option<OverlayHoverInfo> {
        if self.suspended {
            return None;
        }
        let tab_index = self.hover_tab?;
        if self.hover_close == Some(tab_index) {
            return None;
        }
        let entry = self.tabs.iter().find(|tab| tab.tab_index == tab_index)?;
        let visual = self
            .layout
            .iter()
            .find(|visual| visual.tab_index == tab_index)?;
        if entry.alias.is_none() && !visual.truncated {
            return None;
        }
        let placed = self.placed?;
        let x = placed.x.saturating_add(visual.bounds.x.round() as i32);
        let y = placed.y.saturating_add(visual.bounds.y.round() as i32);
        let w = (visual.bounds.w.round() as i32).max(1);
        let h = (visual.bounds.h.round() as i32).max(1);
        let bounds = PixelRect::new(x, y, w, h).ok()?;
        Some(OverlayHoverInfo {
            overlay: win::raw(self.hwnd),
            window: WindowHandle::new(self.target_raw)?,
            tab_index,
            text: entry.display_title().to_owned(),
            bounds,
        })
    }

    pub(in crate::tab_overlay) fn sync_position_and_zorder(&mut self) -> Option<()> {
        let view = overlay_bounds(self.tab_view?, self.scale);
        if self.placed != Some(view) {
            let same_size = self
                .placed
                .is_some_and(|placed| placed.w == view.w && placed.h == view.h);
            let mut flags = SWP_NOACTIVATE | SWP_NOZORDER | SWP_SHOWWINDOW;
            let (w, h) = if same_size {
                flags |= SWP_NOSIZE;
                (0, 0)
            } else {
                (view.w, view.h)
            };
            // SAFETY: repositions/shows our own overlay window without activating it.
            let _ = unsafe { SetWindowPos(self.hwnd, None, view.x, view.y, w, h, flags) };
            self.placed = Some(view);
        }
        // Keep the overlay directly above its Explorer window in the Z order.
        // Cross-process owner assignment alone does not keep the popup in the
        // target's Z-order band: it would stay above unrelated windows that
        // cover the Explorer window.
        place_above_target(self.target, self.hwnd);
        Some(())
    }
}

#[cfg(test)]
mod tests {
    use std::time::Instant;

    use windows::Win32::Foundation::HWND;

    use super::super::super::test_support::{entry, rect};
    use super::*;

    #[test]
    fn hover_info_covers_aliases_and_truncated_tabs_only() {
        let mut overlay = OverlayWindow::new(HWND::default(), HWND::default());
        overlay.target_raw = 0x100;
        overlay.tab_view = Some(rect(50, 60, 400, 38));
        overlay.placed = Some(rect(50, 60, 260, 38));
        let mut labelled = entry(0, "Windows", true);
        labelled.alias = Some("Win Docs".to_owned());
        overlay.tabs = vec![labelled];
        let now = Instant::now();
        overlay.rebuild_layout(now, false, true);
        overlay.hover_tab = Some(0);
        let info = overlay.hover_info().expect("alias hover");
        assert_eq!(info.text, "Win Docs");
        assert_eq!(info.tab_index, 0);
        assert_eq!(info.bounds.x, 54);
        assert_eq!(info.bounds.y, 62);
        // Hovering the close glyph suppresses the tooltip.
        overlay.hover_close = Some(0);
        assert!(overlay.hover_info().is_none());
        overlay.hover_close = None;
        // The tooltip hit area matches the tab, not the whole strip height.
        assert_eq!(info.bounds.h, 34);

        // A plain, fully visible title has no tooltip.
        overlay.tabs = vec![entry(0, "Ivan", true)];
        overlay.rebuild_layout(now, false, true);
        assert!(overlay.hover_info().is_none());

        // A long title in a shrunk tab is truncated and gets a tooltip.
        overlay.tab_view = Some(rect(50, 60, 340, 38));
        overlay.placed = Some(rect(50, 60, 200, 38));
        let long = "A very long folder title that cannot fit in one tab";
        overlay.tabs = vec![entry(0, long, true)];
        overlay.rebuild_layout(now, false, true);
        assert!(overlay.layout[0].truncated);
        let info = overlay.hover_info().expect("truncated hover");
        assert_eq!(info.text, long);
    }
}
