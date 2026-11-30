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
    true
}

impl RepoConfig {
    /// 从文件解析所有仓库
    pub fn from_file(path: &std::path::Path) -> anyhow::Result<Vec<Self>> {
        let content = std::fs::read_to_string(path)?;
        Self::parse(&content)
    }

    /// 解析仓库配置
    pub fn parse(content: &str) -> anyhow::Result<Vec<Self>> {
        let mut repos = Vec::new();
        let mut current_repo: Option<RepoConfig> = None;

        for line in content.lines() {
            let line = line.trim();

            // 跳过注释和空行
            if line.is_empty() || line.starts_with('#') {
                continue;
            }

            // 新仓库段
            if line.starts_with('[') && line.ends_with(']') {
                if let Some(repo) = current_repo.take() {
                    repos.push(repo);
                }
                let id = line[1..line.len() - 1].to_string();
                current_repo = Some(RepoConfig {
                    id: id.clone(),
                    name: id,
                    ..Default::default()
                });
                continue;
            }

            // 配置项
            if let Some(ref mut repo) = current_repo {
                if line.contains('=') {
                    let parts: Vec<&str> = line.splitn(2, '=').collect();
                    if parts.len() == 2 {
                        let key = parts[0].trim();
                        let value = parts[1].trim();
                        repo.set(key, value)?;
                    }
                }
            }
        }

        if let Some(repo) = current_repo {
            repos.push(repo);
        }

        Ok(repos)
    }

    /// 设置配置项
    ///
    /// 返回值表示 key 是否为 cu-dnf 认识的仓库配置项：`--setopt=<repo>.<key>`
    /// 遇到未知 key 只告警（与 dnf 的 `Repo X did not have a Y attr.` 一致），
    /// 读 `.repo` 文件时则静默忽略。
    pub fn set(&mut self, key: &str, value: &str) -> anyhow::Result<bool> {
        match key {
            "name" => self.name = value.to_string(),
            "baseurl" => {
                self.baseurl = value
                    .split('\n')
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty())
                    .collect();
            }
            "metalink" => self.metalink = Some(value.to_string()),
            "mirrorlist" => self.mirrorlist = Some(value.to_string()),
            "enabled" => self.enabled = parse_bool(value)?,
            "gpgcheck" => self.gpgcheck = parse_bool(value)?,
            "gpgkey" => {
                self.gpgkey = value
                    .split('\n')
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty())
                    .collect();
            }
            "priority" => self.priority = value.parse()?,
            "cost" => self.cost = value.parse().unwrap_or(1000),
            "skip_if_unavailable" => self.skip_if_unavailable = parse_bool(value)?,
            "sslcacert" => self.sslcacert = Some(PathBuf::from(value)),
            "sslclientcert" => self.sslclientcert = Some(PathBuf::from(value)),
            "sslclientkey" => self.sslclientkey = Some(PathBuf::from(value)),
            "sslverify" => self.sslverify = parse_bool(value)?,
            "includepkgs" => self.includepkgs = parse_list(value),
            // dnf 里 `exclude` 是 `excludepkgs` 的旧写法，两者等价
            "excludepkgs" | "exclude" => self.excludepkgs = parse_list(value),
            _ => return Ok(false),
        }
        Ok(true)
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
    match s.to_lowercase().as_str() {
        "true" | "yes" | "1" | "on" => Ok(true),
        "false" | "no" | "0" | "off" => Ok(false),
        _ => anyhow::bail!("Invalid boolean value: {}", s),
    }
}

fn parse_list(s: &str) -> Vec<String> {
    s.split([' ', ','])
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_repo_config() {
        let content = r#"
[baseos]
name=BaseOS
baseurl=http://mirror.openeuler.org/openEuler-22.03-LTS/BaseOS/$basearch/
enabled=1
gpgcheck=1
gpgkey=http://mirror.openeuler.org/openEuler-22.03-LTS/RPM-GPG-KEY-openEuler
priority=1
"#;
        let repos = RepoConfig::parse(content).unwrap();
        assert_eq!(repos.len(), 1);
        let repo = &repos[0];
        assert_eq!(repo.id, "baseos");
        assert_eq!(repo.name, "BaseOS");
        assert!(repo.enabled);
        assert!(repo.gpgcheck);
        assert_eq!(repo.priority, 1);
    }

    #[test]
    fn test_parse_multiple_repos() {
        let content = r#"
[repo1]
name=Repository 1
enabled=1

[repo2]
name=Repository 2
enabled=0
"#;
        let repos = RepoConfig::parse(content).unwrap();
        assert_eq!(repos.len(), 2);
        assert_eq!(repos[0].id, "repo1");
        assert_eq!(repos[1].id, "repo2");
        assert!(repos[0].enabled);
        assert!(!repos[1].enabled);
    }
}
