//! 本地 RPM 文件解析（`install ./x.rpm` / `install --local`）
//!
//! 对应 dnf 的 `sack.add_cmdline_package()`：把命令行上的 `.rpm` 文件解析成一个
//! 来自 `@commandline` 仓库的 `Solvable`，参与正常的依赖求解，但执行安装时直接
//! 使用该本地文件，不经过下载。
//!
//! dnf 侧的关键实现（`dnf/cli/commands/install.py` + `dnf/base.py`）：
//! - `dnf.util._parse_specs()` 把以 `.rpm` 结尾或 `http(s)/ftp/file` 开头的参数
//!   归到 `filenames`，其余归到 `pkg_specs`；
//! - `Base.add_remote_rpms()` → `sack.add_cmdline_package()`，失败时报
//!   `Can not load RPM file: <path>.`，strict 模式下再抛 `Could not open: <paths>`；
//! - `localinstall` 对非文件路径参数打印 `Not a valid rpm file path: <spec>`；
//! - 命令行包在事务表里的仓库列显示为 `@commandline`，且走 `localpkg_gpgcheck`
//!   （默认 0，即不校验签名）。

use crate::error::{CuDnfError, Result};
use crate::package::{DepFlags, Dependency, Nevra};
use crate::solver::Solvable;
use std::path::{Path, PathBuf};
use std::process::Command;

/// dnf / libsolv 给命令行包打的仓库标记
pub const CMDLINE_REPO_ID: &str = "@commandline";

/// 参数的 URL scheme（dnf `_parse_specs()` 认可的远程文件形式）
const FILE_SCHEMES: [&str; 4] = ["http://", "https://", "ftp://", "file://"];

/// 本地 RPM 文件的头信息
#[derive(Debug, Clone)]
pub struct LocalRpm {
    /// RPM 文件路径
    pub path: PathBuf,
    /// NEVRA
    pub nevra: Nevra,
    /// 依赖（已过滤 rpmlib / config 等无法按名求解的项）
    pub requires: Vec<Dependency>,
    /// 提供的能力
    pub provides: Vec<Dependency>,
    /// RPM 文件自身大小（dnf 事务表 Size 列显示的就是这个值）
    pub file_size: u64,
    /// 安装后占用空间（`%{SIZE}`）
    pub installed_size: u64,
}

impl LocalRpm {
    /// 读取本地 RPM 文件的头信息
    ///
    /// 文件不存在、不是普通文件或 `rpm -qp` 解析失败时返回
    /// `Can not load RPM file: <path>.`（与 dnf/hawkey 的告警文案一致）。
    pub fn load(path: &Path) -> Result<Self> {
        let header = Self::query(path, "%{NAME}\t%{EPOCHNUM}\t%{VERSION}\t%{RELEASE}\t%{ARCH}\t%{SIZE}\n")?;

        let nevra = parse_nevra(&header).ok_or_else(|| Self::load_error(path))?;
        let installed_size = header
            .split('\t')
            .nth(5)
            .and_then(|s| s.trim().parse().ok())
            .unwrap_or(0);

        let file_size = std::fs::metadata(path).map(|m| m.len()).unwrap_or(0);

        Ok(Self {
            path: path.to_path_buf(),
            nevra,
            requires: Self::query_deps(
                path,
                "[%{REQUIRENAME}\t%{REQUIREFLAGS:deptype}\t%{REQUIREFLAGS:depflags}\t%{REQUIREVERSION}\n]",
                true,
            ),
            provides: Self::query_deps(
                path,
                "[%{PROVIDENAME}\t%{PROVIDEFLAGS:deptype}\t%{PROVIDEFLAGS:depflags}\t%{PROVIDEVERSION}\n]",
                false,
            ),
            file_size,
            installed_size,
        })
    }

