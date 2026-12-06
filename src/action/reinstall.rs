//! Reinstall action implementation
//!
//! This module implements the `dnf reinstall` command functionality.

use crate::error::{CuDnfError, Result};
use crate::solver::{DependencySolver, Solvable, SolveJob, SolverConfig, Transaction};
use std::cmp::Ordering;

/// 重装规格
#[derive(Debug, Clone)]
pub struct ReinstallSpec {
    /// 包名列表
    pub packages: Vec<String>,
    /// 是否跳过损坏的包
    pub skip_broken: bool,
    /// 重装所有已安装的包（`reinstall --all`）
    pub all: bool,
}

impl Default for ReinstallSpec {
    fn default() -> Self {
        Self {
            packages: Vec::new(),
            skip_broken: false,
            all: false,
        }
    }
}

impl ReinstallSpec {
    /// 创建重装指定包的规格
    pub fn reinstall_packages(packages: Vec<String>) -> Self {
        Self {
            packages,
            ..Default::default()
        }
    }

    /// 创建重装所有已安装包的规格（`reinstall --all`）
    pub fn reinstall_all() -> Self {
        Self {
            all: true,
            ..Default::default()
        }
    }
}

/// 重装动作选项
#[derive(Debug, Clone)]
pub struct ReinstallOptions {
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

impl Default for ReinstallOptions {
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

/// 重装动作
pub struct ReinstallAction {
    /// 重装选项
    options: ReinstallOptions,
    /// 依赖求解器
    solver: DependencySolver,
}

impl ReinstallAction {
    /// 设置求解策略（T-22：`--best` / `--nobest`）
    pub fn with_policy(mut self, policy: crate::solver::SolverPolicy) -> Self {
        self.solver.set_policy(policy);
        self
    }

