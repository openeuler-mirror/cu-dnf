//! Common action functions and executor

use crate::config::RepoConfig;
use crate::error::{CuDnfError, Result};
use crate::solver::{SolverResult, Transaction, TransactionExecutor, TransactionExecutorConfig};
use std::collections::HashMap;
use std::path::PathBuf;

/// 动作执行器
/// 负责协调包管理操作的执行，包括下载、验证、安装等
pub struct ActionExecutor {
    /// 下载目录
    download_dir: Option<PathBuf>,
    /// 是否仅下载不安装
    download_only: bool,
    /// 是否跳过 GPG 验证 (--nogpgcheck)
    skip_gpgcheck: bool,
    /// 仓库 ID → baseurl 映射
    repo_urls: HashMap<String, String>,
    /// 生效的仓库配置（用于判断 gpgcheck 是否需要签名校验）
    repos: Vec<RepoConfig>,
}

impl ActionExecutor {
    /// 默认 RPM 下载目录（`--installroot` 时放到根目录下，P6）
    pub fn default_download_dir() -> PathBuf {
        crate::rpm::under_root("/var/cache/cu-dnf/packages")
    }

    /// 创建新的执行器
    pub fn new() -> Self {
        Self {
            download_dir: None,
            download_only: false,
            skip_gpgcheck: false,
            repo_urls: HashMap::new(),
            repos: Vec::new(),
        }
    }

    /// 从配置创建执行器
    pub fn from_repos(repos: &[RepoConfig]) -> Self {
        let mut repo_urls = HashMap::new();
        for repo in repos {
            if repo.enabled {
                if let Some(baseurl) = repo.baseurl.first() {
                    repo_urls.insert(repo.id.clone(), baseurl.clone());
                }
            }
        }
        Self {
            download_dir: None,
            download_only: false,
            skip_gpgcheck: false,
            repo_urls,
            repos: repos.to_vec(),
        }
    }

    /// 设置下载目录
    pub fn with_download_dir(mut self, dir: PathBuf) -> Self {
        self.download_dir = Some(dir);
        self
    }

    /// 设置仅下载模式
    pub fn with_download_only(mut self, enabled: bool) -> Self {
        self.download_only = enabled;
        self
    }

    /// 设置跳过 GPG 验证
    pub fn with_skip_gpgcheck(mut self, skip: bool) -> Self {
        self.skip_gpgcheck = skip;
        self
    }

    /// 设置仓库 URL 映射
    pub fn with_repo_urls(mut self, urls: HashMap<String, String>) -> Self {
        self.repo_urls = urls;
        self
    }

    /// 获取仓库 URL 映射
    pub fn repo_urls(&self) -> &HashMap<String, String> {
        &self.repo_urls
    }

    /// 执行安装事务
    pub fn execute_transaction(
        &self,
        transaction: &Transaction,
        _solver_result: &SolverResult,
    ) -> Result<TransactionResult> {
        if transaction.is_empty() {
            return Ok(TransactionResult {
                success: true,
                installed: Vec::new(),
                removed: Vec::new(),
                failed: Vec::new(),
                errors: Vec::new(),
            });
        }

        // 构建 TransactionExecutor 并执行
        let mut config = TransactionExecutorConfig::default();
        let download_dir = self
            .download_dir
            .clone()
            .unwrap_or_else(Self::default_download_dir);

        if self.download_only {
            // 仅下载模式：跳过磁盘/权限检查，下载完就不再改动系统（T-22）
            config.check_disk_space = false;
            config.check_permissions = false;
            config.download_only = true;
        }

        // 任一启用仓库开启 gpgcheck 即执行签名校验；--nogpgcheck 走 Disabled
        config.gpg_policy = crate::package::GpgPolicy::from_gpgcheck(
            !self.skip_gpgcheck && self.repos.iter().any(|r| r.enabled && r.gpgcheck),
        );

        let mut executor = TransactionExecutor::with_config(config)
            .with_download_dir(download_dir)
            .with_repo_urls(self.repo_urls.clone());

        match executor.execute(transaction) {
            Ok(progress) => {
                let mut result = TransactionResult::success();

                // `--downloadonly`：包只进了下载目录，没有被真正安装/卸载
                if self.download_only {
                    tracing::info!("Download only: skipped installing the transaction");
                    return Ok(result);
                }

                for item in &transaction.items {
                    match item.action {
                        crate::solver::TransactionAction::Install
                        | crate::solver::TransactionAction::Upgrade
                        | crate::solver::TransactionAction::Downgrade
                        | crate::solver::TransactionAction::Reinstall => {
                            result.add_installed(item.nevra.to_string());
                        }
                        crate::solver::TransactionAction::Remove => {
                            result.add_removed(item.nevra.to_string());
                        }
                        _ => {}
                    }
                }
                tracing::info!("Transaction completed: {:?}", progress);
                Ok(result)
            }
            Err(e) => {
                let msg = e.to_string();
                Ok(TransactionResult::failure(&msg))
            }
        }
    }

