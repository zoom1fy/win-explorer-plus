//! Settings window chrome: border, header and footer.

use windows::Win32::Graphics::Direct2D::Common::D2D_RECT_F;
use windows::Win32::Graphics::Direct2D::{
    D2D1_BITMAP_INTERPOLATION_MODE_LINEAR, ID2D1HwndRenderTarget,
};

use super::super::hit_test::{Focus, Hit};
use super::super::layout::{BUTTON_H, BUTTON_Y, CLOSE_RECT, INFO_RECT, RectF, WIDTH, scaled_rect};
use super::super::render::{
    Brushes, Formats, GLYPH_CLOSE, GLYPH_INFO, Theme, draw_glyph, draw_text, fill_round, rect_from,
    rgba, set_brush_color, stroke_round,
};
use super::super::state::SettingsWindow;

impl SettingsWindow {
    pub(super) fn draw_outer_border(
        &self,
        target: &ID2D1HwndRenderTarget,
        brushes: &Brushes,
        theme: &Theme,
        width: f32,
        height: f32,
    ) {
        let scale = self.scale;
        let outer_radius = 10.0 * scale;
        // Outer window border.
        stroke_round(
            target,
            &brushes.shape,
            RectF {
                x: 0.5,
                y: 0.5,
                w: width - 1.0,
                h: height - 1.0,
            },
            outer_radius,
            rgba(theme.text.r, theme.text.g, theme.text.b, 0.12),
            1.0,
        );
    }

    pub(super) fn draw_header(
        &self,
        target: &ID2D1HwndRenderTarget,
        formats: &Formats,
        brushes: &Brushes,
        theme: &Theme,
        width: f32,
    ) {
        self.draw_logo(target, formats, brushes, theme);
        self.draw_title(target, formats, brushes, theme, width);
        self.draw_info_button(target, formats, brushes, theme);
        self.draw_close_button(target, formats, brushes, theme);
    }

    fn draw_logo(
        &self,
        target: &ID2D1HwndRenderTarget,
        formats: &Formats,
        brushes: &Brushes,
        theme: &Theme,
    ) {
        let scale = self.scale;
        // Header logo (falls back to the text badge if the icon is unavailable).
        if let Some((_, logo)) = &self.logo {
            let logo_rect = rect_from(RectF {
                x: 22.0 * scale,
                y: 20.0 * scale,
                w: 40.0 * scale,
                h: 40.0 * scale,
            });
            // SAFETY: the bitmap was created on this live render target and the
            // destination rect is valid for the current frame.
            unsafe {
                target.DrawBitmap(
                    logo,
                    Some(&logo_rect),
                    1.0,
                    D2D1_BITMAP_INTERPOLATION_MODE_LINEAR,
                    None,
                );
            }
        } else {
            let badge = RectF {
                x: 24.0 * scale,
                y: 22.0 * scale,
                w: 36.0 * scale,
                h: 36.0 * scale,
            };
            fill_round(
                target,
                &brushes.shape,
                badge,
                9.0 * scale,
                theme.accent,
                1.0,
            );
            set_brush_color(&brushes.text, theme.on_accent);
            draw_text(
                target,
                "W+",
                &formats.badge,
                &rect_from(badge),
                &brushes.text,
            );
        }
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
        // Title.
        set_brush_color(&brushes.text, theme.text);
        draw_text(
            target,
            "Settings",
            &formats.title,
            &D2D_RECT_F {
                left: 72.0 * scale,
                top: 20.0 * scale,
                right: width - 116.0 * scale,
                bottom: 56.0 * scale,
            },
            &brushes.text,
        );
    }

    fn draw_info_button(
        &self,
        target: &ID2D1HwndRenderTarget,
        formats: &Formats,
        brushes: &Brushes,
        theme: &Theme,
    ) {
        let scale = self.scale;
        // Header buttons: info (About) and close.
        let info = scaled_rect(INFO_RECT, scale);
        if self.show_about || self.hover == Some(Hit::Info) {
            fill_round(
                target,
                &brushes.shape,
                info,
                7.0 * scale,
                if self.show_about {
                    theme.card_hover
                } else {
                    theme.card
                },
                1.0,
            );
        }
        if self.focus == Focus::Info {
            stroke_round(target, &brushes.shape, info, 7.0 * scale, theme.accent, 1.5);
        }
        set_brush_color(
            &brushes.text,
            if self.show_about || self.hover == Some(Hit::Info) {
                theme.text
            } else {
                theme.secondary
            },
        );
        draw_glyph(
            target,
            GLYPH_INFO,
            &formats.info_icon,
            &rect_from(info),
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

    pub(super) fn draw_footer(
        &self,
        target: &ID2D1HwndRenderTarget,
        formats: &Formats,
        brushes: &Brushes,
        theme: &Theme,
    ) {
        let scale = self.scale;
        // Footer hint and buttons.
        set_brush_color(&brushes.text, theme.hint);
        draw_text(
            target,
            "Tab  Space  ←/→  Enter save  Esc cancel",
            &formats.hint,
            &D2D_RECT_F {
                left: 24.0 * scale,
                top: BUTTON_Y * scale,
                right: 310.0 * scale,
                bottom: (BUTTON_Y + BUTTON_H) * scale,
            },
            &brushes.text,
        );

        let cancel = RectF {
            x: (WIDTH - 24.0 - super::super::layout::BUTTON_W * 2.0 - 10.0) * scale,
            y: BUTTON_Y * scale,
            w: super::super::layout::BUTTON_W * scale,
            h: BUTTON_H * scale,
        };
        let save = RectF {
            x: (WIDTH - 24.0 - super::super::layout::BUTTON_W) * scale,
            y: BUTTON_Y * scale,
            w: super::super::layout::BUTTON_W * scale,
            h: BUTTON_H * scale,
        };
        self.draw_secondary_button(
            target,
            formats,
            brushes,
            theme,
            cancel,
            "Cancel",
            Hit::Cancel,
            Focus::Cancel,
        );

        let save_hover = self.hover == Some(Hit::Save) || self.focus == Focus::Save;
        let save_fill = if save_hover {
            theme.accent_hover
        } else {
            theme.accent
        };
        fill_round(target, &brushes.shape, save, 8.0 * scale, save_fill, 1.0);
        if self.focus == Focus::Save {
            stroke_round(
                target,
                &brushes.shape,
                save,
                8.0 * scale,
                theme.on_accent,
                1.5,
            );
        }
        set_brush_color(&brushes.text, theme.on_accent);
        draw_text(
            target,
            "Save",
            &formats.button,
            &rect_from(save),
            &brushes.text,
        );
    }
}