    /// 创建新的重装动作
    pub fn new(options: ReinstallOptions) -> Self {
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

    /// 执行重装
    pub fn execute(&self, spec: &ReinstallSpec) -> Result<ReinstallResult> {
        // `--all`：重装所有已安装且仓库里仍有相同版本的包
        let packages = if spec.all {
            self.reinstallable_packages()
        } else {
            spec.packages.clone()
        };

        if packages.is_empty() {
            let message = if spec.all {
                "No installed package is available for reinstall."
            } else {
                "No packages specified for reinstall"
            };
            return Err(CuDnfError::PackageError(message.to_string()));
        }

        // 对齐 dnf `base.reinstall()`：包必须已安装，且仓库里要有完全相同的
        // NEVRA，否则报错而不是生成一个空事务
        if !spec.all {
            for name in &packages {
                self.check_reinstallable(name)?;
            }
        }

        // 构建求解任务
        let mut job = SolveJob::default();
        job.reinstall = packages;
        job.skip_broken = spec.skip_broken;
        job.allow_erasing = self.options.allow_erasing;

        // 执行依赖求解
        let solver_result = self.solver.solve(&job)?;

        // 构建结果
        let problems: Vec<String> = solver_result
            .problems
            .iter()
            .map(|p| p.description.clone())
            .collect();

        Ok(ReinstallResult {
            success: solver_result.success,
            transaction: solver_result.transaction,
            problems,
        })
    }

    /// 解析重装规格
    pub fn parse_spec(spec: &str) -> ReinstallSpec {
        ReinstallSpec {
            packages: vec![spec.to_string()],
            ..Default::default()
        }
    }

    /// 批量解析重装规格
    pub fn parse_specs(specs: &[String]) -> ReinstallSpec {
        ReinstallSpec {
            packages: specs.to_vec(),
            ..Default::default()
        }
    }

    /// 校验包能否重装：必须已安装，且仓库里存在完全相同的 NEVRA
    ///
    /// 与 dnf `base.reinstall()` 抛出的 `PackagesNotInstalledError` /
    /// `PackagesNotAvailableError` 同口径，避免给出空事务让用户白确认一次。
    fn check_reinstallable(&self, name: &str) -> Result<()> {
        let Some(installed) = self.find_installed(name) else {
            if self.solver.available.find_by_name(name).is_empty() {
                return Err(CuDnfError::PackageError(format!(
                    "No match for argument: {}",
                    name
                )));
            }
            return Err(CuDnfError::PackageError(format!(
                "Package {} available, but not installed.",
                name
            )));
        };

        let reusable = self
            .solver
            .available
            .find_by_name(name)
            .iter()
            .any(|candidate| candidate.nevra.compare(&installed.nevra) == Ordering::Equal);

        if !reusable {
            return Err(CuDnfError::PackageError(format!(
                "Installed package {} not available.",
                installed.nevra
            )));
        }

        Ok(())
    }

    /// 查找已安装的包
    fn find_installed(&self, name: &str) -> Option<Solvable> {
        self.solver
            .installed
            .find_by_name(name)
            .first()
            .map(|solvable| (*solvable).clone())
    }

    /// `reinstall --all`：所有「仓库里仍存在完全相同版本」的已安装包
    ///
    /// 对齐 dnf `base.reinstall('*')`，它按 NEVRA 精确匹配可用包；仓库里已经没有
    /// 对应版本的包会被跳过（dnf 输出 `Installed package X not available.`）。
    fn reinstallable_packages(&self) -> Vec<String> {
        let mut names: Vec<String> = self
            .solver
            .installed
            .all()
            .into_iter()
            .filter(|installed| {
                self.solver
                    .available
                    .find_by_name(&installed.nevra.name)
                    .iter()
                    .any(|candidate| candidate.nevra.compare(&installed.nevra) == Ordering::Equal)
            })
            .map(|installed| installed.nevra.name.clone())
            .collect();

        names.sort();
        names.dedup();
        names
    }
}

/// 重装结果
#[derive(Debug, Clone)]
pub struct ReinstallResult {
    /// 是否成功
    pub success: bool,
    /// 事务
    pub transaction: Transaction,
    /// 问题列表
    pub problems: Vec<String>,
}

impl ReinstallResult {
    /// 获取重装计数
    pub fn reinstall_count(&self) -> usize {
        self.transaction.reinstall_count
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
                "Reinstall complete!\n\
                 Transaction Summary:\n\
                 Reinstall: {}\n\
                 Install:   {}\n\
                 Remove:    {}",
                self.reinstall_count(),
                self.install_count(),
                self.remove_count()
            )
        } else {
            format!(
                "Reinstall failed!\n\
                 Problems: {}",
                self.problems.len()
            )
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_reinstall_spec_default() {
        let spec = ReinstallSpec::default();
        assert!(spec.packages.is_empty());
        assert!(!spec.skip_broken);
    }

    #[test]
    fn test_reinstall_spec_packages() {
        let spec = ReinstallSpec::reinstall_packages(vec!["vim".to_string(), "bash".to_string()]);
        assert_eq!(spec.packages.len(), 2);
        assert!(!spec.skip_broken);
    }

    #[test]
    fn test_reinstall_options_default() {
        let options = ReinstallOptions::default();
        assert!(!options.allow_erasing);
        assert!(!options.skip_broken);
        assert!(!options.download_only);
        assert!(options.install_recommends);
        assert!(!options.install_weak_deps);
    }

    #[test]
    fn test_reinstall_action_new() {
        let action = ReinstallAction::new(ReinstallOptions::default());
        assert!(!action.options.allow_erasing);
    }

    #[test]
    fn test_reinstall_action_parse_spec() {
        let spec = ReinstallAction::parse_spec("vim");
        assert_eq!(spec.packages, vec!["vim"]);
    }

    #[test]
    fn test_reinstall_action_parse_specs() {
        let spec = ReinstallAction::parse_specs(&["vim".to_string(), "bash".to_string()]);
        assert_eq!(spec.packages.len(), 2);
    }

    #[test]
    fn test_reinstall_result_counts() {
        let result = ReinstallResult {
            success: true,
            transaction: Transaction::new(),
            problems: Vec::new(),
        };
        assert_eq!(result.reinstall_count(), 0);
        assert_eq!(result.install_count(), 0);
        assert_eq!(result.remove_count(), 0);
    }

    #[test]
    fn test_reinstall_result_summary() {
        let result = ReinstallResult {
            success: true,
            transaction: Transaction::new(),
            problems: Vec::new(),
        };
        let summary = result.summary();
        assert!(summary.contains("complete"));
        assert!(summary.contains("Reinstall"));
    }

    #[test]
    fn test_reinstall_result_summary_failure() {
        let result = ReinstallResult {
            success: false,
            transaction: Transaction::new(),
            problems: vec!["Package not found".to_string()],
        };
        let summary = result.summary();
        assert!(summary.contains("failed"));
    }

    // ========== `reinstall --all` ==========

    use crate::package::Nevra;

    fn reinstall_solvable(id: u64, name: &str, version: &str) -> Solvable {
        Solvable {
            id,
            nevra: Nevra {
                name: name.to_string(),
                epoch: 0,
                version: version.to_string(),
                release: "1".to_string(),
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

    /// `installed` / `available`：`(包名, 版本)`
    fn reinstall_action(installed: &[(&str, &str)], available: &[(&str, &str)]) -> ReinstallAction {
        let mut action = ReinstallAction::new(ReinstallOptions::default());
        action.load_installed(
            installed
                .iter()
                .enumerate()
                .map(|(i, (name, version))| reinstall_solvable(i as u64, name, version))
                .collect(),
        );
        action.load_available(
            available
                .iter()
                .enumerate()
                .map(|(i, (name, version))| {
                    reinstall_solvable(installed.len() as u64 + i as u64, name, version)
                })
                .collect(),
        );
        action
    }

    /// 只挑「仓库里仍存在完全相同版本」的已安装包，版本不同的跳过
    #[test]
    fn test_reinstall_all_picks_matching_versions() {
        let action = reinstall_action(
            &[("bash", "5.2"), ("vim", "9.1"), ("zsh", "5.9")],
            &[("bash", "5.2"), ("vim", "9.0"), ("zsh", "5.9")],
        );

        assert_eq!(
            action.reinstallable_packages(),
            vec!["bash".to_string(), "zsh".to_string()]
        );
    }

    /// 结果按包名排序且去重（同一包的多个 arch 只出现一次）
    #[test]
    fn test_reinstall_all_is_sorted_and_deduped() {
        let action = reinstall_action(
            &[("zsh", "5.9"), ("bash", "5.2"), ("bash", "5.2")],
            &[("zsh", "5.9"), ("bash", "5.2")],
        );

        assert_eq!(
            action.reinstallable_packages(),
            vec!["bash".to_string(), "zsh".to_string()]
        );
    }

    /// `--all` 重装挑出来的包，且不碰版本对不上的包
    #[test]
    fn test_reinstall_all_execute() {
        let action = reinstall_action(
            &[("bash", "5.2"), ("vim", "9.1")],
            &[("bash", "5.2"), ("vim", "9.0")],
        );

        let result = action.execute(&ReinstallSpec::reinstall_all()).unwrap();

        let names: Vec<String> = result
            .transaction
            .items
            .iter()
            .map(|item| item.nevra.name.clone())
            .collect();
        assert_eq!(names, vec!["bash".to_string()]);
        assert_eq!(result.reinstall_count(), 1);
    }

    /// `--all` 但没有可重装的包时报「没有可用的包」，而不是「未指定包」
    #[test]
    fn test_reinstall_all_without_candidates() {
        let action = reinstall_action(&[("vim", "9.1")], &[("vim", "9.0")]);

        let err = action.execute(&ReinstallSpec::reinstall_all()).unwrap_err();
        assert!(err
            .to_string()
            .contains("No installed package is available for reinstall"));
    }

    /// 不带 `--all` 且没给包名时报「未指定包」
    #[test]
    fn test_reinstall_without_packages() {
        let action = reinstall_action(&[("vim", "9.1")], &[("vim", "9.1")]);

        let err = action
            .execute(&ReinstallSpec::reinstall_packages(Vec::new()))
            .unwrap_err();
        assert!(err.to_string().contains("No packages specified for reinstall"));
    }

    /// 仓库里没有同版本时报「已安装的版本不可用」，而不是给出空事务
    #[test]
    fn test_reinstall_rejects_version_not_available() {
        let action = reinstall_action(&[("vim", "9.1")], &[("vim", "9.0")]);

        let err = action
            .execute(&ReinstallSpec::reinstall_packages(vec!["vim".to_string()]))
            .unwrap_err();
        assert!(err.to_string().contains("not available"));
    }

    /// 包未安装时报「未安装」，仓库里也没有时报「无匹配」
    #[test]
    fn test_reinstall_rejects_not_installed() {
        let action = reinstall_action(&[], &[("vim", "9.1")]);

        let err = action
            .execute(&ReinstallSpec::reinstall_packages(vec!["vim".to_string()]))
            .unwrap_err();
        assert!(err.to_string().contains("but not installed"));

        let err = action
            .execute(&ReinstallSpec::reinstall_packages(vec![
                "unknown".to_string()
            ]))
            .unwrap_err();
        assert!(err.to_string().contains("No match for argument"));
    }
}
