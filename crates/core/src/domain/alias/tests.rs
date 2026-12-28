use super::*;

fn location(raw: &str) -> Location {
    Location::parse(raw).expect("location")
}

fn tab(raw: &str, alias: Option<&str>) -> TabSnapshot {
    let mut tab = TabSnapshot::new(location(raw), "title");
    if let Some(alias) = alias {
        tab.set_alias(Some(alias)).expect("alias");
    }
    tab
}

#[test]
fn color_names_parse_and_format() {
    for color in TabColor::ALL {
        assert_eq!(TabColor::parse(color.as_str()), Some(color));
        assert_eq!(TabColor::parse(&color.as_str().to_uppercase()), Some(color));
    }
    assert_eq!(TabColor::parse("nope"), None);
    assert_eq!(
        serde_json::from_str::<TabColor>("\"teal\"").expect("deserialize"),
        TabColor::Teal
    );
}

#[test]
fn labels_match_slot_and_location_case_insensitively() {
    let window = WindowHandle::new(0x10).expect("handle");
    let slot = TabSlot { window, index: 1 };
    let mut labels = TabLabels::default();
    labels.insert(
        slot,
        location(r"C:\Work"),
        TabLabel::new(Some(" Job "), Some(TabColor::Teal)).expect("label"),
    );
    assert_eq!(
        labels
            .get(slot, &location(r"c:\work"))
            .expect("label")
            .alias
            .as_deref(),
        Some("Job")
    );
    assert!(
        labels
            .get(TabSlot { window, index: 0 }, &location(r"C:\Work"),)
            .is_none()
    );
    assert!(labels.get(slot, &location(r"C:\Other")).is_none());

    let record = TabAliasRecord::new(window, 1, location(r"C:\Work"), None, Some(TabColor::Blue))
        .expect("record");
    let from_records = TabLabels::from_records(&[record]);
    assert_eq!(
        from_records
            .get(slot, &location(r"C:\Work"))
            .expect("label")
            .color,
        Some(TabColor::Blue)
    );
}

