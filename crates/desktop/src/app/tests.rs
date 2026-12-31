use super::startup::should_prompt_restore;
use super::*;
use wxp_core::{Location, TabSnapshot};

fn session(captured_at: i64, windows: usize) -> SessionSnapshot {
    let window = WindowSnapshot::new(
        vec![TabSnapshot::new(
            Location::parse(r"C:\Windows").expect("location"),
            "Windows",
        )],
        0,
    )
    .expect("window");
    SessionSnapshot::new(SessionSource::Auto, vec![window; windows], captured_at).expect("snapshot")
}

#[test]
fn preset_brief_omits_window_count_for_single_window_presets() {
    let meta = |windows, tabs| PresetMeta {
        id: Uuid::new_v4(),
        name: "Work".to_owned(),
        windows,
        tabs,
        updated_at: 0,
    };

    assert_eq!(preset_brief(&meta(1, 5)), "5t");
    assert_eq!(preset_brief(&meta(2, 5)), "2w/5t");
}

#[test]
fn prompts_only_for_a_previous_boot() {
    let settings = Settings::default();
    let now = 10_000;
    let uptime = 1_000; // boot time = 9_000

    assert!(!should_prompt_restore(None, &settings, now, uptime));
    assert!(should_prompt_restore(
        Some(&session(8_000, 1)),
        &settings,
        now,
        uptime
    ));
    assert!(!should_prompt_restore(
        Some(&session(9_500, 1)),
        &settings,
        now,
        uptime
    ));
    assert!(!should_prompt_restore(
        Some(&session(9_000, 1)),
        &settings,
        now,
        uptime
    ));
}

#[test]
fn does_not_prompt_for_empty_session_or_disabled_setting() {
    let now = 10_000;
    let uptime = 1_000;
    let old_empty = session(8_000, 0);

    let mut settings = Settings::default();
    assert!(!should_prompt_restore(
        Some(&old_empty),
        &settings,
        now,
        uptime
    ));

    settings.startup.prompt_restore = false;
    assert!(!should_prompt_restore(
        Some(&session(8_000, 2)),
        &settings,
        now,
        uptime
    ));
}
