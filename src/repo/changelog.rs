//! other.xml 里的 changelog 数据（`dnf check-update --changelogs` 的数据源）
//!
//! 仓库把每个包的 `%changelog` 放在 `other.xml(.gz/.zst)` 里：
//!
//! ```xml
//! <package pkgid="..." name="bash" arch="x86_64">
//!   <version epoch="0" ver="5.2.15" rel="14.ule4"/>
//!   <changelog author="Name <mail>" date="1732276800">- fix something</changelog>
//! </package>
//! ```
//!
//! dnf 只在带 `--changelogs` 时才让仓库加载这份元数据
//! （`Repo.load_metadata_other = True`），解压后同样可达几百 MB，
//! 因此与 filelists 一样流式解析、只保留调用方要的那些包。

use std::collections::{HashMap, HashSet};
use std::io::BufRead;

use quick_xml::events::Event;
use quick_xml::Reader;

use crate::error::{CuDnfError, Result};

/// 一条 changelog 条目
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChangelogEntry {
    /// 条目时间（Unix 秒，来自 `<changelog date="...">`）
    pub timestamp: i64,
    /// 提交者（`Name <mail>`）
    pub author: String,
    /// 条目正文（`%changelog` 的内容，通常每行以 `- ` 开头）
    pub text: String,
}

impl ChangelogEntry {
    /// 按 dnf `Output.format_changelog()` 渲染：`* <时间> <作者>\n<正文>`
    ///
    /// 时间与 dnf 的 `strftime("%c")` 一致，取本地时区。
    pub fn format(&self) -> String {
        use chrono::TimeZone;

        let when = chrono::Local
            .timestamp_opt(self.timestamp, 0)
            .single()
            .map(|t| t.format("%c").to_string())
            .unwrap_or_else(|| self.timestamp.to_string());

        format!("* {} {}\n{}", when, self.author, self.text)
    }
}

/// 包标识：`(包名, version-release)`
///
/// `other.xml` 的 `<package>` 只有 name/arch 与 `<version>`，
/// 用 `version-release` 就能定位到 check-update 给出的那个可用版本。
pub type ChangelogKey = (String, String);

/// 只保留比已安装版本更新的条目
///
/// 对齐 dnf `latest_changelogs()`：条目本身不带版本号，dnf 用 rpmdb 里
/// 已安装包的最新 changelog 时间做切分，`installed` 为 `None`（rpmdb 里
/// 没有 changelog）时全部输出。
pub fn newer_than(entries: &[ChangelogEntry], installed: Option<i64>) -> Vec<ChangelogEntry> {
    match installed {
        Some(since) => entries
            .iter()
            .filter(|entry| entry.timestamp > since)
            .cloned()
            .collect(),
        None => entries.to_vec(),
    }
}

/// 一个待输出 changelog 的包（`check-update` 给出的可用版本）
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChangelogPackage {
    /// 包名
    pub name: String,
    /// 可用版本 `version-release`
    pub evr: String,
    /// 架构
    pub arch: String,
    /// epoch；`Some(0)` / `None` 都不显示（dnf 的 `str(pkg)` 同款）
    pub epoch: Option<u32>,
    /// 源码包名（`sourcerpm`）；同源打出来的二进制包共享一份 changelog
    pub source: Option<String>,
}

impl ChangelogPackage {
    /// `check-update --changelog` 标题里的写法：`name-[epoch:]version-release.arch`
    ///
    /// 与 dnf `str(pkg)` 同款：epoch 非 0 时显示为 `1:1.44.2-9.ule4`。
    pub fn label(&self) -> String {
        match self.epoch {
            Some(epoch) if epoch > 0 => format!("{}-{}:{}.{}", self.name, epoch, self.evr, self.arch),
            _ => format!("{}-{}.{}", self.name, self.evr, self.arch),
        }
    }

    /// other.xml 里的定位键
    pub fn key(&self) -> ChangelogKey {
        (self.name.clone(), self.evr.clone())
    }
}

