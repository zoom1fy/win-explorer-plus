//! Application services.
//!
//! These orchestrate the ports (`Explorer`, `PresetStore`, `SessionStore`) and
//! contain no operating-system code. Implemented in phase 1:
//!
//! * `SessionService` — capture and restore a full session;
//! * `PresetService` — save/list/restore/rename/delete named presets.
//!
//! Both will delegate to a single shared `restore_windows` routine so the
//! restore logic exists in exactly one place.
