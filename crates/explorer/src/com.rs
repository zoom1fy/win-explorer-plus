use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx, CoUninitialize};
use wxp_core::ExplorerError;

/// Keeps COM initialized for the lifetime of the guard.
///
/// The CLI uses an STA because every shell object is created and released on
/// the same thread. The UI Automation worker (phase 1) will initialize itself
/// as MTA on its own thread.
pub struct ComGuard {
    active: bool,
}

impl ComGuard {
    pub fn init_sta() -> Result<Self, ExplorerError> {
        // SAFETY: `CoInitializeEx` is safe to call with a null reserved pointer.
        let result = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
        if result.is_err() {
            return Err(ExplorerError::com("CoInitializeEx", result.0));
        }
        Ok(Self { active: true })
    }
}

impl Drop for ComGuard {
    fn drop(&mut self) {
        if self.active {
            // SAFETY: balances the successful `CoInitializeEx` above.
            unsafe { CoUninitialize() };
        }
    }
}
