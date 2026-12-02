//! 已安装包（rpmdb）读取与 `list --extras` / `--obsoletes` / `--autoremovable` 的判定
//!
//! 这三个过滤条件都作用在「系统已安装的包」上：
//! - `extras`：已安装，但仓库里已经没有同名包（装过但仓库不再提供）；
//! - `obsoletes`：已安装，但被仓库中某个包声明废弃；
//! - `autoremovable`：作为依赖装进来、现在没有任何已安装包依赖它的包。
//!
//! 判定逻辑与 rpmdb 的读取方式解耦，纯函数可以直接单测。

use std::collections::{HashMap, HashSet};

use crate::error::{CuDnfError, Result};
use crate::package::{CompareFlag, Nevra};
use crate::repo::{DepFlags, Dependency, PackageInfo};

/// `list` 输出已安装包时使用的仓库列（dnf 显示 `@<repo>`，这里统一为 installed）
pub const INSTALLED_REPO_ID: &str = "installed";

/// 未配置 `priority` 的仓库使用的默认优先级（数字越小优先级越高）
const DEFAULT_REPO_PRIORITY: u8 = 99;

/// 基本信息查询格式：name / epoch / version / release / arch / summary
const BASE_FORMAT: &str = "%{NAME}\t%{EPOCHNUM}\t%{VERSION}\t%{RELEASE}\t%{ARCH}\t%{SUMMARY}\n";
/// provides 查询格式（单值字段放在 [...] 外，数组字段放在 [...] 内）
const PROVIDES_FORMAT: &str = "===PKG===\t%{NAME}\n[===PROV===\t%{PROVIDENAME}\n]";
/// requires 查询格式
const REQUIRES_FORMAT: &str = "===PKG===\t%{NAME}\n[===REQ===\t%{REQUIRENAME}\n]";
/// 文件清单查询格式（只在按路径查询时才会执行，输出量很大）
const FILES_FORMAT: &str = "===PKG===\t%{NAME}.%{ARCH}\n[===FILE===\t%{FILENAMES}\n]";
/// description / URL 查询格式（只在 `search --all` 时执行）
///
/// description 是多行文本，因此用 `===END===` 标记包的结束，
/// 中间的行都算作 description 的续行。
const DETAILS_FORMAT: &str = "===PKG===\t%{NAME}.%{ARCH}\t%{URL}\t%{DESCRIPTION}\n===END===\n";

/// rpmdb 中的一个已安装包
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct InstalledPackage {
    /// 包名
    pub name: String,
    /// epoch
    pub epoch: u32,
    /// 版本
    pub version: String,
    /// release
    pub release: String,
    /// 架构
    pub arch: String,
    /// 摘要（%{SUMMARY}）
    pub summary: String,
    /// 详细描述（%{DESCRIPTION}），只有调用过 `fill_details()` 才有值
    pub description: String,
    /// 主页（%{URL}），只有调用过 `fill_details()` 才有值
    pub url: String,
    /// 提供的能力名（%{PROVIDENAME}）
    pub provides: Vec<String>,
    /// 依赖的能力名（%{REQUIRENAME}）
    pub requires: Vec<String>,
    /// 包内文件清单（%{FILENAMES}），只有调用过 `fill_files()` 才有值
    pub files: Vec<String>,
}

impl InstalledPackage {
    /// 构造 NEVRA
    pub fn nevra(&self) -> Nevra {
        Nevra::new(
            self.name.clone(),
            self.epoch,
            self.version.clone(),
            self.release.clone(),
            self.arch.clone(),
        )
    }

    /// 构造 EVR（epoch 非 0 时带 `epoch:` 前缀）
    pub fn evr(&self) -> String {
        if self.epoch > 0 {
            format!("{}:{}-{}", self.epoch, self.version, self.release)
        } else {
            format!("{}-{}", self.version, self.release)
        }
    }

    /// `name.arch`，与 dnf 列表第一列一致
    pub fn na(&self) -> String {
        format!("{}.{}", self.name, self.arch)
    }
}