/// 一组待输出的 changelog（标题 + 条目）
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChangelogGroup {
    /// `Changelogs for <包>, <包>, ...`
    pub title: String,
    /// 要显示的条目（已按 dnf 口径过滤掉不比已安装版本更新的部分）
    pub entries: Vec<ChangelogEntry>,
}

/// 按 dnf `print_changelogs()` 的口径分组并挑出要显示的条目
///
/// - 同一源码包（`sourcerpm`）打出的多个二进制包共享同一份 changelog，dnf 把它们
///   归到同一条 `Changelogs for ...` 标题下避免重复输出，这里同口径；
///   `sourcerpm` 缺失时退化为按包名分组；
/// - 每组只用其中一个包取 changelog，条目经 `newer_than()` 过滤掉不比 rpmdb 里
///   已安装包更新的部分（dnf `latest_changelogs()`）；
/// - 没有 changelog 或过滤后无条目的组直接跳过，输出按源码包名排序。
pub fn group_changelogs(
    packages: &[ChangelogPackage],
    changelogs: &HashMap<ChangelogKey, Vec<ChangelogEntry>>,
    installed_changelog_time: impl Fn(&str) -> Option<i64>,
) -> Vec<ChangelogGroup> {
    // 按源码包分组，按源码包名排序输出（dnf 用 sorted(bysrpm)）
    let mut members: HashMap<String, Vec<&ChangelogPackage>> = HashMap::new();
    for package in packages {
        let source = package.source.clone().unwrap_or_else(|| package.name.clone());
        let group = members.entry(source).or_default();
        // 同一个包可能同时出现在多个仓库里，标题里只列一次
        if !group.iter().any(|p| p.label() == package.label()) {
            group.push(package);
        }
    }

    let mut keys: Vec<&String> = members.keys().collect();
    keys.sort();

    let mut groups = Vec::new();
    for key in keys {
        let group = &members[key];
        let Some(entries) = group.iter().find_map(|p| changelogs.get(&p.key())) else {
            continue;
        };

        // dnf 的输出是「新条目在前」，other.xml 里的顺序并不保证，这里显式排序
        let mut entries = newer_than(entries, installed_changelog_time(&group[0].name));
        entries.sort_by(|a, b| b.timestamp.cmp(&a.timestamp));
        if entries.is_empty() {
            continue;
        }

        groups.push(ChangelogGroup {
            title: format!(
                "Changelogs for {}",
                group
                    .iter()
                    .map(|p| p.label())
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
            entries,
        });
    }

    groups
}

/// 取出属性值并解码 XML 实体
///
/// other.xml 里作者写成 `Name &lt;mail&gt;`，不解码就会原样显示 `&lt;`。
fn decode_attr(xml: &Reader<impl BufRead>, attr: &quick_xml::events::attributes::Attribute) -> String {
    attr.decode_and_unescape_value(xml.decoder())
        .map(|value| value.to_string())
        .unwrap_or_default()
}

/// 流式解析 other.xml，只收集 `wanted` 里那些包的 changelog
///
/// 与 `MetadataParser::parse_filelists()` 同思路：解压后的 other.xml 很大，
/// 不驻留内存，边解析边丢弃无关的包。
pub fn parse_changelogs<R: BufRead>(
    reader: R,
    wanted: &HashSet<ChangelogKey>,
) -> Result<HashMap<ChangelogKey, Vec<ChangelogEntry>>> {
    let mut changelogs: HashMap<ChangelogKey, Vec<ChangelogEntry>> = HashMap::new();

    let mut xml = Reader::from_reader(reader);
    xml.config_mut().trim_text(true);

    let mut buf = Vec::new();
    let mut text = Vec::new();

    // 当前 <package> 的标识与当前 <changelog> 的属性
    let mut name = String::new();
    let mut evr = String::new();
    let mut author = String::new();
    let mut timestamp = 0i64;
    let mut in_changelog = false;

    loop {
        match xml.read_event_into(&mut buf) {
            Ok(Event::Start(e)) => match e.name().as_ref() {
                b"package" => {
                    name.clear();
                    evr.clear();
                    for attr in e.attributes().filter_map(|a| a.ok()) {
                        if attr.key.as_ref() == b"name" {
                            name = std::str::from_utf8(&attr.value)
                                .unwrap_or("")
                                .to_string();
                        }
                    }
                }
                b"changelog" => {
                    in_changelog = true;
                    text.clear();
                    author.clear();
                    timestamp = 0;
                    for attr in e.attributes().filter_map(|a| a.ok()) {
                        let value = decode_attr(&xml, &attr);
                        match attr.key.as_ref() {
                            b"author" => author = value,
                            b"date" => timestamp = value.parse().unwrap_or(0),
                            _ => {}
                        }
                    }
                }
                _ => {}
            },
            Ok(Event::Empty(e)) => {
                if e.name().as_ref() == b"version" {
                    let (mut ver, mut rel) = (String::new(), String::new());
                    for attr in e.attributes().filter_map(|a| a.ok()) {
                        let value = decode_attr(&xml, &attr);
                        match attr.key.as_ref() {
                            b"ver" => ver = value,
                            b"rel" => rel = value,
                            _ => {}
                        }
                    }
                    evr = format!("{}-{}", ver, rel);
                }
            }
            Ok(Event::Text(e)) => {
                if in_changelog {
                    text.extend_from_slice(
                        xml.decoder().decode(&e).unwrap_or_default().as_bytes(),
                    );
                }
            }
            Ok(Event::CData(e)) => {
                if in_changelog {
                    text.extend_from_slice(&e);
                }
            }
            Ok(Event::End(e)) => {
                if e.name().as_ref() == b"changelog" && in_changelog {
                    let key = (name.clone(), evr.clone());
                    if wanted.contains(&key) {
                        changelogs.entry(key).or_default().push(ChangelogEntry {
                            timestamp,
                            author: author.clone(),
                            text: String::from_utf8_lossy(&text).trim().to_string(),
                        });
                    }
                    in_changelog = false;
                }
            }
            Ok(Event::Eof) => break,
            Err(e) => return Err(CuDnfError::RepoError(format!("XML parse error: {}", e))),
            _ => {}
        }
        buf.clear();
    }

    Ok(changelogs)
}

#[cfg(test)]
mod tests {
    use super::*;

    const OTHER_XML: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<otherdata xmlns="http://linux.duke.edu/metadata/other" packages="2">
<package pkgid="aaa" name="bash" arch="x86_64">
  <version epoch="0" ver="5.2.15" rel="14.ule4"/>
  <changelog author="Zhang San &lt;zs@example.com&gt;" date="1732276800">- rebuild</changelog>
  <changelog author="Li Si &lt;ls@example.com&gt;" date="1732104000">- older entry</changelog>
</package>
<package pkgid="bbb" name="zsh" arch="x86_64">
  <version epoch="0" ver="5.9" rel="1.ule4"/>
  <changelog author="Wang Wu &lt;ww@example.com&gt;" date="1732000000">- initial</changelog>
</package>
</otherdata>
"#;

    fn wanted(keys: &[(&str, &str)]) -> HashSet<ChangelogKey> {
        keys.iter()
            .map(|(name, evr)| (name.to_string(), evr.to_string()))
            .collect()
    }

    #[test]
    fn test_parse_only_wanted_packages() {
        let changelogs = parse_changelogs(OTHER_XML.as_bytes(), &wanted(&[("bash", "5.2.15-14.ule4")]))
            .unwrap();

        assert_eq!(changelogs.len(), 1);
        let entries = changelogs.get(&("bash".to_string(), "5.2.15-14.ule4".to_string())).unwrap();
        assert_eq!(entries.len(), 2);
        // other.xml 里新条目在前，顺序保持
        assert_eq!(entries[0].timestamp, 1732276800);
        assert_eq!(entries[0].author, "Zhang San <zs@example.com>");
        assert_eq!(entries[0].text, "- rebuild");
        assert_eq!(entries[1].text, "- older entry");
    }

    #[test]
    fn test_parse_multiple_packages() {
        let changelogs = parse_changelogs(
            OTHER_XML.as_bytes(),
            &wanted(&[("bash", "5.2.15-14.ule4"), ("zsh", "5.9-1.ule4")]),
        )
        .unwrap();

        assert_eq!(changelogs.len(), 2);
        assert!(changelogs.contains_key(&("zsh".to_string(), "5.9-1.ule4".to_string())));
    }

    /// 版本对不上就没有 changelog（other.xml 里同一包的不同版本各自有条目）
    #[test]
    fn test_parse_ignores_other_versions() {
        let changelogs =
            parse_changelogs(OTHER_XML.as_bytes(), &wanted(&[("bash", "5.2.15-13.ule4")])).unwrap();

        assert!(changelogs.is_empty());
    }

    #[test]
    fn test_newer_than_installed_version() {
        let entries = vec![
            ChangelogEntry { timestamp: 300, author: "c".to_string(), text: "- c".to_string() },
            ChangelogEntry { timestamp: 200, author: "b".to_string(), text: "- b".to_string() },
            ChangelogEntry { timestamp: 100, author: "a".to_string(), text: "- a".to_string() },
        ];

        let newer = newer_than(&entries, Some(200));
        assert_eq!(newer.len(), 1);
        assert_eq!(newer[0].text, "- c");

        // rpmdb 里没有 changelog 时全部输出（dnf 同口径）
        assert_eq!(newer_than(&entries, None).len(), 3);
    }

    fn package(name: &str, evr: &str, source: Option<&str>) -> ChangelogPackage {
        ChangelogPackage {
            name: name.to_string(),
            evr: evr.to_string(),
            arch: "x86_64".to_string(),
            epoch: None,
            source: source.map(|s| s.to_string()),
        }
    }

    fn entry(timestamp: i64, text: &str) -> ChangelogEntry {
        ChangelogEntry {
            timestamp,
            author: "someone <s@example.com>".to_string(),
            text: text.to_string(),
        }
    }

    /// 同源的多个二进制包合并到一条标题下，只用其中一份 changelog
    #[test]
    fn test_group_changelogs_merges_same_source() {
        let packages = vec![
            package("NetworkManager", "1.44.2-9.ule4", Some("NetworkManager")),
            package("NetworkManager-libnm", "1.44.2-9.ule4", Some("NetworkManager")),
            package("zsh", "5.9-1.ule4", Some("zsh")),
        ];
        let mut changelogs = HashMap::new();
        changelogs.insert(
            ("NetworkManager".to_string(), "1.44.2-9.ule4".to_string()),
            vec![entry(300, "- fix")],
        );
        changelogs.insert(
            ("zsh".to_string(), "5.9-1.ule4".to_string()),
            vec![entry(200, "- initial")],
        );

        let groups = group_changelogs(&packages, &changelogs, |_| None);

        assert_eq!(groups.len(), 2);
        assert_eq!(
            groups[0].title,
            "Changelogs for NetworkManager-1.44.2-9.ule4.x86_64, \
             NetworkManager-libnm-1.44.2-9.ule4.x86_64"
        );
        assert_eq!(groups[0].entries.len(), 1);
        // 输出按源码包名排序
        assert_eq!(groups[1].title, "Changelogs for zsh-5.9-1.ule4.x86_64");
    }

    /// 没有 sourcerpm 时按包名分组，不会互相吞掉
    #[test]
    fn test_group_changelogs_without_source() {
        let packages = vec![
            package("bash", "5.2-1.ule4", None),
            package("zsh", "5.9-1.ule4", None),
        ];
        let mut changelogs = HashMap::new();
        changelogs.insert(
            ("bash".to_string(), "5.2-1.ule4".to_string()),
            vec![entry(300, "- fix")],
        );

        let groups = group_changelogs(&packages, &changelogs, |_| None);

        assert_eq!(groups.len(), 1);
        assert_eq!(groups[0].title, "Changelogs for bash-5.2-1.ule4.x86_64");
    }

    /// 只显示比已安装版本更新的条目；过滤后为空的组不输出
    #[test]
    fn test_group_changelogs_skips_older_entries() {
        let packages = vec![
            package("bash", "5.2-1.ule4", Some("bash")),
            package("zsh", "5.9-1.ule4", Some("zsh")),
        ];
        let mut changelogs = HashMap::new();
        changelogs.insert(
            ("bash".to_string(), "5.2-1.ule4".to_string()),
            vec![entry(300, "- new"), entry(100, "- old")],
        );
        changelogs.insert(
            ("zsh".to_string(), "5.9-1.ule4".to_string()),
            vec![entry(200, "- old")],
        );

        // bash 已装版本的最新 changelog 时间是 200，zsh 是 300（全部条目都不算新）
        let groups = group_changelogs(&packages, &changelogs, |name| match name {
            "bash" => Some(200),
            _ => Some(300),
        });

        assert_eq!(groups.len(), 1);
        assert_eq!(groups[0].title, "Changelogs for bash-5.2-1.ule4.x86_64");
        assert_eq!(groups[0].entries.len(), 1);
        assert_eq!(groups[0].entries[0].text, "- new");
    }

    /// 标题里 epoch 非 0 时写成 `1:1.44.2-9.ule4`，与 dnf `str(pkg)` 一致
    #[test]
    fn test_changelog_package_label_with_epoch() {
        let mut pkg = package("NetworkManager", "1.44.2-9.ule4", None);
        assert_eq!(pkg.label(), "NetworkManager-1.44.2-9.ule4.x86_64");

        pkg.epoch = Some(1);
        assert_eq!(pkg.label(), "NetworkManager-1:1.44.2-9.ule4.x86_64");

        // epoch 为 0 时 dnf 不显示
        pkg.epoch = Some(0);
        assert_eq!(pkg.label(), "NetworkManager-1.44.2-9.ule4.x86_64");
    }

    /// 同一个包同时出现在多个仓库时，标题里只列一次
    #[test]
    fn test_group_changelogs_dedups_packages() {
        let packages = vec![
            package("bash", "5.2-1.ule4", Some("bash")),
            package("bash", "5.2-1.ule4", Some("bash")),
        ];
        let mut changelogs = HashMap::new();
        changelogs.insert(
            ("bash".to_string(), "5.2-1.ule4".to_string()),
            vec![entry(300, "- new"), entry(100, "- old")],
        );

        let groups = group_changelogs(&packages, &changelogs, |_| None);

        assert_eq!(groups.len(), 1);
        assert_eq!(groups[0].title, "Changelogs for bash-5.2-1.ule4.x86_64");
        // 新条目在前（dnf 的输出顺序）
        assert_eq!(groups[0].entries[0].text, "- new");
        assert_eq!(groups[0].entries[1].text, "- old");
    }

    /// 仓库没提供 changelog 的包直接跳过
    #[test]
    fn test_group_changelogs_skips_missing_packages() {
        let packages = vec![package("bash", "5.2-1.ule4", Some("bash"))];
        let changelogs = HashMap::new();

        assert!(group_changelogs(&packages, &changelogs, |_| None).is_empty());
    }

    #[test]
    fn test_format_entry() {
        let entry = ChangelogEntry {
            timestamp: 1732276800,
            author: "Zhang San <zs@example.com>".to_string(),
            text: "- rebuild".to_string(),
        };

        let rendered = entry.format();
        assert!(rendered.starts_with("* "));
        assert!(rendered.contains("Zhang San <zs@example.com>"));
        assert!(rendered.ends_with("- rebuild"));
        // 形如 `* <时间> <作者>\n<正文>`
        assert_eq!(rendered.lines().count(), 2);
    }
}
