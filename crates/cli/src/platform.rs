use windows::Win32::System::Console::SetConsoleOutputCP;
use windows::Win32::UI::HiDpi::{
    DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetProcessDpiAwarenessContext,
};

/// Configures the process before any window or COM call.
///
/// * Per-monitor DPI awareness v2: window rectangles and UI Automation
///   coordinates are physical pixels, matching what Explorer reports.
/// * UTF-8 console output so Cyrillic window titles are readable.
pub fn init() {
    // SAFETY: both calls only affect this process and tolerate failure (for
    // example when no console is attached).
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let _ = SetConsoleOutputCP(65001);
    }
}
