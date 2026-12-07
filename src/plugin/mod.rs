//! 插件系统模块
//!
//! 实现可扩展的插件系统，允许第三方或用户自定义功能扩展。

pub mod context;
pub mod hooks;
pub mod loader;
pub mod plugin;

pub use context::{create_default_context, ConfigProvider, PluginContext, RepoInfo, RepoProvider};
pub use hooks::{DownloadInfo, HookContext, HookResult, HookType, InstallInfo, PluginHook, TransactionInfo};
pub use loader::PluginLoader;

pub use plugin::{Plugin, PluginInstance, PluginMetadata};