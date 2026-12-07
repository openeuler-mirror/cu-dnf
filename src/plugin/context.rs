//! 插件上下文

use crate::plugin::hooks::{DownloadInfo, HookContext, InstallInfo, TransactionInfo};
use std::sync::Arc;

/// 插件上下文，提供插件访问核心功能的接口
pub struct PluginContext {
    config: Arc<dyn ConfigProvider>,
    repos: Arc<dyn RepoProvider>,
}

impl PluginContext {
    pub fn new(
        config: Arc<dyn ConfigProvider>,
        repos: Arc<dyn RepoProvider>,
    ) -> Self {
        Self { config, repos }
    }

    /// 获取配置值
    pub fn get_config(&self, key: &str) -> Option<String> {
        self.config.get(key)
    }

    /// 获取所有配置
    pub fn get_all_config(&self) -> Vec<(String, String)> {
        self.config.get_all()
    }

    /// 获取仓库列表
    pub fn get_repos(&self) -> Vec<String> {
        self.repos.list()
    }

    /// 获取启用的仓库列表
    pub fn get_enabled_repos(&self) -> Vec<String> {
        self.repos.enabled()
    }

    /// 获取仓库信息
    pub fn get_repo_info(&self, repo_id: &str) -> Option<RepoInfo> {
        self.repos.info(repo_id)
    }

    /// 检查是否为调试模式
    pub fn is_debug(&self) -> bool {
        self.config.get("debuglevel")
            .and_then(|v| v.parse().ok())
            .map(|v: u8| v >= 6)
            .unwrap_or(false)
    }

    /// 获取缓存目录
    pub fn get_cache_dir(&self) -> String {
        self.config.get("cachedir")
            .unwrap_or_else(|| "/var/cache/dnf".to_string())
    }

    /// 获取安装根目录
    pub fn get_installroot(&self) -> String {
        self.config.get("installroot")
            .unwrap_or_else(|| "/".to_string())
    }
}

impl HookContext for PluginContext {
    fn get_config(&self, key: &str) -> Option<String> {
        self.get_config(key)
    }

    fn get_repos(&self) -> Vec<String> {
        self.get_repos()
    }

    fn get_transaction_info(&self) -> Option<TransactionInfo> {
        todo!()
    }

    fn get_download_info(&self) -> Option<DownloadInfo> {
        todo!()
    }

    fn get_install_info(&self) -> Option<InstallInfo> {
        todo!()
    }
}

/// 配置提供者 trait
pub trait ConfigProvider: Send + Sync {
    fn get(&self, key: &str) -> Option<String>;
    fn get_all(&self) -> Vec<(String, String)>;
}

/// 仓库提供者 trait
pub trait RepoProvider: Send + Sync {
    fn list(&self) -> Vec<String>;
    fn enabled(&self) -> Vec<String>;
    fn info(&self, repo_id: &str) -> Option<RepoInfo>;
}

/// 仓库信息
#[derive(Debug, Clone)]
pub struct RepoInfo {
    pub id: String,
    pub name: String,
    pub baseurl: Option<String>,
    pub enabled: bool,
    pub priority: i32,
}

/// 默认配置提供者（空实现）
pub struct DefaultConfigProvider;

impl DefaultConfigProvider {
    pub fn new() -> Self {
        Self
    }
}

impl ConfigProvider for DefaultConfigProvider {
    fn get(&self, _key: &str) -> Option<String> {
        todo!()
    }

    fn get_all(&self) -> Vec<(String, String)> {
        todo!()
    }
}

/// 默认仓库提供者（空实现）
pub struct DefaultRepoProvider;

impl DefaultRepoProvider {
    pub fn new() -> Self {
        Self
    }
}

impl RepoProvider for DefaultRepoProvider {
    fn list(&self) -> Vec<String> {
        todo!()
    }

    fn enabled(&self) -> Vec<String> {
        todo!()
    }

    fn info(&self, _repo_id: &str) -> Option<RepoInfo> {
        todo!()
    }
}

/// 创建默认插件上下文
pub fn create_default_context() -> PluginContext {
    PluginContext::new(
        Arc::new(DefaultConfigProvider::new()),
        Arc::new(DefaultRepoProvider::new()),
    )
}

