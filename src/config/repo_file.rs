//! 仓库配置文件的写回
//!
//! `repolist --enable/--disable` 对应 dnf 的 `config-manager --set-enabled/--set-disabled`，
//! 需要把 `enabled` 写回 `.repo` 文件。dnf 走 libdnf 的 `ConfigParser.setValue()` +
//! `parser.write()`，这里用等价的「就地改写」实现：只动目标段里的那一行，
//! 其余内容（注释、空行、其它段、其它配置项）原样保留。

use anyhow::{anyhow, Result};
use std::path::Path;

/// 把 `key=value` 写回 `path` 的 `[repo_id]` 段
pub fn set_repo_option(path: &Path, repo_id: &str, key: &str, value: &str) -> Result<()> {
    let content = std::fs::read_to_string(path)?;
    let updated = update_option(&content, repo_id, key, value)
        .ok_or_else(|| anyhow!("No repository section [{}] in {}", repo_id, path.display()))?;

    std::fs::write(path, updated)?;
    Ok(())
}

/// 写回 `enabled`（`1` / `0`）
pub fn set_repo_enabled(path: &Path, repo_id: &str, enabled: bool) -> Result<()> {
    set_repo_option(path, repo_id, "enabled", if enabled { "1" } else { "0" })
}

/// 纯函数版改写：段内已有该配置项则替换，否则追加到该段末尾；找不到段返回 `None`
fn update_option(content: &str, repo_id: &str, key: &str, value: &str) -> Option<String> {
    todo!()
}

/// 找到 `[repo_id]` 段的行范围（含段标题行，不含下一段）
fn find_section(lines: &[String], repo_id: &str) -> Option<(usize, usize)> {
    todo!()
}

/// 还原成文本，保留原有的换行风格与末尾换行
fn join(lines: &[String], newline: &str, original: &str) -> String {
    todo!()
}


