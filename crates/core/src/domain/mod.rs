//! Domain types shared by every layer.

mod error;
mod geometry;
mod ids;
mod location;
mod preset;
mod session;

pub use error::DomainError;
pub use geometry::{Environment, MonitorId, MonitorInfo, PixelRect, Placement};
pub use ids::{TabSlot, WindowHandle};
pub use location::{Location, LocationKind};
pub use preset::{Preset, PresetMeta};
pub use session::{
    MAX_LABEL_CHARS, ObservedTab, SCHEMA_VERSION, SessionSnapshot, SessionSource, TabSnapshot,
    UnixSeconds, WindowInfo, WindowSnapshot,
};
