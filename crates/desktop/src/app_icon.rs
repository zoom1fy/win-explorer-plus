//! Application logo loaded from the icon embedded in the executable.
//!
//! Window classes and the tray use shared `HICON` handles from the Win32
//! resources compiled by `build.rs`. The settings window additionally needs
//! raw premultiplied BGRA pixels to draw the same logo through Direct2D.

use std::ffi::c_void;
use std::mem::size_of;

use windows::Win32::Foundation::HINSTANCE;
use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAP, BITMAPINFO, BITMAPINFOHEADER, CreateCompatibleDC, DIB_RGB_COLORS, DeleteDC,
    DeleteObject, GetDIBits, GetObjectW, HBITMAP, HDC, HGDIOBJ,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::{
    DestroyIcon, GetIconInfo, GetSystemMetrics, HICON, ICONINFO, IDI_APPLICATION, IMAGE_FLAGS,
    IMAGE_ICON, LR_DEFAULTCOLOR, LR_SHARED, LoadIconW, LoadImageW, SM_CXICON, SM_CXSMICON,
    SM_CYICON, SM_CYSMICON,
};
use windows::core::PCWSTR;

const APP_ICON_RESOURCE_ID: usize = 1;

/// Premultiplied BGRA pixels of the application logo.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct AppIconPixels {
    width: u32,
    height: u32,
    bgra: Vec<u8>,
}

impl AppIconPixels {
    /// Loads the logo rendered at `size` pixels from the embedded icon.
    pub(crate) fn load(size: u32) -> Option<Self> {
        let size = size.clamp(16, 256) as i32;
        let icon = load_handle(size, size, LR_DEFAULTCOLOR)?;
        // SAFETY: `icon` is an owned handle from LoadImageW and stays alive until DestroyIcon.
        let pixels = unsafe { extract_icon(icon) };
        // SAFETY: `icon` was loaded without LR_SHARED and is no longer used.
        let _ = unsafe { DestroyIcon(icon) };
        pixels
    }

    /// Pixels ready for `ID2D1RenderTarget::CreateBitmap`.
    pub(crate) fn premultiplied_bgra(&self) -> &[u8] {
        &self.bgra
    }

    pub(crate) fn width(&self) -> u32 {
        self.width
    }

    pub(crate) fn height(&self) -> u32 {
        self.height
    }
}

/// Shared large application icon for window classes.
pub(crate) fn large() -> HICON {
    shared_icon(false)
}

/// Shared small application icon for window classes and the tray.
pub(crate) fn small() -> HICON {
    shared_icon(true)
}

fn shared_icon(small: bool) -> HICON {
    let (cx_metric, cy_metric) = if small {
        (SM_CXSMICON, SM_CYSMICON)
    } else {
        (SM_CXICON, SM_CYICON)
    };
    // SAFETY: GetSystemMetrics has no preconditions and returns the system metric.
    let cx = unsafe { GetSystemMetrics(cx_metric) }.max(16);
    // SAFETY: same as above.
    let cy = unsafe { GetSystemMetrics(cy_metric) }.max(16);
    if let Some(icon) = load_handle(cx, cy, LR_DEFAULTCOLOR | LR_SHARED) {
        return icon;
    }
    tracing::warn!("application icon resource is unavailable; using the stock icon");
    // SAFETY: IDI_APPLICATION is a shared system icon and needs no destruction.
    unsafe { LoadIconW(None, IDI_APPLICATION) }.unwrap_or_default()
}

fn load_handle(cx: i32, cy: i32, flags: IMAGE_FLAGS) -> Option<HICON> {
    // SAFETY: a null module name requests the current executable's module handle.
    let module = unsafe { GetModuleHandleW(PCWSTR::null()) }.ok()?;
    let name = PCWSTR(APP_ICON_RESOURCE_ID as *const u16);
    // SAFETY: build.rs embeds the icon under resource id 1 in this module.
    let handle =
        unsafe { LoadImageW(Some(HINSTANCE(module.0)), name, IMAGE_ICON, cx, cy, flags) }.ok()?;
    Some(HICON(handle.0))
}

struct GdiBitmap(HBITMAP);

impl Drop for GdiBitmap {
    fn drop(&mut self) {
        if !self.0.0.is_null() {
            // SAFETY: this bitmap handle is owned by the guard and released once.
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

unsafe fn extract_icon(hicon: HICON) -> Option<AppIconPixels> {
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
    if height == 0 {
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
    Some(AppIconPixels {
        width,
        height,
        bgra,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn embedded_application_icon_is_loadable() {
        assert!(!small().0.is_null());
        assert!(!large().0.is_null());
        let pixels = AppIconPixels::load(32).expect("embedded app icon pixels");
        assert_eq!((pixels.width(), pixels.height()), (32, 32));
        assert_eq!(
            pixels.premultiplied_bgra().len(),
            32 * 32 * 4,
            "32x32 BGRA buffer"
        );
    }
}
