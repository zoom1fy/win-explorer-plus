use super::*;

#[test]
fn resolves_by_name_uuid_and_prefix() {
    let store = MemoryPresetStore::default();
    let alpha = preset(
        "Alpha",
        Uuid::from_u128(0x1111_2222_3333_4444_5555_6666_7777_8888),
    );
    let beta = preset(
        "Beta",
        Uuid::from_u128(0x1111_9999_3333_4444_5555_6666_7777_8888),
    );
    store.save(&alpha).expect("save alpha");
    store.save(&beta).expect("save beta");
    let service = PresetService::new(&store);

    assert_eq!(service.resolve("alpha").expect("name"), alpha.id);
    assert_eq!(service.resolve("  ALPHA ").expect("name trimmed"), alpha.id);
    assert_eq!(
        service.resolve(&alpha.id.to_string()).expect("uuid"),
        alpha.id
    );
    assert_eq!(service.resolve("11112222").expect("prefix"), alpha.id);
    assert_eq!(
        service.resolve("1111-2222").expect("prefix with hyphen"),
        alpha.id
    );

    match service.resolve("1111").expect_err("ambiguous") {
        PresetError::Ambiguous { matches, .. } => assert_eq!(matches.len(), 2),
        other => panic!("unexpected error: {other:?}"),
    }
    assert!(matches!(
        service.resolve("deadbeef"),
        Err(PresetError::NotFound(_))
    ));
    assert!(matches!(
        service.resolve("ab"),
        Err(PresetError::NotFound(_))
    ));
    assert!(matches!(service.resolve(""), Err(PresetError::NotFound(_))));
}

#[test]
fn rename_keeps_id_and_rejects_duplicates() {
    let store = MemoryPresetStore::default();
    let alpha = preset("Alpha", Uuid::from_u128(1));
    let beta = preset("Beta", Uuid::from_u128(2));
    store.save(&alpha).expect("save alpha");
    store.save(&beta).expect("save beta");
    let service = PresetService::new(&store);

    let error = service.rename("alpha", " beta ").expect_err("duplicate");
    assert!(matches!(error, PresetError::NameTaken(_)));

    let renamed = service.rename("alpha", "Gamma").expect("rename");
    assert_eq!(renamed.name, "Gamma");
    assert_eq!(renamed.id, alpha.id);
    assert_eq!(renamed.created_at, alpha.created_at);
    assert!(renamed.updated_at > alpha.updated_at);
    assert_eq!(service.resolve("gamma").expect("resolve"), alpha.id);

    // Renaming to the same name (different case) is allowed for the same preset.
    let same = service.rename("gamma", "GAMMA").expect("self rename");
    assert_eq!(same.name, "GAMMA");
}

#[test]
fn delete_removes_the_preset() {
    let store = MemoryPresetStore::default();
    store
        .save(&preset("Alpha", Uuid::from_u128(1)))
        .expect("save");
    let service = PresetService::new(&store);

    let removed = service.delete("alpha").expect("delete");
    assert_eq!(removed.name, "Alpha");
    assert_eq!(store.len(), 0);
    assert!(matches!(
        service.delete("alpha"),
        Err(PresetError::NotFound(_))
    ));
}

#[test]
fn set_alias_uses_flat_tab_index_and_validates() {
    let store = MemoryPresetStore::default();
    let id = Uuid::from_u128(1);
    store.save(&multi_window_preset("Work", id)).expect("save");
    let service = PresetService::new(&store);

    // Tab 2 is the only tab of the second window.
    let updated = service
        .set_alias("work", 2, Some("Проекты"))
        .expect("alias");
    assert_eq!(updated.windows[1].tabs[0].alias.as_deref(), Some("Проекты"));
    assert_eq!(updated.windows[0].tabs[0].alias, None);

    let cleared = service.set_alias("work", 2, None).expect("clear");
    assert_eq!(cleared.windows[1].tabs[0].alias, None);

    let error = service
        .set_alias("work", 3, Some("x"))
        .expect_err("out of range");
    assert!(matches!(
        error,
        PresetError::TabOutOfRange { index: 3, tabs: 3 }
    ));

    let error = service
        .set_alias("work", 0, Some("   "))
        .expect_err("blank");
    assert!(matches!(
        error,
        PresetError::Domain(DomainError::InvalidAlias(_))
    ));
}

#[test]
fn save_window_attaches_live_labels_and_set_color_preserves_alias() {
    let store = MemoryPresetStore::default();
    let service = PresetService::new(&store);
    let explorer = explorer();
    let window = WindowHandle::new(0x100).expect("handle");
    let tab = crate::domain::TabSlot { window, index: 0 };
    let mut labels = TabLabels::default();
    labels.insert(
        tab,
        crate::domain::Location::parse(r"C:\Windows").expect("location"),
        crate::domain::TabLabel::new(Some("System"), Some(TabColor::Blue)).expect("label"),
    );

    let saved = service
        .save_window(&explorer, "Work", window, &labels)
        .expect("save");
    assert_eq!(saved.windows[0].tabs[0].alias.as_deref(), Some("System"));
    assert_eq!(saved.windows[0].tabs[0].color, Some(TabColor::Blue));

    let colored = service
        .set_color("work", 0, Some(TabColor::Purple))
        .expect("color");
    assert_eq!(colored.windows[0].tabs[0].color, Some(TabColor::Purple));
    assert_eq!(colored.windows[0].tabs[0].alias.as_deref(), Some("System"));

    let cleared = service.set_color("work", 0, None).expect("clear");
    assert_eq!(cleared.windows[0].tabs[0].color, None);
    assert_eq!(cleared.windows[0].tabs[0].alias.as_deref(), Some("System"));

    let error = service
        .set_color("work", 9, Some(TabColor::Red))
        .expect_err("out of range");
    assert!(matches!(error, PresetError::TabOutOfRange { index: 9, .. }));
}

#[test]
fn restore_uses_the_shared_routine() {
    let store = MemoryPresetStore::default();
    store
        .save(&preset("Work", Uuid::from_u128(1)))
        .expect("save");
    let service = PresetService::new(&store);
    let explorer = FakeExplorer::new(primary_only());

    let report = service
        .restore(
            &explorer,
            "work",
            &RestorePolicy::default(),
            &RecordingSink::default(),
        )
        .expect("restore");

    assert_eq!(report.windows_ok, 1);
    assert_eq!(report.tabs_ok, 2);
    assert!(!report.has_failures());
    let calls = explorer.calls();
    assert!(calls.contains(&"open_window -> 0x1000".to_owned()));
    assert!(calls.contains(&"navigate 0x1000:0 C:\\Windows".to_owned()));
    assert!(calls.contains(&"navigate 0x1000:1 C:\\Users".to_owned()));
    assert!(calls.contains(&"activate 0x1000:1".to_owned()));
}

#[test]
fn load_rejects_missing_presets() {
    let store = MemoryPresetStore::default();
    let service = PresetService::new(&store);
    assert!(matches!(
        service.get(Uuid::from_u128(7)),
        Err(PresetError::NotFound(_))
    ));
}
