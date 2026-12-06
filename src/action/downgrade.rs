//! Downgrade action implementation
//!
//! This module implements the `dnf downgrade` command functionality.

use crate::error::{CuDnfError, Result};
use crate::solver::{DependencySolver, Solvable, SolveJob, SolverConfig, Transaction};
use std::cmp::Ordering;
use std::collections::HashMap;

/// 一次降级请求
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DowngradeRequest {
    /// 包名
    pub name: String,
    /// 目标版本（`dnf downgrade pkg-1.0`）；`None` 表示降到下一个更低版本
    pub target_version: Option<String>,
}

/// 降级规格
#[derive(Debug, Clone)]
pub struct DowngradeSpec {
    /// 包名列表，允许带版本（`pkg-1.0-1.el8`）；为空表示降级所有可降级的包
    pub packages: Vec<String>,
    /// 是否跳过损坏的包
    pub skip_broken: bool,
    /// 目标版本（`downgrade pkg-1.0`）；`None` 表示降到下一个更低版本
    pub target_version: Option<String>,
}

impl Default for DowngradeSpec {
    fn default() -> Self {
        Self {
            packages: Vec::new(),
            skip_broken: false,
            target_version: None,
        }
    }
}

impl DowngradeSpec {
    /// 创建降级所有可降级包的规格
    pub fn downgrade_all() -> Self {
        Self::default()
    }

    /// 创建降级指定包的规格
    pub fn downgrade_packages(packages: Vec<String>) -> Self {
        Self { packages, ..Default::default() }
    }

    /// 创建降级到指定版本的规格（`dnf downgrade pkg-1.0`）
    pub fn downgrade_to(packages: Vec<String>, target_version: &str) -> Self {
        Self {
            packages,
            target_version: Some(target_version.to_string()),
            ..Default::default()
        }
    }
}

/// 降级动作选项
#[derive(Debug, Clone)]
pub struct DowngradeOptions {
    /// 是否允许删除其他包来解决依赖
    pub allow_erasing: bool,
    /// 是否跳过损坏的包
    pub skip_broken: bool,
    /// 是否仅下载不安装
    pub download_only: bool,
    /// 下载目录
    pub destdir: Option<std::path::PathBuf>,
    /// 是否安装建议的依赖
    pub install_recommends: bool,
    /// 是否安装弱依赖
    pub install_weak_deps: bool,
    /// 是否跳过 GPG 检查
    pub skip_gpgcheck: bool,
    /// 是否输出求解器调试信息
    pub debug_solver: bool,
}

impl Default for DowngradeOptions {
    fn default() -> Self {
        Self {
            allow_erasing: false,
            skip_broken: false,
            download_only: false,
            destdir: None,
            install_recommends: true,
            install_weak_deps: false,
            skip_gpgcheck: false,
            debug_solver: false,
        }
    }
}

/// 降级动作
pub struct DowngradeAction {
    /// 降级选项
    options: DowngradeOptions,
    /// 依赖求解器
    solver: DependencySolver,
}

impl DowngradeAction {
    /// 设置求解策略（T-22：`--best` / `--nobest`）
    pub fn with_policy(mut self, policy: crate::solver::SolverPolicy) -> Self {
        self.solver.set_policy(policy);
        self
    }

    /// 创建新的降级动作
    pub fn new(options: DowngradeOptions) -> Self {
        let solver_config = SolverConfig {
            policy: crate::solver::SolverPolicy::Best,
            install_recommends: options.install_recommends,
            install_weak_deps: options.install_weak_deps,
            max_steps: 10000,
            allow_protected: true,
            debug_solver: options.debug_solver,
        };

        let solver = DependencySolver::new(solver_config);

        Self { options, solver }
    }

    /// 加载已安装包
    pub fn load_installed(&mut self, solvables: Vec<Solvable>) {
        self.solver.load_installed(solvables);
    }

    /// 加载可用包
    pub fn load_available(&mut self, solvables: Vec<Solvable>) {
        self.solver.load_available(solvables);
    }

