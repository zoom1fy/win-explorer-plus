use super::*;

fn tab(index: u32, title: &str, location: &str) -> TabEntry {
    TabEntry {
        window: WindowHandle::new(0x100).expect("handle"),
        tab_index: index,
        title: title.to_owned(),
        location: Location::parse(location).expect("location"),
        alias: None,
        color: None,
        active: index == 0,
    }
}

fn aliased(mut entry: TabEntry, alias: &str) -> TabEntry {
    entry.alias = Some(alias.to_owned());
    entry
}

fn colored(mut entry: TabEntry, color: TabColor) -> TabEntry {
    entry.color = Some(color);
    entry
}

fn record(
    window: WindowHandle,
    index: u32,
    location: &str,
    alias: Option<&str>,
    color: Option<TabColor>,
) -> TabAliasRecord {
    TabAliasRecord::new(
        window,
        index,
        Location::parse(location).expect("location"),
        alias,
        color,
    )
    .expect("record")
}

#[test]
fn removes_tab_and_shifts_later_indices_in_the_same_window() {
    let window = WindowHandle::new(0x100).expect("handle");
    let other = WindowHandle::new(0x200).expect("handle");
    let mut other_tab = tab(0, "Other", r"D:\Other");
    other_tab.window = other;
    let cache = Mutex::new(TabCache {
        tabs: vec![
            colored(aliased(tab(0, "A", r"C:\A"), "First"), TabColor::Red),
            tab(1, "B", r"C:\B"),
            aliased(tab(2, "C", r"C:\C"), "Third"),
            other_tab,
        ],
        pending_aliases: Vec::new(),
        revision: 0,
        ..TabCache::default()
    });

    remove_tab(&cache, window, 1);

    let guard = cache.lock().expect("lock");
    type SummaryRow<'a> = (
        WindowHandle,
        u32,
        &'a str,
        Option<&'a str>,
        Option<TabColor>,
    );
    let summary: Vec<SummaryRow<'_>> = guard
        .tabs
        .iter()
        .map(|entry| {
            (
                entry.window,
                entry.tab_index,
                entry.title.as_str(),
                entry.alias.as_deref(),
                entry.color,
            )
        })
        .collect();
    assert_eq!(
        summary,
        vec![
            (window, 0, "A", Some("First"), Some(TabColor::Red)),
            (window, 1, "C", Some("Third"), None),
            (other, 0, "Other", None, None),
        ]
    );
    assert_eq!(guard.revision(), 1);
}

#[test]
fn merge_aliases_reconciles_changed_tabs_and_applies_pending_records() {
    let window = WindowHandle::new(0x100).expect("handle");
    let absent = WindowHandle::new(0x900).expect("handle");
    let old = vec![
        colored(
            aliased(tab(0, "Windows", r"C:\Windows"), "System"),
            TabColor::Blue,
        ),
        tab(1, "Users", r"C:\Users"),
        aliased(tab(2, "Projects", r"D:\Projects"), "Code"),
    ];
    let mut fresh = vec![
        tab(0, "Windows", r"C:\Windows"),
        tab(1, "Music", r"E:\Music"),
        tab(2, "Projects", r"D:\Projects"),
    ];
    let mut pending = vec![
        record(
            window,
            1,
            r"E:\Music",
            Some("Tunes"),
            Some(TabColor::Orange),
        ),
        record(absent, 0, r"D:\Other", Some("Later"), None),
    ];

    merge_aliases(&old, &mut fresh, &mut pending);

    assert_eq!(fresh[0].alias.as_deref(), Some("System"));
    assert_eq!(fresh[0].color, Some(TabColor::Blue));
    assert_eq!(fresh[1].alias.as_deref(), Some("Tunes"));
    assert_eq!(fresh[1].color, Some(TabColor::Orange));
    assert_eq!(fresh[2].alias.as_deref(), Some("Code"));
    assert_eq!(pending.len(), 1);
    assert_eq!(pending[0].window, absent);
}

