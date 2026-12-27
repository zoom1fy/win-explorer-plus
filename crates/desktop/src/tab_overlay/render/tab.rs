//! Per-tab painting: active/hover pills, folder icon, close button and title.

use windows::Win32::Graphics::Direct2D::Common::D2D_RECT_F;
use windows::Win32::Graphics::Direct2D::D2D1_BITMAP_INTERPOLATION_MODE_LINEAR;

use crate::tab_colors::{DEFAULT_FOLDER_RGB, color_rgb};
use crate::tab_index::TabEntry;

use super::super::layout::{FloatRect, mix_color};
use super::super::state::{OverlayWindow, TabLayout};
use super::paint::PaintCtx;
use super::primitives::{
    draw_glyph, draw_text, paint_pill, rgb, rgba, set_brush_color, set_brush_opacity,
};

const GLYPH_FOLDER: char = '\u{E8B7}';
const GLYPH_CLOSE: char = '\u{E8BB}';

impl OverlayWindow {
    pub(super) fn draw_tabs(&self, ctx: &PaintCtx<'_>) {
        for visual in &self.layout {
            if visual.bounds.w <= 0.5 {
                continue;
            }
            let Some(entry) = self
                .tabs
                .iter()
                .find(|tab| tab.tab_index == visual.tab_index)
            else {
                continue;
            };
            self.draw_tab(ctx, visual, entry);
        }
    }

    fn draw_tab(&self, ctx: &PaintCtx<'_>, visual: &TabLayout, entry: &TabEntry) {
        let scale = ctx.theme.scale;
        let active = visual.active.clamp(0.0, 1.0);
        let hovered = visual.hover.clamp(0.0, 1.0);
        let left = visual.bounds.x + 1.0 * scale;
        let top = visual.bounds.y + 1.0 * scale;
        let right = visual.bounds.right() - 1.0 * scale;
        let bottom = visual.bounds.bottom() - 1.0 * scale;
        if right <= left || bottom <= top {
            return;
        }

        let (folder_rgb, tab_tint) = match entry.color {
            Some(color) => (color_rgb(color), Some(color_rgb(color))),
            None => (DEFAULT_FOLDER_RGB, None),
        };
        let bounds = FloatRect {
            x: left,
            y: top,
            w: right - left,
            h: bottom - top,
        };
        self.draw_tab_fill(ctx, bounds, active, hovered, tab_tint);

        let icon_left = visual.bounds.x + 7.0 * scale;
        self.draw_tab_icon(ctx, visual, entry, icon_left, folder_rgb);

        let close_rect = Self::close_rect_for(visual.bounds, scale);
        self.draw_tab_close(ctx, visual.tab_index, close_rect, active, hovered);
        let emphasis = active.max(hovered);
        self.draw_tab_title(ctx, visual, entry, close_rect, icon_left, emphasis);
    }

    fn draw_tab_fill(
        &self,
        ctx: &PaintCtx<'_>,
        bounds: FloatRect,
        active: f32,
        hovered: f32,
        tab_tint: Option<(f32, f32, f32)>,
    ) {
        let scale = ctx.theme.scale;
        if active > 0.004 {
            if let Some((red, green, blue)) = tab_tint {
                let strength = if ctx.theme.dark { 0.26 } else { 0.20 };
                paint_pill(
                    ctx.target,
                    &ctx.brushes.active,
                    bounds,
                    6.0 * scale,
                    rgba(red, green, blue, 1.0),
                    active * strength,
                );
            } else {
                paint_pill(
                    ctx.target,
                    &ctx.brushes.active,
                    bounds,
                    6.0 * scale,
                    ctx.theme.active_base,
                    active * ctx.theme.active_strength,
                );
            }
        }
        if hovered > 0.004 {
            let strength = if active > 0.5 {
                ctx.theme.hover_strength * (1.0 - active * 0.5)
            } else {
                ctx.theme.hover_strength
            };
            paint_pill(
                ctx.target,
                &ctx.brushes.hover,
                bounds,
                6.0 * scale,
                ctx.theme.hover_base,
                hovered * strength,
            );
        }
    }

