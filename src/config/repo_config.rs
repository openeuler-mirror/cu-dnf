//! Repository configuration

use serde::{Deserialize, Serialize};
use std::path::PathBuf;

/// 仓库配置
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RepoConfig {
    /// 仓库 ID
    pub id: String,

    /// 仓库名称
    pub name: String,

    /// 基础 URL (可多个)
    #[serde(default)]
    pub baseurl: Vec<String>,

    /// 镜像列表 URL
    #[serde(default)]
    pub metalink: Option<String>,

    /// 镜像列表 URL (另一格式)
    #[serde(default)]
    pub mirrorlist: Option<String>,

    /// 是否启用
    #[serde(default = "default_true")]
    pub enabled: bool,

    /// 是否 GPG 检查
    #[serde(default)]
    pub gpgcheck: bool,

    /// GPG 密钥 URL
    #[serde(default)]
    pub gpgkey: Vec<String>,

    /// 优先级 (数字越小优先级越高)
    #[serde(default)]
    pub priority: u8,

    /// 成本
    #[serde(default)]
    pub cost: u16,

    /// 是否跳过如果不可用
    #[serde(default)]
    pub skip_if_unavailable: bool,

    /// HTTPS 证书路径
    #[serde(default)]
    pub sslcacert: Option<PathBuf>,

    /// HTTPS 客户端证书
    #[serde(default)]
    pub sslclientcert: Option<PathBuf>,

    /// HTTPS 客户端密钥
    #[serde(default)]
    pub sslclientkey: Option<PathBuf>,

    /// 是否验证 SSL
    #[serde(default = "default_true")]
    pub sslverify: bool,

    /// 包含包
    #[serde(default)]
    pub includepkgs: Vec<String>,

    /// 排除包
    #[serde(default)]
    pub excludepkgs: Vec<String>,

    /// 该仓库来自哪个 `.repo` 文件（加载时填入，`--enable/--disable` 写回时用）
    #[serde(default)]
    pub source_file: Option<PathBuf>,
}

fn default_true() -> bool {
    todo!()
}

impl RepoConfig {
    /// 从文件解析所有仓库
    pub fn from_file(path: &std::path::Path) -> anyhow::Result<Vec<Self>> {
        let content = std::fs::read_to_string(path)?;
        Self::parse(&content)
    }

    /// 解析仓库配置
    pub fn parse(content: &str) -> anyhow::Result<Vec<Self>> {
        todo!()
    }

    /// 设置配置项
    ///
    /// 返回值表示 key 是否为 cu-dnf 认识的仓库配置项：`--setopt=<repo>.<key>`
    /// 遇到未知 key 只告警（与 dnf 的 `Repo X did not have a Y attr.` 一致），
    /// 读 `.repo` 文件时则静默忽略。
    pub fn set(&mut self, key: &str, value: &str) -> anyhow::Result<bool> {
        todo!()
    }
}

impl Default for RepoConfig {
    fn default() -> Self {
        Self {
            id: String::new(),
            name: String::new(),
            baseurl: vec![],
            metalink: None,
            mirrorlist: None,
            enabled: true,
            gpgcheck: false,
            gpgkey: vec![],
            priority: 99,
            cost: 1000,
            skip_if_unavailable: false,
            sslcacert: None,
            sslclientcert: None,
            sslclientkey: None,
            sslverify: true,
            includepkgs: vec![],
            excludepkgs: vec![],
            source_file: None,
        }
    }
}

/// 解析布尔值
fn parse_bool(s: &str) -> anyhow::Result<bool> {
    todo!()
}

fn parse_list(s: &str) -> Vec<String> {
    todo!()
}


