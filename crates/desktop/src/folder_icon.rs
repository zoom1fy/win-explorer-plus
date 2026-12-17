//! Native Windows folder icons for the tab overlay.
//!
//! The shell stock folder icon (`SIID_FOLDER`) is extracted as premultiplied
//! BGRA pixels so Direct2D can draw the same yellow folder Explorer uses. A
//! luminance-preserving tinted copy keeps the optional per-tab color tags.

use std::ffi::c_void;
use std::mem::size_of;

use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAP, BITMAPINFO, BITMAPINFOHEADER, CreateCompatibleDC, DIB_RGB_COLORS, DeleteDC,
    DeleteObject, GetDIBits, GetObjectW, HBITMAP, HDC, HGDIOBJ,
};
use windows::Win32::UI::Shell::{
    SHGSI_FLAGS, SHGSI_ICON, SHGSI_LARGEICON, SHGSI_SMALLICON, SHGetStockIconInfo, SHSTOCKICONINFO,
    SIID_FOLDER,
};
use windows::Win32::UI::WindowsAndMessaging::{DestroyIcon, GetIconInfo, HICON, ICONINFO};

/// Premultiplied BGRA pixels of one square shell icon.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct FolderIcon {
    width: u32,
    height: u32,
    bgra: Vec<u8>,
}

impl FolderIcon {
    /// Stock icon pixels ready for `ID2D1RenderTarget::CreateBitmap`.
    pub(crate) fn premultiplied_bgra(&self) -> &[u8] {
        &self.bgra
    }

    pub(crate) fn width(&self) -> u32 {
        self.width
    }

    pub(crate) fn height(&self) -> u32 {
        self.height
    }

    /// Recolors the icon while keeping the native shading and alpha mask.
    pub(crate) fn tinted(&self, target: (f32, f32, f32)) -> Self {
        let mut pixels = self.bgra.clone();
        let max_luma = pixels
            .chunks_exact(4)
            .filter_map(|pixel| {
                let alpha = f32::from(pixel[3]) / 255.0;
                (alpha > 0.01).then(|| {
                    let straight = |value: u8| (f32::from(value) / 255.0 / alpha).min(1.0);
                    let red = straight(pixel[2]);
                    let green = straight(pixel[1]);
                    let blue = straight(pixel[0]);
                    0.2126 * red + 0.7152 * green + 0.0722 * blue
                })
            })
            .fold(0.0_f32, f32::max);
        if max_luma <= 0.01 {
            return self.clone();
        }
        for pixel in pixels.chunks_exact_mut(4) {
            let alpha = f32::from(pixel[3]) / 255.0;
            if alpha <= 0.01 {
                pixel.fill(0);
                continue;
            }
            let straight = |value: u8| (f32::from(value) / 255.0 / alpha).min(1.0);
            let red = straight(pixel[2]);
            let green = straight(pixel[1]);
            let blue = straight(pixel[0]);
            let luma = 0.2126 * red + 0.7152 * green + 0.0722 * blue;
            let shade = (luma / max_luma).clamp(0.28, 1.0);
            let out_red = (target.0 * shade).clamp(0.0, 1.0) * alpha;
            let out_green = (target.1 * shade).clamp(0.0, 1.0) * alpha;
            let out_blue = (target.2 * shade).clamp(0.0, 1.0) * alpha;
            pixel[0] = (out_blue * 255.0).round() as u8;
            pixel[1] = (out_green * 255.0).round() as u8;
            pixel[2] = (out_red * 255.0).round() as u8;
            pixel[3] = (alpha * 255.0).round() as u8;
        }
        Self {
            width: self.width,
            height: self.height,
            bgra: pixels,
        }
    }
}

/// Small and large stock folder bitmaps for the current DPI scale.
#[derive(Clone, Debug)]
pub(crate) struct FolderIcons {
    small: FolderIcon,
    large: FolderIcon,
}

impl FolderIcons {
    pub(crate) fn load() -> Option<Self> {
        let small = FolderIcon::load(SHGSI_SMALLICON);
        let large = FolderIcon::load(SHGSI_LARGEICON);
        match (small, large) {
            (Some(small), Some(large)) => Some(Self { small, large }),
            (Some(small), None) => Some(Self {
                large: small.clone(),
                small,
            }),
            (None, Some(large)) => Some(Self {
                small: large.clone(),
                large,
            }),
            (None, None) => None,
        }
    }

    pub(crate) fn for_scale(&self, scale: f32) -> &FolderIcon {
        if scale <= 1.0 {
            &self.small
        } else {
            &self.large
        }
    }
}

