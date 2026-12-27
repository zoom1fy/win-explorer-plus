//! Shared tab_overlay test fixtures.

use wxp_core::{Location, PixelRect, TabColor, WindowHandle};

use crate::tab_index::TabEntry;

pub(super) fn rect(x: i32, y: i32, w: i32, h: i32) -> PixelRect {
    PixelRect::new(x, y, w, h).expect("rect")
}

pub(super) fn entry(index: u32, title: &str, active: bool) -> TabEntry {
    TabEntry {
        window: WindowHandle::new(0x100).expect("window"),
        tab_index: index,
        title: title.to_owned(),
        location: Location::parse(r"C:\Windows").expect("location"),
        alias: None,
        color: Some(TabColor::Blue),
        active,
    }
}

pub(super) fn tabs(count: usize, active: usize) -> Vec<TabEntry> {
    (0..count)
        .map(|index| {
            entry(
                index as u32,
                &format!("Folder number {index}"),
                index == active,
            )
        })
        .collect()
}
