use std::fmt;
use std::num::NonZeroIsize;

use serde::{Deserialize, Serialize};

/// Opaque handle of a top-level Explorer window.
///
/// The domain never dereferences it: validity is checked by the adapter
/// (`IsWindow`) right before use.
#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(transparent)]
pub struct WindowHandle(NonZeroIsize);

impl WindowHandle {
    /// Wraps a raw `HWND` value. Returns `None` for a null handle.
    pub fn new(raw: isize) -> Option<Self> {
        NonZeroIsize::new(raw).map(Self)
    }

    /// Returns the raw value.
    pub const fn get(self) -> isize {
        self.0.get()
    }
}

impl fmt::Debug for WindowHandle {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "WindowHandle(0x{:X})", self.0)
    }
}

impl fmt::Display for WindowHandle {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "0x{:X}", self.0)
    }
}

/// Address of a tab: its window plus the position within that window.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct TabSlot {
    pub window: WindowHandle,
    pub index: u32,
}
