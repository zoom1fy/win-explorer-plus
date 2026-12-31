//! Reusable settings cards and button painting helpers.

use windows::Win32::Graphics::Direct2D::Common::D2D_RECT_F;
use windows::Win32::Graphics::Direct2D::ID2D1HwndRenderTarget;

use super::super::hit_test::{Focus, Hit};
use super::super::layout::{CARD_W, CARD_X, RectF, VALUE_ROW_H, scaled_rect, stepper_rects};
use super::super::render::{
    Brushes, Formats, Theme, draw_text, fill_round, rect_from, set_brush_color, stroke_round,
};
use super::super::state::SettingsWindow;

impl SettingsWindow {
    #[allow(clippy::too_many_arguments)]
    pub(super) fn draw_section(
        &self,
        target: &ID2D1HwndRenderTarget,
        formats: &Formats,
        brushes: &Brushes,
        theme: &Theme,
        label: &str,
        top: f32,
    ) {
        set_brush_color(&brushes.text, theme.hint);
        draw_text(
            target,
            label,
            &formats.section,
            &D2D_RECT_F {
                left: CARD_X * self.scale,
                top,
                right: (CARD_X + CARD_W) * self.scale,
                bottom: top + 18.0 * self.scale,
            },
            &brushes.text,
        );
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn draw_toggle_card(
        &self,
        target: &ID2D1HwndRenderTarget,
        formats: &Formats,
        brushes: &Brushes,
        theme: &Theme,
        rect: RectF,
        hit: Hit,
        focus: Focus,
        title: &str,
        description: &str,
        enabled: bool,
    ) {
        let scale = self.scale;
        let hovered = self.hover == Some(hit);
        let focused = self.focus == focus;
        let fill = if hovered {
            theme.card_hover
        } else {
            theme.card
        };
        fill_round(target, &brushes.shape, rect, 10.0 * scale, fill, 1.0);
        stroke_round(
            target,
            &brushes.shape,
            rect,
            10.0 * scale,
            if focused { theme.accent } else { theme.border },
            if focused { 1.5 } else { 1.0 },
        );

        set_brush_color(&brushes.text, theme.text);
        draw_text(
            target,
            title,
            &formats.card_title,
            &D2D_RECT_F {
                left: rect.x + 16.0 * scale,
                top: rect.y + 8.0 * scale,
                right: rect.x + rect.w - 76.0 * scale,
                bottom: rect.y + 30.0 * scale,
            },
            &brushes.text,
        );
        set_brush_color(&brushes.text, theme.secondary);
        draw_text(
            target,
            description,
            &formats.card_desc,
            &D2D_RECT_F {
                left: rect.x + 16.0 * scale,
                top: rect.y + 30.0 * scale,
                right: rect.x + rect.w - 76.0 * scale,
                bottom: rect.y + 54.0 * scale,
            },
            &brushes.text,
        );

        // Toggle switch.
        let switch_w = 44.0 * scale;
        let switch_h = 24.0 * scale;
        let switch = RectF {
            x: rect.x + rect.w - 16.0 * scale - switch_w,
            y: rect.y + (rect.h - switch_h) / 2.0,
            w: switch_w,
            h: switch_h,
        };
        fill_round(
            target,
            &brushes.shape,
            switch,
            switch_h / 2.0,
            if enabled {
                theme.accent
            } else {
                theme.toggle_off
            },
            1.0,
        );
        let knob_size = 18.0 * scale;
        let knob_x = if enabled {
            switch.x + switch.w - knob_size - 3.0 * scale
        } else {
            switch.x + 3.0 * scale
        };
        let knob = RectF {
            x: knob_x,
            y: switch.y + (switch.h - knob_size) / 2.0,
            w: knob_size,
            h: knob_size,
        };
        fill_round(
            target,
            &brushes.shape,
            knob,
            knob_size / 2.0,
            if enabled {
                theme.on_accent
            } else {
                theme.knob_off
            },
            1.0,
        );
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn draw_value_row(
        &self,
        target: &ID2D1HwndRenderTarget,
        formats: &Formats,
        brushes: &Brushes,
        theme: &Theme,
        row_y: f32,
        title: &str,
        description: &str,
        value: &str,
        hit_decrease: Hit,
        hit_increase: Hit,
        focus: Focus,
    ) {
        let scale = self.scale;
        let row = RectF {
            x: CARD_X * scale,
            y: row_y * scale,
            w: CARD_W * scale,
            h: VALUE_ROW_H * scale,
        };
        let focused = self.focus == focus;
        let hovered = self.hover == Some(hit_decrease) || self.hover == Some(hit_increase);
        fill_round(
            target,
            &brushes.shape,
            row,
            10.0 * scale,
            if focused || hovered {
                theme.card_hover
            } else {
                theme.card
            },
            1.0,
        );
        stroke_round(
            target,
            &brushes.shape,
            row,
            10.0 * scale,
            if focused { theme.accent } else { theme.border },
            if focused { 1.5 } else { 1.0 },
        );

        let label_right = (CARD_X + CARD_W - 168.0) * scale;
        set_brush_color(&brushes.text, theme.text);
        draw_text(
            target,
            title,
            &formats.card_title,
            &D2D_RECT_F {
                left: (CARD_X + 16.0) * scale,
                top: (row_y + 4.0) * scale,
                right: label_right,
                bottom: (row_y + 23.0) * scale,
            },
            &brushes.text,
        );
        set_brush_color(&brushes.text, theme.secondary);
        draw_text(
            target,
            description,
            &formats.card_desc,
            &D2D_RECT_F {
                left: (CARD_X + 16.0) * scale,
                top: (row_y + 23.0) * scale,
                right: label_right,
                bottom: (row_y + 42.0) * scale,
            },
            &brushes.text,
        );

        let (decrease, value_rect, increase) = stepper_rects(row_y);
        self.draw_stepper_button(
            target,
            formats,
            brushes,
            theme,
            scaled_rect(decrease, scale),
            "-",
            hit_decrease,
        );
        self.draw_stepper_button(
            target,
            formats,
            brushes,
            theme,
            scaled_rect(increase, scale),
            "+",
            hit_increase,
        );
        set_brush_color(&brushes.text, theme.text);
        draw_text(
            target,
            value,
            &formats.button,
            &rect_from(scaled_rect(value_rect, scale)),
            &brushes.text,
        );
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn draw_stepper_button(
        &self,
        target: &ID2D1HwndRenderTarget,
        formats: &Formats,
        brushes: &Brushes,
        theme: &Theme,
        rect: RectF,
        symbol: &str,
        hit: Hit,
    ) {
        let hovered = self.hover == Some(hit);
        fill_round(
            target,
            &brushes.shape,
            rect,
            6.0 * self.scale,
            if hovered {
                theme.button_secondary_hover
            } else {
                theme.button_secondary
            },
            1.0,
        );
        stroke_round(
            target,
            &brushes.shape,
            rect,
            6.0 * self.scale,
            theme.border,
            1.0,
        );
        set_brush_color(&brushes.text, theme.text);
        draw_text(
            target,
            symbol,
            &formats.button,
            &rect_from(rect),
            &brushes.text,
        );
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn draw_secondary_button(
        &self,
        target: &ID2D1HwndRenderTarget,
        formats: &Formats,
        brushes: &Brushes,
        theme: &Theme,
        rect: RectF,
        label: &str,
        hit: Hit,
        focus: Focus,
    ) {
        let scale = self.scale;
        let focused = self.focus == focus;
        let fill = if self.hover == Some(hit) || focused {
            theme.button_secondary_hover
        } else {
            theme.button_secondary
        };
        fill_round(target, &brushes.shape, rect, 8.0 * scale, fill, 1.0);
        stroke_round(
            target,
            &brushes.shape,
            rect,
            8.0 * scale,
            if focused { theme.accent } else { theme.border },
            if focused { 1.5 } else { 1.0 },
        );
        set_brush_color(&brushes.text, theme.text);
        draw_text(
            target,
            label,
            &formats.button,
            &rect_from(rect),
            &brushes.text,
        );
    }
}
