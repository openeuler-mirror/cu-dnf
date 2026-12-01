//! GPG signature verifier implementation

use super::gpg::{GpgConfig, GpgKey, GpgMode};
use super::signature::{SignatureInfo, VerifyResult, VerifyStatus};
use crate::config::RepoConfig;
use crate::error::{CuDnfError, Result};
use std::collections::HashMap;
use std::path::PathBuf;

/// 验证器错误
#[derive(Debug, Clone)]
pub enum VerifierError {
    /// 密钥加载失败
    KeyLoadFailed(String),
    /// 签名验证失败
    VerifyFailed(String),
    /// 包不存在
    PackageNotFound(String),
    /// 密钥不可用
    KeyUnavailable(String),
    /// 执行命令失败
    CommandFailed(String),
}

impl std::fmt::Display for VerifierError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            VerifierError::KeyLoadFailed(msg) => write!(f, "Failed to load GPG key: {}", msg),
            VerifierError::VerifyFailed(msg) => write!(f, "Signature verification failed: {}", msg),
            VerifierError::PackageNotFound(msg) => write!(f, "Package not found: {}", msg),
            VerifierError::KeyUnavailable(msg) => write!(f, "GPG key unavailable: {}", msg),
            VerifierError::CommandFailed(msg) => write!(f, "Command execution failed: {}", msg),
        }
    }
}

impl std::error::Error for VerifierError {}

impl From<VerifierError> for CuDnfError {
    fn from(err: VerifierError) -> Self {
        match err {
            VerifierError::KeyLoadFailed(msg) => CuDnfError::GpgError(msg),
            VerifierError::VerifyFailed(msg) => CuDnfError::GpgError(msg),
            VerifierError::PackageNotFound(msg) => CuDnfError::PackageNotFound(msg),
            VerifierError::KeyUnavailable(msg) => CuDnfError::GpgError(msg),
            VerifierError::CommandFailed(msg) => CuDnfError::GpgError(msg),
        }
    }
}

/// GPG 上下文
pub struct GpgContext {
    /// 配置
    config: GpgConfig,
    /// 已加载的密钥
    loaded_keys: HashMap<String, GpgKey>,
    /// 缓存的验证结果
    cache: HashMap<String, VerifyResult>,
}

impl GpgContext {
    /// 创建新的 GPG 上下文
    pub fn new(config: GpgConfig) -> Self {
        Self {
            config: config.clone(),
            loaded_keys: HashMap::new(),
            cache: HashMap::new(),
        }
    }

    /// 从仓库配置创建 GPG 上下文
    pub fn from_repo_config(repo_config: &RepoConfig) -> Self {
        let config = GpgConfig {
            mode: if repo_config.gpgcheck {
                GpgMode::Strict
            } else {
                GpgMode::None
            },
            ..Default::default()
        };

        let mut context = Self::new(config);

        // 如果仓库配置了 gpgkey，加载密钥
        if !repo_config.gpgkey.is_empty() {
            for gpgkey in &repo_config.gpgkey {
                let key = GpgKey::from_url(
                    gpgkey.split('/').last().unwrap_or("unknown").to_string(),
                    gpgkey.clone(),
                );
                context.add_key(key);
            }
        }

        context
    }

    /// 添加密钥
    pub fn add_key(&mut self, key: GpgKey) {
        self.loaded_keys.insert(key.id.clone(), key);
    }

    /// 获取密钥
    pub fn get_key(&self, key_id: &str) -> Option<&GpgKey> {
        self.loaded_keys.get(key_id)
    }

    /// 获取配置
    pub fn config(&self) -> &GpgConfig {
        &self.config
    }

    /// 检查是否启用验证
    pub fn is_verification_enabled(&self) -> bool {
        self.config.is_enabled()
    }

    /// 验证包签名
    pub fn verify_package(&mut self, package_path: &str, package_name: &str) -> VerifyResult {
        // 如果禁用验证，直接返回通过
        if !self.is_verification_enabled() {
            tracing::debug!(
                "GPG check is disabled, skipping verification for {}",
                package_name
            );
            return VerifyResult::valid(package_name.to_string());
        }

        // 检查缓存
        if let Some(cached) = self.cache.get(package_path) {
            return cached.clone();
        }

        // 执行验证
        let result = self.perform_verification(package_path, package_name);

        // 缓存结果
        self.cache.insert(package_path.to_string(), result.clone());

        result
    }