impl FolderIcon {
    fn load(flags: SHGSI_FLAGS) -> Option<Self> {
        let mut info = SHSTOCKICONINFO {
            cbSize: size_of::<SHSTOCKICONINFO>() as u32,
            ..SHSTOCKICONINFO::default()
        };
        // SAFETY: `info` is initialized with its size and receives an owned HICON.
        unsafe { SHGetStockIconInfo(SIID_FOLDER, SHGSI_ICON | flags, &mut info) }.ok()?;
        let hicon = info.hIcon;
        if hicon.0.is_null() {
            return None;
        }
        // SAFETY: `hicon` is a valid stock icon handle until DestroyIcon below.
        let extracted = unsafe { extract_icon(hicon) };
        // SAFETY: `hicon` was returned by SHGetStockIconInfo and is no longer used.
        let _ = unsafe { DestroyIcon(hicon) };
        extracted
    }
}

struct GdiBitmap(HBITMAP);

impl Drop for GdiBitmap {
    fn drop(&mut self) {
        if !self.0.0.is_null() {
            // SAFETY: this bitmap handle is owned by the guard and is being released once.
            unsafe {
                let _ = DeleteObject(HGDIOBJ(self.0.0));
            }
        }
    }
}

struct MemoryDc(HDC);

impl Drop for MemoryDc {
    fn drop(&mut self) {
        if !self.0.0.is_null() {
            // SAFETY: this DC was created by CreateCompatibleDC and is released once.
            unsafe {
                let _ = DeleteDC(self.0);
            }
        }
    }
}

unsafe fn extract_icon(hicon: HICON) -> Option<FolderIcon> {
    let mut info = ICONINFO::default();
    // SAFETY: `hicon` is live and `info` is a valid output pointer.
    unsafe { GetIconInfo(hicon, &mut info) }.ok()?;
    let color = GdiBitmap(info.hbmColor);
    let _mask = GdiBitmap(info.hbmMask);
    if color.0.0.is_null() {
        return None;
    }

    let mut bitmap = BITMAP::default();
    // SAFETY: `bitmap` is a valid output buffer and the color bitmap is live.
    let got = unsafe {
        GetObjectW(
            HGDIOBJ(color.0.0),
            size_of::<BITMAP>() as i32,
            Some((&mut bitmap as *mut BITMAP).cast::<c_void>()),
        )
    };
    if got == 0 || bitmap.bmWidth <= 0 || bitmap.bmWidth > 256 || bitmap.bmHeight == 0 {
        return None;
    }
    let width = bitmap.bmWidth as u32;
    let height = bitmap.bmHeight.unsigned_abs().min(256);
    if height == 0 || width == 0 {
        return None;
    }

    let mut bmi = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: width as i32,
            biHeight: -(height as i32),
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..BITMAPINFOHEADER::default()
        },
        ..BITMAPINFO::default()
    };
    // SAFETY: creates a memory DC compatible with the screen, or null on failure.
    let dc = MemoryDc(unsafe { CreateCompatibleDC(None) });
    if dc.0.0.is_null() {
        return None;
    }
    let mut bgra = vec![0u8; width as usize * height as usize * 4];
    // SAFETY: `dc` is live, the HBITMAP is live, and `bgra` is large enough for
    // the requested top-down 32-bit rows.
    let lines = unsafe {
        GetDIBits(
            dc.0,
            color.0,
            0,
            height,
            Some(bgra.as_mut_ptr().cast::<c_void>()),
            &mut bmi,
            DIB_RGB_COLORS,
        )
    };
    if lines == 0 {
        return None;
    }
    for pixel in bgra.chunks_exact_mut(4) {
        let alpha = u32::from(pixel[3]);
        for channel in &mut pixel[..3] {
            *channel = ((u32::from(*channel) * alpha + 127) / 255) as u8;
        }
    }
    Some(FolderIcon {
        width,
        height,
        bgra,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tiny_icon() -> FolderIcon {
        // Two opaque pixels: dark and bright yellow, plus one transparent pixel.
        FolderIcon {
            width: 3,
            height: 1,
            bgra: vec![
                0, 0, 128, 255, // dark-red premultiplied sample (straight b=0,g=0,r=128)
                0, 230, 255, 255, // bright yellow
                10, 20, 30, 0, // fully transparent
            ],
        }
    }

    #[test]
    fn tinted_icon_preserves_shading_and_alpha() {
        let tinted = tiny_icon().tinted((1.0, 0.25, 0.25));
        assert_eq!(tinted.width, 3);
        assert_eq!(tinted.height, 1);
        let dark = &tinted.bgra[0..4];
        let bright = &tinted.bgra[4..8];
        let clear = &tinted.bgra[8..12];
        assert_eq!(dark[3], 255);
        assert_eq!(bright[3], 255);
        assert_eq!(clear, &[0, 0, 0, 0]);
        // Bright pixel reaches the target red; the dark pixel remains darker.
        assert!(bright[2] > dark[2]);
        assert_eq!(bright[2], 255);
        assert_eq!(bright[1], 64);
    }
}
