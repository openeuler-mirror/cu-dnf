//! 动态库加载器

use crate::error::{CuDnfError as Error, Result};
use crate::plugin::plugin::{Plugin, PluginInstance};
use libloading::{Library, Symbol};
use std::path::Path;

/// 插件构造函数类型
type PluginConstructor = fn() -> *mut Box<dyn Plugin>;

/// 插件库加载器
pub struct PluginLoader {
    library: Option<Library>,
    path: String,
}

impl PluginLoader {
    /// 从动态库文件加载插件
    pub fn load<P: AsRef<Path>>(path: P) -> Result<PluginLoader> {
        let path_str = path.as_ref().to_string_lossy().to_string();

        // 安全检查：只允许加载特定目录下的插件
        Self::validate_plugin_path(path.as_ref())?;

        let library = unsafe {
            Library::new(path.as_ref())
                .map_err(|e| Error::Plugin(format!("Failed to load plugin library: {}", e)))?
        };

        Ok(Self {
            library: Some(library),
            path: path_str,
        })
    }

    /// 验证插件路径安全性
    fn validate_plugin_path(path: &Path) -> Result<()> {
        // 获取插件目录
        let plugin_dirs = Self::get_plugin_dirs();

        // 检查插件是否在允许的目录中
        let path_canonical = path.canonicalize()
            .map_err(|e| Error::Plugin(format!("Invalid plugin path: {}", e)))?;

        for dir in &plugin_dirs {
            let dir_canonical = match dir.canonicalize() {
                Ok(c) => c,
                Err(_) => continue,
            };

            if path_canonical.starts_with(&dir_canonical) {
                return Ok(());
            }
        }

        Err(Error::Plugin(format!(
            "Plugin must be in one of: {:?}",
            plugin_dirs
        )))
    }

    /// 获取允许加载插件的目录列表
    fn get_plugin_dirs() -> Vec<std::path::PathBuf> {
        let mut dirs = Vec::new();

        // 系统插件目录
        if let Ok(dir) = std::env::var("DNF_PLUGINS_DIR") {
            dirs.push(dir.into());
        } else {
            dirs.push(std::path::PathBuf::from("/usr/lib/dnf-plugins"));
        }

        // 用户插件目录
        if let Ok(dir) = std::env::var("DNF_USER_PLUGINS_DIR") {
            dirs.push(dir.into());
        } else if let Some(home) = dirs::home_dir() {
            dirs.push(home.join(".local/share/dnf/plugins"));
        }

        // 当前工作目录插件（仅用于开发调试）
        #[cfg(debug_assertions)]
        dirs.push(std::path::PathBuf::from("plugins"));

        dirs
    }

    /// 创建插件实例
    pub fn create_instance(&self) -> Result<PluginInstance> {
        let library = self.library.as_ref()
            .ok_or_else(|| Error::Plugin("Library not loaded".to_string()))?;

        // 查找插件构造函数符号
        let constructor: Symbol<PluginConstructor> = unsafe {
            library.get(b"create_plugin")
                .map_err(|e| Error::Plugin(format!("Failed to find create_plugin symbol: {}", e)))?
        };

        // 调用构造函数创建插件
        let plugin_box = unsafe {
            let constructor_fn = constructor;
            let raw = constructor_fn();
            Box::from_raw(raw)
        };

        // 获取插件元数据
        let metadata = plugin_box.metadata().clone();
        let hooks = plugin_box.register_hooks();

        // 保持插件实例在内存中（这里简化处理，实际需要更好的生命周期管理）
        std::mem::forget(plugin_box);

        Ok(PluginInstance::new(metadata, hooks))
    }

    /// 获取插件路径
    pub fn path(&self) -> &str {
        &self.path
    }

    /// 卸载插件库
    pub fn unload(&mut self) {
        self.library = None;
    }
}

impl Drop for PluginLoader {
    fn drop(&mut self) {
        self.unload();
    }
}

/// 插件加载器管理
pub struct LoaderManager {
    loaders: std::collections::HashMap<String, PluginLoader>,
}

impl LoaderManager {
    pub fn new() -> Self {
        Self {
            loaders: std::collections::HashMap::new(),
        }
    }

    /// 加载插件
    pub fn load_plugin<P: AsRef<Path>>(&mut self, path: P) -> Result<String> {
        let path_buf = path.as_ref().to_path_buf();
        let loader = PluginLoader::load(&path_buf)?;

        // 创建实例以获取ID
        let instance = loader.create_instance()?;
        let id = instance.id().to_string();

        // 存储加载器
        self.loaders.insert(id.clone(), loader);

        Ok(id)
    }

    /// 卸载插件
    pub fn unload_plugin(&mut self, plugin_id: &str) -> Result<()> {
        if let Some(mut loader) = self.loaders.remove(plugin_id) {
            loader.unload();
        }
        Ok(())
    }

    /// 卸载所有插件
    pub fn unload_all(&mut self) {
        for (_, mut loader) in self.loaders.drain() {
            loader.unload();
        }
    }

    /// 获取已加载的插件数量
    pub fn count(&self) -> usize {
        self.loaders.len()
    }
}

impl Default for LoaderManager {
    fn default() -> Self {
        Self::new()
    }
}