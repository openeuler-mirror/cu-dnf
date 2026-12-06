//! DistroSync action implementation
//!
//! This module implements the `dnf distrosync` command functionality.
//! DistroSync synchronizes installed packages to match the versions
//! available in enabled repositories: upgrading, downgrading, or
//! reinstalling as needed.

use crate::error::Result;
use crate::solver::{DependencySolver, Solvable, SolveJob, SolverConfig, Transaction};

/// 发行版同步规格
#[derive(Debug, Clone)]
pub struct DistroSyncSpec {
    /// 包名列表 (为空表示同步所有已安装的包)
    pub packages: Vec<String>,
    /// 是否跳过损坏的包
    pub skip_broken: bool,
}

impl Default for DistroSyncSpec {
    fn default() -> Self {
        Self {
            packages: Vec::new(),
            skip_broken: false,
        }
    }
}

impl DistroSyncSpec {
    /// 创建同步所有包的规格
    pub fn sync_all() -> Self {
        Self::default()
    }

    /// 创建同步指定包的规格
    pub fn sync_packages(packages: Vec<String>) -> Self {
        Self {
            packages,
            ..Default::default()
        }
    }
}

/// 发行版同步动作选项
#[derive(Debug, Clone)]
pub struct DistroSyncOptions {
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

impl Default for DistroSyncOptions {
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

/// 发行版同步动作
pub struct DistroSyncAction {
    /// 同步选项
    options: DistroSyncOptions,
    /// 依赖求解器
    solver: DependencySolver,
}

impl DistroSyncAction {
    /// 设置求解策略（T-22：`--best` / `--nobest`）
    pub fn with_policy(mut self, policy: crate::solver::SolverPolicy) -> Self {
        self.solver.set_policy(policy);
        self
    }

    /// 创建新的发行版同步动作
    pub fn new(options: DistroSyncOptions) -> Self {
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

    /// 执行发行版同步
    pub fn execute(&self, spec: &DistroSyncSpec) -> Result<DistroSyncResult> {
        // 1. 如果包列表为空，获取所有已安装的可同步包
        let packages = if spec.packages.is_empty() {
            self.get_syncable_packages()?
        } else {
            spec.packages.clone()
        };

        if packages.is_empty() {
            return Ok(DistroSyncResult::nothing_to_do());
        }

        // 2. 构建求解任务（使用 distrosync 字段，允许升级/降级双向同步）
        let mut job = SolveJob::default();
        job.distrosync = packages;
        job.allow_downgrade = true; // 发行版同步必须允许降级
        job.skip_broken = spec.skip_broken;
        job.allow_erasing = self.options.allow_erasing;

        // 3. 执行依赖求解
        let solver_result = self.solver.solve(&job)?;

        // 4. 构建同步结果
        let problems: Vec<String> = solver_result
            .problems
            .iter()
            .map(|p| p.description.clone())
            .collect();

        Ok(DistroSyncResult {
            success: solver_result.success,
            transaction: solver_result.transaction,
            problems,
        })
    }

    /// 获取所有可同步的包（已安装且在仓库中有对应版本的包）
    fn get_syncable_packages(&self) -> Result<Vec<String>> {
        let mut syncable = Vec::new();

        for installed in self.solver.installed.all() {
            // 检查在仓库中是否存在该包
            let candidates = self.solver.available.find_by_name(&installed.nevra.name);
            if !candidates.is_empty() {
                // 存在仓库对应版本 → 可同步
                syncable.push(installed.nevra.name.clone());
            }
        }

        Ok(syncable)
    }
}

/// 发行版同步结果
#[derive(Debug, Clone)]
pub struct DistroSyncResult {
    /// 是否成功
    pub success: bool,
    /// 事务
    pub transaction: Transaction,
    /// 问题列表
    pub problems: Vec<String>,
}

impl DistroSyncResult {
    /// 创建一个"没有需要同步的"结果
    pub fn nothing_to_do() -> Self {
        Self {
            success: true,
            transaction: Transaction::new(),
            problems: Vec::new(),
        }
    }

    /// 获取同步计数
    pub fn sync_count(&self) -> usize {
        self.transaction.distrosync_count
    }

    /// 获取升级计数
    pub fn upgrade_count(&self) -> usize {
        self.transaction.upgrade_count
    }

    /// 获取降级计数
    pub fn downgrade_count(&self) -> usize {
        self.transaction.downgrade_count
    }

    /// 获取重装计数
    pub fn reinstall_count(&self) -> usize {
        self.transaction.reinstall_count
    }

    /// 获取删除计数
    pub fn remove_count(&self) -> usize {
        self.transaction.remove_count
    }

    /// 摘要
    pub fn summary(&self) -> String {
        if self.success {
            format!(
                "DistroSync complete!\n\
                 Transaction Summary:\n\
                 Total Sync:  {}\n\
                   Upgraded:  {}\n\
                   Downgraded:{}\n\
                   Reinstalled:{}\n\
                 Remove:      {}",
                self.sync_count(),
                self.upgrade_count(),
                self.downgrade_count(),
                self.reinstall_count(),
                self.remove_count()
            )
        } else {
            format!(
                "DistroSync failed!\n\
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
    fn test_distrosync_spec_default() {
        let spec = DistroSyncSpec::default();
        assert!(spec.packages.is_empty());
        assert!(!spec.skip_broken);
    }

    #[test]
    fn test_distrosync_spec_sync_all() {
        let spec = DistroSyncSpec::sync_all();
        assert!(spec.packages.is_empty());
    }

    #[test]
    fn test_distrosync_spec_sync_packages() {
        let spec = DistroSyncSpec::sync_packages(vec!["vim".to_string(), "bash".to_string()]);
        assert_eq!(spec.packages.len(), 2);
    }

    #[test]
    fn test_distrosync_options_default() {
        let options = DistroSyncOptions::default();
        assert!(!options.allow_erasing);
        assert!(!options.skip_broken);
        assert!(!options.download_only);
        assert!(options.install_recommends);
        assert!(!options.install_weak_deps);
    }

    #[test]
    fn test_distrosync_action_new() {
        let action = DistroSyncAction::new(DistroSyncOptions::default());
        assert!(!action.options.allow_erasing);
    }

    #[test]
    fn test_distrosync_result_nothing_to_do() {
        let result = DistroSyncResult::nothing_to_do();
        assert!(result.success);
        assert_eq!(result.sync_count(), 0);
    }

    #[test]
    fn test_distrosync_result_summary() {
        let result = DistroSyncResult::nothing_to_do();
        let summary = result.summary();
        assert!(summary.contains("complete"));
    }
}
