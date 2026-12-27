//! Picker painting helpers.

use windows::Win32::Graphics::Direct2D::Common::D2D_RECT_F;
use windows::Win32::Graphics::Direct2D::ID2D1HwndRenderTarget;

use super::super::PICKER_TITLE;
use super::super::WindowCandidate;
use super::super::hit_test::{PickerFocus, PickerHit};
use super::super::layout::{
    CLOSE_RECT, PADDING, ROW_HEIGHT, ROW_PADDING_X, RectF, SUBTITLE_TOP, TITLE_TOP,
    TOPMOST_TAG_HEIGHT, TOPMOST_TAG_WIDTH, WIDTH,
};
use super::super::state::PickerState;
use super::theme::{
    Theme, draw_glyph, draw_text, fill_round, rect_from, rgba, scaled_rect, set_brush_color,
    stroke_round,
};
use super::{Brushes, Formats};

const GLYPH_CLOSE: char = '\u{E8BB}';
const SUBTITLE_TEXT: &str = "Choose the Explorer window to save";
const CANCEL_LABEL: &str = "Cancel";
const SAVE_LABEL: &str = "Save";
const TOPMOST_TAG: &str = "Topmost";

impl PickerState {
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
        self.draw_title(target, formats, brushes, theme);
        self.draw_close_button(target, formats, brushes, theme);
        self.draw_rows(target, formats, brushes, theme);
        self.draw_scrollbar(target, brushes, theme);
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
            RectF {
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

    fn draw_title(
        &self,
        target: &ID2D1HwndRenderTarget,
        formats: &Formats,
        brushes: &Brushes,
        theme: &Theme,
    ) {
        let scale = self.scale;
        set_brush_color(&brushes.text, theme.text);
        draw_text(
            target,
            PICKER_TITLE,
            &formats.title,
            &D2D_RECT_F {
                left: PADDING * scale,
                top: TITLE_TOP * scale,
                right: (WIDTH - PADDING - 40.0) * scale,
                bottom: (TITLE_TOP + 28.0) * scale,
            },
            &brushes.text,
        );
        set_brush_color(&brushes.text, theme.secondary);
        draw_text(
            target,
            SUBTITLE_TEXT,
            &formats.subtitle,
            &D2D_RECT_F {
                left: PADDING * scale,
                top: SUBTITLE_TOP * scale,
                right: (WIDTH - PADDING - 40.0) * scale,
                bottom: (SUBTITLE_TOP + 20.0) * scale,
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
        if self.hover == Some(PickerHit::Close) {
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

    fn draw_rows(
        &self,
        target: &ID2D1HwndRenderTarget,
        formats: &Formats,
        brushes: &Brushes,
        theme: &Theme,
    ) {
        let scroll = self.model.scroll();
        let visible = self.model.visible_rows();
        for visual in 0..visible {
            let index = scroll + visual;
            let Some(candidate) = self.model.candidate(index) else {
                break;
            };
            let row = self.layout.row_rect(visual);
            self.draw_row(target, formats, brushes, theme, index, candidate, row);
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_row(
        &self,
        target: &ID2D1HwndRenderTarget,
        formats: &Formats,
        brushes: &Brushes,
        theme: &Theme,
        index: usize,
        candidate: &WindowCandidate,
        row: RectF,
    ) {
        let scale = self.scale;
        let row_px = scaled_rect(row, scale);
        let selected = index == self.model.selected_index();
        if selected {
            fill_round(
                target,
                &brushes.shape,
                row_px,
                8.0 * scale,
                theme.selection,
                1.0,
            );
            if self.model.focus() == PickerFocus::List {
                stroke_round(
                    target,
                    &brushes.shape,
                    row_px,
                    8.0 * scale,
                    theme.accent,
                    1.5,
                );
            }
        } else if self.hover == Some(PickerHit::Row(index)) {
            fill_round(
                target,
                &brushes.shape,
                row_px,
                8.0 * scale,
                theme.row_hover,
                1.0,
            );
        }

        let show_topmost_tag = index == 0 && self.model.len() > 1;
        let text_left = (row.x + ROW_PADDING_X) * scale;
        let text_right = if show_topmost_tag {
            (row.x + row.w - ROW_PADDING_X - TOPMOST_TAG_WIDTH - 8.0) * scale
        } else {
            (row.x + row.w - ROW_PADDING_X) * scale
        };
        set_brush_color(&brushes.text, theme.text);
        draw_text(
            target,
            &candidate.title,
            &formats.primary,
            &D2D_RECT_F {
                left: text_left,
                top: (row.y + 8.0) * scale,
                right: text_right,
                bottom: (row.y + 26.0) * scale,
            },
            &brushes.text,
        );
        set_brush_color(&brushes.text, theme.secondary);
        let secondary = candidate.secondary_line();
        draw_text(
            target,
            &secondary,
            &formats.secondary,
            &D2D_RECT_F {
                left: text_left,
                top: (row.y + 29.0) * scale,
                right: text_right,
                bottom: (row.y + 46.0) * scale,
            },
            &brushes.text,
        );

        if show_topmost_tag {
            let tag = RectF {
                x: row.x + row.w - ROW_PADDING_X - TOPMOST_TAG_WIDTH,
                y: row.y + (ROW_HEIGHT - TOPMOST_TAG_HEIGHT) / 2.0,
                w: TOPMOST_TAG_WIDTH,
                h: TOPMOST_TAG_HEIGHT,
            };
            let tag_px = scaled_rect(tag, scale);
            fill_round(
                target,
                &brushes.shape,
                tag_px,
                11.0 * scale,
                theme.tag_fill,
                1.0,
            );
            set_brush_color(&brushes.text, theme.tag_text);
            draw_text(
                target,
                TOPMOST_TAG,
                &formats.tag,
                &rect_from(tag_px),
                &brushes.text,
            );
        }
    }

    fn draw_scrollbar(&self, target: &ID2D1HwndRenderTarget, brushes: &Brushes, theme: &Theme) {
        let visible = self.model.visible_rows();
        if self.model.len() > visible {
            let scale = self.scale;
            let track = RectF {
                x: WIDTH - PADDING - 3.0,
                y: self.layout.list_top + 4.0,
                w: 3.0,
                h: self.layout.list_height - 8.0,
            };
            fill_round(
                target,
                &brushes.shape,
                scaled_rect(track, scale),
                1.5 * scale,
                theme.scroll_track,
                1.0,
            );
            let total = self.model.len() as f32;
            let thumb_height = (track.h * visible as f32 / total).max(24.0).min(track.h);
            let max_scroll = self.model.max_scroll().max(1) as f32;
            let progress = self.model.scroll() as f32 / max_scroll;
            let thumb = RectF {
                x: track.x,
                y: track.y + (track.h - thumb_height) * progress,
                w: track.w,
                h: thumb_height,
            };
            fill_round(
                target,
                &brushes.shape,
                scaled_rect(thumb, scale),
                1.5 * scale,
                theme.scroll_thumb,
                1.0,
            );
        }
    }

    fn draw_buttons(
        &self,
        target: &ID2D1HwndRenderTarget,
        formats: &Formats,
        brushes: &Brushes,
        theme: &Theme,
    ) {
        let scale = self.scale;
        let cancel = scaled_rect(self.layout.cancel, scale);
        let cancel_active =
            self.hover == Some(PickerHit::Cancel) || self.model.focus() == PickerFocus::Cancel;
        fill_round(
            target,
            &brushes.shape,
            cancel,
            8.0 * scale,
            if cancel_active {
                theme.button_secondary_hover
            } else {
                theme.button_secondary
            },
            1.0,
        );
        stroke_round(
            target,
            &brushes.shape,
            cancel,
            8.0 * scale,
            if self.model.focus() == PickerFocus::Cancel {
                theme.accent
            } else {
                theme.border
            },
            if self.model.focus() == PickerFocus::Cancel {
                1.5
            } else {
                1.0
            },
        );
        set_brush_color(&brushes.text, theme.text);
        draw_text(
            target,
            CANCEL_LABEL,
            &formats.button,
            &rect_from(cancel),
            &brushes.text,
        );

        let save = scaled_rect(self.layout.save, scale);
        let save_active =
            self.hover == Some(PickerHit::Save) || self.model.focus() == PickerFocus::Save;
        fill_round(
            target,
            &brushes.shape,
            save,
            8.0 * scale,
            if save_active {
                theme.accent_hover
            } else {
                theme.accent
            },
            1.0,
        );
        if self.model.focus() == PickerFocus::Save {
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
            SAVE_LABEL,
            &formats.button,
            &rect_from(save),
            &brushes.text,
        );
    }
}
