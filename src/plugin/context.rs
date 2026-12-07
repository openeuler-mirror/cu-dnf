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
        None
    }

    fn get_download_info(&self) -> Option<DownloadInfo> {
        None
    }

    fn get_install_info(&self) -> Option<InstallInfo> {
        None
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
        None
    }

    fn get_all(&self) -> Vec<(String, String)> {
        Vec::new()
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
        Vec::new()
    }

    fn enabled(&self) -> Vec<String> {
        Vec::new()
    }

    fn info(&self, _repo_id: &str) -> Option<RepoInfo> {
        None
    }
}

/// 创建默认插件上下文
pub fn create_default_context() -> PluginContext {
    PluginContext::new(
        Arc::new(DefaultConfigProvider::new()),
        Arc::new(DefaultRepoProvider::new()),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    #[test]
    fn test_default_config_provider() {
        let provider = DefaultConfigProvider::new();
        assert_eq!(provider.get("test"), None);
        assert_eq!(provider.get_all(), Vec::<(String, String)>::new());
    }

    #[test]
    fn test_default_repo_provider() {
        let provider = DefaultRepoProvider::new();
        assert_eq!(provider.list(), Vec::<String>::new());
        assert_eq!(provider.enabled(), Vec::<String>::new());
        // Test that info returns None (not Some(None))
        assert!(provider.info("test").is_none());
    }

    #[test]
    fn test_create_default_context() {
        let context = create_default_context();
        assert_eq!(context.get_repos(), Vec::<String>::new());
        assert!(!context.is_debug());
    }

    #[test]
    fn test_plugin_context_with_empty_providers() {
        let context = PluginContext::new(
            Arc::new(DefaultConfigProvider::new()),
            Arc::new(DefaultRepoProvider::new()),
        );

        assert_eq!(context.get_config("key"), None);
        assert_eq!(context.get_all_config().len(), 0);
        assert_eq!(context.get_repos().len(), 0);
        assert_eq!(context.get_enabled_repos().len(), 0);
    }

    #[test]
    fn test_plugin_context_default_cache_dir() {
        let context = create_default_context();
        assert_eq!(context.get_cache_dir(), "/var/cache/dnf");
    }

    #[test]
    fn test_plugin_context_default_installroot() {
        let context = create_default_context();
        assert_eq!(context.get_installroot(), "/");
    }

    #[test]
    fn test_plugin_context_is_debug_false_for_low_level() {
        let context = PluginContext::new(
            Arc::new(TestConfigProvider::new(vec![("debuglevel".to_string(), "2".to_string())])),
            Arc::new(DefaultRepoProvider::new()),
        );
        assert!(!context.is_debug());
    }

    #[test]
    fn test_plugin_context_is_debug_true_for_high_level() {
        let context = PluginContext::new(
            Arc::new(TestConfigProvider::new(vec![("debuglevel".to_string(), "8".to_string())])),
            Arc::new(DefaultRepoProvider::new()),
        );
        assert!(context.is_debug());
    }

    #[test]
    fn test_plugin_context_get_cache_dir_from_config() {
        let context = PluginContext::new(
            Arc::new(TestConfigProvider::new(vec![("cachedir".to_string(), "/custom/cache".to_string())])),
            Arc::new(DefaultRepoProvider::new()),
        );
        assert_eq!(context.get_cache_dir(), "/custom/cache");
    }

    #[test]
    fn test_plugin_context_get_installroot_from_config() {
        let context = PluginContext::new(
            Arc::new(TestConfigProvider::new(vec![("installroot".to_string(), "/custom/root".to_string())])),
            Arc::new(DefaultRepoProvider::new()),
        );
        assert_eq!(context.get_installroot(), "/custom/root");
    }

    #[test]
    fn test_repo_info() {
        let info = RepoInfo {
            id: "baseos".to_string(),
            name: "BaseOS".to_string(),
            baseurl: Some("http://example.com".to_string()),
            enabled: true,
            priority: 1,
        };
        assert_eq!(info.id, "baseos");
        assert!(info.enabled);
    }

    // Test helper struct
    struct TestConfigProvider {
        config: Vec<(String, String)>,
    }

    impl TestConfigProvider {
        fn new(config: Vec<(String, String)>) -> Self {
            Self { config }
        }
    }

    impl ConfigProvider for TestConfigProvider {
        fn get(&self, key: &str) -> Option<String> {
            self.config.iter()
                .find(|(k, _)| k == key)
                .map(|(_, v)| v.clone())
        }

        fn get_all(&self) -> Vec<(String, String)> {
            self.config.clone()
        }
    }

    // Test helper struct for RepoProvider
    struct TestRepoProvider {
        repos: Vec<String>,
        enabled_repos: Vec<String>,
    }

    impl TestRepoProvider {
        fn new(repos: Vec<String>, enabled: Vec<String>) -> Self {
            Self {
                repos,
                enabled_repos: enabled,
            }
        }
    }

    impl RepoProvider for TestRepoProvider {
        fn list(&self) -> Vec<String> {
            self.repos.clone()
        }

        fn enabled(&self) -> Vec<String> {
            self.enabled_repos.clone()
        }

        fn info(&self, repo_id: &str) -> Option<RepoInfo> {
            if self.repos.contains(&repo_id.to_string()) {
                Some(RepoInfo {
                    id: repo_id.to_string(),
                    name: repo_id.to_string(),
                    baseurl: None,
                    enabled: self.enabled_repos.contains(&repo_id.to_string()),
                    priority: 1,
                })
            } else {
                None
            }
        }
    }

    #[test]
    fn test_plugin_context_with_custom_repos() {
        let context = PluginContext::new(
            Arc::new(DefaultConfigProvider::new()),
            Arc::new(TestRepoProvider::new(
                vec!["baseos".to_string(), "appstream".to_string()],
                vec!["baseos".to_string()],
            )),
        );

        let repos = context.get_repos();
        assert_eq!(repos.len(), 2);
        assert!(repos.contains(&"baseos".to_string()));

        let enabled = context.get_enabled_repos();
        assert_eq!(enabled.len(), 1);
        assert!(enabled.contains(&"baseos".to_string()));
    }

    #[test]
    fn test_plugin_context_get_repo_info() {
        let context = PluginContext::new(
            Arc::new(DefaultConfigProvider::new()),
            Arc::new(TestRepoProvider::new(
                vec!["baseos".to_string()],
                vec!["baseos".to_string()],
            )),
        );

        let info = context.get_repo_info("baseos");
        assert!(info.is_some());
        assert_eq!(info.unwrap().id, "baseos");

        let info = context.get_repo_info("nonexistent");
        assert!(info.is_none());
    }
}