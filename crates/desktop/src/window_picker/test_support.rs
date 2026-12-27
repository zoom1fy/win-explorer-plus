//! Shared window_picker test fixtures.

use super::WindowCandidate;
use wxp_core::WindowHandle;

pub(super) fn handle(raw: isize) -> WindowHandle {
    WindowHandle::new(raw).expect("valid handle")
}

pub(super) fn candidate(
    raw: isize,
    title: &str,
    location: Option<&str>,
    tab_count: usize,
    minimized: bool,
) -> WindowCandidate {
    WindowCandidate::new(
        handle(raw),
        title.to_owned(),
        location.map(str::to_owned),
        tab_count,
        minimized,
    )
}
