//! Tab layout reconciliation, layout/hover animation and viewport tracking.

use std::collections::HashMap;
use std::time::Instant;

use crate::tab_index::TabEntry;

use super::super::layout::{approach_f32, natural_tab_width, overlay_bounds, plan_strip};
use super::OverlayWindow;
use super::model::TabLayout;

/// Animation time constants (seconds): time to cover ~63% of the distance.
const LAYOUT_TAU: f32 = 0.045;
const HOVER_TAU: f32 = 0.028;

impl OverlayWindow {
    pub(in crate::tab_overlay) fn apply_tabs(&mut self, tabs: Vec<TabEntry>, now: Instant) {
        if self.tabs == tabs {
            return;
        }
        self.tabs = tabs;
        if self
            .hover_tab
            .is_some_and(|index| !self.tabs.iter().any(|tab| tab.tab_index == index))
        {
            self.hover_tab = None;
            self.hover_close = None;
        }
        self.rebuild_layout(now, true, true);
        self.invalidate();
    }

    pub(in crate::tab_overlay) fn rebuild_layout(
        &mut self,
        _now: Instant,
        animate: bool,
        reveal_active: bool,
    ) {
        let Some(tab_view) = self.tab_view else {
            return;
        };
        let view = overlay_bounds(tab_view, self.scale);
        let plan = plan_strip(
            &self.tabs,
            view.w,
            view.h,
            self.scale,
            self.scroll_pos,
            reveal_active,
        );
        self.scroll_pos = plan.scroll_pos;
        self.max_scroll = plan.max_scroll;
        self.overflow = plan.overflow;
        self.tabs_clip_right = plan.tabs_clip_right;
        self.scroll_left = plan.scroll_left;
        self.scroll_right = plan.scroll_right;

        let mut existing: HashMap<u32, TabLayout> = self
            .layout
            .drain(..)
            .map(|visual| (visual.tab_index, visual))
            .collect();
        let mut layout = Vec::with_capacity(self.tabs.len());
        for (entry, target) in self.tabs.iter().zip(plan.tabs) {
            let active_target = if entry.active { 1.0 } else { 0.0 };
            let hovered = self.hover_tab == Some(entry.tab_index);
            let truncated = target.w + 0.5 < natural_tab_width(entry.display_title(), self.scale);
            if let Some(mut visual) = existing.remove(&entry.tab_index) {
                visual.target = target;
                visual.active_target = active_target;
                visual.truncated = truncated;
                if !animate {
                    visual.bounds = target;
                    visual.active = active_target;
                    visual.hover = if hovered { 1.0 } else { 0.0 };
                }
                layout.push(visual);
            } else {
                let mut bounds = target;
                if animate {
                    // New tabs grow from their left anchor.
                    bounds.w = 0.0;
                }
                layout.push(TabLayout {
                    tab_index: entry.tab_index,
                    bounds,
                    target,
                    active: if animate { 0.0 } else { active_target },
                    active_target,
                    hover: if !animate && hovered { 1.0 } else { 0.0 },
                    truncated,
                });
            }
        }
        self.layout = layout;
        self.add_target = Some(plan.plus);
        if !animate || self.add_rect.is_none() {
            self.add_rect = Some(plan.plus);
        }
    }

    pub(in crate::tab_overlay) fn animate(&mut self, now: Instant) -> bool {
        let dt = now
            .saturating_duration_since(self.last_tick)
            .as_secs_f32()
            .clamp(0.001, 0.05);
        self.last_tick = now;
        let layout_factor = 1.0 - (-dt / LAYOUT_TAU).exp();
        let hover_factor = 1.0 - (-dt / HOVER_TAU).exp();
        let mut changed = false;
        let hover_tab = self.hover_tab;

        for visual in &mut self.layout {
            changed |= approach_f32(&mut visual.bounds.x, visual.target.x, layout_factor);
            changed |= approach_f32(&mut visual.bounds.y, visual.target.y, layout_factor);
            changed |= approach_f32(&mut visual.bounds.w, visual.target.w, layout_factor);
            changed |= approach_f32(&mut visual.bounds.h, visual.target.h, layout_factor);
            changed |= approach_f32(&mut visual.active, visual.active_target, layout_factor);
            let hover_target = if hover_tab == Some(visual.tab_index) {
                1.0
            } else {
                0.0
            };
            changed |= approach_f32(&mut visual.hover, hover_target, hover_factor);
        }
        if let (Some(add), Some(target)) = (self.add_rect.as_mut(), self.add_target) {
            changed |= approach_f32(&mut add.x, target.x, layout_factor);
            changed |= approach_f32(&mut add.y, target.y, layout_factor);
            changed |= approach_f32(&mut add.w, target.w, layout_factor);
            changed |= approach_f32(&mut add.h, target.h, layout_factor);
        }
        let plus_target = if self.hover_plus { 1.0 } else { 0.0 };
        changed |= approach_f32(&mut self.plus_hover, plus_target, hover_factor);
        let left_enabled = self.overflow && self.scroll_pos > 0.5;
        let right_enabled = self.overflow && self.scroll_pos < self.max_scroll - 0.5;
        let left_target = if self.hover_scroll == Some(-1) && left_enabled {
            1.0
        } else {
            0.0
        };
        let right_target = if self.hover_scroll == Some(1) && right_enabled {
            1.0
        } else {
            0.0
        };
        changed |= approach_f32(&mut self.scroll_left_hover, left_target, hover_factor);
        changed |= approach_f32(&mut self.scroll_right_hover, right_target, hover_factor);
        if changed {
            self.invalidate();
        }
        changed
    }

    pub(in crate::tab_overlay) fn scroll_by(&mut self, delta: f32, now: Instant) {
        if !self.overflow {
            return;
        }
        let next = (self.scroll_pos + delta).clamp(0.0, self.max_scroll);
        if (next - self.scroll_pos).abs() < 0.01 {
            return;
        }
        self.scroll_pos = next;
        self.rebuild_layout(now, true, false);
    }

    /// Recomputes the cached tab-view rect from the current window rect and
    /// the stored DIP insets. Returns `true` when its width or height changed.
    pub(in crate::tab_overlay) fn refresh_tab_view(&mut self) -> bool {
        let Some(insets) = self.insets else {
            return false;
        };
        if self.target_rect.right == 0 && self.target_rect.bottom == 0 {
            return false;
        }
        let view = insets.apply(self.target_rect, self.scale);
        let dimensions_changed = self
            .tab_view
            .map(|old| old.w != view.w || old.h != view.h)
            .unwrap_or(true);
        self.tab_view = Some(view);
        dimensions_changed
    }
}
