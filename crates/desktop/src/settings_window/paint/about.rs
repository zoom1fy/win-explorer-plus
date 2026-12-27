//! Settings window About page painting.

use windows::Win32::Graphics::Direct2D::Common::D2D_RECT_F;
use windows::Win32::Graphics::Direct2D::ID2D1HwndRenderTarget;

use super::super::hit_test::{Focus, Hit};
use super::super::layout::{
    ABOUT_CARD_H, ABOUT_CARD_Y, BACK_W, BUTTON_H, BUTTON_Y, CARD_W, CARD_X, REPO_CARD_H,
    REPO_CARD_Y, REPO_SECTION_Y, RectF, UPDATE_CARD_H, UPDATE_CARD_Y, UPDATE_SECTION_Y, WIDTH,
    repo_button_rect, scaled_rect, update_button_rect,
};
use super::super::render::{
    Brushes, Formats, Theme, draw_text, fill_round, rect_from, set_brush_color, stroke_round,
};
use super::super::state::SettingsWindow;

impl SettingsWindow {
    pub(super) fn draw_about(
        &self,
        target: &ID2D1HwndRenderTarget,
        formats: &Formats,
        brushes: &Brushes,
        theme: &Theme,
    ) {
        self.draw_about_card(target, formats, brushes, theme);
        self.draw_repo_card(target, formats, brushes, theme);
        self.draw_updates_card(target, formats, brushes, theme);
        self.draw_about_footer(target, formats, brushes, theme);
    }

    fn draw_about_card(
        &self,
        target: &ID2D1HwndRenderTarget,
        formats: &Formats,
        brushes: &Brushes,
        theme: &Theme,
    ) {
        let scale = self.scale;
        let card_radius = 10.0 * scale;
        self.draw_section(target, formats, brushes, theme, "About", 82.0 * scale);
        let about = RectF {
            x: CARD_X * scale,
            y: ABOUT_CARD_Y * scale,
            w: CARD_W * scale,
            h: ABOUT_CARD_H * scale,
        };
        fill_round(target, &brushes.shape, about, card_radius, theme.card, 1.0);
        stroke_round(
            target,
            &brushes.shape,
            about,
            card_radius,
            theme.border,
            1.0,
        );

        let left = (CARD_X + 16.0) * scale;
        let right = (CARD_X + CARD_W - 16.0) * scale;
        set_brush_color(&brushes.text, theme.text);
        draw_text(
            target,
            "WinExplorer+",
            &formats.card_title,
            &D2D_RECT_F {
                left,
                top: (ABOUT_CARD_Y + 20.0) * scale,
                right,
                bottom: (ABOUT_CARD_Y + 42.0) * scale,
            },
            &brushes.text,
        );
        let version_line = match &self.available_update {
            Some(version) => format!(
                "Version {} — update v{version} available",
                env!("CARGO_PKG_VERSION")
            ),
            None => format!("Version {}", env!("CARGO_PKG_VERSION")),
        };
        set_brush_color(
            &brushes.text,
            if self.available_update.is_some() {
                theme.accent
            } else {
                theme.secondary
            },
        );
        draw_text(
            target,
            &version_line,
            &formats.card_desc,
            &D2D_RECT_F {
                left,
                top: (ABOUT_CARD_Y + 46.0) * scale,
                right,
                bottom: (ABOUT_CARD_Y + 66.0) * scale,
            },
            &brushes.text,
        );
    }

    fn draw_repo_card(
        &self,
        target: &ID2D1HwndRenderTarget,
        formats: &Formats,
        brushes: &Brushes,
        theme: &Theme,
    ) {
        let scale = self.scale;
        let card_radius = 10.0 * scale;
        let left = (CARD_X + 16.0) * scale;
        self.draw_section(
            target,
            formats,
            brushes,
            theme,
            "Repository",
            REPO_SECTION_Y * scale,
        );
        let repo = RectF {
            x: CARD_X * scale,
            y: REPO_CARD_Y * scale,
            w: CARD_W * scale,
            h: REPO_CARD_H * scale,
        };
        fill_round(target, &brushes.shape, repo, card_radius, theme.card, 1.0);
        stroke_round(target, &brushes.shape, repo, card_radius, theme.border, 1.0);

        let repo_button = scaled_rect(repo_button_rect(), scale);
        set_brush_color(&brushes.text, theme.text);
        draw_text(
            target,
            "GitHub repository",
            &formats.card_title,
            &D2D_RECT_F {
                left,
                top: (REPO_CARD_Y + 20.0) * scale,
                right: repo_button.x - 12.0 * scale,
                bottom: (REPO_CARD_Y + 44.0) * scale,
            },
            &brushes.text,
        );
        self.draw_secondary_button(
            target,
            formats,
            brushes,
            theme,
            repo_button,
            "Open on GitHub",
            Hit::Repo,
            Focus::Repo,
        );
    }