    /// 转成参与求解的 `Solvable`（仓库标记为 `@commandline`，携带本地文件路径）
    pub fn to_solvable(&self) -> Solvable {
        Solvable {
            nevra: self.nevra.clone(),
            repo_id: CMDLINE_REPO_ID.to_string(),
            requires: self.requires.clone(),
            provides: self.provides.clone(),
            installed: false,
            local_path: Some(self.path.clone()),
            download_size: self.file_size,
            installed_size: self.installed_size,
            location: Some(self.path.display().to_string()),
            ..Default::default()
        }
    }

    /// 是否应被当作「本地 RPM 文件路径」而不是包名
    ///
    /// 取 dnf `_parse_specs()`（`.rpm` 后缀 / URL）与 cu-dnf 既有约定
    /// （`/`、`./`、`../` 开头的路径）的并集。
    pub fn is_local_spec(spec: &str) -> bool {
        spec.ends_with(".rpm")
            || spec.starts_with('/')
            || spec.starts_with("./")
            || spec.starts_with("../")
            || FILE_SCHEMES.iter().any(|s| spec.starts_with(s))
    }

    /// 是否应被当作「源码 RPM 文件」（T-25，`builddep` 的 BuildRequires 来源）
    ///
    /// `--srpm` 时所有参数都按此处理；不带标志时按 dnf 的自动判别口径，
    /// 只有 `.src.rpm` / `.nosrc.rpm` 后缀才算 SRPM（普通 `.rpm` 是二进制包）。
    pub fn is_srpm_spec(spec: &str) -> bool {
        spec.ends_with(".src.rpm") || spec.ends_with(".nosrc.rpm")
    }

    /// 解析 src.rpm 的 BuildRequires（T-25，`builddep` / `builddep --srpm`）
    ///
    /// src.rpm 的 requires 即 BuildRequires（`rpm -qp --requires` 的输出），
    /// `LocalRpm::load()` 已过滤 `rpmlib(...)` 与 `config(...)`；这里再把依赖名
    /// 剥离出来供按名求解：
    /// - 带版本约束的项（`gcc >= 4.8`）只保留包名——cu-dnf 求解器按名匹配，
    ///   版本约束交给安装时的候选选择；
    /// - 布尔/rich 依赖（`(gcc or clang)`）无法按名表达，跳过并由调用方告警
    ///   （dnf 由 libsolv 求解可选包，cu-dnf 暂不支持）。
    ///
    /// 返回（源码包名，BuildRequires 包名列表，被跳过的 rich 依赖）。
    pub fn load_build_requires(path: &Path) -> Result<(String, Vec<String>, Vec<String>)> {
        let rpm = LocalRpm::load(path)?;
        Ok(build_require_names(&rpm))
    }

    /// 从 sourcerpm 文件名解析（name, version, release）（T-26b）
    ///
    /// dnf4 `download --source` 用二进制包元数据的 sourcerpm（如
    /// `tree-2.1.1-1.ule4.src.rpm`）反查源码包；这里按 rpm 命名规则拆解：
    /// 剥掉 `.rpm` 后，最后一段 `-` 是 arch（src/nosrc），再往前两段 `-`
    /// 分别是 release 与 version，剩下的整体是包名（包名里允许含 `-`）。
    /// 返回 None 表示不是合法的 rpm 文件名。
    pub fn parse_sourcerpm_name(filename: &str) -> Option<(String, String, String)> {
        let base = filename.strip_suffix(".rpm")?;
        // arch 与 release 之间是点号（`name-ver-rel.src`），arch 段本身无点
        let (rest, _arch) = base.rsplit_once('.')?;
        // release 段不含 `-`（如 `1.ule4`），`-` 分隔的是 version 与 release
        let (name_ver, release) = rest.rsplit_once('-')?;
        let (name, version) = name_ver.rsplit_once('-')?;
        if name.is_empty() || version.is_empty() || release.is_empty() {
            return None;
        }
        // epoch 前缀（`1:name-...`）去掉，与 dnf 的 NEVRA 解析一致
        let name = name.split_once(':').map(|(_, n)| n).unwrap_or(name);
        Some((name.to_string(), version.to_string(), release.to_string()))
    }

