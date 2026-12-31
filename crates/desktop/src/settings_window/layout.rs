//! Settings window DIP metrics and layout geometry.

pub(super) const WIDTH: f32 = 540.0;
pub(super) const HEIGHT: f32 = 680.0;
pub(super) const CARD_X: f32 = 24.0;
pub(super) const CARD_W: f32 = 492.0;
pub(super) const CARD_H: f32 = 60.0;
pub(super) const VALUE_ROW_H: f32 = 44.0;
pub(super) const STARTUP_SECTION_Y: f32 = 76.0;
pub(super) const SESSION_SECTION_Y: f32 = 340.0;
pub(super) const AUTOSTART_Y: f32 = 94.0;
pub(super) const START_MINIMIZED_Y: f32 = 158.0;
pub(super) const PROMPT_RESTORE_Y: f32 = 222.0;
pub(super) const HOTKEY_Y: f32 = 286.0;
pub(super) const AUTOSAVE_Y: f32 = 358.0;
pub(super) const INTERVAL_Y: f32 = 422.0;
pub(super) const HISTORY_Y: f32 = 470.0;
pub(super) const STEPPER_BUTTON: f32 = 28.0;
pub(super) const STEPPER_GAP: f32 = 6.0;
pub(super) const STEPPER_VALUE_W: f32 = 76.0;
pub(super) const HOTKEY_VALUE_W: f32 = 156.0;
pub(super) const HOTKEY_VALUE_H: f32 = 28.0;
pub(super) const DATA_Y: f32 = 520.0;
pub(super) const DATA_H: f32 = 88.0;
pub(super) const DATA_OPEN_X: f32 = CARD_X + 16.0;
pub(super) const DATA_OPEN_W: f32 = 124.0;
pub(super) const DATA_COPY_X: f32 = DATA_OPEN_X + DATA_OPEN_W + 8.0;
pub(super) const DATA_COPY_W: f32 = 112.0;
pub(super) const DATA_BUTTON_Y: f32 = DATA_Y + 52.0;
pub(super) const DATA_BUTTON_H: f32 = 28.0;
pub(super) const BUTTON_W: f32 = 96.0;
pub(super) const BUTTON_H: f32 = 36.0;
pub(super) const BUTTON_Y: f32 = 624.0;
pub(super) const INFO_RECT: RectF = RectF {
    x: 448.0,
    y: 18.0,
    w: 32.0,
    h: 32.0,
};
pub(super) const CLOSE_RECT: RectF = RectF {
    x: 488.0,
    y: 18.0,
    w: 32.0,
    h: 32.0,
};
pub(super) const ABOUT_CARD_Y: f32 = 102.0;
pub(super) const ABOUT_CARD_H: f32 = 92.0;
pub(super) const REPO_SECTION_Y: f32 = 208.0;
pub(super) const REPO_CARD_Y: f32 = 232.0;
pub(super) const REPO_CARD_H: f32 = 72.0;
pub(super) const REPO_BUTTON_W: f32 = 158.0;
pub(super) const REPO_BUTTON_H: f32 = 32.0;
pub(super) const UPDATE_SECTION_Y: f32 = 324.0;
pub(super) const UPDATE_CARD_Y: f32 = 348.0;
pub(super) const UPDATE_CARD_H: f32 = 72.0;
pub(super) const UPDATE_BUTTON_W: f32 = 158.0;
pub(super) const UPDATE_BUTTON_H: f32 = 32.0;
pub(super) const BACK_W: f32 = 142.0;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct RectF {
    pub(super) x: f32,
    pub(super) y: f32,
    pub(super) w: f32,
    pub(super) h: f32,
}

impl RectF {
    pub(super) fn contains(self, x: f32, y: f32) -> bool {
        x >= self.x && x < self.x + self.w && y >= self.y && y < self.y + self.h
    }
}

pub(super) fn hotkey_rect() -> RectF {
    RectF {
        x: CARD_X,
        y: HOTKEY_Y,
        w: CARD_W,
        h: VALUE_ROW_H,
    }
}

pub(super) fn hotkey_value_rect() -> RectF {
    RectF {
        x: CARD_X + CARD_W - 16.0 - HOTKEY_VALUE_W,
        y: HOTKEY_Y + (VALUE_ROW_H - HOTKEY_VALUE_H) / 2.0,
        w: HOTKEY_VALUE_W,
        h: HOTKEY_VALUE_H,
    }
}

pub(super) fn data_open_rect() -> RectF {
    RectF {
        x: DATA_OPEN_X,
        y: DATA_BUTTON_Y,
        w: DATA_OPEN_W,
        h: DATA_BUTTON_H,
    }
}

pub(super) fn data_copy_rect() -> RectF {
    RectF {
        x: DATA_COPY_X,
        y: DATA_BUTTON_Y,
        w: DATA_COPY_W,
        h: DATA_BUTTON_H,
    }
}

pub(super) fn repo_button_rect() -> RectF {
    RectF {
        x: CARD_X + CARD_W - 16.0 - REPO_BUTTON_W,
        y: REPO_CARD_Y + (REPO_CARD_H - REPO_BUTTON_H) / 2.0,
        w: REPO_BUTTON_W,
        h: REPO_BUTTON_H,
    }
}

pub(super) fn update_button_rect() -> RectF {
    RectF {
        x: CARD_X + CARD_W - 16.0 - UPDATE_BUTTON_W,
        y: UPDATE_CARD_Y + (UPDATE_CARD_H - UPDATE_BUTTON_H) / 2.0,
        w: UPDATE_BUTTON_W,
        h: UPDATE_BUTTON_H,
    }
}

pub(super) fn back_rect() -> RectF {
    RectF {
        x: WIDTH - 24.0 - BACK_W,
        y: BUTTON_Y,
        w: BACK_W,
        h: BUTTON_H,
    }
}

pub(super) fn stepper_rects(row_y: f32) -> (RectF, RectF, RectF) {
    let button_y = row_y + (VALUE_ROW_H - STEPPER_BUTTON) / 2.0;
    let plus_x = CARD_X + CARD_W - 16.0 - STEPPER_BUTTON;
    let value_x = plus_x - STEPPER_GAP - STEPPER_VALUE_W;
    let minus_x = value_x - STEPPER_GAP - STEPPER_BUTTON;
    (
        RectF {
            x: minus_x,
            y: button_y,
            w: STEPPER_BUTTON,
            h: STEPPER_BUTTON,
        },
        RectF {
            x: value_x,
            y: button_y,
            w: STEPPER_VALUE_W,
            h: STEPPER_BUTTON,
        },
        RectF {
            x: plus_x,
            y: button_y,
            w: STEPPER_BUTTON,
            h: STEPPER_BUTTON,
        },
    )
}

pub(super) fn scaled_rect(rect: RectF, scale: f32) -> RectF {
    RectF {
        x: rect.x * scale,
        y: rect.y * scale,
        w: rect.w * scale,
        h: rect.h * scale,
    }
}
