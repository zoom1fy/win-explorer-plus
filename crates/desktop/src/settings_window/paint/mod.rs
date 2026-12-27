//! Settings window Direct2D painting.

mod about;
mod cards;
mod chrome;

use windows::Win32::Graphics::Direct2D::ID2D1HwndRenderTarget;

use super::hit_test::{Focus, Hit};
use super::layout::{
    AUTOSAVE_Y, AUTOSTART_Y, CARD_H, CARD_W, CARD_X, DATA_H, DATA_Y, HISTORY_Y, INTERVAL_Y,
    PROMPT_RESTORE_Y, RectF, SESSION_SECTION_Y, START_MINIMIZED_Y, STARTUP_SECTION_Y,
    data_copy_rect, data_open_rect,
};
use super::render::{Brushes, Formats, Theme};
use super::state::{SettingsWindow, format_interval};

impl SettingsWindow {
    pub(super) fn draw(
        &self,
        target: &ID2D1HwndRenderTarget,
        formats: &Formats,
        brushes: &Brushes,
        theme: &Theme,
        width: f32,
        height: f32,
    ) -> windows::core::Result<()> {
        self.draw_outer_border(target, brushes, theme, width, height);
        self.draw_header(target, formats, brushes, theme, width);

        if self.show_about {
            self.draw_about(target, formats, brushes, theme);
            return Ok(());
        }

        self.draw_startup_section(target, formats, brushes, theme);
        self.draw_session_section(target, formats, brushes, theme);
        self.draw_data_card(target, formats, brushes, theme);
        self.draw_footer(target, formats, brushes, theme);
        Ok(())
    }

    fn draw_startup_section(
        &self,
        target: &ID2D1HwndRenderTarget,
        formats: &Formats,
        brushes: &Brushes,
        theme: &Theme,
    ) {
        let scale = self.scale;
        self.draw_section(
            target,
            formats,
            brushes,
            theme,
            "Startup",
            STARTUP_SECTION_Y * scale,
        );
        self.draw_toggle_card(
            target,
            formats,
            brushes,
            theme,
            RectF {
                x: CARD_X * scale,
                y: AUTOSTART_Y * scale,
                w: CARD_W * scale,
                h: CARD_H * scale,
            },
            Hit::Autostart,
            Focus::Autostart,
            "Start with Windows",
            "Launch WinExplorer+ in the tray when you sign in",
            self.autostart_enabled,
        );
        self.draw_toggle_card(
            target,
            formats,
            brushes,
            theme,
            RectF {
                x: CARD_X * scale,
                y: START_MINIMIZED_Y * scale,
                w: CARD_W * scale,
                h: CARD_H * scale,
            },
            Hit::StartMinimized,
            Focus::StartMinimized,
            "Start minimized",
            "Open in the tray without showing the settings window",
            self.start_minimized_enabled,
        );
        self.draw_toggle_card(
            target,
            formats,
            brushes,
            theme,
            RectF {
                x: CARD_X * scale,
                y: PROMPT_RESTORE_Y * scale,
                w: CARD_W * scale,
                h: CARD_H * scale,
            },
            Hit::PromptRestore,
            Focus::PromptRestore,
            "Restore prompt after restart",
            "Ask before reopening the previous session when Windows starts",
            self.prompt_restore_enabled,
        );
    }

    fn draw_session_section(
        &self,
        target: &ID2D1HwndRenderTarget,
        formats: &Formats,
        brushes: &Brushes,
        theme: &Theme,
    ) {
        let scale = self.scale;
        self.draw_section(
            target,
            formats,
            brushes,
            theme,
            "Session",
            SESSION_SECTION_Y * scale,
        );
        self.draw_toggle_card(
            target,
            formats,
            brushes,
            theme,
            RectF {
                x: CARD_X * scale,
                y: AUTOSAVE_Y * scale,
                w: CARD_W * scale,
                h: CARD_H * scale,
            },
            Hit::Autosave,
            Focus::Autosave,
            "Autosave session",
            "Remember open Explorer windows and tabs in the background",
            self.autosave_enabled,
        );
        let interval_value = format_interval(self.autosave_interval_ms);
        self.draw_value_row(
            target,
            formats,
            brushes,
            theme,
            INTERVAL_Y,
            "Autosave interval",
            "How often Explorer is polled (10 s - 5 min)",
            &interval_value,
            Hit::IntervalDecrease,
            Hit::IntervalIncrease,
            Focus::AutosaveInterval,
        );
        self.draw_value_row(
            target,
            formats,
            brushes,
            theme,
            HISTORY_Y,
            "Snapshot limit",
            "Old snapshots kept in sessions/ (1-20)",
            &self.history_limit.to_string(),
            Hit::HistoryDecrease,
            Hit::HistoryIncrease,
            Focus::HistoryLimit,
        );
    }

    fn draw_data_card(
        &self,
        target: &ID2D1HwndRenderTarget,
        formats: &Formats,
        brushes: &Brushes,
        theme: &Theme,
    ) {
        let scale = self.scale;
        let card_radius = 10.0 * scale;
        let data = RectF {
            x: CARD_X * scale,
            y: DATA_Y * scale,
            w: CARD_W * scale,
            h: DATA_H * scale,
        };
        super::render::fill_round(target, &brushes.shape, data, card_radius, theme.card, 1.0);
        super::render::stroke_round(target, &brushes.shape, data, card_radius, theme.border, 1.0);
        super::render::set_brush_color(&brushes.text, theme.text);
        super::render::draw_text(
            target,
            "Data folder",
            &formats.card_title,
            &windows::Win32::Graphics::Direct2D::Common::D2D_RECT_F {
                left: (CARD_X + 16.0) * scale,
                top: (DATA_Y + 10.0) * scale,
                right: (CARD_X + CARD_W - 16.0) * scale,
                bottom: (DATA_Y + 30.0) * scale,
            },
            &brushes.text,
        );
        super::render::set_brush_color(&brushes.text, theme.secondary);
        super::render::draw_text(
            target,
            &self.data_path,
            &formats.card_desc,
            &windows::Win32::Graphics::Direct2D::Common::D2D_RECT_F {
                left: (CARD_X + 16.0) * scale,
                top: (DATA_Y + 30.0) * scale,
                right: (CARD_X + CARD_W - 16.0) * scale,
                bottom: (DATA_Y + 50.0) * scale,
            },
            &brushes.text,
        );
        let data_open = super::layout::scaled_rect(data_open_rect(), scale);
        self.draw_secondary_button(
            target,
            formats,
            brushes,
            theme,
            data_open,
            "Open folder",
            Hit::DataOpen,
            Focus::DataOpen,
        );
        let data_copy = super::layout::scaled_rect(data_copy_rect(), scale);
        self.draw_secondary_button(
            target,
            formats,
            brushes,
            theme,
            data_copy,
            "Copy path",
            Hit::DataCopy,
            Focus::DataCopy,
        );
    }
}
