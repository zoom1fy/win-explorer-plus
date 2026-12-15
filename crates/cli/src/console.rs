use windows::Win32::System::Console::SetConsoleOutputCP;

/// Switches the console to UTF-8 so window titles with non-ASCII characters
/// are readable. A redirected stdout is unaffected.
pub fn init() {
    // SAFETY: the call only changes the console code page; failures are
    // harmless (for example when no console is attached).
    unsafe {
        let _ = SetConsoleOutputCP(65001);
    }
}
