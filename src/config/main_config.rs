//! Main DNF configuration

use serde::{Deserialize, Serialize};
use std::path::PathBuf;

/// DNF 主配置
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MainConfig {
    /// 缓存目录
    #[serde(default = "default_cachedir")]
    pub cachedir: PathBuf,

    /// 是否保留缓存
    #[serde(default = "default_true")]
    pub keepcache: bool,

    /// 调试级别 (0-10)
    #[serde(default = "default_debuglevel")]
    pub debuglevel: u8,

    /// 日志文件路径
    #[serde(default = "default_logfile")]
    pub logfile: PathBuf,

    /// 是否精确匹配架构
    #[serde(default = "default_true")]
    pub exactarch: bool,

    /// 是否处理过时包
    #[serde(default = "default_true")]
    pub obsoletes: bool,

    /// 是否启用 GPG 检查
    #[serde(default = "default_true")]
    pub gpgcheck: bool,

    /// 是否启用插件
    #[serde(default = "default_true")]
    pub plugins: bool,

    /// 安装限制 (内核等)
    #[serde(default = "default_installonly_limit")]
    pub installonly_limit: u8,

    /// 是否选择最佳版本
    #[serde(default = "default_true")]
    pub best: bool,

    /// 是否跳过不可用包
    #[serde(default)]
    pub skip_unavailable: bool,

    /// 安装根目录
    #[serde(default)]
    pub installroot: Option<PathBuf>,

    /// 默认启用仓库
    #[serde(default)]
    pub enabled_repos: Vec<String>,

    /// 默认禁用仓库
    #[serde(default)]
    pub disabled_repos: Vec<String>,

    /// 元数据过期时间（秒）
    #[serde(default = "default_metadata_expire")]
    pub metadata_expire: u32,

    /// 全局排除的包（`exclude` / `excludepkgs`，T-23）
    ///
    /// dnf 的 `[main] excludepkgs`（旧名 `exclude`），对全部仓库生效；
    /// `--disableexcludes=main` / `all` 会把它清空。
    #[serde(default)]
    pub exclude: Vec<String>,

    /// 定时刷新的最小间隔（秒，`metadata_timer_sync`）
    ///
    /// `makecache --timer` 距上次刷新小于该值时直接跳过；<= 0 表示关闭定时刷新。
    #[serde(default = "default_metadata_timer_sync")]
    pub metadata_timer_sync: i64,
}

// 默认值函数
fn default_cachedir() -> PathBuf {
    PathBuf::from("/var/cache/dnf")
}
fn default_logfile() -> PathBuf {
    PathBuf::from("/var/log/dnf.log")
}
fn default_debuglevel() -> u8 {
    2
}
fn default_installonly_limit() -> u8 {
    3
}
fn default_true() -> bool {
    true
}
fn default_metadata_expire() -> u32 {
    43200 // 12 hours
}
fn default_metadata_timer_sync() -> i64 {
    10800 // 3 hours，与 dnf 一致
}

impl Default for MainConfig {
    fn default() -> Self {
        Self {
            cachedir: default_cachedir(),
            keepcache: true,
            debuglevel: 2,
            logfile: default_logfile(),
            exactarch: true,
            obsoletes: true,
            gpgcheck: true,
            plugins: true,
            installonly_limit: 3,
            best: true,
            skip_unavailable: false,
            installroot: None,
            enabled_repos: vec![],
            disabled_repos: vec![],
            metadata_expire: default_metadata_expire(),
            metadata_timer_sync: default_metadata_timer_sync(),
            exclude: vec![],
        }
    }
}

impl MainConfig {
    /// 从文件加载配置
    pub fn from_file(path: &std::path::Path) -> anyhow::Result<Self> {
        let content = std::fs::read_to_string(path)?;
        Self::parse(&content)
    }