    /// 执行实际验证
    fn perform_verification(&self, package_path: &str, package_name: &str) -> VerifyResult {
        // 首先确保有可用的密钥
        if self.loaded_keys.is_empty() {
            // 尝试从系统导入密钥
            if let Ok(system_keys) = self.load_system_keys() {
                if system_keys.is_empty() {
                    return VerifyResult::key_not_found(
                        package_name.to_string(),
                        "No GPG key available".to_string(),
                    );
                }
                // 将系统密钥添加到上下文中（不保存到loaded_keys，只用于验证）
                return self.verify_with_system_keys(package_path, package_name, &system_keys);
            } else {
                return VerifyResult::key_not_found(
                    package_name.to_string(),
                    "No GPG key configured".to_string(),
                );
            }
        }

        // 使用已加载的密钥进行验证
        self.verify_with_loaded_keys(package_path, package_name)
    }

    /// 使用已加载的密钥验证包
    fn verify_with_loaded_keys(&self, package_path: &str, package_name: &str) -> VerifyResult {
        // 检查包文件是否存在
        let path = PathBuf::from(package_path);
        if !path.exists() {
            return VerifyResult::invalid(
                package_name.to_string(),
                format!("Package file not found: {}", package_path),
            );
        }

        // 首先尝试导入已加载的密钥到RPM
        for key in self.loaded_keys.values() {
            if let Err(e) = self.import_key_to_rpm(key) {
                tracing::warn!("Failed to import key {}: {}", key.id, e);
            }
        }

        // 使用rpm命令验证签名
        self.rpm_verify_signature(package_path, package_name)
    }

    /// 使用系统密钥验证包
    fn verify_with_system_keys(
        &self,
        package_path: &str,
        package_name: &str,
        _keys: &[GpgKey],
    ) -> VerifyResult {
        // 检查包文件是否存在
        let path = PathBuf::from(package_path);
        if !path.exists() {
            return VerifyResult::invalid(
                package_name.to_string(),
                format!("Package file not found: {}", package_path),
            );
        }

        // 尝试使用rpm命令验证签名（rpm会使用已导入的系统密钥）
        self.rpm_verify_signature(package_path, package_name)
    }

    /// 使用rpm命令验证签名
    fn rpm_verify_signature(&self, package_path: &str, package_name: &str) -> VerifyResult {
        // 使用rpm --checksig命令验证签名
        let output = crate::rpm::command()
            .args(["--checksig", package_path])
            .output();

        match output {
            Ok(result) => {
                let stdout = String::from_utf8_lossy(&result.stdout);
                let stderr = String::from_utf8_lossy(&result.stderr);
                let output_str = format!("{}{}", stdout, stderr);

                // rpm --checksig 返回以下标识：
                // - OK: 签名验证通过
                // - NOKEY: 密钥未找到
                // - BAD: 签名无效
                // - FAILURE: 验证失败

                if output_str.contains("OK")
                    && !output_str.contains("NOKEY")
                    && !output_str.contains("BAD")
                {
                    // 提取密钥ID（如果可用）
                    let key_id = self.extract_key_id_from_output(&output_str);

                    let mut sig_info = SignatureInfo::new(key_id.clone());
                    sig_info.status = VerifyStatus::Valid;

                    VerifyResult {
                        status: VerifyStatus::Valid,
                        error_message: None,
                        signature_info: Some(sig_info),
                        key_fingerprint: Some(key_id),
                        package_name: Some(package_name.to_string()),
                    }
                } else if output_str.contains("NOKEY") {
                    VerifyResult::key_not_found(
                        package_name.to_string(),
                        "GPG key not found in RPM database".to_string(),
                    )
                } else if output_str.contains("BAD") || output_str.contains("FAILURE") {
                    VerifyResult::invalid(
                        package_name.to_string(),
                        format!("Signature verification failed: {}", output_str.trim()),
                    )
                } else {
                    // 不确定的状态，视为验证失败
                    VerifyResult::invalid(
                        package_name.to_string(),
                        format!("Unknown verification result: {}", output_str.trim()),
                    )
                }
            }
            Err(e) => VerifyResult::invalid(
                package_name.to_string(),
                format!("Failed to execute rpm --checksig: {}", e),
            ),
        }
    }

