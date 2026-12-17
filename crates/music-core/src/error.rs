use thiserror::Error;

/// Errors every provider maps its failures into, so the UI can treat them uniformly.
///
/// `Clone` so results can travel inside UI messages.
#[derive(Debug, Clone, Error, PartialEq, Eq)]
pub enum ProviderError {
    #[error("not authorized: check the username, password or API key")]
    Unauthorized,
    #[error("not found")]
    NotFound,
    #[error("network error: {0}")]
    Network(String),
    #[error("not supported by this provider: {0}")]
    Unsupported(&'static str),
    #[error("server error {code}: {message}")]
    Server { code: i64, message: String },
    #[error("unexpected response: {0}")]
    Decode(String),
    #[error("{0}")]
    Other(String),
}

pub type Result<T> = std::result::Result<T, ProviderError>;
