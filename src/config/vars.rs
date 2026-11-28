//! Variable system for DNF configuration

use std::collections::HashMap;
use std::path::{Path, PathBuf};

/// 变量系统
#[derive(Debug, Clone)]
pub struct Vars {
    /// 变量映射
    variables: HashMap<String, String>,
}

impl Vars {
    /// 创建默认变量（读宿主系统的 `os-release` 与 `/etc/dnf/vars`）
    pub fn new() -> Self {
        Self::with_root(None)
    }

    /// 按 installroot 创建变量（P6）
    ///
    /// `--installroot` 时 `$releasever` 等变量要从根目录下的 `os-release`、
    /// `<root>/etc/dnf/vars` 读取，否则会把宿主系统的发行版版本套到别的根上。
    pub fn with_root(root: Option<&Path>) -> Self {
        let mut vars = Self {
            variables: HashMap::new(),
        };

        // 设置默认值
        vars.set("arch", get_arch());
        vars.set("basearch", get_basearch());
        vars.set("releasever", get_releasever(root));

        // 加载系统变量文件
        vars.load_system_vars(root);

        vars
    }

    /// 设置变量
    pub fn set(&mut self, key: &str, value: String) {
        self.variables.insert(key.to_string(), value);
    }

    /// 获取变量
    pub fn get(&self, key: &str) -> Option<&String> {
        self.variables.get(key)
    }

    /// 替换字符串中的变量
    pub fn substitute(&self, input: &str) -> String {
        let mut result = input.to_string();

        for (key, value) in &self.variables {
            let placeholder = format!("${}", key);
            result = result.replace(&placeholder, value);
        }

        result
    }

    /// 加载系统变量文件
    /// 从 `<installroot>/etc/dnf/vars/` 目录加载
    fn load_system_vars(&mut self, root: Option<&Path>) {
        let vars_dir = match root {
            Some(root) => root.join("etc/dnf/vars"),
            None => PathBuf::from("/etc/dnf/vars"),
        };

        if !vars_dir.exists() {
            return;
        }

        if let Ok(entries) = std::fs::read_dir(vars_dir) {
            for entry in entries.flatten() {
                let path = entry.path();
                if path.is_file() {
                    if let Some(name) = path.file_name().and_then(|n| n.to_str()) {
                        if let Ok(content) = std::fs::read_to_string(&path) {
                            let value = content.trim().to_string();
                            self.set(name, value);
                        }
                    }
                }
            }
        }
    }

    /// 从 os-release 获取发行版本
    ///
    /// `--installroot` 时读根目录下的那份（dnf 的 `conf.releasever` 同口径）。
    pub fn detect_releasever(&self) -> Option<String> {
        let path = crate::rpm::under_root("/etc/os-release");
        if let Ok(content) = std::fs::read_to_string(path) {
            for line in content.lines() {
                if line.starts_with("VERSION_ID=") {
                    let value = line.split('=').nth(1)?;
                    return Some(value.trim_matches('"').to_string());
                }
            }
        }
        None
    }
}

impl Default for Vars {
    fn default() -> Self {
        Self::new()
    }
}

/// 获取当前架构
fn get_arch() -> String {
    std::env::consts::ARCH.to_string()
}

/// 获取基础架构
fn get_basearch() -> String {
    // 对于某些架构，basearch 和 arch 相同
    // 对于 x86_64, basearch 是 x86_64
    // 对于 i686, basearch 是 i386
    match std::env::consts::ARCH {
        "x86_64" => "x86_64".to_string(),
        "aarch64" => "aarch64".to_string(),
        "armv7hl" => "armhfp".to_string(),
        "i686" | "i586" | "i386" => "i386".to_string(),
        "ppc64le" => "ppc64le".to_string(),
        "s390x" => "s390x".to_string(),
        other => other.to_string(),
    }
}

/// 获取发行版本
fn get_releasever(root: Option<&Path>) -> String {
    let os_release = match root {
        Some(root) => root.join("etc/os-release"),
        None => PathBuf::from("/etc/os-release"),
    };

    // 尝试从 os-release 获取
    if let Ok(content) = std::fs::read_to_string(os_release) {
        for line in content.lines() {
            if line.starts_with("VERSION_ID=") {
                if let Some(value) = line.split('=').nth(1) {
                    return value.trim_matches('"').to_string();
                }
            }
        }
    }

    // 默认值
    "22.03".to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_substitute() {
        let mut vars = Vars::new();
        vars.set("releasever", "22.03".to_string());
        vars.set("basearch", "x86_64".to_string());

        let url = "http://mirror/$releasever/$basearch/";
        let result = vars.substitute(url);

        assert_eq!(result, "http://mirror/22.03/x86_64/");
    }

    #[test]
    fn test_get_and_set() {
        let mut vars = Vars::new();
        vars.set("testvar", "testvalue".to_string());
        assert_eq!(vars.get("testvar"), Some(&"testvalue".to_string()));
        assert_eq!(vars.get("nonexistent"), None);
    }

    #[test]
    fn test_default_vars() {
        let vars = Vars::new();
        // 应该有默认的 arch, basearch, releasever
        assert!(vars.get("arch").is_some());
        assert!(vars.get("basearch").is_some());
        assert!(vars.get("releasever").is_some());
    }
}
