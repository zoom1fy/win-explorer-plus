//! Settings focus model and DIP-aware hit testing.

use super::layout::{
    AUTOSAVE_Y, AUTOSTART_Y, BUTTON_H, BUTTON_W, BUTTON_Y, CARD_H, CARD_W, CARD_X, CLOSE_RECT,
    HISTORY_Y, INFO_RECT, INTERVAL_Y, PROMPT_RESTORE_Y, RectF, START_MINIMIZED_Y, WIDTH, back_rect,
    data_copy_rect, data_open_rect, hotkey_rect, repo_button_rect, stepper_rects,
    update_button_rect,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Focus {
    Autostart,
    StartMinimized,
    PromptRestore,
    Hotkey,
    Autosave,
    AutosaveInterval,
    HistoryLimit,
    DataOpen,
    DataCopy,
    Save,
    Cancel,
    Info,
    Update,
    Repo,
    Back,
}

impl Focus {
    pub(super) fn next(self, backwards: bool, about: bool) -> Self {
        const SETTINGS: [Focus; 12] = [
            Focus::Autostart,
            Focus::StartMinimized,
            Focus::PromptRestore,
            Focus::Hotkey,
            Focus::Autosave,
            Focus::AutosaveInterval,
            Focus::HistoryLimit,
            Focus::DataOpen,
            Focus::DataCopy,
            Focus::Save,
            Focus::Cancel,
            Focus::Info,
        ];
        const ABOUT: [Focus; 4] = [Focus::Info, Focus::Update, Focus::Repo, Focus::Back];
        let order: &[Focus] = if about { &ABOUT } else { &SETTINGS };
        let index = order.iter().position(|item| *item == self).unwrap_or(0);
        let step = if backwards { order.len() - 1 } else { 1 };
        order[(index + step) % order.len()]
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Hit {
    Autostart,
    StartMinimized,
    PromptRestore,
    Hotkey,
    Autosave,
    IntervalDecrease,
    IntervalIncrease,
    HistoryDecrease,
    HistoryIncrease,
    DataOpen,
    DataCopy,
    Save,
    Cancel,
    Close,
    Info,
    Update,
    Repo,
    Back,
}

pub(super) fn hit_test(x: i32, y: i32, scale: f32, about: bool) -> Option<Hit> {
    let scale = scale.max(0.5);
    let px = x as f32 / scale;
    let py = y as f32 / scale;
    if INFO_RECT.contains(px, py) {
        return Some(Hit::Info);
    }
    if CLOSE_RECT.contains(px, py) {
        return Some(Hit::Close);
    }
    if about {
        if update_button_rect().contains(px, py) {
            return Some(Hit::Update);
        }
        if repo_button_rect().contains(px, py) {
            return Some(Hit::Repo);
        }
        if back_rect().contains(px, py) {
            return Some(Hit::Back);
        }
        return None;
    }
    if (RectF {
        x: CARD_X,
        y: AUTOSTART_Y,
        w: CARD_W,
        h: CARD_H,
    })
    .contains(px, py)
    {
        return Some(Hit::Autostart);
    }
    if (RectF {
        x: CARD_X,
        y: START_MINIMIZED_Y,
        w: CARD_W,
        h: CARD_H,
    })
    .contains(px, py)
    {
        return Some(Hit::StartMinimized);
    }
    if (RectF {
        x: CARD_X,
        y: PROMPT_RESTORE_Y,
        w: CARD_W,
        h: CARD_H,
    })
    .contains(px, py)
    {
        return Some(Hit::PromptRestore);
    }
    if hotkey_rect().contains(px, py) {
        return Some(Hit::Hotkey);
    }
    if (RectF {
        x: CARD_X,
        y: AUTOSAVE_Y,
        w: CARD_W,
        h: CARD_H,
    })
    .contains(px, py)
    {
        return Some(Hit::Autosave);
    }
    let (interval_minus, _, interval_plus) = stepper_rects(INTERVAL_Y);
    if interval_minus.contains(px, py) {
        return Some(Hit::IntervalDecrease);
    }
    if interval_plus.contains(px, py) {
        return Some(Hit::IntervalIncrease);
    }
    let (history_minus, _, history_plus) = stepper_rects(HISTORY_Y);
    if history_minus.contains(px, py) {
        return Some(Hit::HistoryDecrease);
    }
    if history_plus.contains(px, py) {
        return Some(Hit::HistoryIncrease);
    }
    if data_open_rect().contains(px, py) {
        return Some(Hit::DataOpen);
    }
    if data_copy_rect().contains(px, py) {
        return Some(Hit::DataCopy);
    }
    let cancel = RectF {
        x: WIDTH - 24.0 - BUTTON_W * 2.0 - 10.0,
        y: BUTTON_Y,
        w: BUTTON_W,
        h: BUTTON_H,
    };
    if cancel.contains(px, py) {
        return Some(Hit::Cancel);
    }
    let save = RectF {
        x: WIDTH - 24.0 - BUTTON_W,
        y: BUTTON_Y,
        w: BUTTON_W,
        h: BUTTON_H,
    };
    if save.contains(px, py) {
        return Some(Hit::Save);
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn focus_cycles_through_controls_in_both_directions() {
        let mut focus = Focus::Autostart;
        for expected in [
            Focus::StartMinimized,
            Focus::PromptRestore,
            Focus::Hotkey,
            Focus::Autosave,
            Focus::AutosaveInterval,
            Focus::HistoryLimit,
            Focus::DataOpen,
            Focus::DataCopy,
            Focus::Save,
            Focus::Cancel,
            Focus::Info,
            Focus::Autostart,
        ] {
            focus = focus.next(false, false);
            assert_eq!(focus, expected);
        }
        for expected in [
            Focus::Info,
            Focus::Cancel,
            Focus::Save,
            Focus::DataCopy,
            Focus::DataOpen,
            Focus::HistoryLimit,
            Focus::AutosaveInterval,
            Focus::Autosave,
            Focus::Hotkey,
            Focus::PromptRestore,
            Focus::StartMinimized,
            Focus::Autostart,
        ] {
            focus = focus.next(true, false);
            assert_eq!(focus, expected);
        }
    }

    #[test]
    fn about_focus_cycles_between_info_update_repository_and_back() {
        let focus = Focus::Info;
        assert_eq!(focus.next(false, true), Focus::Update);
        assert_eq!(Focus::Update.next(false, true), Focus::Repo);
        assert_eq!(Focus::Repo.next(false, true), Focus::Back);
        assert_eq!(Focus::Back.next(false, true), Focus::Info);
        assert_eq!(Focus::Info.next(true, true), Focus::Back);
    }

    #[test]
    fn hit_test_matches_cards_buttons_and_close_across_dpi_scales() {
        for scale in [1.0_f32, 1.25, 1.5, 2.0] {
            let at = |x: f32, y: f32| {
                hit_test(
                    (x * scale).round() as i32,
                    (y * scale).round() as i32,
                    scale,
                    false,
                )
            };
            assert_eq!(at(100.0, 120.0), Some(Hit::Autostart));
            assert_eq!(at(100.0, 190.0), Some(Hit::StartMinimized));
            assert_eq!(at(100.0, 260.0), Some(Hit::PromptRestore));
            assert_eq!(at(100.0, 308.0), Some(Hit::Hotkey));
            assert_eq!(at(100.0, 360.0), Some(Hit::Autosave));
            assert_eq!(at(100.0, 420.0), None);
            let (interval_minus, _, interval_plus) = stepper_rects(INTERVAL_Y);
            assert_eq!(
                at(
                    interval_minus.x + interval_minus.w / 2.0,
                    interval_minus.y + interval_minus.h / 2.0
                ),
                Some(Hit::IntervalDecrease)
            );
            assert_eq!(
                at(
                    interval_plus.x + interval_plus.w / 2.0,
                    interval_plus.y + interval_plus.h / 2.0
                ),
                Some(Hit::IntervalIncrease)
            );
            let (history_minus, _, history_plus) = stepper_rects(HISTORY_Y);
            assert_eq!(
                at(
                    history_minus.x + history_minus.w / 2.0,
                    history_minus.y + history_minus.h / 2.0
                ),
                Some(Hit::HistoryDecrease)
            );
            assert_eq!(
                at(
                    history_plus.x + history_plus.w / 2.0,
                    history_plus.y + history_plus.h / 2.0
                ),
                Some(Hit::HistoryIncrease)
            );
            assert_eq!(at(400.0, 586.0), None);
            assert_eq!(at(102.0, 586.0), Some(Hit::DataOpen));
            assert_eq!(at(228.0, 586.0), Some(Hit::DataCopy));
            assert_eq!(at(168.0, 586.0), None);
            assert_eq!(at(362.0, 642.0), Some(Hit::Cancel));
            assert_eq!(at(468.0, 642.0), Some(Hit::Save));
            assert_eq!(at(464.0, 34.0), Some(Hit::Info));
            assert_eq!(at(504.0, 34.0), Some(Hit::Close));
            assert_eq!(at(10.0, 10.0), None);
        }
    }

    #[test]
    fn hit_test_in_about_view_uses_about_controls_only() {
        for scale in [1.0_f32, 1.5, 2.0] {
            let at = |x: f32, y: f32| {
                hit_test(
                    (x * scale).round() as i32,
                    (y * scale).round() as i32,
                    scale,
                    true,
                )
            };
            assert_eq!(at(464.0, 34.0), Some(Hit::Info));
            assert_eq!(at(504.0, 34.0), Some(Hit::Close));
            assert_eq!(at(400.0, 265.0), Some(Hit::Repo));
            let update_button = update_button_rect();
            assert_eq!(
                at(
                    update_button.x + update_button.w / 2.0,
                    update_button.y + update_button.h / 2.0
                ),
                Some(Hit::Update)
            );
            assert_eq!(at(420.0, 642.0), Some(Hit::Back));
            assert_eq!(at(340.0, 642.0), None);
            assert_eq!(at(168.0, 586.0), None);
            assert_eq!(at(100.0, 120.0), None);
            assert_eq!(at(100.0, 190.0), None);
            assert_eq!(at(100.0, 260.0), None);
            assert_eq!(at(100.0, 308.0), None);
            assert_eq!(at(100.0, 360.0), None);
            let (interval_minus, _, _) = stepper_rects(INTERVAL_Y);
            assert_eq!(
                at(
                    interval_minus.x + interval_minus.w / 2.0,
                    interval_minus.y + interval_minus.h / 2.0
                ),
                None
            );
        }
    }
}