#[test]
fn validates_aliases_and_snapshot() {
    assert_eq!(validate_alias("  Work  ").expect("alias"), "Work");
    assert!(validate_alias("   ").is_err());
    assert!(validate_alias("line\nbreak").is_err());
    assert!(validate_alias(&"x".repeat(MAX_ALIAS_CHARS)).is_ok());
    assert!(validate_alias(&"x".repeat(MAX_ALIAS_CHARS + 1)).is_err());
    assert!(validate_alias(&"я".repeat(MAX_ALIAS_CHARS + 1)).is_err());

    let handle = WindowHandle::new(0x10).expect("handle");
    let record = TabAliasRecord::new(
        handle,
        1,
        location(r"C:\Windows"),
        Some("System"),
        Some(TabColor::Blue),
    )
    .expect("record");
    let color_only = TabAliasRecord::new(
        handle,
        2,
        location(r"C:\Users"),
        None,
        Some(TabColor::Green),
    )
    .expect("color-only record");
    let snapshot = AliasSnapshot::new(vec![record, color_only]).expect("snapshot");
    let json = serde_json::to_string_pretty(&snapshot).expect("serialize");
    let back: AliasSnapshot = serde_json::from_str(&json).expect("deserialize");
    assert_eq!(snapshot, back);
    assert!(TabAliasRecord::new(handle, 3, location(r"C:\"), None, None).is_err());
}

#[test]
fn loads_schema_v1_alias_records() {
    let json = r#"{
        "schema": 1,
        "aliases": [{
            "window": 4096,
            "index": 0,
            "location": { "kind": "path", "value": "C:\\Windows" },
            "alias": "System"
        }]
    }"#;
    let snapshot: AliasSnapshot = serde_json::from_str(json).expect("v1 snapshot");
    snapshot.validate().expect("v1 stays valid");
    assert_eq!(snapshot.aliases[0].alias.as_deref(), Some("System"));
    assert_eq!(snapshot.aliases[0].color, None);
}

#[test]
fn cycles_tab_colors_and_wraps_to_none() {
    let mut current = None;
    let mut seen = Vec::new();
    for _ in 0..TabColor::ALL.len() {
        current = TabColor::after(current);
        seen.push(current.expect("color"));
    }
    assert_eq!(seen, TabColor::ALL);
    assert_eq!(TabColor::after(current), None);
}

#[test]
fn rejects_newer_alias_schema() {
    let snapshot = AliasSnapshot {
        schema: ALIAS_SCHEMA_VERSION + 1,
        aliases: Vec::new(),
    };
    assert!(matches!(
        snapshot.validate(),
        Err(DomainError::SchemaTooNew { .. })
    ));
}

#[test]
fn reconcile_keeps_aliases_when_tabs_are_inserted_and_removed() {
    let old = vec![
        tab(r"C:\Windows", Some("System")),
        tab(r"C:\Users", None),
        tab(r"D:\Projects", Some("Code")),
    ];
    let new = vec![
        tab(r"C:\Windows", None),
        tab(r"D:\Projects", None),
        tab(r"E:\Music", None),
    ];

    let mapping = reconcile(&old, &new);
    assert_eq!(mapping, vec![Some(0), Some(2), None]);
    assert_eq!(
        mapping[0].and_then(|index| old[index].alias.as_deref()),
        Some("System")
    );
    assert_eq!(
        mapping[1].and_then(|index| old[index].alias.as_deref()),
        Some("Code")
    );

    let inserted = reconcile(
        &old,
        &[old[0].clone(), tab(r"E:\Music", None), old[2].clone()],
    );
    assert_eq!(inserted, vec![Some(0), None, Some(2)]);
}

#[test]
fn reconcile_maps_duplicate_locations_one_to_one_in_order() {
    let old = vec![location(r"C:\A"), location(r"C:\B")];
    let new = vec![location(r"C:\A"), location(r"C:\B"), location(r"C:\B")];

    let mapping = reconcile_locations(&old, &new);
    assert_eq!(mapping, vec![Some(0), Some(1), None]);
}

#[test]
fn reconcile_is_case_insensitive_for_paths_and_handles_empty_lists() {
    let old = vec![tab(r"C:\Windows", Some("System"))];
    let new = vec![tab(r"c:\windows", None)];
    assert_eq!(reconcile(&old, &new), vec![Some(0)]);
    assert!(reconcile_locations(&[], &[]).is_empty());
    let old_locations = vec![location(r"C:\Windows")];
    let new_locations = vec![location(r"C:\Other")];
    assert_eq!(
        reconcile_locations(&old_locations, &new_locations),
        vec![None]
    );
}

fn live_tab(
    window: WindowHandle,
    index: u32,
    path: &str,
    alias: Option<&str>,
    color: Option<TabColor>,
) -> LabeledTab {
    LabeledTab {
        window,
        index,
        location: location(path),
        label: TabLabel {
            alias: alias.map(str::to_owned),
            color,
        },
    }
}

#[test]
fn live_labels_follow_tabs_and_attach_pending_records() {
    let window = WindowHandle::new(0x100).expect("handle");
    let absent = WindowHandle::new(0x900).expect("handle");
    let old = vec![
        live_tab(
            window,
            0,
            r"C:\Windows",
            Some("System"),
            Some(TabColor::Blue),
        ),
        live_tab(window, 1, r"C:\Users", None, None),
        live_tab(window, 2, r"D:\Projects", Some("Code"), None),
    ];
    let mut fresh = vec![
        live_tab(window, 0, r"C:\Windows", None, None),
        live_tab(window, 1, r"E:\Music", None, None),
        live_tab(window, 2, r"D:\Projects", None, None),
    ];
    let mut pending = vec![
        TabAliasRecord::new(
            window,
            1,
            location(r"E:\Music"),
            Some("Tunes"),
            Some(TabColor::Orange),
        )
        .expect("record"),
        TabAliasRecord::new(absent, 0, location(r"D:\Other"), Some("Later"), None).expect("record"),
    ];

    reconcile_live_labels(&old, &mut fresh, &mut pending);

    assert_eq!(fresh[0].label.alias.as_deref(), Some("System"));
    assert_eq!(fresh[0].label.color, Some(TabColor::Blue));
    assert_eq!(fresh[1].label.alias.as_deref(), Some("Tunes"));
    assert_eq!(fresh[1].label.color, Some(TabColor::Orange));
    assert_eq!(fresh[2].label.alias.as_deref(), Some("Code"));
    assert_eq!(pending.len(), 1);
    assert_eq!(pending[0].window, absent);
}

#[test]
fn live_labels_follow_a_tab_that_navigated_in_place() {
    let window = WindowHandle::new(0x100).expect("handle");
    let old = vec![
        live_tab(
            window,
            0,
            r"C:\Windows",
            Some("System"),
            Some(TabColor::Red),
        ),
        live_tab(window, 1, r"C:\Users", Some("Home"), None),
    ];
    let mut fresh = vec![
        live_tab(window, 0, r"C:\Windows", None, None),
        live_tab(window, 1, r"C:\Users\Ivan\Downloads", None, None),
    ];
    let mut pending = Vec::new();

    reconcile_live_labels(&old, &mut fresh, &mut pending);

    assert_eq!(fresh[0].label.alias.as_deref(), Some("System"));
    assert_eq!(fresh[0].label.color, Some(TabColor::Red));
    assert_eq!(fresh[1].label.alias.as_deref(), Some("Home"));
}

#[test]
fn live_labels_match_pending_records_by_location_case_insensitively() {
    let window = WindowHandle::new(0x100).expect("handle");
    let mut fresh = vec![
        live_tab(window, 0, r"C:\Windows", None, None),
        live_tab(window, 1, r"C:\Users\Ivan\Projects", None, None),
    ];
    let mut pending = vec![
        TabAliasRecord::new(
            window,
            0,
            location(r"c:\users\ivan\projects"),
            None,
            Some(TabColor::Teal),
        )
        .expect("record"),
    ];

    reconcile_live_labels(&[], &mut fresh, &mut pending);

    assert_eq!(fresh[0].label.color, None);
    assert_eq!(fresh[1].label.color, Some(TabColor::Teal));
    assert!(fresh[1].label.alias.is_none());
    assert!(pending.is_empty());
}