#[test]
fn alias_follows_a_tab_that_navigated_in_place() {
    let old = vec![
        colored(
            aliased(tab(0, "Windows", r"C:\Windows"), "System"),
            TabColor::Red,
        ),
        aliased(tab(1, "Users", r"C:\Users"), "Home"),
    ];
    let mut fresh = vec![
        tab(0, "Windows", r"C:\Windows"),
        tab(1, "Downloads", r"C:\Users\Ivan\Downloads"),
    ];
    let mut pending = Vec::new();

    merge_aliases(&old, &mut fresh, &mut pending);

    assert_eq!(fresh[0].alias.as_deref(), Some("System"));
    assert_eq!(fresh[0].color, Some(TabColor::Red));
    assert_eq!(fresh[1].alias.as_deref(), Some("Home"));
}

#[test]
fn persisted_aliases_match_current_tabs_by_window_and_location() {
    let window = WindowHandle::new(0x100).expect("handle");
    let mut fresh = vec![
        tab(0, "Windows", r"C:\Windows"),
        tab(1, "Projects", r"C:\Users\Ivan\Projects"),
    ];
    let mut pending = vec![record(
        window,
        0,
        r"c:\users\ivan\projects",
        None,
        Some(TabColor::Teal),
    )];

    merge_aliases(&[], &mut fresh, &mut pending);

    assert_eq!(fresh[0].color, None);
    assert_eq!(fresh[1].color, Some(TabColor::Teal));
    assert!(fresh[1].alias.is_none());
    assert!(pending.is_empty());
}

#[test]
fn setting_alias_and_color_preserves_the_other_field() {
    let window = WindowHandle::new(0x100).expect("handle");
    let location = Location::parse(r"C:\A").expect("location");
    let cache = Mutex::new(TabCache {
        tabs: vec![tab(0, "A", r"C:\A")],
        pending_aliases: Vec::new(),
        revision: 0,
        ..TabCache::default()
    });

    assert!(set_tab_color(
        &cache,
        window,
        0,
        &location,
        Some(TabColor::Green)
    ));
    assert!(set_tab_alias(
        &cache,
        window,
        0,
        &location,
        Some("Alpha".to_owned())
    ));
    {
        let guard = cache.lock().expect("lock");
        assert_eq!(guard.tabs[0].alias.as_deref(), Some("Alpha"));
        assert_eq!(guard.tabs[0].color, Some(TabColor::Green));
        assert_eq!(guard.alias_records().len(), 1);
    }
    assert!(set_tab_alias(&cache, window, 0, &location, None));
    {
        let guard = cache.lock().expect("lock");
        assert_eq!(guard.tabs[0].alias, None);
        assert_eq!(guard.tabs[0].color, Some(TabColor::Green));
        assert_eq!(guard.alias_records()[0].color, Some(TabColor::Green));
    }
    assert!(set_tab_color(&cache, window, 0, &location, None));
    {
        let guard = cache.lock().expect("lock");
        assert!(guard.alias_records().is_empty());
        assert_eq!(guard.revision(), 4);
    }
}

#[test]
fn alias_records_cover_only_cached_tabs_with_labels() {
    let window = WindowHandle::new(0x100).expect("handle");
    let cache = TabCache {
        tabs: vec![
            aliased(tab(0, "A", r"C:\A"), "Alpha"),
            tab(1, "B", r"C:\B"),
            colored(tab(2, "C", r"C:\C"), TabColor::Purple),
        ],
        pending_aliases: Vec::new(),
        revision: 0,
        ..TabCache::default()
    };
    let records = cache.alias_records();
    assert_eq!(records.len(), 2);
    assert_eq!(records[0].window, window);
    assert_eq!(records[0].index, 0);
    assert_eq!(records[0].alias.as_deref(), Some("Alpha"));
    assert_eq!(records[0].color, None);
    assert_eq!(records[1].index, 2);
    assert_eq!(records[1].alias, None);
    assert_eq!(records[1].color, Some(TabColor::Purple));
}

