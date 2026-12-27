//! Private window messages used between the tray window and worker threads.

use windows::Win32::UI::WindowsAndMessaging::WM_APP;

/// Tray icon callback (wParam = icon id, lParam = mouse message).
pub const WM_APP_TRAY: u32 = WM_APP + 1;
/// A worker thread updated the shared status string; refresh the tray tooltip.
pub const WM_APP_STATUS: u32 = WM_APP + 2;
/// lParam is a `Box<NotifyPayload>` pointer; show a tray notification.
pub const WM_APP_NOTIFY: u32 = WM_APP + 3;
/// Posted after startup to ask about restoring the previous boot's session.
pub const WM_APP_PROMPT_RESTORE: u32 = WM_APP + 4;
/// The shared tab cache was refreshed; the palette should rebuild its list.
pub const WM_APP_PALETTE_REFRESH: u32 = WM_APP + 5;
/// lParam is a `Box<RestoreProgressEvent>` pointer; update the restore-progress toast.
pub const WM_APP_RESTORE_PROGRESS: u32 = WM_APP + 6;
/// lParam is a `Box<SavePresetCandidates>` pointer; choose or save a preset.
pub const WM_APP_SAVE_PRESET_CANDIDATES: u32 = WM_APP + 7;
/// lParam is a `Box<UpdateEvent>` pointer; apply an update check result.
pub const WM_APP_UPDATE: u32 = WM_APP + 8;