    fn draw_tab_icon(
        &self,
        ctx: &PaintCtx<'_>,
        visual: &TabLayout,
        entry: &TabEntry,
        icon_left: f32,
        folder_rgb: (f32, f32, f32),
    ) {
        let scale = ctx.theme.scale;
        let icon_size = 16.0 * scale;
        let icon_rect = D2D_RECT_F {
            left: icon_left,
            top: (visual.bounds.y + visual.bounds.bottom()) / 2.0 - icon_size / 2.0,
            right: icon_left + icon_size,
            bottom: (visual.bounds.y + visual.bounds.bottom()) / 2.0 + icon_size / 2.0,
        };
        let folder_bitmap = self.folder_bitmaps.as_ref().map(|bitmaps| {
            entry
                .color
                .and_then(|color| bitmaps.tinted.get(&color))
                .unwrap_or(&bitmaps.default)
        });
        if let Some(bitmap) = folder_bitmap {
            // SAFETY: the bitmap belongs to this live render target and the
            // destination rect is valid for the current frame.
            unsafe {
                ctx.target.DrawBitmap(
                    bitmap,
                    Some(&icon_rect),
                    1.0,
                    D2D1_BITMAP_INTERPOLATION_MODE_LINEAR,
                    None,
                );
            }
        } else {
            set_brush_color(&ctx.brushes.text, rgb(folder_rgb));
            set_brush_opacity(&ctx.brushes.text, 1.0);
            draw_glyph(
                ctx.target,
                GLYPH_FOLDER,
                &ctx.formats.folder,
                &icon_rect,
                &ctx.brushes.text,
            );
        }
    }

    fn draw_tab_close(
        &self,
        ctx: &PaintCtx<'_>,
        tab_index: u32,
        close_rect: Option<FloatRect>,
        active: f32,
        hovered: f32,
    ) {
        let scale = ctx.theme.scale;
        let close_alpha = active.max(hovered);
        if let Some(close) = close_rect {
            if close_alpha > 0.004 {
                let close_hovered = self.hover_close == Some(tab_index) && hovered > 0.02;
                if close_hovered {
                    paint_pill(
                        ctx.target,
                        &ctx.brushes.close,
                        FloatRect {
                            x: close.x + 1.0 * scale,
                            y: close.y + 1.0 * scale,
                            w: close.w - 2.0 * scale,
                            h: close.h - 2.0 * scale,
                        },
                        4.0 * scale,
                        ctx.theme.close_hover_base,
                        hovered * ctx.theme.close_hover_strength,
                    );
                }
                let color = mix_color(ctx.theme.muted_text, ctx.theme.strong_text, close_alpha);
                set_brush_color(&ctx.brushes.text, rgba(color.0, color.1, color.2, 1.0));
                set_brush_opacity(&ctx.brushes.text, close_alpha);
                let glyph_rect = D2D_RECT_F {
                    left: close.x,
                    top: close.y,
                    right: close.right(),
                    bottom: close.bottom(),
                };
                draw_glyph(
                    ctx.target,
                    GLYPH_CLOSE,
                    &ctx.formats.small,
                    &glyph_rect,
                    &ctx.brushes.text,
                );
            }
        }
    }

    fn draw_tab_title(
        &self,
        ctx: &PaintCtx<'_>,
        visual: &TabLayout,
        entry: &TabEntry,
        close_rect: Option<FloatRect>,
        icon_left: f32,
        emphasis: f32,
    ) {
        let scale = ctx.theme.scale;
        let title_left = icon_left + 16.0 * scale + 4.0 * scale;
        let title_right = close_rect
            .map(|close| close.x - 2.0 * scale)
            .unwrap_or_else(|| visual.bounds.right() - 6.0 * scale);
        if title_right > title_left + 1.0 {
            let color = mix_color(ctx.theme.muted_text, ctx.theme.strong_text, emphasis);
            set_brush_color(&ctx.brushes.text, rgba(color.0, color.1, color.2, 1.0));
            set_brush_opacity(&ctx.brushes.text, 1.0);
            let title_rect = D2D_RECT_F {
                left: title_left,
                top: visual.bounds.y,
                right: title_right,
                bottom: visual.bounds.bottom(),
            };
            draw_text(
                ctx.target,
                entry.display_title(),
                &ctx.formats.title,
                &title_rect,
                &ctx.brushes.text,
            );
        }
    }
}
