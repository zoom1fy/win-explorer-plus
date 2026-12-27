//! Dialog DIP metrics and geometry.

pub(super) const WIDTH: f32 = 460.0;
pub(super) const PADDING: f32 = 24.0;
pub(super) const MESSAGE_TOP: f32 = 70.0;
pub(super) const MESSAGE_WIDTH: f32 = WIDTH - PADDING * 2.0;
pub(super) const BUTTON_WIDTH: f32 = 104.0;
pub(super) const BUTTON_HEIGHT: f32 = 36.0;
pub(super) const BUTTON_GAP: f32 = 10.0;
pub(super) const CLOSE_RECT: RectF = RectF {
    x: WIDTH - PADDING - 32.0,
    y: 16.0,
    w: 32.0,
    h: 32.0,
};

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

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct DialogLayout {
    pub(super) width: f32,
    pub(super) height: f32,
    pub(super) message_height: f32,
    pub(super) primary: RectF,
    pub(super) secondary: Option<RectF>,
}

impl DialogLayout {
    pub(super) fn for_message(message_height: f32, has_secondary: bool) -> Self {
        let message_height = message_height.ceil().max(18.0);
        let buttons_top = MESSAGE_TOP + message_height + 22.0;
        let height = buttons_top + BUTTON_HEIGHT + 24.0;
        let primary = RectF {
            x: WIDTH - PADDING - BUTTON_WIDTH,
            y: buttons_top,
            w: BUTTON_WIDTH,
            h: BUTTON_HEIGHT,
        };
        let secondary = has_secondary.then_some(RectF {
            x: primary.x - BUTTON_GAP - BUTTON_WIDTH,
            y: buttons_top,
            w: BUTTON_WIDTH,
            h: BUTTON_HEIGHT,
        });
        Self {
            width: WIDTH,
            height,
            message_height,
            primary,
            secondary,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn layout_grows_with_wrapped_message_and_places_buttons() {
        let short = DialogLayout::for_message(18.0, true);
        let tall = DialogLayout::for_message(72.0, true);
        assert!(short.secondary.is_some());
        assert!(tall.height > short.height);
        assert_eq!(short.primary.x + short.primary.w, WIDTH - PADDING);
        let secondary = short.secondary.expect("secondary");
        assert_eq!(secondary.x + secondary.w + BUTTON_GAP, short.primary.x);
        let alert = DialogLayout::for_message(18.0, false);
        assert!(alert.secondary.is_none());
    }
}
