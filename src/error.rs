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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_config_error() {
        let err = CuDnfError::ConfigError("Invalid config".to_string());
        assert_eq!(err.to_string(), "Configuration error: Invalid config");
    }

    #[test]
    fn test_repo_error() {
        let err = CuDnfError::RepoError("Repository not found".to_string());
        assert_eq!(err.to_string(), "Repository error: Repository not found");
    }

    #[test]
    fn test_package_error() {
        let err = CuDnfError::PackageError("Package corrupted".to_string());
        assert_eq!(err.to_string(), "Package error: Package corrupted");
    }

    #[test]
    fn test_dependency_error() {
        let err = CuDnfError::DependencyError("Unsatisfied dependency".to_string());
        assert_eq!(err.to_string(), "Dependency error: Unsatisfied dependency");
    }

    #[test]
    fn test_io_error() {
        let err = CuDnfError::IoError(std::io::Error::new(
            std::io::ErrorKind::NotFound,
            "File not found",
        ));
        assert!(err.to_string().contains("IO error"));
    }

    #[test]
    fn test_network_error() {
        let err = CuDnfError::NetworkError("Connection timeout".to_string());
        assert_eq!(err.to_string(), "Network error: Connection timeout");
    }

    #[test]
    fn test_package_not_found() {
        let err = CuDnfError::PackageNotFound("vim".to_string());
        assert_eq!(err.to_string(), "Package not found: vim");
    }

    #[test]
    fn test_transaction_error() {
        let err = CuDnfError::TransactionError("Transaction failed".to_string());
        assert_eq!(err.to_string(), "Transaction error: Transaction failed");
    }

    #[test]
    fn test_gpg_error() {
        let err = CuDnfError::GpgError("Signature mismatch".to_string());
        assert_eq!(
            err.to_string(),
            "GPG verification failed: Signature mismatch"
        );
    }

    #[test]
    fn test_permission_denied() {
        let err = CuDnfError::PermissionDenied;
        assert_eq!(err.to_string(), "Permission denied");
    }

    #[test]
    fn test_lock_error() {
        let err = CuDnfError::LockError("Cannot acquire lock".to_string());
        assert_eq!(err.to_string(), "Lock error: Cannot acquire lock");
    }

    #[test]
    fn test_error_debug() {
        let err = CuDnfError::PackageNotFound("test".to_string());
        let debug_str = format!("{:?}", err);
        assert!(debug_str.contains("PackageNotFound"));
    }

    #[test]
    fn test_result_type() {
        fn returns_result() -> Result<i32> {
            Ok(42)
        }
        fn returns_error() -> Result<i32> {
            Err(CuDnfError::PackageNotFound("test".to_string()))
        }

        assert_eq!(returns_result().unwrap(), 42);
        assert!(returns_error().is_err());
    }
}