/// 依赖填充目标
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DepKind {
    /// PROVIDENAME
    Provides,
    /// REQUIRENAME
    Requires,
}

/// 已安装包被仓库中的哪个包废弃
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ObsoletedPackage {
    /// 被废弃的已安装包
    pub installed: InstalledPackage,
    /// 废弃它的仓库包（NEVRA）
    pub obsoleted_by: String,
    /// 废弃它的仓库包所在仓库
    pub obsoleted_by_repo: String,
}

/// 读取 rpmdb 中所有已安装包（含 provides / requires）
pub fn load_installed() -> Result<Vec<InstalledPackage>> {
    let mut packages = parse_installed(&run_rpm(BASE_FORMAT)?);
    fill_deps(&mut packages, &run_rpm(PROVIDES_FORMAT)?, DepKind::Provides);
    fill_deps(&mut packages, &run_rpm(REQUIRES_FORMAT)?, DepKind::Requires);
    packages.sort_by(|a, b| a.name.cmp(&b.name).then_with(|| a.arch.cmp(&b.arch)));
    Ok(packages)
}

/// 解析 `rpm -qa` 的基本信息输出
pub fn parse_installed(output: &str) -> Vec<InstalledPackage> {
    let mut packages = Vec::new();

    for line in output.lines() {
        let fields: Vec<&str> = line.splitn(6, '\t').collect();
        if fields.len() < 5 {
            continue;
        }

        let name = fields[0].trim().to_string();
        // gpg-pubkey 是 rpm 的密钥伪包，dnf 从不把它当作普通包列出
        if name.is_empty() || name == "gpg-pubkey" {
            continue;
        }

        packages.push(InstalledPackage {
            name,
            epoch: parse_epoch(fields[1].trim()),
            version: fields[2].trim().to_string(),
            release: fields[3].trim().to_string(),
            arch: fields[4].trim().to_string(),
            summary: fields.get(5).unwrap_or(&"").trim().to_string(),
            description: String::new(),
            url: String::new(),
            provides: Vec::new(),
            requires: Vec::new(),
            files: Vec::new(),
        });
    }

    packages
}

/// 把 provides / requires 输出填充到对应的已安装包上
pub fn fill_deps(packages: &mut [InstalledPackage], output: &str, kind: DepKind) {
    let dep_prefix = match kind {
        DepKind::Provides => "===PROV===\t",
        DepKind::Requires => "===REQ===\t",
    };

    // 同名包可能装了多个（如 kernel），全部填充
    let mut index: HashMap<String, Vec<usize>> = HashMap::new();
    for (i, pkg) in packages.iter().enumerate() {
        index.entry(pkg.name.clone()).or_default().push(i);
    }

    let mut current: Vec<usize> = Vec::new();
    for line in output.lines() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        if let Some(name) = line.strip_prefix("===PKG===\t") {
            current = index.get(name).cloned().unwrap_or_default();
        } else if let Some(dep) = line.strip_prefix(dep_prefix) {
            let dep = dep.trim().to_string();
            if dep.is_empty() {
                continue;
            }
            for &i in &current {
                match kind {
                    DepKind::Provides => packages[i].provides.push(dep.clone()),
                    DepKind::Requires => packages[i].requires.push(dep.clone()),
                }
            }
        }
    }
}

/// 给已安装包填充文件清单（%{FILENAMES}）
///
/// 输出量很大（本机约数十万行），只在按文件路径查询时才调用。
/// 同名包可能有多个架构，因此按 `name.arch` 索引。
pub fn fill_files(packages: &mut [InstalledPackage]) -> Result<()> {
    let output = run_rpm(FILES_FORMAT)?;

    let mut index: HashMap<String, Vec<usize>> = HashMap::new();
    for (i, pkg) in packages.iter().enumerate() {
        index.entry(pkg.na()).or_default().push(i);
    }

    let mut current: Vec<usize> = Vec::new();
    for line in output.lines() {
        let line = line.trim_end();
        if line.is_empty() {
            continue;
        }
        if let Some(key) = line.strip_prefix("===PKG===\t") {
            current = index.get(key.trim()).cloned().unwrap_or_default();
        } else if let Some(file) = line.strip_prefix("===FILE===\t") {
            let file = file.trim().to_string();
            if file.is_empty() {
                continue;
            }
            for &i in &current {
                packages[i].files.push(file.clone());
            }
        }
    }

    Ok(())
}