#[test]
fn labels_map_and_apply_snapshot_labels_work_by_slot_and_location() {
    let window = WindowHandle::new(0x100).expect("handle");
    let cache = TabCache {
        tabs: vec![
            aliased(colored(tab(0, "A", r"C:\A"), TabColor::Blue), "Alpha"),
            tab(1, "B", r"C:\B"),
        ],
        pending_aliases: Vec::new(),
        revision: 0,
        ..TabCache::default()
    };
    let labels = cache.labels();
    assert_eq!(labels.len(), 1);
    let slot = TabSlot { window, index: 0 };
    let location = Location::parse(r"C:\A").expect("location");
    let label = labels.get(slot, &location).expect("label");
    assert_eq!(label.alias.as_deref(), Some("Alpha"));
    assert_eq!(label.color, Some(TabColor::Blue));

    let index = Mutex::new(cache);
    let mut first = TabSnapshot::new(Location::parse(r"C:\A").expect("location"), "A");
    first.set_alias(Some("Restored")).expect("alias");
    first.set_color(Some(TabColor::Green));
    let second = TabSnapshot::new(Location::parse(r"C:\B").expect("location"), "B");
    apply_snapshot_labels(&index, window, &[first, second]);
    let guard = index.lock().expect("lock");
    assert_eq!(guard.tabs[0].alias.as_deref(), Some("Restored"));
    assert_eq!(guard.tabs[0].color, Some(TabColor::Green));
    assert_eq!(guard.tabs[1].alias, None);
    assert_eq!(guard.revision(), 1);
}

#[test]
fn cache_mutation_wakes_the_registered_overlay_window() {
    use windows::Win32::Foundation::{
        ERROR_CLASS_ALREADY_EXISTS, GetLastError, HINSTANCE, HWND, LPARAM, LRESULT, WPARAM,
    };
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DefWindowProcW, DestroyWindow, HWND_MESSAGE, MSG, PM_REMOVE, PeekMessageW,
        RegisterClassExW, WINDOW_EX_STYLE, WNDCLASS_STYLES, WNDCLASSEXW, WS_POPUP,
    };
    use windows::core::PCWSTR;

    unsafe extern "system" fn wake_proc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        // SAFETY: default handling for our message-only test window.
        unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
    }

    let class_name: Vec<u16> = "WxpTabCacheWakeTest\0".encode_utf16().collect();
    let title: Vec<u16> = "WinExplorer+ cache wake test\0".encode_utf16().collect();
    // SAFETY: a null module name requests this executable's module handle.
    let module = unsafe { GetModuleHandleW(PCWSTR::null()) }.expect("module handle");
    let hinstance = HINSTANCE(module.0);
    let wc = WNDCLASSEXW {
        cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
        style: WNDCLASS_STYLES(0),
        lpfnWndProc: Some(wake_proc),
        hInstance: hinstance,
        lpszClassName: PCWSTR(class_name.as_ptr()),
        ..Default::default()
    };
    // SAFETY: `wc` is fully initialized with cbSize and a valid class name.
    let atom = unsafe { RegisterClassExW(&wc) };
    assert!(atom != 0 || unsafe { GetLastError() } == ERROR_CLASS_ALREADY_EXISTS);
    // SAFETY: creates a hidden message-only window that is never shown.
    let hwnd = unsafe {
        CreateWindowExW(
            WINDOW_EX_STYLE(0),
            PCWSTR(class_name.as_ptr()),
            PCWSTR(title.as_ptr()),
            WS_POPUP,
            0,
            0,
            0,
            0,
            Some(HWND_MESSAGE),
            None,
            Some(hinstance),
            None,
        )
    }
    .expect("message-only window");

    let cache = Mutex::new(TabCache::default());
    cache.lock().expect("lock").set_overlay_wake(win::raw(hwnd));
    cache.lock().expect("lock").set_pending_aliases(Vec::new());

    let mut message = MSG::default();
    // SAFETY: `message` is a valid out pointer; peeks only this test window.
    let received = unsafe { PeekMessageW(&mut message, Some(hwnd), 0, 0, PM_REMOVE) };
    assert!(received.as_bool());
    assert_eq!(message.message, win::OVERLAY_WAKE_MESSAGE);
    assert_eq!(message.lParam, LPARAM(0));

    cache.lock().expect("lock").set_overlay_wake(0);
    cache.lock().expect("lock").set_pending_aliases(Vec::new());
    // SAFETY: `message` is a valid out pointer; peeks only this test window.
    assert!(!unsafe { PeekMessageW(&mut message, Some(hwnd), 0, 0, PM_REMOVE) }.as_bool());
    // SAFETY: destroys our own test window.
    let _ = unsafe { DestroyWindow(hwnd) };
}