    /// 验证已下载的包文件
    ///
    /// 目前校验 RPM 文件的摘要（checksum），与下载阶段 `TransactionExecutor`
    /// 使用的逻辑一致；`expected` 为仓库元数据给出的校验和，缺失时跳过校验。
    /// GPG 签名校验见 T-04。
    pub fn verify_package(&self, path: &PathBuf, expected: Option<&str>) -> Result<bool> {
        crate::package::verify_file_checksum(path, expected)?;
        Ok(true)
    }

    /// 下载包
    pub fn download_packages(
        &self,
        _packages: &[String],
        _dest_dir: &PathBuf,
    ) -> Result<Vec<PathBuf>> {
        // TODO: 实现包下载逻辑
        Ok(Vec::new())
    }

    /// 检查磁盘空间
    pub fn check_disk_space(&self, _required: u64) -> Result<bool> {
        // TODO: 实现磁盘空间检查
        Ok(true)
    }

    /// 准备安装目录
    pub fn prepare_install_dirs(&self) -> Result<()> {
        // TODO: 创建必要的临时目录
        Ok(())
    }
}

impl Default for ActionExecutor {
    fn default() -> Self {
        Self::new()
    }
}

/// 事务执行结果
#[derive(Debug, Clone)]
pub struct TransactionResult {
    /// 是否成功
    pub success: bool,
    /// 已安装的包列表
    pub installed: Vec<String>,
    /// 已删除的包列表
    pub removed: Vec<String>,
    /// 失败的包列表
    pub failed: Vec<String>,
    /// 错误信息列表
    pub errors: Vec<String>,
}

impl TransactionResult {
    /// 创建成功结果
    pub fn success() -> Self {
        Self {
            success: true,
            installed: Vec::new(),
            removed: Vec::new(),
            failed: Vec::new(),
            errors: Vec::new(),
        }
    }

    /// 创建失败结果
    pub fn failure(message: &str) -> Self {
        Self {
            success: false,
            installed: Vec::new(),
            removed: Vec::new(),
            failed: Vec::new(),
            errors: vec![message.to_string()],
        }
    }

    /// 添加已安装包
    pub fn add_installed(&mut self, package: String) {
        self.installed.push(package);
    }

    /// 添加已删除包
    pub fn add_removed(&mut self, package: String) {
        self.removed.push(package);
    }

    /// 添加失败包
    pub fn add_failed(&mut self, package: String, error: &str) {
        self.failed.push(package);
        self.errors.push(error.to_string());
    }

    /// 获取安装计数
    pub fn install_count(&self) -> usize {
        self.installed.len()
    }

    /// 获取删除计数
    pub fn remove_count(&self) -> usize {
        self.removed.len()
    }

    /// 获取失败计数
    pub fn failure_count(&self) -> usize {
        self.failed.len()
    }

    /// 获取总变更计数
    pub fn total_changes(&self) -> usize {
        self.installed.len() + self.removed.len()
    }

