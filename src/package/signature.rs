//! Signature information structures

use serde::{Deserialize, Serialize};

/// 签名类型
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum SignatureType {
    /// RSA
    #[default]
    Rsa,
    /// DSA
    Dsa,
    /// ECDSA
    Ecdsa,
    /// EdDSA
    Eddsa,
}

/// 验证状态
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum VerifyStatus {
    /// 未验证
    #[default]
    NotVerified,
    /// 验证通过
    Valid,
    /// 验证失败
    Invalid,
    /// 密钥不存在
    KeyNotFound,
    /// 签名不存在
    SignatureNotFound,
    /// 过期
    Expired,
}

/// 签名信息
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SignatureInfo {
    /// 签名类型
    pub signature_type: SignatureType,
    /// 密钥 ID
    pub key_id: String,
    /// 签名时间戳
    pub timestamp: Option<u64>,
    /// 验证状态
    pub status: VerifyStatus,
    /// 签名算法
    pub algorithm: Option<String>,
}

impl Default for SignatureInfo {
    fn default() -> Self {
        Self {
            signature_type: SignatureType::Rsa,
            key_id: String::new(),
            timestamp: None,
            status: VerifyStatus::NotVerified,
            algorithm: None,
        }
    }
}

impl SignatureInfo {
    /// 创建新的签名信息
    pub fn new(key_id: String) -> Self {
        Self {
            key_id,
            ..Default::default()
        }
    }

    /// 检查签名是否有效
    pub fn is_valid(&self) -> bool {
        self.status == VerifyStatus::Valid
    }

    /// 获取状态的描述
    pub fn status_description(&self) -> &'static str {
        match self.status {
            VerifyStatus::NotVerified => "Not verified",
            VerifyStatus::Valid => "Valid",
            VerifyStatus::Invalid => "Invalid signature",
            VerifyStatus::KeyNotFound => "Key not found",
            VerifyStatus::SignatureNotFound => "Signature not found",
            VerifyStatus::Expired => "Signature expired",
        }
    }
}

/// 验证结果
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VerifyResult {
    /// 验证状态
    pub status: VerifyStatus,
    /// 错误信息
    pub error_message: Option<String>,
    /// 签名详情
    pub signature_info: Option<SignatureInfo>,
    /// 密钥指纹
    pub key_fingerprint: Option<String>,
    /// 包名（被验证的包）
    pub package_name: Option<String>,
}

impl Default for VerifyResult {
    fn default() -> Self {
        Self {
            status: VerifyStatus::NotVerified,
            error_message: None,
            signature_info: None,
            key_fingerprint: None,
            package_name: None,
        }
    }
}

impl VerifyResult {
    /// 创建验证通过的结果
    pub fn valid(package_name: String) -> Self {
        Self {
            status: VerifyStatus::Valid,
            error_message: None,
            signature_info: None,
            key_fingerprint: None,
            package_name: Some(package_name),
        }
    }

    /// 创建验证失败的结果
    pub fn invalid(package_name: String, error: String) -> Self {
        Self {
            status: VerifyStatus::Invalid,
            error_message: Some(error),
            signature_info: None,
            key_fingerprint: None,
            package_name: Some(package_name),
        }
    }

    /// 创建密钥不存在的结果
    pub fn key_not_found(package_name: String, key_id: String) -> Self {
        Self {
            status: VerifyStatus::KeyNotFound,
            error_message: Some(format!("GPG key not found: {}", key_id)),
            signature_info: None,
            key_fingerprint: None,
            package_name: Some(package_name),
        }
    }

    /// 检查是否验证通过
    pub fn is_valid(&self) -> bool {
        self.status == VerifyStatus::Valid
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_signature_info_new() {
        let sig = SignatureInfo::new("ABC123".to_string());
        assert_eq!(sig.key_id, "ABC123");
        assert_eq!(sig.status, VerifyStatus::NotVerified);
    }

    #[test]
    fn test_signature_info_is_valid() {
        let mut sig = SignatureInfo::default();
        assert!(!sig.is_valid());

        sig.status = VerifyStatus::Valid;
        assert!(sig.is_valid());
    }

    #[test]
    fn test_verify_result_valid() {
        let result = VerifyResult::valid("bash".to_string());
        assert!(result.is_valid());
        assert_eq!(result.package_name, Some("bash".to_string()));
    }

    #[test]
    fn test_verify_result_invalid() {
        let result = VerifyResult::invalid("bash".to_string(), "Signature mismatch".to_string());
        assert!(!result.is_valid());
        assert_eq!(result.status, VerifyStatus::Invalid);
    }

    #[test]
    fn test_verify_result_key_not_found() {
        let result = VerifyResult::key_not_found("bash".to_string(), "ABC123".to_string());
        assert!(!result.is_valid());
        assert_eq!(result.status, VerifyStatus::KeyNotFound);
    }

    #[test]
    fn test_signature_status_description() {
        let sig = SignatureInfo::default();
        assert_eq!(sig.status_description(), "Not verified");

        let mut sig_valid = SignatureInfo::default();
        sig_valid.status = VerifyStatus::Valid;
        assert_eq!(sig_valid.status_description(), "Valid");
    }
}
