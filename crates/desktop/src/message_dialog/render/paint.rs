//! Dialog painting helpers.

use windows::Win32::Graphics::Direct2D::Common::D2D_RECT_F;
use windows::Win32::Graphics::Direct2D::ID2D1HwndRenderTarget;

use super::super::DialogKind;
use super::super::hit_test::{Focus, Hit};
use super::super::layout::{CLOSE_RECT, MESSAGE_TOP, PADDING, WIDTH};
use super::super::state::DialogState;
use super::theme::{
    Theme, draw_glyph, draw_text, fill_round, rect_from, rgba, scaled_rect, set_brush_color,
    stroke_round,
};
use super::{Brushes, Formats};

const GLYPH_CLOSE: char = '\u{E8BB}';

impl DialogState {
    pub(super) fn draw(
        &self,
        target: &ID2D1HwndRenderTarget,
        formats: &Formats,
        brushes: &Brushes,
        theme: &Theme,
        width: f32,
        height: f32,
    ) -> windows::core::Result<()> {
        self.draw_border(target, brushes, theme, width, height);
        self.draw_badge(target, formats, brushes, theme);
        self.draw_title(target, formats, brushes, theme, width);
        self.draw_close_button(target, formats, brushes, theme);
        self.draw_message(target, formats, brushes, theme);
        self.draw_buttons(target, formats, brushes, theme);
        Ok(())
    }

    fn draw_border(
        &self,
        target: &ID2D1HwndRenderTarget,
        brushes: &Brushes,
        theme: &Theme,
        width: f32,
        height: f32,
    ) {
        let scale = self.scale;
        stroke_round(
            target,
            &brushes.shape,
            super::super::layout::RectF {
                x: 0.5,
                y: 0.5,
                w: width - 1.0,
                h: height - 1.0,
            },
            10.0 * scale,
            rgba(theme.text.r, theme.text.g, theme.text.b, 0.12),
            1.0,
        );
    }

    fn draw_badge(
        &self,
        target: &ID2D1HwndRenderTarget,
        formats: &Formats,
        brushes: &Brushes,
        theme: &Theme,
    ) {
        let scale = self.scale;
        let danger = matches!(self.kind, DialogKind::Destructive | DialogKind::Error);
        let badge_fill = if danger { theme.danger } else { theme.accent };
        let badge = super::super::layout::RectF {
            x: PADDING * scale,
            y: 20.0 * scale,
            w: 34.0 * scale,
            h: 34.0 * scale,
        };
        fill_round(target, &brushes.shape, badge, 9.0 * scale, badge_fill, 1.0);
        set_brush_color(&brushes.text, theme.on_accent);
        draw_text(
            target,
            if self.kind == DialogKind::Confirm {
                "?"
            } else {
                "!"
            },
            &formats.badge,
            &rect_from(badge),
            &brushes.text,
        );
    }

    fn draw_title(
        &self,
        target: &ID2D1HwndRenderTarget,
        formats: &Formats,
        brushes: &Brushes,
        theme: &Theme,
        width: f32,
    ) {
        let scale = self.scale;
        set_brush_color(&brushes.text, theme.text);
        draw_text(
            target,
            &self.title,
            &formats.title,
            &D2D_RECT_F {
                left: 70.0 * scale,
                top: 21.0 * scale,
                right: width - 64.0 * scale,
                bottom: 50.0 * scale,
            },
            &brushes.text,
        );
    }

    fn draw_close_button(
        &self,
        target: &ID2D1HwndRenderTarget,
        formats: &Formats,
        brushes: &Brushes,
        theme: &Theme,
    ) {
        let scale = self.scale;
        let close = scaled_rect(CLOSE_RECT, scale);
        if self.hover == Some(Hit::Close) {
            fill_round(
                target,
                &brushes.shape,
                close,
                7.0 * scale,
                theme.close_hover,
                1.0,
            );
        }
        set_brush_color(&brushes.text, theme.secondary);
        draw_glyph(
            target,
            GLYPH_CLOSE,
            &formats.icon,
            &rect_from(close),
            &brushes.text,
        );
    }

    fn draw_message(
        &self,
        target: &ID2D1HwndRenderTarget,
        formats: &Formats,
        brushes: &Brushes,
        theme: &Theme,
    ) {
        let scale = self.scale;
        set_brush_color(&brushes.text, theme.secondary);
        draw_text(
            target,
            &self.message,
            &formats.message,
            &D2D_RECT_F {
                left: PADDING * scale,
                top: MESSAGE_TOP * scale,
                right: (WIDTH - PADDING) * scale,
                bottom: (MESSAGE_TOP + self.layout.message_height) * scale,
            },
            &brushes.text,
        );
    }

    fn draw_buttons(
        &self,
        target: &ID2D1HwndRenderTarget,
        formats: &Formats,
        brushes: &Brushes,
        theme: &Theme,
    ) {
        let scale = self.scale;
        let primary_fill = if self.kind == DialogKind::Destructive {
            theme.danger
        } else {
            theme.accent
        };
        let primary_hover = if self.kind == DialogKind::Destructive {
            theme.danger_hover
        } else {
            theme.accent_hover
        };
        let primary = scaled_rect(self.layout.primary, scale);
        let primary_hovered = self.hover == Some(Hit::Primary) || self.focus == Focus::Primary;
        fill_round(
            target,
            &brushes.shape,
            primary,
            8.0 * scale,
            if primary_hovered {
                primary_hover
            } else {
                primary_fill
            },
            1.0,
        );
        if self.focus == Focus::Primary {
            stroke_round(
                target,
                &brushes.shape,
                primary,
                8.0 * scale,
                theme.on_accent,
                1.5,
            );
        }
        set_brush_color(&brushes.text, theme.on_accent);
        draw_text(
            target,
            &self.confirm_label,
            &formats.button,
            &rect_from(primary),
            &brushes.text,
        );

        if let (Some(rect), Some(label)) = (self.layout.secondary, self.cancel_label.as_deref()) {
            let secondary = scaled_rect(rect, scale);
            let hovered = self.hover == Some(Hit::Secondary) || self.focus == Focus::Secondary;
            fill_round(
                target,
                &brushes.shape,
                secondary,
                8.0 * scale,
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
                secondary,
                8.0 * scale,
                if self.focus == Focus::Secondary {
                    theme.accent
                } else {
                    theme.border
                },
                if self.focus == Focus::Secondary {
                    1.5
                } else {
                    1.0
                },
            );
            set_brush_color(&brushes.text, theme.text);
            draw_text(
                target,
                label,
                &formats.button,
                &rect_from(secondary),
                &brushes.text,
            );
        }
    }
}