    /// 摘要
    pub fn summary(&self) -> String {
        if self.success {
            format!(
                "Transaction completed successfully.\n\
                 Installed:  {}\n\
                 Removed:    {}\n\
                 Failed:     {}",
                self.install_count(),
                self.remove_count(),
                self.failure_count()
            )
        } else {
            format!(
                "Transaction failed with {} error(s).\n\
                 Installed:  {}\n\
                 Removed:    {}\n\
                 Failed:     {}",
                self.errors.len(),
                self.install_count(),
                self.remove_count(),
                self.failure_count()
            )
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_action_executor_new() {
        let executor = ActionExecutor::new();
        assert!(executor.download_dir.is_none());
        assert!(!executor.download_only);
        assert!(!executor.skip_gpgcheck);
    }

    #[test]
    fn test_action_executor_with_options() {
        let executor = ActionExecutor::new()
            .with_download_dir(PathBuf::from("/tmp/downloads"))
            .with_download_only(true)
            .with_skip_gpgcheck(true);

        assert!(executor.download_dir.is_some());
        assert!(executor.download_only);
        assert!(executor.skip_gpgcheck);
    }

    #[test]
    fn test_verify_package_checksum() {
        let dir = std::env::temp_dir().join(format!("cu-dnf-verify-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("pkg.rpm");
        std::fs::write(&path, b"payload").unwrap();

        let expected =
            crate::package::file_checksum(&path, crate::package::ChecksumType::Sha256).unwrap();
        let executor = ActionExecutor::new();

        assert!(executor.verify_package(&path, Some(&expected)).unwrap());
        // 元数据未提供校验和时跳过校验
        assert!(executor.verify_package(&path, None).unwrap());
        // 内容被篡改时校验失败
        assert!(executor
            .verify_package(&path, Some(&"0".repeat(64)))
            .is_err());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_transaction_result_success() {
        let result = TransactionResult::success();
        assert!(result.success);
        assert!(result.installed.is_empty());
        assert!(result.failed.is_empty());
    }

    #[test]
    fn test_transaction_result_failure() {
        let result = TransactionResult::failure("Test error");
        assert!(!result.success);
        assert_eq!(result.errors.len(), 1);
    }

    #[test]
    fn test_transaction_result_add_installed() {
        let mut result = TransactionResult::success();
        result.add_installed("vim-9.0-1.x86_64".to_string());
        result.add_installed("bash-5.1-1.x86_64".to_string());

        assert_eq!(result.install_count(), 2);
    }

    #[test]
    fn test_transaction_result_add_removed() {
        let mut result = TransactionResult::success();
        result.add_removed("old-package-1.0.x86_64".to_string());

        assert_eq!(result.remove_count(), 1);
    }

    #[test]
    fn test_transaction_result_add_failed() {
        let mut result = TransactionResult::success();
        result.add_failed(
            "broken-package.x86_64".to_string(),
            "Signature verification failed",
        );

        assert_eq!(result.failure_count(), 1);
        assert_eq!(result.errors.len(), 1);
    }

    #[test]
    fn test_transaction_result_summary_success() {
        let mut result = TransactionResult::success();
        result.add_installed("pkg1".to_string());
        result.add_installed("pkg2".to_string());
        result.add_removed("old-pkg".to_string());

        let summary = result.summary();
        assert!(summary.contains("successfully"));
        assert!(summary.contains("Installed:  2"));
        assert!(summary.contains("Removed:    1"));
    }

    #[test]
    fn test_transaction_result_summary_failure() {
        let mut result = TransactionResult::failure("Test error");
        result.add_failed("pkg1".to_string(), "Error 1");

        let summary = result.summary();
        assert!(summary.contains("failed"));
    }

    #[test]
    fn test_transaction_result_total_changes() {
        let mut result = TransactionResult::success();
        result.add_installed("pkg1".to_string());
        result.add_installed("pkg2".to_string());
        result.add_removed("old-pkg".to_string());

        assert_eq!(result.total_changes(), 3);
    }
}
