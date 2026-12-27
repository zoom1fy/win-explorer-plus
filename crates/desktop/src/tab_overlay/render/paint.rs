//! Tab overlay paint pass: background, separators, pinned controls and draw dispatch.

use windows::Win32::Graphics::Direct2D::Common::{D2D_RECT_F, D2D1_COLOR_F};
use windows::Win32::Graphics::Direct2D::{
    D2D1_ANTIALIAS_MODE_PER_PRIMITIVE, ID2D1HwndRenderTarget,
};

use super::super::layout::{FloatRect, mix_color};
use super::super::state::OverlayWindow;
use super::primitives::{
    draw_glyph, paint_pill, paint_rect, rgba, set_brush_color, set_brush_opacity,
};
use super::resources::{OverlayBrushes, OverlayFormats};

const GLYPH_ADD: char = '\u{E710}';
const GLYPH_CHEVRON_LEFT: char = '\u{E76B}';
const GLYPH_CHEVRON_RIGHT: char = '\u{E76C}';

pub(super) struct PaintTheme {
    pub(super) dark: bool,
    pub(super) scale: f32,
    pub(super) strong_text: (f32, f32, f32),
    pub(super) muted_text: (f32, f32, f32),
    pub(super) active_base: D2D1_COLOR_F,
    pub(super) active_strength: f32,
    pub(super) hover_base: D2D1_COLOR_F,
    pub(super) hover_strength: f32,
    pub(super) close_hover_base: D2D1_COLOR_F,
    pub(super) close_hover_strength: f32,
    separator_color: D2D1_COLOR_F,
    separator_strength: f32,
}

impl PaintTheme {
    fn new(overlay: &OverlayWindow) -> Self {
        let dark = overlay.dark;
        let strong_text = if dark {
            (0.97, 0.97, 0.97)
        } else {
            (0.09, 0.09, 0.09)
        };
        let muted_text = if dark {
            (0.76, 0.76, 0.76)
        } else {
            (0.38, 0.38, 0.38)
        };
        let active_base = if dark {
            rgba(1.0, 1.0, 1.0, 1.0)
        } else {
            rgba(0.0, 0.0, 0.0, 1.0)
        };
        let active_strength = if dark { 0.10 } else { 0.06 };
        let hover_base = if dark {
            rgba(1.0, 1.0, 1.0, 1.0)
        } else {
            rgba(0.0, 0.0, 0.0, 1.0)
        };
        let hover_strength = if dark { 0.06 } else { 0.04 };
        let close_hover_base = if dark {
            rgba(1.0, 1.0, 1.0, 1.0)
        } else {
            rgba(0.0, 0.0, 0.0, 1.0)
        };
        let close_hover_strength = if dark { 0.14 } else { 0.08 };
        let separator_color = if dark {
            rgba(1.0, 1.0, 1.0, 1.0)
        } else {
            rgba(0.0, 0.0, 0.0, 1.0)
        };
        let separator_strength = if dark { 0.10 } else { 0.08 };
        Self {
            dark,
            scale: overlay.scale,
            strong_text,
            muted_text,
            active_base,
            active_strength,
            hover_base,
            hover_strength,
            close_hover_base,
            close_hover_strength,
            separator_color,
            separator_strength,
        }
    }
}

pub(super) struct PaintCtx<'a> {
    pub(super) target: &'a ID2D1HwndRenderTarget,
    pub(super) formats: &'a OverlayFormats,
    pub(super) brushes: &'a OverlayBrushes,
    pub(super) theme: PaintTheme,
}