/// 解析 description / URL 输出，返回按 `name.arch` 索引的 `(url, description)`
pub fn parse_details(output: &str) -> HashMap<String, (String, String)> {
    let mut result: HashMap<String, (String, String)> = HashMap::new();
    let mut key = String::new();
    let mut url = String::new();
    let mut description = String::new();
    let mut in_package = false;

    for line in output.lines() {
        if let Some(rest) = line.strip_prefix("===PKG===\t") {
            let mut fields = rest.splitn(3, '\t');
            key = fields.next().unwrap_or("").trim().to_string();
            url = fields.next().unwrap_or("").trim().to_string();
            description = fields.next().unwrap_or("").trim_end().to_string();
            in_package = true;
        } else if line.trim() == "===END===" {
            if in_package && !key.is_empty() {
                result.insert(key.clone(), (url.clone(), description.clone()));
            }
            in_package = false;
            key.clear();
            url.clear();
            description.clear();
        } else if in_package {
            // description 的续行：保留换行，dnf 也是拿整段文本去匹配
            if !description.is_empty() {
                description.push('\n');
            }
            description.push_str(line.trim_end());
        }
    }

    result
}

/// 给已安装包填充 description / URL（`search --all` 需要）
///
/// 输出量比基本信息大（每个包一段描述文本），因此只在需要时调用。
pub fn fill_details(packages: &mut [InstalledPackage]) -> Result<()> {
    let output = run_rpm(DETAILS_FORMAT)?;
    let details = parse_details(&output);

    for pkg in packages.iter_mut() {
        if let Some((url, description)) = details.get(&pkg.na()) {
            pkg.url = url.clone();
            pkg.description = description.clone();
        }
    }

    Ok(())
}

/// 解析文件清单输出，返回按 `name.arch` 索引的文件列表（供测试使用）
pub fn parse_files(output: &str) -> HashMap<String, Vec<String>> {
    let mut result: HashMap<String, Vec<String>> = HashMap::new();
    let mut current = String::new();

    for line in output.lines() {
        let line = line.trim_end();
        if line.is_empty() {
            continue;
        }
        if let Some(key) = line.strip_prefix("===PKG===\t") {
            current = key.trim().to_string();
            result.entry(current.clone()).or_default();
        } else if let Some(file) = line.strip_prefix("===FILE===\t") {
            let file = file.trim().to_string();
            if !file.is_empty() {
                result.entry(current.clone()).or_default().push(file);
            }
        }
    }

    result
}

/// 找出文件清单里包含指定路径的已安装包
///
/// `/bin` 等目录是 usrmerge 后的符号链接，rpm 记录的都是 `/usr/bin/...`，
/// 因此 `/bin/ls` 这类写法也要匹配 `/usr/bin/ls`（与 dnf 一致）。
pub fn select_by_file<'a>(
    installed: &'a [InstalledPackage],
    path: &str,
) -> Vec<&'a InstalledPackage> {
    let usrmerged = if path.starts_with("/usr/") {
        None
    } else {
        Some(format!("/usr{}", path))
    };
    let alt = usrmerged.as_deref();

    installed
        .iter()
        .filter(|p| {
            p.files
                .iter()
                .any(|f| f == path || alt.map_or(false, |a| f == a))
        })
        .collect()
}

/// `--extras`：已安装但仓库中不存在同名包
pub fn select_extras(
    installed: &[InstalledPackage],
    repo_names: &HashSet<String>,
) -> Vec<InstalledPackage> {
    let mut selected: Vec<InstalledPackage> = installed
        .iter()
        .filter(|p| !repo_names.contains(&p.name))
        .cloned()
        .collect();
    sort_packages(&mut selected);
    selected
}