    /// 从rpm输出中提取密钥ID
    fn extract_key_id_from_output(&self, output: &str) -> String {
        // 尝试从输出中提取密钥ID
        // 输出格式通常类似于：bash-5.1.8-3.oe2203.x86_64: (RSA, MD5, SHA1: OK)
        // 或者：bash-5.1.8-3.oe2203.x86_64: (RSA, SHA256, ID: ABC123DEF456): OK

        // 查找ID:模式
        if let Some(start) = output.find("ID:") {
            let rest = &output[start + 3..];
            // 跳过空格，提取ID（通常是16进制字符串）
            let id: String = rest
                .chars()
                .skip_while(|c| c.is_whitespace())
                .take_while(|c| c.is_alphanumeric())
                .collect();
            if !id.is_empty() {
                return id;
            }
        }

        "unknown".to_string()
    }

    /// 导入密钥到RPM数据库
    fn import_key_to_rpm(&self, key: &GpgKey) -> Result<()> {
        // 如果有本地路径，导入密钥
        if let Some(ref local_path) = key.local_path {
            if local_path.exists() {
                let output = crate::rpm::command()
                    .args(["--import", local_path.to_str().unwrap_or("")])
                    .output()
                    .map_err(|e| VerifierError::CommandFailed(e.to_string()))?;

                if !output.status.success() {
                    let stderr = String::from_utf8_lossy(&output.stderr);
                    tracing::warn!("Failed to import key from {:?}: {}", local_path, stderr);
                } else {
                    tracing::info!("Successfully imported GPG key from {:?}", local_path);
                }
            }
        }

        // 如果有远程URL，尝试下载并导入
        if let Some(ref url) = key.url {
            if url.starts_with("http://")
                || url.starts_with("https://")
                || url.starts_with("ftp://")
            {
                // 下载密钥到临时文件
                let temp_dir = std::env::temp_dir();
                let key_filename = url.split('/').last().unwrap_or("gpg.key");
                let temp_path = temp_dir.join(key_filename);

                // 下载密钥
                if let Ok(response) = reqwest::blocking::get(url) {
                    if let Ok(bytes) = response.bytes() {
                        if std::fs::write(&temp_path, &bytes).is_ok() {
                            let _ = self.import_key_from_path(&temp_path);
                            let _ = std::fs::remove_file(&temp_path);
                        }
                    }
                }
            }
        }

        Ok(())
    }

    /// 从文件路径导入密钥
    pub fn import_key_from_path(&self, path: &PathBuf) -> Result<()> {
        let output = crate::rpm::command()
            .args(["--import", path.to_str().unwrap_or("")])
            .output()
            .map_err(|e| VerifierError::CommandFailed(e.to_string()))?;

        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            return Err(VerifierError::KeyLoadFailed(stderr.to_string()).into());
        }

