use super::*;
use crate::domain::{PixelRect, TabSnapshot, WindowSnapshot};
use crate::ports::PresetStore;
use crate::services::test_support::{
    FakeExplorer, MemoryPresetStore, RecordingSink, loc, primary_only,
};

fn bounds() -> PixelRect {
    PixelRect::new(10, 20, 800, 600).expect("rect")
}

fn explorer() -> FakeExplorer {
    FakeExplorer::new(primary_only())
        .with_window(0x100, &[r"C:\Windows", r"C:\Users"], Some(1), bounds())
        .with_window(0x110, &[r"C:\Projects"], Some(0), bounds())
}

fn preset(name: &str, id: Uuid) -> Preset {
    let tabs = vec![
        TabSnapshot::new(loc(r"C:\Windows"), "Windows"),
        TabSnapshot::new(loc(r"C:\Users"), "Users"),
    ];
    let window = WindowSnapshot::new(tabs, 1).expect("window");
    Preset::new(name, vec![window], id, 100).expect("preset")
}

fn multi_window_preset(name: &str, id: Uuid) -> Preset {
    let first = WindowSnapshot::new(
        vec![
            TabSnapshot::new(loc(r"C:\Windows"), "Windows"),
            TabSnapshot::new(loc(r"C:\Users"), "Users"),
        ],
        0,
    )
    .expect("first");
    let second = WindowSnapshot::new(vec![TabSnapshot::new(loc(r"C:\Projects"), "Projects")], 0)
        .expect("second");
    Preset::new(name, vec![first, second], id, 100).expect("preset")
}

mod capture;
mod store;
