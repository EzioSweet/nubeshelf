use thiserror::Error;

#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum GraphError {
    #[error("resource not found")]
    NotFound,
    #[error("authorization rejected")]
    Unauthorized,
    #[error("OneDrive is not authorized yet")]
    NotConfigured,
    #[error("upstream request failed: {0}")]
    Upstream(String),
}