        tracing::info!("Successfully imported GPG key from {:?}", path);
        Ok(())
    }

    /// 从系统加载密钥
    fn load_system_keys(&self) -> Result<Vec<GpgKey>> {
        let mut keys = Vec::new();

        // 检查常见的 GPG 密钥目录，首先检查自定义密钥目录
        let mut key_paths = Vec::new();

        // 添加自定义密钥目录（如果配置）
        if let Some(ref custom_key_dir) = self.config.key_dir {
            key_paths.push(custom_key_dir.clone());
        }

        // 添加默认密钥目录（`--installroot` 时读根目录下的那份，P6）
        key_paths.extend(vec![
            crate::rpm::under_root("/etc/pki/rpm-gpg"),
            crate::rpm::under_root("/etc/yum/vars/gpgkey"),
            PathBuf::from("/usr/share/distribution-gpg-keys"),
            crate::rpm::under_root("/etc/dnf/protected.d"),
        ]);

        for key_dir in key_paths {
            if key_dir.exists() && key_dir.is_dir() {
                if let Ok(entries) = std::fs::read_dir(&key_dir) {
                    for entry in entries.flatten() {
                        let path = entry.path();
                        if path.extension().map(|e| e == "gpg").unwrap_or(false)
                            || path.extension().map(|e| e == "key").unwrap_or(false)
                            || path.extension().map(|e| e == "pub").unwrap_or(false)
                        {
                            let id = path
                                .file_name()
                                .and_then(|n| n.to_str())
                                .unwrap_or("unknown")
                                .to_string();
                            keys.push(GpgKey::from_local_path(id, path));
                        }
                    }
                }
            }
        }

        // 如果系统目录没有密钥，尝试从RPM数据库获取已导入的密钥信息
        if keys.is_empty() {
            if let Ok(rpm_keys) = self.get_imported_rpm_keys() {
                keys.extend(rpm_keys);
            }
        }

        Ok(keys)
    }

    /// 获取RPM数据库中已导入的密钥信息
    fn get_imported_rpm_keys(&self) -> Result<Vec<GpgKey>> {
        let mut keys = Vec::new();

        // 使用rpm -qa --qf查看已导入的GPG密钥
        let output = crate::rpm::command()
            .args([
                "-qa",
                "--qf",
                "%{NAME}-%{VERSION}-%{RELEASE}.%{ARCH}: %{SIGGPG_UID}\n",
            ])
            .output();

        if let Ok(result) = output {
            let stdout = String::from_utf8_lossy(&result.stdout);
            for line in stdout.lines() {
                if line.contains("@") {
                    // 从密钥UID中提取ID
                    let parts: Vec<&str> = line.split(':').collect();
                    if parts.len() == 2 {
                        let key_id = parts[1].trim().to_string();
                        keys.push(GpgKey::from_url(
                            key_id.clone(),
                            format!("system-imported:{}", key_id),
                        ));
                    }
                }
            }
        }

        Ok(keys)
    }

    /// 导入所有已加载的密钥到RPM
    pub fn import_all_keys(&self) -> Result<()> {
        for key in self.loaded_keys.values() {
            self.import_key_to_rpm(key)?;
        }
        Ok(())
    }

    /// 直接验证 RPM 包的 GPG 签名（使用 RPM 数据库已导入的密钥）
    ///
    /// 此方法不依赖内部缓存或配置模式，直接调用 `rpm --checksig`
    /// 验证指定的 RPM 包文件。适用于 CLI 层面的签名检查。
    pub fn verify_package_signature(&self, package_path: &str, package_name: &str) -> VerifyResult {
        let path = PathBuf::from(package_path);
        if !path.exists() {
            return VerifyResult::invalid(
                package_name.to_string(),
                format!("Package file not found: {}", package_path),
            );
        }
        self.rpm_verify_signature(package_path, package_name)
    }

    /// 清除缓存
    pub fn clear_cache(&mut self) {
        self.cache.clear();
    }

    /// 获取缓存统计
    pub fn cache_stats(&self) -> (usize, usize) {
        let valid = self.cache.values().filter(|r| r.is_valid()).count();
        let invalid = self.cache.len() - valid;
        (valid, invalid)
    }
}

impl Default for GpgContext {
    fn default() -> Self {
        Self::new(GpgConfig::default())
    }
}

/// 包验证器
pub struct PackageVerifier {
    /// GPG 上下文
    gpg_context: GpgContext,
    /// 全局 GPG 检查是否启用
    gpgcheck_enabled: bool,
}

impl PackageVerifier {
    /// 创建新的包验证器
    pub fn new(gpgcheck_enabled: bool) -> Self {
        let config = if gpgcheck_enabled {
            GpgConfig::strict()
        } else {
            GpgConfig::disabled()
        };
        Self {
            gpg_context: GpgContext::new(config),
            gpgcheck_enabled,
        }
    }

    /// 从仓库配置创建验证器
    pub fn from_repo_config(repo_config: &RepoConfig) -> Self {
        let gpg_enabled = repo_config.gpgcheck && repo_config.enabled;
        Self {
            gpg_context: GpgContext::from_repo_config(repo_config),
            gpgcheck_enabled: gpg_enabled,
        }
    }

