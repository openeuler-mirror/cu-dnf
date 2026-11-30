//! Error types for cu-dnf

use thiserror::Error;

// 前向声明
#[cfg(feature = "reqwest")]
use reqwest::Error as ReqwestError;

/// cu-dnf 错误类型
#[derive(Error, Debug)]
pub enum CuDnfError {
    #[error("Configuration error: {0}")]
    ConfigError(String),

    #[error("Repository error: {0}")]
    RepoError(String),

    #[error("Package error: {0}")]
    PackageError(String),

    #[error("Dependency error: {0}")]
    DependencyError(String),

    #[error("IO error: {0}")]
    IoError(#[from] std::io::Error),

    #[error("Network error: {0}")]
    NetworkError(String),

    #[error("Package not found: {0}")]
    PackageNotFound(String),

    #[error("Transaction error: {0}")]
    TransactionError(String),

    #[error("GPG verification failed: {0}")]
    GpgError(String),

    #[error("Permission denied")]
    PermissionDenied,

    #[error("Lock error: {0}")]
    LockError(String),

    #[error("History error: {0}")]
    HistoryError(String),

    #[error("Group error: {0}")]
    GroupError(String),

    #[error("Plugin error: {0}")]
    Plugin(String),
}

/// 实现 From<rusqlite::Error> for CuDnfError
impl From<rusqlite::Error> for CuDnfError {
    fn from(err: rusqlite::Error) -> Self {
        CuDnfError::HistoryError(err.to_string())
    }
}

/// 实现 From<serde_json::Error> for CuDnfError
impl From<serde_json::Error> for CuDnfError {
    fn from(err: serde_json::Error) -> Self {
        CuDnfError::HistoryError(err.to_string())
    }
}

/// 结果类型别名
pub type Result<T> = std::result::Result<T, CuDnfError>;

/// 实现 From<reqwest::Error> for CuDnfError
#[cfg(feature = "reqwest")]
impl From<ReqwestError> for CuDnfError {
    fn from(err: ReqwestError) -> Self {
        CuDnfError::NetworkError(err.to_string())
    }
}