    /// 执行降级
    pub fn execute(&self, spec: &DowngradeSpec) -> Result<DowngradeResult> {
        // 1. 解析规格：包名 + 可选的目标版本（`dnf downgrade pkg-1.0`）
        let requests = self.resolve_requests(spec)?;

        // 2. 没有给出包名时降级所有可降级的包
        let (packages, targets) = if requests.is_empty() {
            (self.get_downgradable_packages()?, HashMap::new())
        } else {
            let mut names = Vec::new();
            let mut targets = HashMap::new();
            for request in &requests {
                if let Some(target) = &request.target_version {
                    targets.insert(request.name.clone(), target.clone());
                }
                names.push(request.name.clone());
            }
            (names, targets)
        };

        if packages.is_empty() {
            return Ok(DowngradeResult::nothing_to_do());
        }

        // 3. 构建求解任务（使用 downgrade 字段触发低版本选择）
        let mut job = SolveJob::default();
        job.downgrade = packages;
        job.downgrade_targets = targets;
        job.allow_downgrade = true;
        job.skip_broken = spec.skip_broken;
        job.allow_erasing = self.options.allow_erasing;

        // 4. 执行依赖求解
        let solver_result = self.solver.solve(&job)?;

        // 5. 构建降级结果
        let problems: Vec<String> = solver_result
            .problems
            .iter()
            .map(|p| p.description.clone())
            .collect();

        Ok(DowngradeResult {
            success: solver_result.success,
            transaction: solver_result.transaction,
            problems,
        })
    }

    /// 获取所有可降级的包（有更低版本可用的包）
    fn get_downgradable_packages(&self) -> Result<Vec<String>> {
        let mut downgradable = Vec::new();

        for installed in self.solver.installed.all() {
            let candidates = self.solver.available.find_by_name(&installed.nevra.name);
            for candidate in candidates {
                if candidate.nevra.compare(&installed.nevra) == std::cmp::Ordering::Less {
                    downgradable.push(installed.nevra.name.clone());
                    break;
                }
            }
        }

        Ok(downgradable)
    }

    /// 解析命令行给出的规格，并校验目标版本确实可以降级
    ///
    /// 对齐 dnf `Base.downgrade_to()`：目标版本必须能在仓库里找到、包必须已安装、
    /// 且目标版本必须低于已安装版本，否则报错而不是生成一个空事务。
    fn resolve_requests(&self, spec: &DowngradeSpec) -> Result<Vec<DowngradeRequest>> {
        let mut requests = Vec::new();

        for raw in &spec.packages {
            let (name, target) = match self.split_spec(raw) {
                (name, target) => (name, target.or_else(|| spec.target_version.clone())),
            };

            // 仓库与 rpmdb 双向校验（T-44 复测发现裸包名分支缺少校验，
            // 此前 `downgrade tree` 会把空候选请求丢进求解器，报出
            // "Package not found: tree" 而不是 dnf 的语义化错误）
            let candidates = self.solver.available.find_by_name(&name);
            if candidates.is_empty() {
                return Err(CuDnfError::PackageError(format!(
                    "No match for argument: {}",
                    raw
                )));
            }

            let Some(installed) = self.find_installed(&name) else {
                return Err(CuDnfError::PackageError(format!(
                    "Packages for argument {} available, but not installed.",
                    raw
                )));
            };

            if let Some(target) = &target {
                let matching: Vec<_> = candidates
                    .iter()
                    .filter(|c| c.nevra.matches_evr(target))
                    .collect();

                if matching.is_empty() {
                    return Err(CuDnfError::PackageError(format!(
                        "No match for argument: {}",
                        raw
                    )));
                }

                if !matching
                    .iter()
                    .any(|c| c.nevra.compare(&installed.nevra) == Ordering::Less)
                {
                    return Err(CuDnfError::PackageError(format!(
                        "Package {} of lowest version already installed, cannot downgrade it.",
                        name
                    )));
                }
            } else if !candidates
                .iter()
                .any(|c| c.nevra.compare(&installed.nevra) == Ordering::Less)
            {
                // 裸包名：已安装但仓库里没有更低版本，与 dnf 一致报"已在最低版本"
                return Err(CuDnfError::PackageError(format!(
                    "Package {} of lowest version already installed, cannot downgrade it.",
                    name
                )));
            }

            requests.push(DowngradeRequest {
                name,
                target_version: target,
            });
        }

        Ok(requests)
    }