    /// 解析配置内容
    pub fn parse(content: &str) -> anyhow::Result<Self> {
        // INI 格式解析
        let mut config = Self::default();

        let mut in_main = false;
        for line in content.lines() {
            let line = line.trim();

            if line.starts_with('[') && line.ends_with(']') {
                in_main = line == "[main]";
                continue;
            }

            if in_main && line.contains('=') {
                let parts: Vec<&str> = line.splitn(2, '=').collect();
                if parts.len() == 2 {
                    let key = parts[0].trim();
                    let value = parts[1].trim();
                    config.set(key, value)?;
                }
            }
        }

        Ok(config)
    }

    /// 设置配置项
    ///
    /// 返回值表示这个 key 是否是 cu-dnf 认识的主配置项：`--setopt`
    /// 对未知 key 只告警（与 dnf 的 `Main config did not have a X attr.` 一致），
    /// 读配置文件时则静默忽略。
    pub fn set(&mut self, key: &str, value: &str) -> anyhow::Result<bool> {
        match key {
            "cachedir" => self.cachedir = PathBuf::from(value),
            "keepcache" => self.keepcache = parse_bool(value)?,
            "debuglevel" => self.debuglevel = value.parse()?,
            "logfile" => self.logfile = PathBuf::from(value),
            "exactarch" => self.exactarch = parse_bool(value)?,
            "obsoletes" => self.obsoletes = parse_bool(value)?,
            "gpgcheck" => self.gpgcheck = parse_bool(value)?,
            "plugins" => self.plugins = parse_bool(value)?,
            "installonly_limit" => self.installonly_limit = value.parse()?,
            "best" => self.best = parse_bool(value)?,
            "skip_unavailable" => self.skip_unavailable = parse_bool(value)?,
            "installroot" => self.installroot = Some(PathBuf::from(value)),
            "metadata_expire" => self.metadata_expire = value.parse()?,
            "metadata_timer_sync" => self.metadata_timer_sync = value.parse()?,
            // dnf 里 `excludepkgs` 是 `exclude` 的旧写法，两者等价
            "exclude" | "excludepkgs" => self.exclude = parse_list(value),
            _ => return Ok(false),
        }
        Ok(true)
    }
}

/// 解析以空白或逗号分隔的列表
fn parse_list(value: &str) -> Vec<String> {
    value
        .split([' ', ',', '\t', '\n'])
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect()
}

/// 解析布尔值
fn parse_bool(s: &str) -> anyhow::Result<bool> {
    match s.to_lowercase().as_str() {
        "true" | "yes" | "1" | "on" => Ok(true),
        "false" | "no" | "0" | "off" => Ok(false),
        _ => anyhow::bail!("Invalid boolean value: {}", s),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_default_config() {
        let config = MainConfig::default();
        assert_eq!(config.cachedir, PathBuf::from("/var/cache/dnf"));
        assert!(config.keepcache);
        assert!(config.gpgcheck);
    }

    #[test]
    fn test_parse_bool() {
        assert!(parse_bool("true").unwrap());
        assert!(parse_bool("yes").unwrap());
        assert!(parse_bool("1").unwrap());
        assert!(parse_bool("True").unwrap());
        assert!(!parse_bool("false").unwrap());
        assert!(!parse_bool("no").unwrap());
        assert!(!parse_bool("0").unwrap());
    }

    #[test]
    fn test_parse_metadata_timer_sync() {
        // 默认值与 dnf 一致（3 小时）
        assert_eq!(MainConfig::default().metadata_timer_sync, 10800);

        let config = MainConfig::parse("[main]\nmetadata_timer_sync=0\n").unwrap();
        assert_eq!(config.metadata_timer_sync, 0);

        // 负数同样表示关闭定时刷新
        let config = MainConfig::parse("[main]\nmetadata_timer_sync=-1\n").unwrap();
        assert!(config.metadata_timer_sync < 0);
    }

    #[test]
    fn test_parse_config() {
        let content = r#"
[main]
cachedir=/var/cache/dnf
keepcache=True
debuglevel=2
gpgcheck=1
"#;
        let config = MainConfig::parse(content).unwrap();
        assert_eq!(config.cachedir, PathBuf::from("/var/cache/dnf"));
        assert!(config.keepcache);
        assert_eq!(config.debuglevel, 2);
        assert!(config.gpgcheck);
    }
}