    fn draw_updates_card(
        &self,
        target: &ID2D1HwndRenderTarget,
        formats: &Formats,
        brushes: &Brushes,
        theme: &Theme,
    ) {
        let scale = self.scale;
        let card_radius = 10.0 * scale;
        let left = (CARD_X + 16.0) * scale;
        self.draw_section(
            target,
            formats,
            brushes,
            theme,
            "Updates",
            UPDATE_SECTION_Y * scale,
        );
        let update = RectF {
            x: CARD_X * scale,
            y: UPDATE_CARD_Y * scale,
            w: CARD_W * scale,
            h: UPDATE_CARD_H * scale,
        };
        fill_round(target, &brushes.shape, update, card_radius, theme.card, 1.0);
        stroke_round(
            target,
            &brushes.shape,
            update,
            card_radius,
            theme.border,
            1.0,
        );
        let update_button = scaled_rect(update_button_rect(), scale);
        let (update_title, update_description, update_label) =
            if let Some(version) = &self.available_update {
                (
                    format!("Update v{version} is ready"),
                    "Downloaded and verified".to_owned(),
                    "Install update",
                )
            } else {
                (
                    "Updates".to_owned(),
                    "Check GitHub Releases for a newer version".to_owned(),
                    "Check for updates",
                )
            };
        set_brush_color(
            &brushes.text,
            if self.available_update.is_some() {
                theme.accent
            } else {
                theme.text
            },
        );
        draw_text(
            target,
            &update_title,
            &formats.card_title,
            &D2D_RECT_F {
                left,
                top: (UPDATE_CARD_Y + 14.0) * scale,
                right: update_button.x - 12.0 * scale,
                bottom: (UPDATE_CARD_Y + 36.0) * scale,
            },
            &brushes.text,
        );
        set_brush_color(&brushes.text, theme.secondary);
        draw_text(
            target,
            &update_description,
            &formats.card_desc,
            &D2D_RECT_F {
                left,
                top: (UPDATE_CARD_Y + 38.0) * scale,
                right: update_button.x - 12.0 * scale,
                bottom: (UPDATE_CARD_Y + 60.0) * scale,
            },
            &brushes.text,
        );
        self.draw_secondary_button(
            target,
            formats,
            brushes,
            theme,
            update_button,
            update_label,
            Hit::Update,
            Focus::Update,
        );
    }

    fn draw_about_footer(
        &self,
        target: &ID2D1HwndRenderTarget,
        formats: &Formats,
        brushes: &Brushes,
        theme: &Theme,
    ) {
        let scale = self.scale;
        set_brush_color(&brushes.text, theme.hint);
        draw_text(
            target,
            "Tab / Space select   Esc back",
            &formats.hint,
            &D2D_RECT_F {
                left: 24.0 * scale,
                top: BUTTON_Y * scale,
                right: 340.0 * scale,
                bottom: (BUTTON_Y + BUTTON_H) * scale,
            },
            &brushes.text,
        );
        let back = RectF {
            x: (WIDTH - 24.0 - BACK_W) * scale,
            y: BUTTON_Y * scale,
            w: BACK_W * scale,
            h: BUTTON_H * scale,
        };
        let back_hover = self.hover == Some(Hit::Back) || self.focus == Focus::Back;
        fill_round(
            target,
            &brushes.shape,
            back,
            8.0 * scale,
            if back_hover {
                theme.accent_hover
            } else {
                theme.accent
            },
            1.0,
        );
        if self.focus == Focus::Back {
            stroke_round(
                target,
                &brushes.shape,
                back,
                8.0 * scale,
                theme.on_accent,
                1.5,
            );
        }
        set_brush_color(&brushes.text, theme.on_accent);
        draw_text(
            target,
            "Back to settings",
            &formats.button,
            &rect_from(back),
            &brushes.text,
        );
    }
}