impl OverlayWindow {
    pub(super) fn draw(
        &self,
        target: &ID2D1HwndRenderTarget,
        formats: &OverlayFormats,
        width: f32,
        height: f32,
    ) -> windows::core::Result<()> {
        self.draw_background(target);
        let theme = PaintTheme::new(self);
        let Some(brushes) = self.brushes.as_ref() else {
            return Ok(());
        };
        let ctx = PaintCtx {
            target,
            formats,
            brushes,
            theme,
        };

        // Tabs are clipped to the scrollable viewport so they never draw under
        // the pinned controls.
        let clip_right = self.tabs_clip_right.clamp(0.0, width);
        if clip_right > 0.0 {
            let clip = D2D_RECT_F {
                left: 0.0,
                top: 0.0,
                right: clip_right,
                bottom: height,
            };
            // SAFETY: clips tab drawing to the visible viewport.
            unsafe {
                ctx.target
                    .PushAxisAlignedClip(&clip, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
            }

            self.draw_separators(&ctx, height);
            self.draw_tabs(&ctx);

            // SAFETY: pairs with PushAxisAlignedClip above.
            unsafe {
                ctx.target.PopAxisAlignedClip();
            }
        }

        self.draw_scroll_controls(&ctx);
        self.draw_plus(&ctx);

        // SAFETY: pairs with BeginDraw above.
        unsafe { ctx.target.EndDraw(None, None) }
    }

    fn draw_background(&self, target: &ID2D1HwndRenderTarget) {
        // Match the Explorer titlebar background sampled in the caption strip
        // under the native window buttons. DWM's backdrop tint for our small
        // owned popup can differ from the full Explorer window (accent color,
        // wallpaper, active/inactive state), which leaves a visible seam next
        // to the native minimise/maximise/close buttons.
        let background = match self.titlebar_rgb {
            Some((red, green, blue)) => rgba(
                f32::from(red) / 255.0,
                f32::from(green) / 255.0,
                f32::from(blue) / 255.0,
                1.0,
            ),
            None if self.dark => rgba(0.125, 0.125, 0.125, 1.0),
            None => rgba(0.953, 0.953, 0.953, 1.0),
        };
        // SAFETY: BeginDraw/Clear/EndDraw are paired on our live render target.
        unsafe {
            target.BeginDraw();
            target.Clear(Some(&background));
        }
    }

    fn draw_separators(&self, ctx: &PaintCtx<'_>, height: f32) {
        let scale = ctx.theme.scale;
        // Subtle separators between adjacent idle tabs.
        for pair in self.layout.windows(2) {
            let (previous, current) = (&pair[0], &pair[1]);
            let gap = current.bounds.x - previous.bounds.right();
            if gap < 2.0 * scale {
                continue;
            }
            let calm = (1.0
                - previous
                    .active
                    .max(previous.hover)
                    .max(current.active.max(current.hover)))
            .clamp(0.0, 1.0);
            if calm <= 0.02 {
                continue;
            }
            let x = ((previous.bounds.right() + current.bounds.x) / 2.0).round();
            let h = (14.0 * scale).min(previous.bounds.h);
            let y = (height - h) / 2.0;
            let sep = FloatRect {
                x,
                y,
                w: (1.0 * scale).max(1.0),
                h,
            };
            paint_rect(
                ctx.target,
                &ctx.brushes.text,
                sep,
                0.0,
                ctx.theme.separator_color,
                calm * ctx.theme.separator_strength,
            );
        }
    }

    fn draw_scroll_controls(&self, ctx: &PaintCtx<'_>) {
        // Overflow navigation buttons.
        let left_enabled = self.overflow && self.scroll_pos > 0.5;
        let right_enabled = self.overflow && self.scroll_pos < self.max_scroll - 0.5;
        if let Some(rect) = self.scroll_left {
            draw_scroll_button(
                ctx,
                rect,
                GLYPH_CHEVRON_LEFT,
                self.scroll_left_hover,
                left_enabled,
            );
        }
        if let Some(rect) = self.scroll_right {
            draw_scroll_button(
                ctx,
                rect,
                GLYPH_CHEVRON_RIGHT,
                self.scroll_right_hover,
                right_enabled,
            );
        }
    }

    fn draw_plus(&self, ctx: &PaintCtx<'_>) {
        // Pinned/floating "+" button.
        if let Some(add) = self.add_rect {
            let scale = ctx.theme.scale;
            let hover_alpha = self.plus_hover.clamp(0.0, 1.0);
            if hover_alpha > 0.004 {
                paint_pill(
                    ctx.target,
                    &ctx.brushes.hover,
                    FloatRect {
                        x: add.x + 2.0 * scale,
                        y: add.y + 2.0 * scale,
                        w: add.w - 4.0 * scale,
                        h: add.h - 4.0 * scale,
                    },
                    5.0 * scale,
                    ctx.theme.hover_base,
                    hover_alpha * ctx.theme.hover_strength * 1.5,
                );
            }
            let glyph_alpha = if self.pending_add {
                0.45
            } else if hover_alpha > 0.004 {
                1.0
            } else {
                0.82
            };
            let color = mix_color(
                ctx.theme.muted_text,
                ctx.theme.strong_text,
                hover_alpha.max(0.25),
            );
            set_brush_color(&ctx.brushes.text, rgba(color.0, color.1, color.2, 1.0));
            set_brush_opacity(&ctx.brushes.text, glyph_alpha);
            let rect = D2D_RECT_F {
                left: add.x,
                top: add.y,
                right: add.right(),
                bottom: add.bottom(),
            };
            draw_glyph(
                ctx.target,
                GLYPH_ADD,
                &ctx.formats.plus,
                &rect,
                &ctx.brushes.text,
            );
        }
    }
}

fn draw_scroll_button(ctx: &PaintCtx<'_>, rect: FloatRect, glyph: char, hover: f32, enabled: bool) {
    let scale = ctx.theme.scale;
    let hover = hover.clamp(0.0, 1.0);
    if hover > 0.004 && enabled {
        paint_pill(
            ctx.target,
            &ctx.brushes.hover,
            FloatRect {
                x: rect.x + 1.0 * scale,
                y: rect.y + 1.0 * scale,
                w: rect.w - 2.0 * scale,
                h: rect.h - 2.0 * scale,
            },
            5.0 * scale,
            ctx.theme.hover_base,
            hover * 0.08,
        );
    }
    let emphasis = if enabled { 0.35 + hover * 0.65 } else { 0.25 };
    let color = mix_color(ctx.theme.muted_text, ctx.theme.strong_text, emphasis);
    set_brush_color(&ctx.brushes.text, rgba(color.0, color.1, color.2, 1.0));
    set_brush_opacity(
        &ctx.brushes.text,
        if enabled { 0.65 + hover * 0.35 } else { 0.35 },
    );
    let glyph_rect = D2D_RECT_F {
        left: rect.x,
        top: rect.y,
        right: rect.right(),
        bottom: rect.bottom(),
    };
    draw_glyph(
        ctx.target,
        glyph,
        &ctx.formats.chevron,
        &glyph_rect,
        &ctx.brushes.text,
    );
}
