//! 插件钩子系统

use serde::{Deserialize, Serialize};

/// 插件钩子类型
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum HookType {
    /// 配置加载前
    PreConfig,
    /// 配置加载后
    PostConfig,
    /// 事务执行前
    PreTransaction,
    /// 事务执行后
    PostTransaction,
    /// 下载前
    PreDownload,
    /// 下载后
    PostDownload,
    /// 安装前
    PreInstall,
    /// 安装后
    PostInstall,
}

impl HookType {
    pub fn name(&self) -> &'static str {
        todo!()
    }
}

impl std::fmt::Display for HookType {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        todo!()
    }
}

/// 插件钩子，包含钩子类型和优先级
#[derive(Debug, Clone)]
pub struct PluginHook {
    hook_type: HookType,
    priority: i32,
}

impl PluginHook {
    pub fn new(hook_type: HookType) -> Self {
        Self {
            hook_type,
            priority: 50,
        }
    }

    pub fn with_priority(mut self, priority: i32) -> Self {
        todo!()
    }

    pub fn hook_type(&self) -> HookType {
        todo!()
    }

    pub fn priority(&self) -> i32 {
        todo!()
    }
}

/// 钩子执行结果
#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum HookResult {
    /// 继续执行，不影响主流程
    Continue,
    /// 中止执行，阻止后续操作
    Abort,
    /// 跳过当前操作
    Skip,
    /// 发生错误
    Error(String),
    /// 修改了上下文，需要重新加载
    Modified,
}

impl HookResult {
    pub fn is_continue(&self) -> bool {
        todo!()
    }

    pub fn is_abort(&self) -> bool {
        todo!()
    }

    pub fn is_error(&self) -> bool {
        todo!()
    }
}

impl From<()> for HookResult {
    fn from(_: ()) -> Self {
        todo!()
    }
}

impl<T, E: std::fmt::Display> From<std::result::Result<T, E>> for HookResult {
    fn from(result: std::result::Result<T, E>) -> Self {
        todo!()
    }
}

/// 钩子执行器 trait
pub trait HookExecutor: Send + Sync {
    /// 执行钩子
    fn execute(&self, hook_type: HookType, context: &dyn HookContext) -> HookResult;
}

/// 钩子上下文 trait，提供给插件访问核心功能的接口
pub trait HookContext: Send + Sync {
    /// 获取配置值
    fn get_config(&self, key: &str) -> Option<String>;

    /// 获取当前仓库列表
    fn get_repos(&self) -> Vec<String>;

    /// 获取事务信息
    fn get_transaction_info(&self) -> Option<TransactionInfo>;

    /// 获取下载文件信息
    fn get_download_info(&self) -> Option<DownloadInfo>;

    /// 获取安装包信息
    fn get_install_info(&self) -> Option<InstallInfo>;
}

/// 事务信息
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TransactionInfo {
    pub transaction_id: i64,
    pub action: String,
    pub packages: Vec<PackageInfo>,
}

/// 包信息
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PackageInfo {
    pub name: String,
    pub version: String,
    pub arch: String,
    pub action: String,
}

/// 下载信息
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DownloadInfo {
    pub url: String,
    pub destination: String,
    pub size: u64,
}

/// 安装信息
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct InstallInfo {
    pub package_path: String,
    pub package_name: String,
}