/// 同名包只保留优先级最高（数字最小）的仓库中的版本
///
/// 对应 dnf 的 `filter(obsoletes_by_priority=...)`：低优先级仓库里的旧版本
/// 不参与废弃判定，否则同一个包会在两个仓库里重复出现。
pub fn keep_highest_priority_repos(
    available: &[PackageInfo],
    repo_priority: &HashMap<String, u8>,
) -> Vec<PackageInfo> {
    let priority_of = |repo_id: &str| -> u8 {
        repo_priority
            .get(repo_id)
            .copied()
            .unwrap_or(DEFAULT_REPO_PRIORITY)
    };

    // 包名 -> 提供该包的最高优先级
    let mut best: HashMap<&str, u8> = HashMap::new();
    for pkg in available {
        let priority = priority_of(&pkg.repo_id);
        best.entry(pkg.name.as_str())
            .and_modify(|current| *current = (*current).min(priority))
            .or_insert(priority);
    }

    available
        .iter()
        .filter(|pkg| best.get(pkg.name.as_str()).copied() == Some(priority_of(&pkg.repo_id)))
        .cloned()
        .collect()
}

/// `--obsoletes`：已安装且被仓库中某个包声明废弃
///
/// 与 dnf 一致：仓库里每个声明了废弃关系的包都会单独列一行，
/// 因此同一个已安装包可能出现多次（被多个版本/多个包废弃）。
pub fn select_obsoletes(
    installed: &[InstalledPackage],
    available: &[PackageInfo],
) -> Vec<ObsoletedPackage> {
    // 输出顺序与 dnf 一致：先按「废弃者」的包名、再按其 EVR 升序
    let mut obsoleters: Vec<&PackageInfo> = available.iter().collect();
    obsoleters.sort_by(|a, b| {
        a.name
            .cmp(&b.name)
            .then_with(|| repo_nevra(&a.nevra).compare(&repo_nevra(&b.nevra)))
    });

    let mut selected = Vec::new();
    for candidate in obsoleters {
        for pkg in installed {
            let obsoleted = candidate
                .obsoletes
                .iter()
                .any(|o| o.name == pkg.name && version_matches(pkg, o));
            if obsoleted {
                selected.push(ObsoletedPackage {
                    installed: pkg.clone(),
                    obsoleted_by: candidate.nevra.to_string(),
                    obsoleted_by_repo: candidate.repo_id.clone(),
                });
            }
        }
    }

    selected
}

/// `--autoremovable`：没有被任何已安装包依赖、未被标记为用户安装、
/// 且 reason 记录为 dependency（保守默认：无记录的包不进入候选）
pub fn select_autoremovable(
    installed: &[InstalledPackage],
    user_installed: &HashSet<String>,
    dependency_candidates: &HashSet<String>,
) -> Vec<InstalledPackage> {
    // 能力名 -> 提供该能力的包下标
    let mut providers: HashMap<&str, Vec<usize>> = HashMap::new();
    for (i, pkg) in installed.iter().enumerate() {
        providers.entry(pkg.name.as_str()).or_default().push(i);
        for provide in &pkg.provides {
            providers.entry(provide.as_str()).or_default().push(i);
        }
    }

    // 先算出哪些包被别的包依赖：一次遍历所有 requires
    let mut needed = vec![false; installed.len()];
    for (j, other) in installed.iter().enumerate() {
        for req in &other.requires {
            let Some(owners) = providers.get(req.as_str()) else {
                continue;
            };
            for &i in owners {
                if i != j {
                    needed[i] = true;
                }
            }
        }
    }

    let mut selected = Vec::new();
    for (i, pkg) in installed.iter().enumerate() {
        if user_installed.contains(&pkg.name) {
            continue;
        }
        // 保守默认：无 reason 记录（非 dependency）的包不进入候选
        if !dependency_candidates.contains(&pkg.name) {
            continue;
        }
        if !needed[i] {
            selected.push(pkg.clone());
        }
    }

    sort_packages(&mut selected);
    selected
}

