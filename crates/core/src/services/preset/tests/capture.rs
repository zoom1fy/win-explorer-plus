use super::*;

#[test]
fn save_current_captures_one_window_with_all_its_tabs() {
    let store = MemoryPresetStore::default();
    let service = PresetService::new(&store);
    let explorer = explorer();

    let saved = service
        .save_current(&explorer, "  Работа  ", &TabLabels::default())
        .expect("save");

    assert_eq!(saved.name, "Работа");
    assert_eq!(saved.windows.len(), 1);
    assert_eq!(saved.tab_count(), 2);
    assert_eq!(saved.windows[0].active_tab, 1);
    assert_eq!(saved.windows[0].tabs[0].location, loc(r"C:\Windows"));
    assert_eq!(store.len(), 1);
    assert_eq!(
        store.load(saved.id).expect("load").map(|p| p.name),
        Some("Работа".to_owned())
    );
    assert!(saved.created_at > 0);
}

#[test]
fn save_current_prefers_topmost_non_minimized_window() {
    let store = MemoryPresetStore::default();
    let service = PresetService::new(&store);
    let explorer = FakeExplorer::new(primary_only())
        .with_window_placement(
            0x100,
            &[r"C:\Minimized"],
            Some(0),
            bounds(),
            Placement::Minimized,
        )
        .with_window_placement(
            0x110,
            &[r"C:\Top", r"C:\Second"],
            Some(1),
            bounds(),
            Placement::Normal,
        )
        .with_window_placement(
            0x120,
            &[r"C:\Back", r"C:\Back2", r"C:\Back3"],
            Some(0),
            bounds(),
            Placement::Normal,
        );

    let saved = service
        .save_current(&explorer, "Work", &TabLabels::default())
        .expect("save");

    assert_eq!(saved.windows.len(), 1);
    assert_eq!(saved.tab_count(), 2);
    assert_eq!(saved.windows[0].tabs[0].location, loc(r"C:\Top"));
    assert_eq!(saved.windows[0].active_tab, 1);
    assert_eq!(saved.windows[0].placement, Placement::Normal);
}

#[test]
fn save_current_falls_back_to_minimized_window_without_active_tab() {
    let store = MemoryPresetStore::default();
    let service = PresetService::new(&store);
    let explorer = FakeExplorer::new(primary_only()).with_window_placement(
        0x100,
        &[r"C:\Minimized"],
        None,
        bounds(),
        Placement::Minimized,
    );

    let saved = service
        .save_current(&explorer, "Work", &TabLabels::default())
        .expect("save");

    assert_eq!(saved.windows.len(), 1);
    assert_eq!(saved.tab_count(), 1);
    assert_eq!(saved.windows[0].placement, Placement::Minimized);
    assert_eq!(saved.windows[0].active_tab, 0);
}

#[test]
fn save_current_rejects_duplicate_names_case_insensitively() {
    let store = MemoryPresetStore::default();
    let service = PresetService::new(&store);
    let explorer = explorer();

    service
        .save_current(&explorer, "Работа", &TabLabels::default())
        .expect("first");
    let error = service
        .save_current(&explorer, " работа ", &TabLabels::default())
        .expect_err("duplicate must fail");
    assert!(matches!(error, PresetError::NameTaken(_)));
    assert_eq!(store.len(), 1);
}

#[test]
fn save_current_requires_windows_and_a_valid_name() {
    let store = MemoryPresetStore::default();
    let service = PresetService::new(&store);

    let error = service
        .save_current(
            &FakeExplorer::new(primary_only()),
            "Work",
            &TabLabels::default(),
        )
        .expect_err("no windows");
    assert!(matches!(error, PresetError::NoWindows));

    let error = service
        .save_current(&explorer(), "   ", &TabLabels::default())
        .expect_err("empty name");
    assert!(matches!(
        error,
        PresetError::Domain(DomainError::InvalidName(_))
    ));
}

#[test]
fn save_window_captures_the_requested_handle_even_when_not_topmost() {
    let store = MemoryPresetStore::default();
    let service = PresetService::new(&store);
    let top_bounds = PixelRect::new(10, 20, 800, 600).expect("rect");
    let chosen_bounds = PixelRect::new(50, 60, 700, 500).expect("rect");
    let explorer = FakeExplorer::new(primary_only())
        .with_window_placement(
            0x100,
            &[r"C:\Top", r"C:\TopTwo"],
            Some(1),
            top_bounds,
            Placement::Maximized,
        )
        .with_window_placement(
            0x110,
            &[r"C:\Other", r"C:\OtherTwo", r"C:\OtherThree"],
            Some(2),
            chosen_bounds,
            Placement::Normal,
        )
        .with_window_placement(
            0x120,
            &[r"C:\Minimized"],
            Some(0),
            top_bounds,
            Placement::Minimized,
        );
    let chosen = WindowHandle::new(0x110).expect("handle");

    let saved = service
        .save_window(&explorer, "  Work  ", chosen, &TabLabels::default())
        .expect("save");

    assert_eq!(saved.name, "Work");
    assert_eq!(saved.windows.len(), 1);
    assert_eq!(saved.tab_count(), 3);
    assert_eq!(saved.windows[0].active_tab, 2);
    assert_eq!(saved.windows[0].tabs[0].location, loc(r"C:\Other"));
    assert_eq!(saved.windows[0].tabs[2].location, loc(r"C:\OtherThree"));
    assert_eq!(saved.windows[0].bounds, Some(chosen_bounds));
    assert_eq!(saved.windows[0].placement, Placement::Normal);
    assert_eq!(store.len(), 1);
}

#[test]
fn save_window_rejects_gone_or_tabless_handles() {
    let store = MemoryPresetStore::default();
    let service = PresetService::new(&store);
    let explorer = FakeExplorer::new(primary_only())
        .with_window(0x100, &[r"C:\Windows"], Some(0), bounds())
        .with_window(0x110, &[], Some(0), bounds())
        .with_vanished_window(0x120, bounds());

    let empty = WindowHandle::new(0x110).expect("handle");
    let error = service
        .save_window(&explorer, "Empty", empty, &TabLabels::default())
        .expect_err("tabless window");
    assert!(matches!(
        error,
        PresetError::WindowUnavailable(handle) if handle == empty
    ));

    let vanished = WindowHandle::new(0x120).expect("handle");
    let error = service
        .save_window(&explorer, "Gone", vanished, &TabLabels::default())
        .expect_err("vanished window");
    assert!(matches!(
        error,
        PresetError::WindowUnavailable(handle) if handle == vanished
    ));

    let missing = WindowHandle::new(0x999).expect("handle");
    let error = service
        .save_window(&explorer, "Missing", missing, &TabLabels::default())
        .expect_err("unknown handle");
    assert!(matches!(
        error,
        PresetError::WindowUnavailable(handle) if handle == missing
    ));
    assert_eq!(store.len(), 0);
}

#[test]
fn save_window_rejects_duplicate_names_case_insensitively() {
    let store = MemoryPresetStore::default();
    let service = PresetService::new(&store);
    let explorer = explorer();
    let first = WindowHandle::new(0x110).expect("handle");
    let second = WindowHandle::new(0x100).expect("handle");

    service
        .save_window(&explorer, "Work", first, &TabLabels::default())
        .expect("save");
    let error = service
        .save_window(&explorer, " work ", second, &TabLabels::default())
        .expect_err("duplicate must fail");
    assert!(matches!(error, PresetError::NameTaken(_)));
    assert_eq!(store.len(), 1);
}
