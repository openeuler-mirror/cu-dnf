//! GPG key management

use serde::{Deserialize, Serialize};
use std::path::PathBuf;

/// GPG 密钥结构
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GpgKey {
    /// 密钥 ID
    pub id: String,
    /// 密钥名称
    pub name: Option<String>,
    /// 密钥 URL (远程)
    pub url: Option<String>,
    /// 本地密钥路径
    pub local_path: Option<PathBuf>,
    /// 密钥指纹
    pub fingerprint: Option<String>,
    /// 密钥是否可信
    pub trusted: bool,
    /// 密钥过期时间
    pub expires: Option<u64>,
}

impl GpgKey {
    /// 从 URL 创建密钥
    pub fn from_url(id: String, url: String) -> Self {
        Self {
            id,
            name: None,
            url: Some(url),
            local_path: None,
            fingerprint: None,
            trusted: false,
            expires: None,
        }
    }

    /// 从本地路径创建密钥
    pub fn from_local_path(id: String, path: PathBuf) -> Self {
        Self {
            id,
            name: None,
            url: None,
            local_path: Some(path),
            fingerprint: None,
            trusted: false,
            expires: None,
        }
    }

    /// 检查密钥是否可用
    pub fn is_available(&self) -> bool {
        self.url.is_some() || self.local_path.is_some()
    }

    /// 获取密钥的显示名称
    pub fn display_name(&self) -> String {
        if let Some(ref name) = self.name {
            name.clone()
        } else if let Some(ref path) = self.local_path {
            path.file_name()
                .and_then(|n| n.to_str())
                .unwrap_or(&self.id)
                .to_string()
        } else {
            self.id.clone()
        }
    }
}

impl Default for GpgKey {
    fn default() -> Self {
        Self {
            id: String::new(),
            name: None,
            url: None,
            local_path: None,
            fingerprint: None,
            trusted: false,
            expires: None,
        }
    }
}

/// GPG 验证模式
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum GpgMode {
    /// 严格模式：签名验证失败则终止操作
    #[default]
    Strict,
    /// 宽松模式：签名验证失败仅记录警告，继续执行
    Relaxed,
    /// 无验证：跳过 GPG 验证
    None,
}

impl GpgMode {
    /// 从布尔值创建模式
    pub fn from_bool(enabled: bool) -> Self {
        if enabled {
            GpgMode::Strict
        } else {
            GpgMode::None
        }
    }

    /// 检查是否启用验证
    pub fn is_enabled(&self) -> bool {
        !matches!(self, GpgMode::None)
    }

    /// 检查是否为严格模式
    pub fn is_strict(&self) -> bool {
        matches!(self, GpgMode::Strict)
    }
}

/// GPG 上下文配置
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GpgConfig {
    /// 验证模式
    pub mode: GpgMode,
    /// 允许不安全的 HTTP 密钥下载
    pub allow_insecure: bool,
    /// 密钥服务器
    pub key_server: Option<String>,
    /// 自定义密钥目录
    pub key_dir: Option<PathBuf>,
    /// 跳过已知密钥检查
    pub skip_unknown_keys: bool,
}

impl Default for GpgConfig {
    fn default() -> Self {
        Self {
            mode: GpgMode::Strict,
            allow_insecure: false,
            key_server: Some("keys.openpgp.org".to_string()),
            key_dir: None,
            skip_unknown_keys: false,
        }
    }
}

impl GpgConfig {
    /// 创建严格模式的配置
    pub fn strict() -> Self {
        Self {
            mode: GpgMode::Strict,
            ..Default::default()
        }
    }

    /// 创建宽松模式的配置
    pub fn relaxed() -> Self {
        Self {
            mode: GpgMode::Relaxed,
            ..Default::default()
        }
    }

    /// 创建禁用验证的配置
    pub fn disabled() -> Self {
        Self {
            mode: GpgMode::None,
            ..Default::default()
        }
    }

    /// 检查是否启用 GPG 验证
    pub fn is_enabled(&self) -> bool {
        self.mode.is_enabled()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_gpg_key_from_url() {
        let key = GpgKey::from_url(
            "ABC123".to_string(),
            "http://example.com/gpg.key".to_string(),
        );
        assert_eq!(key.id, "ABC123");
        assert_eq!(key.url, Some("http://example.com/gpg.key".to_string()));
        assert!(key.is_available());
    }

    #[test]
    fn test_gpg_key_from_local_path() {
        let key = GpgKey::from_local_path(
            "ABC123".to_string(),
            PathBuf::from("/etc/pki/rpm-gpg/RPM-GPG-KEY"),
        );
        assert_eq!(key.id, "ABC123");
        assert!(key.local_path.is_some());
        assert!(key.is_available());
    }

    #[test]
    fn test_gpg_key_display_name() {
        let key = GpgKey::from_url(
            "ABC123".to_string(),
            "http://example.com/gpg.key".to_string(),
        );
        assert_eq!(key.display_name(), "ABC123");
    }

    #[test]
    fn test_gpg_mode_from_bool() {
        assert_eq!(GpgMode::from_bool(true), GpgMode::Strict);
        assert_eq!(GpgMode::from_bool(false), GpgMode::None);
    }

    #[test]
    fn test_gpg_mode_is_enabled() {
        assert!(GpgMode::Strict.is_enabled());
        assert!(GpgMode::Relaxed.is_enabled());
        assert!(!GpgMode::None.is_enabled());
    }

    #[test]
    fn test_gpg_config_is_enabled() {
        let strict_config = GpgConfig::strict();
        assert!(strict_config.is_enabled());

        let disabled_config = GpgConfig::disabled();
        assert!(!disabled_config.is_enabled());
    }
}