/// 把仓库里的 NEVRA 转成带版本比较能力的 `package::Nevra`
fn repo_nevra(nevra: &crate::repo::Nevra) -> Nevra {
    Nevra::new(
        nevra.name.clone(),
        nevra.epoch,
        nevra.version.clone(),
        nevra.release.clone(),
        nevra.arch.clone(),
    )
}

/// 判断已安装包是否满足废弃声明上的版本约束
fn version_matches(pkg: &InstalledPackage, obsoletes: &Dependency) -> bool {
    // 没有版本约束时按包名判定
    if obsoletes.version.is_empty() {
        return true;
    }

    let raw = obsoletes.flags.raw();
    let flag = if raw == DepFlags::LESS.raw() {
        CompareFlag::Less
    } else if raw == DepFlags::GREATER.raw() {
        CompareFlag::Greater
    } else if raw == DepFlags::EQUAL.raw() {
        CompareFlag::Equal
    } else if raw == DepFlags::LESS.raw() | DepFlags::EQUAL.raw() {
        CompareFlag::LessOrEqual
    } else if raw == DepFlags::GREATER.raw() | DepFlags::EQUAL.raw() {
        CompareFlag::GreaterOrEqual
    } else {
        return true;
    };

    // 声明上没有 release 时不参与比较，否则 "foo < 2.0" 会被 release 影响
    let release = if obsoletes.release.is_empty() {
        pkg.release.clone()
    } else {
        obsoletes.release.clone()
    };
    let other = Nevra::new(
        obsoletes.name.clone(),
        obsoletes.epoch,
        obsoletes.version.clone(),
        release,
        String::new(),
    );

    pkg.nevra().satisfies(&other, flag)
}

fn sort_packages(packages: &mut [InstalledPackage]) {
    packages.sort_by(|a, b| a.name.cmp(&b.name).then_with(|| a.arch.cmp(&b.arch)));
}

fn parse_epoch(s: &str) -> u32 {
    if s == "(none)" || s.is_empty() {
        0
    } else {
        s.parse().unwrap_or(0)
    }
}

/// 已安装包的最新 changelog 时间（Unix 秒）
///
/// `check-update --changelog` 只显示**比已安装版本更新**的条目，而 rpm 的
/// changelog 条目本身不带版本号，dnf 用 rpmdb 里 `CHANGELOGTIME` 的最大值
/// 做切分（`Output.latest_changelogs()`），这里同口径。
/// 包没有 changelog 或未安装时返回 `None`。
pub fn latest_changelog_time(name: &str) -> Option<i64> {
    let output = crate::rpm::command()
        .args(["-q", "--queryformat", "[%{CHANGELOGTIME}\n]", name])
        .output()
        .ok()?;

    if !output.status.success() {
        return None;
    }

    String::from_utf8_lossy(&output.stdout)
        .lines()
        .filter_map(|line| line.trim().parse::<i64>().ok())
        .max()
}

