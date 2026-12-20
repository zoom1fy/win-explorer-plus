//! Win32 clipboard writer used by the settings window.

use anyhow::{Context, anyhow};
use windows::Win32::Foundation::{GlobalFree, HANDLE};
use windows::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData,
};
use windows::Win32::System::Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalUnlock};
use windows::Win32::System::Ole::CF_UNICODETEXT;

/// Replaces the clipboard contents with `text` as NUL-terminated UTF-16.
///
/// Returns an error when another application holds the clipboard open or when
/// Windows rejects any step of the transfer.
pub(crate) fn copy_text(text: &str) -> anyhow::Result<()> {
    let buffer = utf16_with_nul(text);
    // SAFETY: `None` associates the clipboard with the current task; the call
    // fails cleanly if another window holds the clipboard open.
    unsafe { OpenClipboard(None) }.context("open the clipboard")?;
    let written = write_clipboard_text(&buffer);
    // SAFETY: the clipboard was opened by this thread above and is closed on
    // every path, whether writing succeeded or failed.
    let closed = unsafe { CloseClipboard() };
    written?;
    closed.context("close the clipboard")
}

fn write_clipboard_text(buffer: &[u16]) -> anyhow::Result<()> {
    // SAFETY: the clipboard is open and owned by the current thread.
    unsafe { EmptyClipboard() }.context("empty the clipboard")?;

    let bytes = std::mem::size_of_val(buffer);
    // SAFETY: `bytes` is the exact allocation size; GMEM_MOVEABLE returns a
    // movable global block that we own until it is freed or transferred.
    let memory =
        unsafe { GlobalAlloc(GMEM_MOVEABLE, bytes) }.context("allocate clipboard memory")?;

    // SAFETY: `memory` is a live movable global block; GlobalLock returns a
    // pointer valid for `bytes` bytes until the matching GlobalUnlock.
    let pointer = unsafe { GlobalLock(memory) };
    if pointer.is_null() {
        // SAFETY: the allocation is still owned by us because it was never
        // passed to SetClipboardData.
        let _ = unsafe { GlobalFree(Some(memory)) };
        return Err(anyhow!("lock clipboard memory"));
    }
    // SAFETY: `pointer` is non-null, writable for `bytes` bytes, and `buffer`
    // holds `bytes / 2` UTF-16 code units; the ranges do not overlap.
    unsafe {
        std::ptr::copy_nonoverlapping(buffer.as_ptr().cast::<u8>(), pointer.cast::<u8>(), bytes);
    }
    // SAFETY: `memory` is the handle locked above; unlocking balances GlobalLock.
    // A zero return with NO_ERROR is normal when the lock count reaches zero.
    let _ = unsafe { GlobalUnlock(memory) };

    let format = u32::from(CF_UNICODETEXT.0);
    // SAFETY: `memory` is a valid GMEM_MOVEABLE block containing a
    // NUL-terminated UTF-16 string; on success ownership transfers to the
    // system, so it must not be freed here.
    match unsafe { SetClipboardData(format, Some(HANDLE(memory.0))) } {
        Ok(_) => Ok(()),
        Err(error) => {
            // SAFETY: SetClipboardData failed, so ownership of the allocation
            // stayed with us and it can be freed.
            let _ = unsafe { GlobalFree(Some(memory)) };
            Err(error).context("set clipboard text")
        }
    }
}

fn utf16_with_nul(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encodes_text_as_utf16_with_nul_terminator() {
        assert_eq!(utf16_with_nul(""), [0]);
        assert_eq!(
            utf16_with_nul(r"C:\data"),
            [
                u16::from(b'C'),
                u16::from(b':'),
                u16::from(b'\\'),
                u16::from(b'd'),
                u16::from(b'a'),
                u16::from(b't'),
                u16::from(b'a'),
                0,
            ]
        );
        assert_eq!(utf16_with_nul("A😀"), [0x0041, 0xD83D, 0xDE00, 0]);
    }
}