    /// 执行 `rpm -qp --queryformat` 并返回原始输出
    ///
    /// `-qp` 查的是 RPM 文件本身而非 rpmdb，不需要 `--root`（`--installroot`
    /// 影响的只是“装到哪”，本地文件的元数据与根无关）。
    fn query(path: &Path, format: &str) -> Result<String> {
        if !path.is_file() {
            return Err(Self::load_error(path));
        }

        let output = Command::new("rpm")
            .arg("-qp")
            .arg("--queryformat")
            .arg(format)
            .arg(path)
            .output()
            .map_err(|e| CuDnfError::PackageError(format!("Failed to execute rpm: {}", e)))?;

        if !output.status.success() {
            return Err(Self::load_error(path));
        }

        Ok(String::from_utf8_lossy(&output.stdout).to_string())
    }

    fn load_error(path: &Path) -> CuDnfError {
        CuDnfError::PackageError(format!("Can not load RPM file: {}.", path.display()))
    }

    /// 解析 requires / provides
    ///
    /// `is_require` 为真时过滤掉两类求解器按名无法解析的项：
    /// - `rpmlib(...)`：由 rpm 自身提供，dnf 由 libsolv 的 rpmlib provides 满足；
    /// - `config(<pkg>)`：由本包自己提供，属于自依赖。
    fn query_deps(path: &Path, format: &str, is_require: bool) -> Vec<Dependency> {
        let raw = match Self::query(path, format) {
            Ok(raw) => raw,
            Err(_) => return Vec::new(),
        };

        let mut deps = Vec::new();
        for line in raw.lines() {
            let fields: Vec<&str> = line.split('\t').collect();
            let name = fields.first().unwrap_or(&"").trim();
            if name.is_empty() {
                continue;
            }

            let deptype = fields.get(1).copied().unwrap_or("").trim();
            let flags = parse_dep_flags(fields.get(2).copied().unwrap_or(""));
            let version = fields.get(3).copied().unwrap_or("").trim();

            if is_require && (deptype == "rpmlib" || name.starts_with("config(")) {
                continue;
            }

            deps.push(Dependency {
                name: name.to_string(),
                flags,
                epoch: None,
                version: if version.is_empty() {
                    None
                } else {
                    Some(version.to_string())
                },
                release: None,
                pre: deptype == "pre",
            });
        }

        deps
    }
}

/// 从 src.rpm 的 requires 里提取 BuildRequires 包名（T-25）
///
/// 纯函数便于单测。规则：
/// - 普通/带版本约束的名字保留包名，版本约束丢弃；
/// - rich/布尔依赖（以 `(` 开头）进 `skipped` 列表由调用方告警；
/// - 文件路径依赖（`/usr/bin/gcc` 这类以 `/` 开头）保留——求解器找不到时
///   会自然落入 not_found 告警，与 dnf 解析不到时的提示路径一致。
fn build_require_names(rpm: &LocalRpm) -> (String, Vec<String>, Vec<String>) {
    let mut names = Vec::new();
    let mut skipped = Vec::new();

    for dep in &rpm.requires {
        let name = dep.name.trim();
        if name.is_empty() {
            continue;
        }
        if name.starts_with('(') {
            skipped.push(name.to_string());
            continue;
        }
        if !names.iter().any(|n| n == name) {
            names.push(name.to_string());
        }
    }

    (rpm.nevra.name.clone(), names, skipped)
}

/// 解析 `%{EPOCHNUM}` 等可能为 `(none)` 的数值字段
fn parse_rpm_u32(s: &str) -> u32 {
    if s == "(none)" { 0 } else { s.trim().parse().unwrap_or(0) }
}