fn run_rpm(queryformat: &str) -> Result<String> {
    let output = crate::rpm::command()
        .args(["-qa", "--queryformat", queryformat])
        .output()
        .map_err(|e| CuDnfError::PackageError(format!("failed to run rpm: {e}")))?;

    if !output.status.success() {
        return Err(CuDnfError::PackageError(format!(
            "rpm -qa failed: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        )));
    }

    Ok(String::from_utf8_lossy(&output.stdout).to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pkg(name: &str, version: &str, release: &str) -> InstalledPackage {
        InstalledPackage {
            name: name.to_string(),
            epoch: 0,
            version: version.to_string(),
            release: release.to_string(),
            arch: "x86_64".to_string(),
            summary: format!("{name} summary"),
            description: String::new(),
            url: String::new(),
            provides: vec![name.to_string()],
            requires: Vec::new(),
            files: Vec::new(),
        }
    }

    fn names(packages: &[InstalledPackage]) -> Vec<&str> {
        packages.iter().map(|p| p.name.as_str()).collect()
    }

    fn available(name: &str, version: &str, obsoletes: Vec<Dependency>) -> PackageInfo {
        available_in(name, version, "baseos", obsoletes)
    }

    fn available_in(
        name: &str,
        version: &str,
        repo_id: &str,
        obsoletes: Vec<Dependency>,
    ) -> PackageInfo {
        PackageInfo {
            name: name.to_string(),
            nevra: crate::repo::Nevra {
                name: name.to_string(),
                epoch: 0,
                version: version.to_string(),
                release: "1".to_string(),
                arch: "noarch".to_string(),
            },
            obsoletes,
            repo_id: repo_id.to_string(),
            ..Default::default()
        }
    }

    fn obsoletes_dep(name: &str, flags: DepFlags, version: &str) -> Dependency {
        Dependency {
            name: name.to_string(),
            flags,
            epoch: 0,
            version: version.to_string(),
            release: String::new(),
        }
    }

    #[test]
    fn test_parse_installed_basic() {
        let packages = parse_installed(
            "bash\t(none)\t5.2\t1.oe2403\tx86_64\tGNU Bourne Again shell\n\
             docker-ce\t1\t29.1.3\t1.el9\tx86_64\tDocker\n",
        );

        assert_eq!(packages.len(), 2);
        assert_eq!(packages[0].name, "bash");
        assert_eq!(packages[0].epoch, 0);
        assert_eq!(packages[0].evr(), "5.2-1.oe2403");
        assert_eq!(packages[0].na(), "bash.x86_64");
        assert_eq!(packages[0].summary, "GNU Bourne Again shell");
        assert_eq!(packages[1].epoch, 1);
        assert_eq!(packages[1].evr(), "1:29.1.3-1.el9");
    }

    #[test]
    fn test_parse_installed_skips_gpg_pubkey_and_broken_lines() {
        let packages =
            parse_installed("gpg-pubkey\t(none)\t1\t1\tnoarch\tkey\n\nweird\tline\n\t\t\t\n");
        assert!(packages.is_empty());
    }

    #[test]
    fn test_fill_deps_provides_and_requires() {
        let mut packages = parse_installed("glibc\t(none)\t2.38\t1\tx86_64\tC library\n");
        fill_deps(
            &mut packages,
            "===PKG===\tglibc\n===PROV===\tglibc\n===PROV===\tlibm.so.6\n",
            DepKind::Provides,
        );
        fill_deps(
            &mut packages,
            "===PKG===\tglibc\n===REQ===\tglibc-common\n",
            DepKind::Requires,
        );

        assert_eq!(packages[0].provides, vec!["glibc", "libm.so.6"]);
        assert_eq!(packages[0].requires, vec!["glibc-common"]);
    }

    #[test]
    fn test_parse_details_keeps_multiline_description() {
        let output = "\
===PKG===\tbash.x86_64\thttps://www.gnu.org/software/bash/\tThe GNU Bourne Again shell
is a shell compatible with the Bourne shell.
===END===
===PKG===\tglibc.x86_64\t\tThe GNU C Library
===END===
";
        let details = parse_details(output);

        assert_eq!(
            details.get("bash.x86_64").map(|(url, _)| url.as_str()),
            Some("https://www.gnu.org/software/bash/")
        );
        assert_eq!(
            details.get("bash.x86_64").map(|(_, desc)| desc.as_str()),
            Some(
                "The GNU Bourne Again shell\nis a shell compatible with the Bourne shell."
            )
        );
        assert_eq!(
            details.get("glibc.x86_64"),
            Some(&(String::new(), "The GNU C Library".to_string()))
        );
    }

    #[test]
    fn test_fill_details_fills_url_and_description() {
        let mut packages = parse_installed("bash\t(none)\t5.2\t1\tx86_64\tBourne Again shell\n");
        let output = "\
===PKG===\tbash.x86_64\thttps://www.gnu.org/software/bash/\tThe GNU Bourne Again shell
===END===
";
        let details = parse_details(output);
        for pkg in packages.iter_mut() {
            if let Some((url, description)) = details.get(&pkg.na()) {
                pkg.url = url.clone();
                pkg.description = description.clone();
            }
        }

        assert_eq!(packages[0].url, "https://www.gnu.org/software/bash/");
        assert_eq!(packages[0].description, "The GNU Bourne Again shell");
    }

    #[test]
    fn test_fill_deps_ignores_unknown_package() {
        let mut packages = parse_installed("glibc\t(none)\t2.38\t1\tx86_64\tC library\n");
        fill_deps(
            &mut packages,
            "===PKG===\tnot-installed\n===PROV===\tsomething\n",
            DepKind::Provides,
        );

        assert!(packages[0].provides.is_empty());
    }

    #[test]
    fn test_select_extras_excludes_packages_present_in_repos() {
        let installed = vec![pkg("bash", "5.2", "1"), pkg("docker-ce", "29.1.3", "1.el9")];
        let repo_names: HashSet<String> = ["bash".to_string()].into_iter().collect();

        assert_eq!(names(&select_extras(&installed, &repo_names)), ["docker-ce"]);
    }

    #[test]
    fn test_select_extras_empty_repo_set_lists_everything() {
        let installed = vec![pkg("bash", "5.2", "1"), pkg("docker-ce", "29.1.3", "1.el9")];
        let repo_names = HashSet::new();

        assert_eq!(select_extras(&installed, &repo_names).len(), 2);
    }

    #[test]
    fn test_select_obsoletes_matches_by_name() {
        let installed = vec![pkg("openEuler-release", "24.03", "55.oe2403sp1")];
        let available = vec![available(
            "cuos-release",
            "4.0",
            vec![obsoletes_dep(
                "openEuler-release",
                DepFlags::default(),
                "",
            )],
        )];

        let obsoleted = select_obsoletes(&installed, &available);
        assert_eq!(obsoleted.len(), 1);
        assert_eq!(obsoleted[0].installed.name, "openEuler-release");
        assert_eq!(obsoleted[0].obsoleted_by, "cuos-release-4.0-1.noarch");
        assert_eq!(obsoleted[0].obsoleted_by_repo, "baseos");
    }

    #[test]
    fn test_select_obsoletes_respects_version_constraint() {
        let installed = vec![pkg("foo", "2.5", "1")];
        let available = vec![
            available(
                "foo-new",
                "3.0",
                vec![obsoletes_dep("foo", DepFlags::LESS, "3.0")],
            ),
            available(
                "foo-old",
                "1.0",
                vec![obsoletes_dep("foo", DepFlags::GREATER, "3.0")],
            ),
        ];

        let obsoleted = select_obsoletes(&installed, &available);
        assert_eq!(obsoleted.len(), 1);
        assert_eq!(obsoleted[0].obsoleted_by, "foo-new-3.0-1.noarch");
    }

    #[test]
    fn test_keep_highest_priority_repos_drops_lower_priority_versions() {
        let available = vec![
            available_in("cuos-release", "4.0", "Base", vec![]),
            available_in("cuos-release", "4.1", "Update", vec![]),
            available_in("cuos-logos", "4.0", "Base", vec![]),
        ];
        let priority: HashMap<String, u8> =
            [("Base".to_string(), 20), ("Update".to_string(), 10)]
                .into_iter()
                .collect();

        let kept = keep_highest_priority_repos(&available, &priority);
        let kept: Vec<(&str, &str)> = kept.iter().map(|p| (p.name.as_str(), p.repo_id.as_str())).collect();

        // cuos-release 只保留 Update 里的版本，cuos-logos 只有 Base 提供
        assert_eq!(
            kept,
            [("cuos-release", "Update"), ("cuos-logos", "Base")]
        );
    }

    #[test]
    fn test_keep_highest_priority_repos_keeps_everything_without_priorities() {
        let available = vec![available_in("bash", "5.2", "Base", vec![])];
        let priority = HashMap::new();

        assert_eq!(keep_highest_priority_repos(&available, &priority).len(), 1);
    }

    #[test]
    fn test_select_obsoletes_excludes_newer_installed_package() {
        // coreutils-9.4-11 不满足 `Obsoletes: coreutils < 8.24`
        let installed = vec![pkg("coreutils", "9.4", "11.oe2403sp1")];
        let available = vec![available(
            "coreutils",
            "9.4",
            vec![obsoletes_dep("coreutils", DepFlags::LESS, "8.24")],
        )];

        assert!(select_obsoletes(&installed, &available).is_empty());
    }

    #[test]
    fn test_select_obsoletes_lists_every_obsoleting_version() {
        // 与 dnf 一致：仓库里每个声明了废弃关系的版本都单独成行
        let installed = vec![pkg("openEuler-release", "24.03", "55.oe2403sp1")];
        let available = vec![
            available(
                "cuos-release",
                "4.0",
                vec![obsoletes_dep("openEuler-release", DepFlags::LESS, "99")],
            ),
            available(
                "cuos-release",
                "4.1",
                vec![obsoletes_dep("openEuler-release", DepFlags::LESS, "99")],
            ),
        ];

        let obsoleted = select_obsoletes(&installed, &available);
        let obsoleters: Vec<&str> = obsoleted.iter().map(|o| o.obsoleted_by.as_str()).collect();
        assert_eq!(
            obsoleters,
            ["cuos-release-4.0-1.noarch", "cuos-release-4.1-1.noarch"]
        );
    }

    #[test]
    fn test_select_obsoletes_ignores_unrelated_packages() {
        let installed = vec![pkg("bash", "5.2", "1")];
        let available = vec![available(
            "foo",
            "1.0",
            vec![obsoletes_dep("bar", DepFlags::default(), "")],
        )];

        assert!(select_obsoletes(&installed, &available).is_empty());
    }


    #[test]
    fn test_select_autoremovable_skips_user_installed_and_needed_packages() {
        let mut glibc = pkg("glibc", "2.38", "1");
        glibc.provides = vec!["glibc".to_string(), "libm.so.6".to_string()];
        let mut vim = pkg("vim", "9.0", "1");
        vim.requires = vec!["libm.so.6".to_string()];
        let mut leaf = pkg("leaf-pkg", "1.0", "1");
        leaf.requires = Vec::new();

        let installed = vec![glibc, vim, leaf];
        let user_installed: HashSet<String> = ["vim".to_string()].into_iter().collect();
        let dependency: HashSet<String> = ["leaf-pkg".to_string()].into_iter().collect();

        assert_eq!(
            names(&select_autoremovable(&installed, &user_installed, &dependency)),
            ["leaf-pkg"]
        );
    }

    /// 保守默认：无 dependency 记录的叶子包不进入候选
    #[test]
    fn test_select_autoremovable_conservative_untracked() {
        let leaf = pkg("untracked-leaf", "1.0", "1");
        let installed = vec![leaf];
        let user_installed = HashSet::new();
        let dependency = HashSet::new();

        assert!(names(&select_autoremovable(&installed, &user_installed, &dependency)).is_empty());
    }

    #[test]
    fn test_select_autoremovable_ignores_self_reference() {
        let mut pkg_self = pkg("self-dep", "1.0", "1");
        pkg_self.provides = vec!["self-dep".to_string()];
        pkg_self.requires = vec!["self-dep".to_string()];

        let installed = vec![pkg_self];
        let user_installed = HashSet::new();
        let dependency: HashSet<String> = ["self-dep".to_string()].into_iter().collect();

        assert_eq!(
            names(&select_autoremovable(&installed, &user_installed, &dependency)),
            ["self-dep"]
        );
    }

    #[test]
    fn test_select_autoremovable_resolves_provides() {
        let mut provider = pkg("provider", "1.0", "1");
        provider.provides = vec!["virtual-thing".to_string()];
        let mut consumer = pkg("consumer", "1.0", "1");
        consumer.requires = vec!["virtual-thing".to_string()];

        let installed = vec![provider, consumer];
        let user_installed = HashSet::new();
        let dependency: HashSet<String> = ["consumer".to_string()].into_iter().collect();

        // provider 被 consumer 依赖，只剩 consumer 自己可移除
        assert_eq!(
            names(&select_autoremovable(&installed, &user_installed, &dependency)),
            ["consumer"]
        );
    }
}