    /// 验证单个包
    pub fn verify(&mut self, package_path: &str, package_name: &str) -> VerifyResult {
        if !self.gpgcheck_enabled {
            tracing::debug!(
                "GPG check is disabled, skipping verification for {}",
                package_name
            );
            return VerifyResult::valid(package_name.to_string());
        }

        self.gpg_context.verify_package(package_path, package_name)
    }

    /// 验证多个包
    pub fn verify_batch(&mut self, packages: &[(&str, &str)]) -> Vec<VerifyResult> {
        packages
            .iter()
            .map(|(path, name)| self.verify(path, name))
            .collect()
    }

    /// 检查验证失败时是否终止
    pub fn should_abort_on_failure(&self, result: &VerifyResult) -> bool {
        if result.is_valid() {
            return false;
        }

        match self.gpg_context.config().mode {
            GpgMode::Strict => true,   // 严格模式：必须终止
            GpgMode::Relaxed => false, // 宽松模式：记录警告但继续
            GpgMode::None => false,    // 无验证模式：不会发生
        }
    }

    /// 导入所有已配置的密钥到RPM
    pub fn import_keys(&self) -> Result<()> {
        self.gpg_context.import_all_keys()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_gpg_context_new() {
        let context = GpgContext::new(GpgConfig::default());
        assert!(context.is_verification_enabled());
    }

    #[test]
    fn test_gpg_context_disabled() {
        let context = GpgContext::new(GpgConfig::disabled());
        assert!(!context.is_verification_enabled());
    }

    #[test]
    fn test_gpg_context_add_key() {
        let mut context = GpgContext::new(GpgConfig::default());
        let key = GpgKey::from_url(
            "test-key".to_string(),
            "http://example.com/key.gpg".to_string(),
        );
        context.add_key(key);

        assert!(context.get_key("test-key").is_some());
    }

    #[test]
    fn test_package_verifier_disabled() {
        let mut verifier = PackageVerifier::new(false);
        let result = verifier.verify("/path/to/package.rpm", "test-package");
        assert!(result.is_valid());
    }

    #[test]
    fn test_should_abort_on_failure_strict() {
        let strict_verifier = PackageVerifier::new(true);
        let failed_result = VerifyResult::invalid("test".to_string(), "Error".to_string());

        assert!(strict_verifier.should_abort_on_failure(&failed_result));
    }

    #[test]
    fn test_cache_stats() {
        let mut context = GpgContext::new(GpgConfig::default());

        // 初始缓存为空
        let (valid, invalid) = context.cache_stats();
        assert_eq!(valid, 0);
        assert_eq!(invalid, 0);

        // 添加一些缓存结果
        context.cache.insert(
            "/path1".to_string(),
            VerifyResult::valid("pkg1".to_string()),
        );
        context.cache.insert(
            "/path2".to_string(),
            VerifyResult::invalid("pkg2".to_string(), "err".to_string()),
        );

        let (valid, invalid) = context.cache_stats();
        assert_eq!(valid, 1);
        assert_eq!(invalid, 1);
    }

    #[test]
    fn test_clear_cache() {
        let mut context = GpgContext::new(GpgConfig::default());

        context
            .cache
            .insert("/path".to_string(), VerifyResult::valid("pkg".to_string()));
        assert!(!context.cache.is_empty());

        context.clear_cache();
        assert!(context.cache.is_empty());
    }

    #[test]
    fn test_extract_key_id_from_output() {
        let context = GpgContext::new(GpgConfig::default());

        // 测试正常输出
        let output = "bash-5.1.8-3.oe2203.x86_64: (RSA, SHA256, ID: ABC123DEF456): OK";
        let key_id = context.extract_key_id_from_output(output);
        assert_eq!(key_id, "ABC123DEF456");

        // 测试没有ID的输出
        let output2 = "bash-5.1.8-3.oe2203.x86_64: (RSA, MD5, SHA1: OK)";
        let key_id2 = context.extract_key_id_from_output(output2);
        assert_eq!(key_id2, "unknown");
    }
}
