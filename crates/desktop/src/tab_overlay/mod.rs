//! Interactive tab-strip overlay for Explorer windows.
//!
//! A separate thread owns one borderless, no-activate popup per Explorer
//! window, positioned over the native `TabView` (whose screen rectangle comes
//! from UI Automation). The popup draws our own adaptive tabs with aliases,
//! colored folder glyphs, overflow scrolling and close buttons, and relays
//! clicks to Explorer through the existing UI Automation worker. The native
//! strip stays underneath untouched; the overlay never injects anything into
//! Explorer.
//!
//! The overlay thread never blocks on UI Automation: geometry requests and tab
//! actions run on short-lived worker threads and report back through a
//! channel. A high-resolution waitable timer keeps motion, hover and layout
//! animation smooth instead of inheriting the default 15.6 ms timer tick.

mod actions;
mod alias_editor;
mod app;
mod hit_test;
mod host;
mod layout;
mod render;
mod state;
#[cfg(test)]
mod test_support;
mod window;

pub use self::window::TabOverlayHandle;

pub(crate) use self::state::{OverlayHoverInfo, OverlayHoverRegistry, publish_overlay_hover};
#[cfg(test)]
pub(crate) use self::window::register_overlay_menu_class;

const OVERLAY_CLASS: &str = "WxpTabOverlay";
const OVERLAY_TITLE: &str = "WinExplorer+ Tabs";
const ALIAS_EDITOR_CLASS: &str = "WxpTabAliasEditor";
const ALIAS_EDITOR_TITLE: &str = "WinExplorer+ Alias";
const WAKE_CLASS: &str = "WxpTabOverlayWake";
const WAKE_TITLE: &str = "WinExplorer+ Overlay Wake";
