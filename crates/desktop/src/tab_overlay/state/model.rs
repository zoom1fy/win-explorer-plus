//! Overlay context-menu and layout model types.

use windows::Win32::Foundation::{HWND, RECT};
use wxp_core::WindowHandle;

use crate::overlay_menu_view::OverlayMenu;
use crate::tab_index::TabEntry;

use super::super::hit_test::Hit;
use super::super::layout::FloatRect;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::tab_overlay) enum ContextMenuTarget {
    Tab { index: u32 },
    General,
}

impl ContextMenuTarget {
    pub(in crate::tab_overlay) fn from_hit(hit: Hit) -> Self {
        match hit {
            Hit::Tab { index, .. } => Self::Tab { index },
            Hit::Plus | Hit::Scroll(_) | Hit::Empty => Self::General,
        }
    }
}

pub(in crate::tab_overlay) struct TabLayout {
    pub(in crate::tab_overlay) tab_index: u32,
    pub(in crate::tab_overlay) bounds: FloatRect,
    pub(in crate::tab_overlay) target: FloatRect,
    pub(in crate::tab_overlay) active: f32,
    pub(in crate::tab_overlay) active_target: f32,
    pub(in crate::tab_overlay) hover: f32,
    pub(in crate::tab_overlay) truncated: bool,
}

pub(in crate::tab_overlay) struct DesiredOverlay {
    pub(in crate::tab_overlay) window: WindowHandle,
    pub(in crate::tab_overlay) tabs: Vec<TabEntry>,
}

/// Everything the custom context menu needs to execute its chosen action and
/// to detect when the target/overlay it was opened for has moved or vanished.
pub(in crate::tab_overlay) struct MenuContext {
    pub(in crate::tab_overlay) overlay_hwnd_raw: isize,
    pub(in crate::tab_overlay) target: HWND,
    pub(in crate::tab_overlay) target_raw: isize,
    pub(in crate::tab_overlay) target_rect: RECT,
    pub(in crate::tab_overlay) menu_target: ContextMenuTarget,
    pub(in crate::tab_overlay) entry: Option<TabEntry>,
}

pub(in crate::tab_overlay) struct ActiveMenu {
    pub(in crate::tab_overlay) menu: OverlayMenu,
    pub(in crate::tab_overlay) context: MenuContext,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn context_menu_target_maps_tab_and_general_hits() {
        assert_eq!(
            ContextMenuTarget::from_hit(Hit::Tab {
                index: 3,
                close: false
            }),
            ContextMenuTarget::Tab { index: 3 }
        );
        assert_eq!(
            ContextMenuTarget::from_hit(Hit::Tab {
                index: 7,
                close: true
            }),
            ContextMenuTarget::Tab { index: 7 }
        );
        for hit in [Hit::Plus, Hit::Scroll(-1), Hit::Scroll(1), Hit::Empty] {
            assert_eq!(ContextMenuTarget::from_hit(hit), ContextMenuTarget::General);
        }
    }
}
