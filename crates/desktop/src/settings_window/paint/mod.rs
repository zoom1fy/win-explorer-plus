//! Settings window Direct2D painting.

mod about;
mod cards;
mod chrome;

use windows::Win32::Graphics::Direct2D::ID2D1HwndRenderTarget;

use super::hit_test::{Focus, Hit};
use super::layout::{
    AUTOSAVE_Y, AUTOSTART_Y, CARD_H, CARD_W, CARD_X, DATA_H, DATA_Y, HISTORY_Y, HOTKEY_Y,
    INTERVAL_Y, PROMPT_RESTORE_Y, RectF, SESSION_SECTION_Y, START_MINIMIZED_Y, STARTUP_SECTION_Y,
    data_copy_rect, data_open_rect, hotkey_rect, hotkey_value_rect, scaled_rect,
};
use super::render::{
    Brushes, Formats, Theme, draw_text, fill_round, rect_from, set_brush_color, stroke_round,
};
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
            "General",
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
        self.draw_hotkey_row(target, formats, brushes, theme);
    }

    fn draw_hotkey_row(
        &self,
        target: &ID2D1HwndRenderTarget,
        formats: &Formats,
        brushes: &Brushes,
        theme: &Theme,
    ) {
        let scale = self.scale;
        let row = scaled_rect(hotkey_rect(), scale);
        let active = self.focus == Focus::Hotkey || self.capturing_hotkey;
        let fill = if active || self.hover == Some(Hit::Hotkey) {
            theme.card_hover
        } else {
            theme.card
        };
        fill_round(target, &brushes.shape, row, 10.0 * scale, fill, 1.0);
        let border = if self.hotkey_error.is_some() {
            theme.error
        } else if active {
            theme.accent
        } else {
            theme.border
        };
        stroke_round(
            target,
            &brushes.shape,
            row,
            10.0 * scale,
            border,
            if active { 1.5 } else { 1.0 },
        );

        let label_right = (hotkey_value_rect().x - 12.0) * scale;
        set_brush_color(&brushes.text, theme.text);
        draw_text(
            target,
            "Global hotkey",
            &formats.card_title,
            &windows::Win32::Graphics::Direct2D::Common::D2D_RECT_F {
                left: (CARD_X + 16.0) * scale,
                top: (HOTKEY_Y + 4.0) * scale,
                right: label_right,
                bottom: (HOTKEY_Y + 23.0) * scale,
            },
            &brushes.text,
        );
        let (description, description_color) = if let Some(error) = self.hotkey_error {
            (error.message(), theme.error)
        } else if self.capturing_hotkey {
            ("Press shortcut…  Esc cancels", theme.secondary)
        } else {
            ("Open the command palette from anywhere", theme.secondary)
        };
        set_brush_color(&brushes.text, description_color);
        draw_text(
            target,
            description,
            &formats.card_desc,
            &windows::Win32::Graphics::Direct2D::Common::D2D_RECT_F {
                left: (CARD_X + 16.0) * scale,
                top: (HOTKEY_Y + 23.0) * scale,
                right: label_right,
                bottom: (HOTKEY_Y + 42.0) * scale,
            },
            &brushes.text,
        );

        let pill = scaled_rect(hotkey_value_rect(), scale);
        fill_round(
            target,
            &brushes.shape,
            pill,
            6.0 * scale,
            if self.capturing_hotkey {
                theme.button_secondary_hover
            } else {
                theme.button_secondary
            },
            1.0,
        );
        stroke_round(
            target,
            &brushes.shape,
            pill,
            6.0 * scale,
            if self.capturing_hotkey {
                theme.accent
            } else {
                theme.border
            },
            if self.capturing_hotkey { 1.5 } else { 1.0 },
        );
        let value = if self.capturing_hotkey {
            "Press keys…".to_owned()
        } else {
            self.hotkey.to_string()
        };
        set_brush_color(&brushes.text, theme.text);
        draw_text(
            target,
            &value,
            &formats.hotkey,
            &rect_from(pill),
            &brushes.text,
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
                top: (DATA_Y + 8.0) * scale,
                right: (CARD_X + CARD_W - 16.0) * scale,
                bottom: (DATA_Y + 26.0) * scale,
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
                top: (DATA_Y + 26.0) * scale,
                right: (CARD_X + CARD_W - 16.0) * scale,
                bottom: (DATA_Y + 46.0) * scale,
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
