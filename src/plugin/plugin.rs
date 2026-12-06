//! 插件 trait 定义

use crate::error::Result;
use crate::plugin::context::PluginContext;
use crate::plugin::hooks::{HookResult, HookType, PluginHook};

/// 插件元数据信息
#[derive(Debug, Clone)]
pub struct PluginMetadata {
    /// 插件唯一标识符
    pub id: String,
    /// 插件名称
    pub name: String,
    /// 插件版本
    pub version: String,
    /// 插件描述
    pub description: String,
    /// 插件作者
    pub author: String,
    /// 插件优先级（数值越小优先级越高）
    pub priority: i32,
}

impl PluginMetadata {
    pub fn new(id: &str, name: &str, version: &str) -> Self {
        Self {
            id: id.to_string(),
            name: name.to_string(),
            version: version.to_string(),
            description: String::new(),
            author: String::new(),
            priority: 50,
        }
    }
}

/// 插件 trait，定义插件生命周期方法
pub trait Plugin: Send + Sync {
    /// 获取插件元数据
    fn metadata(&self) -> &PluginMetadata;

    /// 初始化插件
    /// 在插件加载后、注册钩子前调用
    fn init(&self, _context: &PluginContext) -> Result<()> {
        Ok(())
    }

    /// 注册插件钩子
    /// 返回插件想要监听的钩子列表
    fn register_hooks(&self) -> Vec<PluginHook> {
        Vec::new()
    }

    /// 插件就绪通知
    /// 在所有插件初始化完成后调用
    fn on_ready(&self, _context: &PluginContext) -> Result<()> {
        Ok(())
    }

    /// 清理插件资源
    /// 在插件卸载前调用
    fn cleanup(&self, _context: &PluginContext) -> Result<()> {
        Ok(())
    }
}

/// 插件实例包装器
pub struct PluginInstance {
    metadata: PluginMetadata,
    hooks: Vec<PluginHook>,
    enabled: bool,
}

impl PluginInstance {
    pub fn new(metadata: PluginMetadata, hooks: Vec<PluginHook>) -> Self {
        Self {
            metadata,
            hooks,
            enabled: true,
        }
    }

    pub fn metadata(&self) -> &PluginMetadata {
        &self.metadata
    }

    pub fn hooks(&self) -> &[PluginHook] {
        &self.hooks
    }

    pub fn is_enabled(&self) -> bool {
        self.enabled
    }

    pub fn set_enabled(&mut self, enabled: bool) {
        self.enabled = enabled;
    }

    pub fn id(&self) -> &str {
        &self.metadata.id
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_plugin_metadata_new() {
        let metadata = PluginMetadata::new("test-plugin", "Test Plugin", "1.0.0");
        assert_eq!(metadata.id, "test-plugin");
        assert_eq!(metadata.name, "Test Plugin");
        assert_eq!(metadata.version, "1.0.0");
        assert_eq!(metadata.description, "");
        assert_eq!(metadata.author, "");
        assert_eq!(metadata.priority, 50);
    }

    #[test]
    fn test_plugin_metadata_clone() {
        let metadata = PluginMetadata::new("test-plugin", "Test Plugin", "1.0.0");
        let cloned = metadata.clone();
        assert_eq!(cloned.id, metadata.id);
        assert_eq!(cloned.name, metadata.name);
    }

    #[test]
    fn test_plugin_instance_new() {
        let metadata = PluginMetadata::new("test-plugin", "Test Plugin", "1.0.0");
        let hooks = vec![PluginHook::new(HookType::PreInstall)];
        let instance = PluginInstance::new(metadata, hooks);

        assert_eq!(instance.id(), "test-plugin");
        assert!(instance.is_enabled());
        assert_eq!(instance.hooks().len(), 1);
    }

    #[test]
    fn test_plugin_instance_set_enabled() {
        let metadata = PluginMetadata::new("test-plugin", "Test Plugin", "1.0.0");
        let instance = PluginInstance::new(metadata, vec![]);

        assert!(instance.is_enabled());

        let mut instance = instance;
        instance.set_enabled(false);
        assert!(!instance.is_enabled());

        instance.set_enabled(true);
        assert!(instance.is_enabled());
    }

    #[test]
    fn test_plugin_instance_metadata() {
        let metadata = PluginMetadata::new("test-plugin", "Test Plugin", "1.0.0");
        let instance = PluginInstance::new(metadata, vec![]);

        let meta = instance.metadata();
        assert_eq!(meta.id, "test-plugin");
        assert_eq!(meta.name, "Test Plugin");
    }

    #[test]
    fn test_plugin_instance_hooks() {
        let metadata = PluginMetadata::new("test-plugin", "Test Plugin", "1.0.0");
        let hooks = vec![
            PluginHook::new(HookType::PreInstall),
            PluginHook::new(HookType::PostInstall),
        ];
        let instance = PluginInstance::new(metadata, hooks);

        assert_eq!(instance.hooks().len(), 2);
    }
}