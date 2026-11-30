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
    let newline = if content.contains("\r\n") {
        "\r\n"
    } else {
        "\n"
    };
    let mut lines: Vec<String> = content.lines().map(|l| l.to_string()).collect();

    let (start, end) = find_section(&lines, repo_id)?;

    for i in start + 1..end {
        let line = &lines[i];
        let trimmed = line.trim_start();
        // 注释掉的配置项不算生效配置，跳过
        if trimmed.starts_with('#') || trimmed.starts_with(';') {
            continue;
        }
        if let Some(eq) = line.find('=') {
            if line[..eq].trim().eq_ignore_ascii_case(key) {
                let indent = &line[..line.len() - trimmed.len()];
                lines[i] = format!("{}{}={}", indent, key, value);
                return Some(join(&lines, newline, content));
            }
        }
    }

    // 段内没有该配置项：追加到该段末尾（紧跟在下一段之前 / 文件末尾），
    // 段尾的空行保持在前，与 libdnf 的 ConfigParser 输出一致
    lines.insert(end, format!("{}={}", key, value));

    Some(join(&lines, newline, content))
}

/// 找到 `[repo_id]` 段的行范围（含段标题行，不含下一段）
fn find_section(lines: &[String], repo_id: &str) -> Option<(usize, usize)> {
    let mut start = None;

    for (i, line) in lines.iter().enumerate() {
        let trimmed = line.trim();
        let is_section = trimmed.starts_with('[') && trimmed.ends_with(']');
        if !is_section {
            continue;
        }

        match start {
            // 目标段之后的第一个段标题就是它的结束位置
            Some(s) => return Some((s, i)),
            None if trimmed[1..trimmed.len() - 1].trim() == repo_id => start = Some(i),
            None => {}
        }
    }

    start.map(|s| (s, lines.len()))
}

/// 还原成文本，保留原有的换行风格与末尾换行
fn join(lines: &[String], newline: &str, original: &str) -> String {
    let mut out = lines.join(newline);
    if original.ends_with('\n') || original.ends_with("\r\n") {
        out.push_str(newline);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn test_update_option_replaces_existing_value() {
        let content = "[base]\nname=Base\nenabled=1\nbaseurl=http://example.com\n";
        let updated = update_option(content, "base", "enabled", "0").unwrap();

        assert_eq!(
            updated,
            "[base]\nname=Base\nenabled=0\nbaseurl=http://example.com\n"
        );
    }

    #[test]
    fn test_update_option_appends_when_missing() {
        let content = "[base]\nname=Base\n\n[extra]\nname=Extra\n";
        let updated = update_option(content, "base", "enabled", "0").unwrap();

        // 追加到本段末尾（紧跟下一段之前），空行保持在前，与 dnf 的输出一致
        assert_eq!(
            updated,
            "[base]\nname=Base\n\nenabled=0\n[extra]\nname=Extra\n"
        );
    }

    #[test]
    fn test_update_option_appends_at_section_end() {
        let content = "[base]\n\n";
        let updated = update_option(content, "base", "enabled", "1").unwrap();

        assert_eq!(updated, "[base]\n\nenabled=1\n");
    }

    #[test]
    fn test_update_option_is_case_insensitive_and_keeps_indent() {
        let content = "[base]\n  Enabled = 1\n";
        let updated = update_option(content, "base", "enabled", "0").unwrap();

        assert_eq!(updated, "[base]\n  enabled=0\n");
    }

    #[test]
    fn test_update_option_skips_commented_lines() {
        let content = "[base]\n#enabled=1\nname=Base\n";
        let updated = update_option(content, "base", "enabled", "0").unwrap();

        assert_eq!(updated, "[base]\n#enabled=1\nname=Base\nenabled=0\n");
    }

    #[test]
    fn test_update_option_preserves_comments_and_other_sections() {
        let content = "\
# top comment
[base]
name=Base
enabled=1
# trailing comment

[extra]
name=Extra
enabled=1
";
        let updated = update_option(content, "extra", "enabled", "0").unwrap();

        assert_eq!(
            updated,
            "\
# top comment
[base]
name=Base
enabled=1
# trailing comment

[extra]
name=Extra
enabled=0
"
        );
    }

    #[test]
    fn test_update_option_returns_none_for_unknown_section() {
        let content = "[base]\nenabled=1\n";
        assert!(update_option(content, "nosuch", "enabled", "0").is_none());
    }

    #[test]
    fn test_update_option_keeps_crlf() {
        let content = "[base]\r\nname=Base\r\nenabled=1\r\n";
        let updated = update_option(content, "base", "enabled", "0").unwrap();

        assert_eq!(updated, "[base]\r\nname=Base\r\nenabled=0\r\n");
    }

    #[test]
    fn test_set_repo_enabled_writes_back_the_file() {
        let tmp = TempDir::new().unwrap();
        let path = tmp.path().join("test.repo");
        std::fs::write(&path, "[base]\nname=Base\nenabled=1\n").unwrap();

        set_repo_enabled(&path, "base", false).unwrap();
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            "[base]\nname=Base\nenabled=0\n"
        );

        // 写回后的文件要能被解析回来
        let repos = crate::config::RepoConfig::from_file(&path).unwrap();
        assert_eq!(repos.len(), 1);
        assert!(!repos[0].enabled);
    }

    #[test]
    fn test_set_repo_enabled_fails_for_unknown_repo() {
        let tmp = TempDir::new().unwrap();
        let path = tmp.path().join("test.repo");
        std::fs::write(&path, "[base]\nenabled=1\n").unwrap();

        let err = set_repo_enabled(&path, "nosuch", false).unwrap_err();
        assert!(err.to_string().contains("[nosuch]"));
    }
}
