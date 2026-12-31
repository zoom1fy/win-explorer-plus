//! Settings DirectWrite text format creation.

use windows::Win32::Graphics::DirectWrite::{
    DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_WEIGHT,
    DWRITE_FONT_WEIGHT_NORMAL, DWRITE_FONT_WEIGHT_SEMI_BOLD, DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
    DWRITE_TEXT_ALIGNMENT, DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT_LEADING,
    DWRITE_TRIMMING, DWRITE_TRIMMING_GRANULARITY_CHARACTER, DWRITE_WORD_WRAPPING_NO_WRAP,
    IDWriteFactory, IDWriteFontCollection, IDWriteInlineObject, IDWriteTextFormat,
};
use windows::core::PCWSTR;

use crate::win;

use super::Formats;

pub(in crate::settings_window) fn create_formats(
    factory: &IDWriteFactory,
    scale: f32,
) -> anyhow::Result<Formats> {
    Ok(Formats {
        title: create_format(
            factory,
            "Segoe UI Variable Display",
            "Segoe UI",
            26.0 * scale,
            DWRITE_FONT_WEIGHT_SEMI_BOLD,
            DWRITE_TEXT_ALIGNMENT_LEADING,
            false,
        )?,
        section: create_format(
            factory,
            "Segoe UI Variable Text",
            "Segoe UI",
            11.5 * scale,
            DWRITE_FONT_WEIGHT_SEMI_BOLD,
            DWRITE_TEXT_ALIGNMENT_LEADING,
            false,
        )?,
        card_title: create_format(
            factory,
            "Segoe UI Variable Text",
            "Segoe UI",
            15.0 * scale,
            DWRITE_FONT_WEIGHT_SEMI_BOLD,
            DWRITE_TEXT_ALIGNMENT_LEADING,
            true,
        )?,
        card_desc: create_format(
            factory,
            "Segoe UI Variable Text",
            "Segoe UI",
            12.0 * scale,
            DWRITE_FONT_WEIGHT_NORMAL,
            DWRITE_TEXT_ALIGNMENT_LEADING,
            true,
        )?,
        hint: create_format(
            factory,
            "Segoe UI Variable Text",
            "Segoe UI",
            11.5 * scale,
            DWRITE_FONT_WEIGHT_NORMAL,
            DWRITE_TEXT_ALIGNMENT_LEADING,
            true,
        )?,
        button: create_format(
            factory,
            "Segoe UI Variable Text",
            "Segoe UI",
            13.0 * scale,
            DWRITE_FONT_WEIGHT_SEMI_BOLD,
            DWRITE_TEXT_ALIGNMENT_CENTER,
            false,
        )?,
        hotkey: create_format(
            factory,
            "Segoe UI Variable Text",
            "Segoe UI",
            12.5 * scale,
            DWRITE_FONT_WEIGHT_SEMI_BOLD,
            DWRITE_TEXT_ALIGNMENT_CENTER,
            true,
        )?,
        badge: create_format(
            factory,
            "Segoe UI Variable Text",
            "Segoe UI",
            14.0 * scale,
            DWRITE_FONT_WEIGHT_SEMI_BOLD,
            DWRITE_TEXT_ALIGNMENT_CENTER,
            false,
        )?,
        icon: create_format(
            factory,
            "Segoe Fluent Icons",
            "Segoe MDL2 Assets",
            11.0 * scale,
            DWRITE_FONT_WEIGHT_NORMAL,
            DWRITE_TEXT_ALIGNMENT_CENTER,
            false,
        )?,
        info_icon: create_format(
            factory,
            "Segoe Fluent Icons",
            "Segoe MDL2 Assets",
            16.0 * scale,
            DWRITE_FONT_WEIGHT_NORMAL,
            DWRITE_TEXT_ALIGNMENT_CENTER,
            false,
        )?,
    })
}

fn create_format(
    factory: &IDWriteFactory,
    family: &str,
    fallback: &str,
    size: f32,
    weight: DWRITE_FONT_WEIGHT,
    alignment: DWRITE_TEXT_ALIGNMENT,
    ellipsis: bool,
) -> anyhow::Result<IDWriteTextFormat> {
    let locale = win::wide("en-US");
    let format = match create_format_with_family(factory, family, size, weight, &locale) {
        Ok(format) => format,
        Err(_) => create_format_with_family(factory, fallback, size, weight, &locale)?,
    };
    // SAFETY: `format` is a live interface; setters copy their arguments.
    unsafe {
        format.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP)?;
        format.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER)?;
        format.SetTextAlignment(alignment)?;
        if ellipsis {
            let sign: IDWriteInlineObject = factory.CreateEllipsisTrimmingSign(&format)?;
            let trimming = DWRITE_TRIMMING {
                granularity: DWRITE_TRIMMING_GRANULARITY_CHARACTER,
                delimiter: 0,
                delimiterCount: 0,
            };
            format.SetTrimming(&trimming, &sign)?;
        }
    }
    Ok(format)
}

fn create_format_with_family(
    factory: &IDWriteFactory,
    family: &str,
    size: f32,
    weight: DWRITE_FONT_WEIGHT,
    locale: &[u16],
) -> windows::core::Result<IDWriteTextFormat> {
    let family = win::wide(family);
    // SAFETY: the wide strings outlive the call; the factory creates a new format object.
    unsafe {
        factory.CreateTextFormat(
            PCWSTR(family.as_ptr()),
            None::<&IDWriteFontCollection>,
            weight,
            DWRITE_FONT_STYLE_NORMAL,
            DWRITE_FONT_STRETCH_NORMAL,
            size,
            PCWSTR(locale.as_ptr()),
        )
    }
}