    /// 把规格拆成包名与目标版本
    ///
    /// 对齐 dnf `Subject` 的解析：`pkg`、`pkg-1.0`、`pkg-1.0-1.el8`、
    /// `pkg-1.0-1.x86_64` 都能识别。包名自身带 `-`（如 `foo-bar-2.0`）时，
    /// 用真实的已安装/可用包名消歧，取最长的已知包名前缀。
    fn split_spec(&self, spec: &str) -> (String, Option<String>) {
        let spec = spec.trim();

        // 剥离架构后缀（`pkg.x86_64`、`pkg-1.0-1.x86_64`）
        let base = match spec.rsplit_once('.') {
            Some((head, tail)) if is_known_arch(tail) => head,
            _ => spec,
        };

        // 规格本身就是包名
        if self.known_package(base) {
            return (base.to_string(), None);
        }

        // 从右往左切出 `name-version[-release]`
        let dashes: Vec<usize> = base.match_indices('-').map(|(i, _)| i).collect();
        for idx in dashes.iter().rev() {
            let name = &base[..*idx];
            if self.known_package(name) {
                return (name.to_string(), Some(base[idx + 1..].to_string()));
            }
        }

        (base.to_string(), None)
    }

    /// 该包名是否真实存在（已安装或仓库可用）
    fn known_package(&self, name: &str) -> bool {
        !self.solver.installed.find_by_name(name).is_empty()
            || !self.solver.available.find_by_name(name).is_empty()
    }

    /// 查找已安装的包
    fn find_installed(&self, name: &str) -> Option<Solvable> {
        self.solver
            .installed
            .find_by_name(name)
            .first()
            .map(|solvable| (*solvable).clone())
    }
}

/// 常见 RPM 架构后缀，用于从规格里剥离 `pkg-1.0-1.x86_64` 的架构部分
fn is_known_arch(arch: &str) -> bool {
    matches!(
        arch,
        "noarch"
            | "x86_64"
            | "i386"
            | "i686"
            | "aarch64"
            | "armv7hl"
            | "ppc64le"
            | "s390x"
            | "riscv64"
            | "loongarch64"
            | "sw_64"
            | "mips64el"
    )
}

/// 降级结果
#[derive(Debug, Clone)]
pub struct DowngradeResult {
    /// 是否成功
    pub success: bool,
    /// 事务
    pub transaction: Transaction,
    /// 问题列表
    pub problems: Vec<String>,
}

impl DowngradeResult {
    /// 创建一个"没有需要降级的"结果
    pub fn nothing_to_do() -> Self {
        Self {
            success: true,
            transaction: Transaction::new(),
            problems: Vec::new(),
        }
    }

    /// 获取降级计数
    pub fn downgrade_count(&self) -> usize {
        self.transaction.downgrade_count
    }

    /// 获取安装计数
    pub fn install_count(&self) -> usize {
        self.transaction.install_count
    }

    /// 获取删除计数
    pub fn remove_count(&self) -> usize {
        self.transaction.remove_count
    }

