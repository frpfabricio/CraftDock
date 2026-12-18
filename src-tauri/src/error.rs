use std::fmt;

/// Error returned by the core and forwarded to the UI as a plain string message.
#[derive(Debug, Clone)]
pub struct ApiError {
    pub message: String,
    /// Application-level status code (kept for parity with the old HTTP API / tests).
    #[allow(dead_code)]
    pub code: u16,
    /// Upstream HTTP status, when the error came from a remote server.
    pub http_status: Option<u16>,
}

pub type ApiResult<T> = Result<T, ApiError>;

impl ApiError {
    pub fn new(message: impl Into<String>) -> Self {
        ApiError {
            message: message.into(),
            code: 400,
            http_status: None,
        }
    }
    pub fn with_code(message: impl Into<String>, code: u16) -> Self {
        ApiError {
            message: message.into(),
            code,
            http_status: None,
        }
    }
    pub fn not_found(message: impl Into<String>) -> Self {
        Self::with_code(message, 404)
    }
    pub fn internal(message: impl Into<String>) -> Self {
        Self::with_code(message, 500)
    }
    pub fn upstream(message: impl Into<String>, http_status: u16) -> Self {
        ApiError {
            message: message.into(),
            code: 502,
            http_status: Some(http_status),
        }
    }
}

impl fmt::Display for ApiError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for ApiError {}

impl serde::Serialize for ApiError {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.message)
    }
}

impl From<std::io::Error> for ApiError {
    fn from(e: std::io::Error) -> Self {
        ApiError::internal(e.to_string())
    }
}
