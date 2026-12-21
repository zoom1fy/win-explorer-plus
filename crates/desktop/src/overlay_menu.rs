//! Pure model and geometry for the Win11-style overlay context menu.
//!
//! The model describes the menu items/actions and their pixel layout at a
//! given DPI scale. It has no Win32 or Direct2D dependencies so it can be
//! unit-tested without touching the desktop; `overlay_menu_view` owns the
//! actual popup window, rendering and pointer/keyboard state.

use wxp_core::{PixelRect, TabColor};

pub(crate) const MAIN_MIN_WIDTH_DIP: f32 = 200.0;
pub(crate) const SUBMENU_MIN_WIDTH_DIP: f32 = 156.0;
const ITEM_HEIGHT_DIP: f32 = 34.0;
const SEPARATOR_HEIGHT_DIP: f32 = 9.0;
pub(crate) const CARD_PADDING_DIP: f32 = 5.0;
pub(crate) const ITEM_PADDING_X_DIP: f32 = 10.0;
pub(crate) const LEADING_COLUMN_DIP: f32 = 24.0;
pub(crate) const TRAILING_COLUMN_DIP: f32 = 24.0;
pub(crate) const CARD_RADIUS_DIP: f32 = 8.0;
pub(crate) const ITEM_RADIUS_DIP: f32 = 5.0;
pub(crate) const SUBMENU_GAP_DIP: f32 = 2.0;
pub(crate) const SWATCH_SIZE_DIP: f32 = 10.0;

const LABEL_CHAR_WIDTH_DIP: f32 = 7.2;

/// Action selected in the overlay context menu.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum OverlayMenuAction {
    RenameAlias,
    ResetAlias,
    SetColor(Option<TabColor>),
    CopyPath,
    NewTab,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum MenuEntryKind {
    Action(OverlayMenuAction),
    Submenu,
    Separator,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct MenuEntry {
    pub label: &'static str,
    pub kind: MenuEntryKind,
    pub checked: bool,
    pub swatch: Option<TabColor>,
}

impl MenuEntry {
    pub(crate) fn is_item(&self) -> bool {
        !matches!(self.kind, MenuEntryKind::Separator)
    }

    fn action(label: &'static str, action: OverlayMenuAction) -> Self {
        Self {
            label,
            kind: MenuEntryKind::Action(action),
            checked: false,
            swatch: None,
        }
    }

    fn color(
        action: OverlayMenuAction,
        label: &'static str,
        color: Option<TabColor>,
        checked: bool,
    ) -> Self {
        Self {
            label,
            kind: MenuEntryKind::Action(action),
            checked,
            swatch: color,
        }
    }

    fn submenu(label: &'static str, current_color: Option<TabColor>) -> Self {
        Self {
            label,
            kind: MenuEntryKind::Submenu,
            checked: false,
            swatch: current_color,
        }
    }

    fn separator() -> Self {
        Self {
            label: "",
            kind: MenuEntryKind::Separator,
            checked: false,
            swatch: None,
        }
    }
}

pub(crate) fn color_label(color: TabColor) -> &'static str {
    match color {
        TabColor::Red => "Red",
        TabColor::Orange => "Orange",
        TabColor::Yellow => "Yellow",
        TabColor::Green => "Green",
        TabColor::Teal => "Teal",
        TabColor::Blue => "Blue",
        TabColor::Purple => "Purple",
        TabColor::Gray => "Gray",
    }
}

/// Entries of the context menu opened on a tab.
pub(crate) fn tab_menu_entries(current_color: Option<TabColor>, has_alias: bool) -> Vec<MenuEntry> {
    let mut entries = vec![MenuEntry::action(
        "Rename alias...",
        OverlayMenuAction::RenameAlias,
    )];
    if has_alias {
        entries.push(MenuEntry::action(
            "Reset alias",
            OverlayMenuAction::ResetAlias,
        ));
    }
    entries.push(MenuEntry::submenu("Color", current_color));
    entries.push(MenuEntry::separator());
    entries.push(MenuEntry::action("Copy path", OverlayMenuAction::CopyPath));
    entries
}

/// Entries of the context menu opened on empty strip / plus / chevrons.
pub(crate) fn general_menu_entries() -> Vec<MenuEntry> {
    vec![MenuEntry::action("New tab", OverlayMenuAction::NewTab)]
}