/// 从 `rpm -qp` 的头信息行解析 NEVRA
fn parse_nevra(header: &str) -> Option<Nevra> {
    let line = header.lines().next()?.trim();
    let fields: Vec<&str> = line.split('\t').collect();
    if fields.len() < 5 {
        return None;
    }

    let name = fields[0].trim();
    if name.is_empty() {
        return None;
    }

    Some(Nevra {
        name: name.to_string(),
        epoch: parse_rpm_u32(fields[1]),
        version: fields[2].trim().to_string(),
        release: fields[3].trim().to_string(),
        arch: fields[4].trim().to_string(),
    })
}

/// 把 `%{*FLAGS:depflags}` 的输出（`<` `<=` `>` `>=` `=`）转成 `DepFlags`
fn parse_dep_flags(raw: &str) -> DepFlags {
    match raw.trim() {
        "<" | "LT" => DepFlags::parse("LT"),
        "<=" | "LE" => DepFlags::parse("LE"),
        ">" | "GT" => DepFlags::parse("GT"),
        ">=" | "GE" => DepFlags::parse("GE"),
        "=" | "EQ" => DepFlags::parse("EQ"),
        _ => DepFlags::ANY,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_cmdline_repo_id_matches_dnf() {
        assert_eq!(CMDLINE_REPO_ID, "@commandline");
    }

    #[test]
    fn test_is_srpm_spec() {
        assert!(LocalRpm::is_srpm_spec("hello-1.0-1.oe2403.src.rpm"));
        assert!(LocalRpm::is_srpm_spec("./pkgs/hello.nosrc.rpm"));
        // 普通 .rpm 是二进制包，不是 SRPM
        assert!(!LocalRpm::is_srpm_spec("hello-1.0-1.oe2403.x86_64.rpm"));
        assert!(!LocalRpm::is_srpm_spec("hello"));
    }

    /// `build_require_names`：版本约束丢弃、rich 依赖跳过、去重保序（T-25）
    #[test]
    fn test_build_require_names() {
        let rpm = LocalRpm {
            path: PathBuf::from("/tmp/hello-1.0-1.src.rpm"),
            nevra: Nevra {
                name: "hello".to_string(),
                epoch: 0,
                version: "1.0".to_string(),
                release: "1".to_string(),
                arch: "src".to_string(),
            },
            requires: vec![
                Dependency::new("gcc".to_string()),
                Dependency::new("make".to_string()),
                // 同名重复（不同版本约束）只保留一个
                Dependency::new("gcc".to_string()),
                // rich/布尔依赖
                Dependency::new("(gcc or clang)".to_string()),
                // 文件路径依赖保留
                Dependency::new("/usr/bin/python3".to_string()),
            ],
            provides: vec![Dependency::new("hello".to_string())],
            file_size: 0,
            installed_size: 0,
        };

        let (srpm_name, names, skipped) = build_require_names(&rpm);
        assert_eq!(srpm_name, "hello");
        assert_eq!(names, ["gcc", "make", "/usr/bin/python3"]);
        assert_eq!(skipped, ["(gcc or clang)"]);
    }

    /// `parse_sourcerpm_name`：标准文件名、带 epoch、非法输入（T-26b）
    #[test]
    fn test_parse_sourcerpm_name() {
        assert_eq!(
            LocalRpm::parse_sourcerpm_name("tree-2.1.1-1.ule4.src.rpm"),
            Some(("tree".to_string(), "2.1.1".to_string(), "1.ule4".to_string()))
        );
        // 包名含 `-`：最长已知后缀优先
        assert_eq!(
            LocalRpm::parse_sourcerpm_name("perl-tree-1.0-2.el8.src.rpm"),
            Some(("perl-tree".to_string(), "1.0".to_string(), "2.el8".to_string()))
        );
        // epoch 前缀
        assert_eq!(
            LocalRpm::parse_sourcerpm_name("1:tree-2.1.1-1.src.rpm"),
            Some(("tree".to_string(), "2.1.1".to_string(), "1".to_string()))
        );
        assert_eq!(LocalRpm::parse_sourcerpm_name("not-a-rpm"), None);
        assert_eq!(LocalRpm::parse_sourcerpm_name("x.src.rpm"), None);
    }

    #[test]
    fn test_is_local_spec() {
        // dnf `_parse_specs()` 的口径
        assert!(LocalRpm::is_local_spec("./words-3.0-34.ule4.noarch.rpm"));
        assert!(LocalRpm::is_local_spec("/tmp/pkg.rpm"));
        assert!(LocalRpm::is_local_spec("../pkg.rpm"));
        assert!(LocalRpm::is_local_spec("pkg.rpm"));
        assert!(LocalRpm::is_local_spec("https://example.com/pkg.rpm"));
        assert!(LocalRpm::is_local_spec("file:///tmp/pkg.rpm"));

        // 包名（含版本）不是文件
        assert!(!LocalRpm::is_local_spec("vim"));
        assert!(!LocalRpm::is_local_spec("vim-9.0"));
        assert!(!LocalRpm::is_local_spec("bash-5.1.8-3.oe2203"));
    }

    #[test]
    fn test_parse_dep_flags() {
        assert_eq!(parse_dep_flags(">="), DepFlags::parse("GE"));
        assert_eq!(parse_dep_flags("<="), DepFlags::parse("LE"));
        assert_eq!(parse_dep_flags("="), DepFlags::EQUAL);
        assert_eq!(parse_dep_flags(">"), DepFlags::parse("GT"));
        assert_eq!(parse_dep_flags("<"), DepFlags::parse("LT"));
        assert!(parse_dep_flags("").is_any());
    }

    #[test]
    fn test_parse_nevra() {
        let nevra = parse_nevra("words\t(none)\t3.0\t34.ule4\tnoarch\t1234\n").unwrap();
        assert_eq!(nevra.name, "words");
        assert_eq!(nevra.epoch, 0);
        assert_eq!(nevra.version, "3.0");
        assert_eq!(nevra.release, "34.ule4");
        assert_eq!(nevra.arch, "noarch");
    }

    #[test]
    fn test_load_reports_missing_file_with_dnf_wording() {
        let err = LocalRpm::load(Path::new("/definitely/not/here.rpm")).unwrap_err();
        assert!(err.to_string().contains("Can not load RPM file: /definitely/not/here.rpm."));
    }

    #[test]
    fn test_load_rejects_non_rpm_file() {
        let tmp = tempfile::TempDir::new().unwrap();
        let path = tmp.path().join("not-an-rpm.rpm");
        std::fs::write(&path, "definitely not an rpm").unwrap();

        // `rpm -qp` 解析失败，同样按 "Can not load RPM file" 处理
        let err = LocalRpm::load(&path).unwrap_err();
        assert!(err.to_string().contains("Can not load RPM file"));
    }

    /// 有真实 rpm 可执行时才跑：构造一个最小 src.rpm 之外的场景较难，
    /// 这里只验证 `to_solvable()` 的字段填充。
    #[test]
    fn test_to_solvable_carries_local_path() {
        let rpm = LocalRpm {
            path: PathBuf::from("/tmp/words-3.0-34.ule4.noarch.rpm"),
            nevra: Nevra {
                name: "words".to_string(),
                epoch: 0,
                version: "3.0".to_string(),
                release: "34.ule4".to_string(),
                arch: "noarch".to_string(),
            },
            requires: vec![Dependency::new("filesystem".to_string())],
            provides: vec![Dependency::new("words".to_string())],
            file_size: 2048,
            installed_size: 4096,
        };

        let solvable = rpm.to_solvable();
        assert_eq!(solvable.repo_id, CMDLINE_REPO_ID);
        assert_eq!(solvable.local_path.as_deref(), Some(rpm.path.as_path()));
        assert_eq!(solvable.download_size, 2048);
        assert_eq!(solvable.installed_size, 4096);
        assert!(!solvable.installed);
    }
}
