use thiserror::Error;

/// Errors produced by domain validation.
///
/// Adapters translate their own errors into these where relevant; the domain
/// never leaks operating-system details.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum DomainError {
    #[error("location is empty")]
    EmptyLocation,

    #[error("unsupported location scheme: {0}")]
    UnsupportedScheme(String),

    #[error("invalid location: {0}")]
    InvalidLocation(String),

    #[error("invalid rectangle: width and height must be positive")]
    InvalidRect,

    #[error("a window must contain at least one tab")]
    EmptyTabList,

    #[error("active tab index {index} is out of range (tabs: {tabs})")]
    ActiveTabOutOfRange { index: usize, tabs: usize },

    #[error("invalid name: {0}")]
    InvalidName(&'static str),

    #[error("invalid alias: {0}")]
    InvalidAlias(&'static str),

    #[error("unsupported schema version {found} (supported: {supported})")]
    SchemaTooNew { found: u32, supported: u32 },
}
