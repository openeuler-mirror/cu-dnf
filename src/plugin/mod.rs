//! 插件系统模块
//!
//! 实现可扩展的插件系统，允许第三方或用户自定义功能扩展。

pub mod plugin;





pub use plugin::{Plugin, PluginInstance, PluginMetadata};