/// Entries of the Color submenu, marking `current_color`.
pub(crate) fn color_menu_entries(current_color: Option<TabColor>) -> Vec<MenuEntry> {
    let mut entries = vec![
        MenuEntry::color(
            OverlayMenuAction::SetColor(None),
            "None",
            None,
            current_color.is_none(),
        ),
        MenuEntry::separator(),
    ];
    for color in TabColor::ALL {
        entries.push(MenuEntry::color(
            OverlayMenuAction::SetColor(Some(color)),
            color_label(color),
            Some(color),
            current_color == Some(color),
        ));
    }
    entries
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct MenuRow {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
    pub separator: bool,
}

/// Pixel layout of one menu card; `rows` parallels the entry list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct MenuLayout {
    pub width: i32,
    pub height: i32,
    pub rows: Vec<MenuRow>,
}

impl MenuLayout {
    pub(crate) fn build(entries: &[MenuEntry], scale: f32, min_width_dip: f32) -> Self {
        let scale = scale.max(0.5);
        let pad = px(CARD_PADDING_DIP, scale);
        let max_chars = entries
            .iter()
            .filter(|entry| entry.is_item())
            .map(|entry| entry.label.chars().count())
            .max()
            .unwrap_or(0) as f32;
        let text_width = max_chars * LABEL_CHAR_WIDTH_DIP * scale;
        let chrome = (CARD_PADDING_DIP * 2.0
            + ITEM_PADDING_X_DIP * 2.0
            + LEADING_COLUMN_DIP
            + TRAILING_COLUMN_DIP)
            * scale;
        let content_width = (text_width + chrome).ceil() as i32;
        let min_width = px(min_width_dip, scale);
        let width = min_width.max(content_width).max(pad * 2 + 1);
        let row_x = pad;
        let row_w = (width - pad * 2).max(1);

        let mut y = pad;
        let mut rows = Vec::with_capacity(entries.len());
        for entry in entries {
            let height = if entry.is_item() {
                px(ITEM_HEIGHT_DIP, scale)
            } else {
                px(SEPARATOR_HEIGHT_DIP, scale)
            }
            .max(1);
            rows.push(MenuRow {
                x: row_x,
                y,
                w: row_w,
                h: height,
                separator: !entry.is_item(),
            });
            y = y.saturating_add(height);
        }
        let height = y.saturating_add(pad).max(1);
        Self {
            width,
            height,
            rows,
        }
    }

    /// Index of the selectable item at client pixel `(x, y)`.
    pub(crate) fn item_at(&self, x: i32, y: i32) -> Option<usize> {
        self.rows.iter().enumerate().find_map(|(index, row)| {
            let hit = !row.separator
                && x >= row.x
                && x < row.x.saturating_add(row.w)
                && y >= row.y
                && y < row.y.saturating_add(row.h);
            hit.then_some(index)
        })
    }

    pub(crate) fn row_rect(&self, index: usize) -> Option<PixelRect> {
        let row = self.rows.get(index)?;
        PixelRect::new(row.x, row.y, row.w, row.h).ok()
    }

    /// Next selectable item in `delta` direction, wrapping around and
    /// skipping separators.
    pub(crate) fn next_item(&self, current: Option<usize>, delta: isize) -> Option<usize> {
        let items: Vec<usize> = self
            .rows
            .iter()
            .enumerate()
            .filter_map(|(index, row)| (!row.separator).then_some(index))
            .collect();
        if items.is_empty() {
            return None;
        }
        let step = if delta < 0 { -1 } else { 1 };
        let len = items.len() as isize;
        if let Some(current) = current {
            let position = items.iter().position(|index| *index == current);
            if let Some(position) = position {
                let next = (position as isize + step).rem_euclid(len) as usize;
                return items.get(next).copied();
            }
            let forward = items.iter().copied().find(|index| {
                if step > 0 {
                    *index > current
                } else {
                    *index < current
                }
            });
            return forward.or_else(|| {
                if step > 0 {
                    items.first().copied()
                } else {
                    items.last().copied()
                }
            });
        }
        if step > 0 {
            items.first().copied()
        } else {
            items.last().copied()
        }
    }
}

fn px(dip: f32, scale: f32) -> i32 {
    (dip * scale.max(0.5)).round() as i32
}

/// Places the main menu at the cursor and clamps it inside `work`.
pub(crate) fn place_main_menu(
    cursor: (i32, i32),
    layout: &MenuLayout,
    work: PixelRect,
) -> PixelRect {
    PixelRect {
        x: cursor.0,
        y: cursor.1,
        w: layout.width.max(1),
        h: layout.height.max(1),
    }
    .clamp_to(work)
}