    /// 摘要
    pub fn summary(&self) -> String {
        if self.success {
            format!(
                "Downgrade complete!\n\
                 Transaction Summary:\n\
                 Downgrade: {}\n\
                 Install:   {}\n\
                 Remove:    {}",
                self.downgrade_count(),
                self.install_count(),
                self.remove_count()
            )
        } else {
            format!(
                "Downgrade failed!\n\
                 Problems: {}",
                self.problems.len()
            )
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::package::Nevra;

    fn downgrade_solvable(id: u64, name: &str, version: &str, release: &str) -> Solvable {
        Solvable {
            id,
            nevra: Nevra {
                name: name.to_string(),
                epoch: 0,
                version: version.to_string(),
                release: release.to_string(),
                arch: "x86_64".to_string(),
            },
            repo_id: "@System".to_string(),
            requires: vec![],
            provides: Vec::new(),
            conflicts: Vec::new(),
            obsoletes: Vec::new(),
            recommends: Vec::new(),
            suggests: Vec::new(),
            supplements: Vec::new(),
            enhances: Vec::new(),
            installed: false,
            local_path: None,
            download_size: 0,
            installed_size: 0,
            location: None,
            checksum: None,
            update_type: crate::repo::UpdateType::default(),
        }
    }

    /// 已安装 `installed_version`，仓库里有 `available_versions`
    fn downgrade_action(installed_version: &str, available_versions: &[&str]) -> DowngradeAction {
        let mut action = DowngradeAction::new(DowngradeOptions::default());
        action.load_installed(vec![downgrade_solvable(0, "pkg", installed_version, "1")]);
        action.load_available(
            available_versions
                .iter()
                .enumerate()
                .map(|(i, v)| downgrade_solvable(i as u64 + 1, "pkg", v, "1"))
                .collect(),
        );
        action
    }

    /// 裸包名降级：已安装且仓库无更低版本 → dnf 同款"已在最低版本"报错（T-44）
    #[test]
    fn test_downgrade_plain_spec_at_lowest_version_errors() {
        let action = downgrade_action("1.0", &["1.0", "1.1"]);
        let spec = DowngradeSpec::downgrade_packages(vec!["pkg".to_string()]);

        let err = action.execute(&spec).unwrap_err();
        assert!(err.to_string().contains("already installed, cannot downgrade it"));
    }

    /// 裸包名降级：仓库里有更低版本 → 正常生成降级事务
    #[test]
    fn test_downgrade_plain_spec_with_lower_version_succeeds() {
        let action = downgrade_action("1.0", &["0.9"]);
        let spec = DowngradeSpec::downgrade_packages(vec!["pkg".to_string()]);

        let result = action.execute(&spec).unwrap();
        assert!(result.success);
        assert_eq!(result.transaction.items.len(), 1);
    }

    /// 裸包名降级：仓库里没有该包 → No match for argument
    #[test]
    fn test_downgrade_plain_spec_unknown_package_errors() {
        let action = downgrade_action("1.0", &[]);
        let spec = DowngradeSpec::downgrade_packages(vec!["nosuchpkg".to_string()]);

        let err = action.execute(&spec).unwrap_err();
        assert!(err.to_string().contains("No match for argument: nosuchpkg"));
    }

    /// 裸包名降级：包在仓库可用但未安装 → dnf 同款提示
    #[test]
    fn test_downgrade_plain_spec_not_installed_errors() {
        // 只往仓库灌可用版本，不设置已安装
        let mut action = DowngradeAction::new(DowngradeOptions::default());
        action.load_available(vec![
            downgrade_solvable(1, "pkg", "0.9", "1"),
            downgrade_solvable(2, "pkg", "1.1", "1"),
        ]);
        let spec = DowngradeSpec::downgrade_packages(vec!["pkg".to_string()]);

        let err = action.execute(&spec).unwrap_err();
        assert!(err
            .to_string()
            .contains("Packages for argument pkg available, but not installed."));
    }

    #[test]
    fn test_downgrade_spec_default() {
        let spec = DowngradeSpec::default();
        assert!(spec.packages.is_empty());
        assert!(!spec.skip_broken);
    }

    #[test]
    fn test_downgrade_spec_downgrade_all() {
        let spec = DowngradeSpec::downgrade_all();
        assert!(spec.packages.is_empty());
    }

    #[test]
    fn test_downgrade_spec_downgrade_packages() {
        let spec = DowngradeSpec::downgrade_packages(vec!["vim".to_string(), "bash".to_string()]);
        assert_eq!(spec.packages.len(), 2);
    }

    #[test]
    fn test_downgrade_options_default() {
        let options = DowngradeOptions::default();
        assert!(!options.allow_erasing);
        assert!(!options.skip_broken);
        assert!(!options.download_only);
        assert!(options.install_recommends);
        assert!(!options.install_weak_deps);
    }

    #[test]
    fn test_downgrade_action_new() {
        let action = DowngradeAction::new(DowngradeOptions::default());
        assert!(!action.options.allow_erasing);
    }

    #[test]
    fn test_downgrade_result_nothing_to_do() {
        let result = DowngradeResult::nothing_to_do();
        assert!(result.success);
        assert_eq!(result.downgrade_count(), 0);
    }

    #[test]
    fn test_downgrade_result_summary() {
        let result = DowngradeResult::nothing_to_do();
        let summary = result.summary();
        assert!(summary.contains("complete"));
    }

    // ========== 降级到指定目标版本（`dnf downgrade pkg-1.0`） ==========

    #[test]
    fn test_downgrade_spec_downgrade_to() {
        let spec = DowngradeSpec::downgrade_to(vec!["pkg".to_string()], "1.0");
        assert_eq!(spec.target_version, Some("1.0".to_string()));
    }

    /// `pkg`、`pkg-1.0`、`pkg-1.0-1`、`pkg.x86_64` 都能拆出包名与目标版本
    #[test]
    fn test_split_spec() {
        let action = downgrade_action("2.0", &["1.0"]);

        assert_eq!(action.split_spec("pkg"), ("pkg".to_string(), None));
        assert_eq!(action.split_spec("pkg.x86_64"), ("pkg".to_string(), None));
        assert_eq!(
            action.split_spec("pkg-1.0"),
            ("pkg".to_string(), Some("1.0".to_string()))
        );
        assert_eq!(
            action.split_spec("pkg-1.0-1.x86_64"),
            ("pkg".to_string(), Some("1.0-1".to_string()))
        );
        assert_eq!(action.split_spec("unknown"), ("unknown".to_string(), None));
    }

    /// `version` 与 `version-release` 两种写法都能匹配到候选
    #[test]
    fn test_matches_evr() {
        let nevra = downgrade_solvable(0, "pkg", "1.0", "1.el8").nevra;

        assert!(nevra.matches_evr("1.0"));
        assert!(nevra.matches_evr("1.0-1.el8"));
        assert!(!nevra.matches_evr("2.0"));
        assert!(!nevra.matches_evr("1.0-2.el8"));
    }

    /// 规格里带版本时解析出目标版本，不带时为 `None`（降到下一个更低版本）
    #[test]
    fn test_resolve_requests() {
        let action = downgrade_action("2.0", &["1.0", "1.5"]);

        let requests = action
            .resolve_requests(&DowngradeSpec::downgrade_packages(vec![
                "pkg-1.0".to_string()
            ]))
            .unwrap();
        assert_eq!(
            requests,
            vec![DowngradeRequest {
                name: "pkg".to_string(),
                target_version: Some("1.0".to_string()),
            }]
        );

        let requests = action
            .resolve_requests(&DowngradeSpec::downgrade_packages(vec![
                "pkg".to_string()
            ]))
            .unwrap();
        assert_eq!(
            requests,
            vec![DowngradeRequest {
                name: "pkg".to_string(),
                target_version: None,
            }]
        );
    }

    /// 目标版本在仓库里不存在时报错，而不是生成一个空事务
    #[test]
    fn test_resolve_requests_rejects_unknown_version() {
        let action = downgrade_action("2.0", &["1.0"]);

        let err = action
            .resolve_requests(&DowngradeSpec::downgrade_packages(vec![
                "pkg-9.9".to_string()
            ]))
            .unwrap_err();
        assert!(err.to_string().contains("No match for argument"));
    }

    /// 目标版本不低于已安装版本时报错（dnf: 已是最低版本）
    #[test]
    fn test_resolve_requests_rejects_higher_version() {
        let action = downgrade_action("1.0", &["1.5"]);

        let err = action
            .resolve_requests(&DowngradeSpec::downgrade_packages(vec![
                "pkg-1.5".to_string()
            ]))
            .unwrap_err();
        assert!(err.to_string().contains("cannot downgrade"));
    }

    /// 指定了目标版本但包未安装时报错
    #[test]
    fn test_resolve_requests_rejects_not_installed() {
        let mut action = DowngradeAction::new(DowngradeOptions::default());
        action.load_available(vec![downgrade_solvable(0, "pkg", "1.0", "1")]);

        let err = action
            .resolve_requests(&DowngradeSpec::downgrade_packages(vec![
                "pkg-1.0".to_string()
            ]))
            .unwrap_err();
        assert!(err.to_string().contains("but not installed"));
    }

    /// `downgrade pkg-1.0` 精确降到 1.0，而不是默认的「降一级」1.5
    #[test]
    fn test_downgrade_to_specified_version() {
        let action = downgrade_action("2.0", &["1.0", "1.5", "2.0", "3.0"]);

        let spec = DowngradeSpec::downgrade_to(vec!["pkg-1.0".to_string()], "1.0");
        let result = action.execute(&spec).unwrap();

        let item = result
            .transaction
            .items
            .iter()
            .find(|i| i.nevra.name == "pkg")
            .expect("pkg should be in the transaction");
        assert_eq!(item.nevra.version, "1.0");
    }

    /// 未指定目标版本时降到低于已安装版本的最高版本（dnf 默认的降一级）
    #[test]
    fn test_downgrade_without_target_picks_next_lower() {
        let action = downgrade_action("2.0", &["1.0", "1.5", "2.0"]);

        let spec = DowngradeSpec::downgrade_packages(vec!["pkg".to_string()]);
        let result = action.execute(&spec).unwrap();

        let item = result
            .transaction
            .items
            .iter()
            .find(|i| i.nevra.name == "pkg")
            .expect("pkg should be in the transaction");
        assert_eq!(item.nevra.version, "1.5");
    }
}