/// Places the submenu beside `parent`, aligned to `anchor_row`, flipping to
/// the left when the right side lacks room and clamping inside `work`.
pub(crate) fn place_submenu_menu(
    parent: PixelRect,
    anchor_row: PixelRect,
    submenu: &MenuLayout,
    work: PixelRect,
    scale: f32,
) -> PixelRect {
    let scale = scale.max(0.5);
    let gap = px(SUBMENU_GAP_DIP, scale);
    let align_offset = px(CARD_PADDING_DIP, scale);
    let w = submenu.width.max(1);
    let h = submenu.height.max(1);
    let right_x = parent.right().saturating_add(gap);
    let left_x = parent.x.saturating_sub(gap).saturating_sub(w);
    let x = if right_x.saturating_add(w) <= work.right() {
        right_x
    } else if left_x >= work.x {
        left_x
    } else {
        right_x
    };
    let y = anchor_row.y.saturating_sub(align_offset);
    PixelRect { x, y, w, h }.clamp_to(work)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rect(x: i32, y: i32, w: i32, h: i32) -> PixelRect {
        PixelRect::new(x, y, w, h).expect("rect")
    }

    fn actions(entries: &[MenuEntry]) -> Vec<Option<OverlayMenuAction>> {
        entries
            .iter()
            .map(|entry| match entry.kind {
                MenuEntryKind::Action(action) => Some(action),
                MenuEntryKind::Submenu => Some(OverlayMenuAction::SetColor(None)),
                MenuEntryKind::Separator => None,
            })
            .collect()
    }

    #[test]
    fn tab_menu_has_expected_items_and_general_menu_has_new_tab() {
        let tab = tab_menu_entries(Some(TabColor::Red), true);
        let labels: Vec<&str> = tab.iter().map(|entry| entry.label).collect();
        assert_eq!(
            labels,
            vec!["Rename alias...", "Reset alias", "Color", "", "Copy path"]
        );
        assert_eq!(
            tab[0].kind,
            MenuEntryKind::Action(OverlayMenuAction::RenameAlias)
        );
        assert_eq!(
            tab[1].kind,
            MenuEntryKind::Action(OverlayMenuAction::ResetAlias)
        );
        assert_eq!(tab[2].kind, MenuEntryKind::Submenu);
        assert_eq!(tab[2].swatch, Some(TabColor::Red));
        assert_eq!(tab[3].kind, MenuEntryKind::Separator);
        assert_eq!(
            tab[4].kind,
            MenuEntryKind::Action(OverlayMenuAction::CopyPath)
        );

        // The reset action is only offered when the tab actually has an alias.
        let no_alias = tab_menu_entries(None, false);
        let labels: Vec<&str> = no_alias.iter().map(|entry| entry.label).collect();
        assert_eq!(labels, vec!["Rename alias...", "Color", "", "Copy path"]);

        let general = general_menu_entries();
        assert_eq!(general.len(), 1);
        assert_eq!(general[0].label, "New tab");
        assert_eq!(
            general[0].kind,
            MenuEntryKind::Action(OverlayMenuAction::NewTab)
        );
        assert!(!general[0].checked);
        assert_eq!(general[0].swatch, None);
    }

    #[test]
    fn color_menu_marks_only_the_current_color() {
        let entries = color_menu_entries(Some(TabColor::Teal));
        assert_eq!(entries[0].label, "None");
        assert!(!entries[0].checked);
        assert_eq!(entries[0].swatch, None);
        assert_eq!(entries[1].kind, MenuEntryKind::Separator);
        let colors: Vec<TabColor> = TabColor::ALL.to_vec();
        assert_eq!(entries.len(), colors.len() + 2);
        for (index, color) in colors.iter().enumerate() {
            let entry = &entries[index + 2];
            assert_eq!(entry.label, color_label(*color));
            assert_eq!(
                entry.kind,
                MenuEntryKind::Action(OverlayMenuAction::SetColor(Some(*color)))
            );
            assert_eq!(entry.swatch, Some(*color));
            assert_eq!(entry.checked, *color == TabColor::Teal);
        }
        assert_eq!(
            entries[0].kind,
            MenuEntryKind::Action(OverlayMenuAction::SetColor(None))
        );
    }

    #[test]
    fn color_menu_checkmarks_none_when_tab_has_no_color() {
        let entries = color_menu_entries(None);
        assert!(entries[0].checked);
        assert!(entries.iter().skip(2).all(|entry| !entry.checked));
        assert_eq!(actions(&entries).len(), entries.len());
    }

    #[test]
    fn layout_rows_cover_items_and_separators_and_scale_with_dpi() {
        let entries = tab_menu_entries(Some(TabColor::Blue), true);
        let layout = MenuLayout::build(&entries, 1.0, MAIN_MIN_WIDTH_DIP);
        assert_eq!(layout.rows.len(), entries.len());
        assert!(layout.width >= MAIN_MIN_WIDTH_DIP as i32);
        assert_eq!(layout.rows[0].y, CARD_PADDING_DIP as i32);
        assert!(layout.rows[3].separator);
        assert!(layout.rows[3].h < layout.rows[4].h);
        assert_eq!(
            layout.height,
            layout.rows.last().expect("last row").y
                + layout.rows.last().expect("last row").h
                + CARD_PADDING_DIP as i32
        );
        let scaled = MenuLayout::build(&entries, 1.5, MAIN_MIN_WIDTH_DIP);
        assert!(scaled.width > layout.width);
        assert!(scaled.height > layout.height);
        assert_eq!(scaled.rows[0].h, (ITEM_HEIGHT_DIP * 1.5).round() as i32);
    }

    #[test]
    fn hit_testing_finds_items_skips_separator_and_outside() {
        let entries = tab_menu_entries(None, false);
        let layout = MenuLayout::build(&entries, 1.0, MAIN_MIN_WIDTH_DIP);
        let row = layout.rows[1];
        assert_eq!(layout.item_at(row.x + 5, row.y + 5), Some(1));
        let sep = layout.rows[2];
        assert_eq!(layout.item_at(sep.x + 5, sep.y + 2), None);
        assert_eq!(layout.item_at(0, 0), None);
        assert_eq!(layout.item_at(layout.width + 10, 10), None);
        assert_eq!(layout.next_item(Some(1), 1), Some(3));
        assert_eq!(layout.next_item(Some(3), 1), Some(0));
        assert_eq!(layout.next_item(Some(0), -1), Some(3));
        assert_eq!(layout.next_item(None, 1), Some(0));
        assert_eq!(layout.next_item(None, -1), Some(3));
    }

    #[test]
    fn main_menu_position_clamps_to_work_area_and_multi_monitor_origin() {
        let entries = tab_menu_entries(None, false);
        let layout = MenuLayout::build(&entries, 1.0, MAIN_MIN_WIDTH_DIP);
        let work = rect(0, 0, 1920, 1040);
        assert_eq!(
            place_main_menu((100, 120), &layout, work),
            rect(100, 120, layout.width, layout.height)
        );
        let bottom_right = place_main_menu((1915, 1035), &layout, work);
        assert_eq!(bottom_right.right(), work.right());
        assert_eq!(bottom_right.bottom(), work.bottom());
        let second = rect(1920, -200, 1280, 900);
        let placed = place_main_menu((1930, -190), &layout, second);
        assert_eq!(placed.x, 1930);
        assert_eq!(placed.y, -190);
        let clamped = place_main_menu((3300, 800), &layout, second);
        assert!(clamped.x >= second.x && clamped.right() <= second.right());
        assert!(clamped.y >= second.y && clamped.bottom() <= second.bottom());
    }

    #[test]
    fn submenu_opens_right_flips_left_and_clamps_vertically() {
        let entries = color_menu_entries(Some(TabColor::Red));
        let layout = MenuLayout::build(&entries, 1.0, SUBMENU_MIN_WIDTH_DIP);
        let work = rect(0, 0, 1920, 1040);
        let parent = rect(100, 100, 300, 220);
        let anchor = rect(106, 145, 288, 34);
        let right = place_submenu_menu(parent, anchor, &layout, work, 1.0);
        assert_eq!(right.x, parent.right() + 2);
        assert_eq!(right.y, anchor.y - CARD_PADDING_DIP as i32);
        assert_eq!(right.w, layout.width);
        assert_eq!(right.h, layout.height);

        let near_right = rect(1700, 100, 300, 220);
        let anchor = rect(1706, 145, 288, 34);
        let flipped = place_submenu_menu(near_right, anchor, &layout, work, 1.0);
        assert_eq!(flipped.x, near_right.x - 2 - layout.width);
        assert!(flipped.right() < near_right.x);

        let near_bottom = rect(100, 900, 300, 220);
        let anchor = rect(106, 1040, 288, 34);
        let clamped = place_submenu_menu(near_bottom, anchor, &layout, work, 1.0);
        assert_eq!(clamped.bottom(), work.bottom());
        assert!(clamped.y >= work.y);
    }

    #[test]
    fn submenu_flips_on_second_monitor_and_never_leaves_work() {
        let entries = color_menu_entries(None);
        let layout = MenuLayout::build(&entries, 1.5, SUBMENU_MIN_WIDTH_DIP);
        let work = rect(1920, 0, 1536, 864);
        let parent = rect(3200, 100, 400, 300);
        let anchor = rect(3208, 140, 384, 51);
        let placed = place_submenu_menu(parent, anchor, &layout, work, 1.5);
        assert_eq!(placed.x, parent.x - 3 - layout.width);
        assert!(placed.x >= work.x && placed.right() <= work.right());
        assert!(placed.y >= work.y && placed.bottom() <= work.bottom());
    }
}
