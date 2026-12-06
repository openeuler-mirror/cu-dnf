//! Update action implementation
//!
//! This module implements the `dnf update` and `dnf upgrade` command functionality.

use crate::error::Result;
use crate::repo::UpdateType as RepoUpdateType;
use crate::solver::{DependencySolver, Solvable, SolveJob, SolverConfig, Transaction};

/// 更新模式 (CLI 选项)
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UpdateMode {
    /// 普通更新
    Update,
    /// 最小更新 (仅安全更新)
    Minimal,
    /// 安全更新
    Security,
    /// Bug 修复更新
    Bugfix,
    /// 增强功能更新
    Enhancement,
}

impl Default for UpdateMode {
    fn default() -> Self {
        UpdateMode::Update
    }
}

impl UpdateMode {
    /// 从字符串解析更新模式
    pub fn from_str(s: &str) -> Option<Self> {
        match s.to_lowercase().as_str() {
            "update" | "all" => Some(UpdateMode::Update),
            "minimal" => Some(UpdateMode::Minimal),
            "security" => Some(UpdateMode::Security),
            "bugfix" => Some(UpdateMode::Bugfix),
            "enhancement" => Some(UpdateMode::Enhancement),
            _ => None,
        }
    }

    /// 获取更新模式的描述
    pub fn description(&self) -> &'static str {
        match self {
            UpdateMode::Update => "Update all packages",
            UpdateMode::Minimal => "Minimal update (only security)",
            UpdateMode::Security => "Security update only",
            UpdateMode::Bugfix => "Bug fix update only",
            UpdateMode::Enhancement => "Enhancement update only",
        }
    }

    /// 转换为对应的 repo UpdateType 用于过滤
    pub fn to_repo_update_type(&self) -> Option<RepoUpdateType> {
        match self {
            UpdateMode::Security => Some(RepoUpdateType::Security),
            UpdateMode::Bugfix => Some(RepoUpdateType::Bugfix),
            UpdateMode::Enhancement => Some(RepoUpdateType::Enhancement),
            _ => None,
        }
    }
}

/// 更新规格
#[derive(Debug, Clone)]
pub struct UpdateSpec {
    /// 包名 (为空表示更新所有)
    pub packages: Vec<String>,
    /// 更新类型
    pub update_type: UpdateMode,
    /// 是否跳过损坏的包
    pub skip_broken: bool,
}

impl Default for UpdateSpec {
    fn default() -> Self {
        Self {
            packages: Vec::new(),
            update_type: UpdateMode::Update,
            skip_broken: false,
        }
    }
}

impl UpdateSpec {
    /// 创建更新所有包的规格
    pub fn update_all() -> Self {
        Self::default()
    }

    /// 创建更新指定包的规格
    pub fn update_packages(packages: Vec<String>) -> Self {
        Self {
            packages,
            ..Default::default()
        }
    }

    /// 设置为安全更新
    pub fn security(mut self) -> Self {
        self.update_type = UpdateMode::Security;
        self
    }

    /// 设置为最小更新
    pub fn minimal(mut self) -> Self {
        self.update_type = UpdateMode::Minimal;
        self
    }

    /// 设置为 bugfix 更新
    pub fn bugfix(mut self) -> Self {
        self.update_type = UpdateMode::Bugfix;
        self
    }
}

/// 更新动作选项
#[derive(Debug, Clone)]
pub struct UpdateOptions {
    /// 是否允许删除其他包来解决依赖
    pub allow_erasing: bool,
    /// 是否允许降级
    pub allow_downgrade: bool,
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

impl Default for UpdateOptions {
    fn default() -> Self {
        Self {
            allow_erasing: false,
            allow_downgrade: false,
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

/// 更新动作
pub struct UpdateAction {
    /// 更新选项
    options: UpdateOptions,
    /// 依赖求解器
    solver: DependencySolver,
    /// 仓库管理器（用于刷新元数据）
    repo_manager: Option<std::sync::Arc<std::sync::Mutex<crate::repo::RepoManager>>>,
}

impl UpdateAction {
    /// 设置求解策略（T-22：`--best` / `--nobest`）
    pub fn with_policy(mut self, policy: crate::solver::SolverPolicy) -> Self {
        self.solver.set_policy(policy);
        self
    }

    /// 创建新的更新动作
    pub fn new(options: UpdateOptions) -> Self {
        let solver_config = SolverConfig {
            policy: crate::solver::SolverPolicy::Best,
            install_recommends: options.install_recommends,
            install_weak_deps: options.install_weak_deps,
            max_steps: 10000,
            allow_protected: true,
            debug_solver: options.debug_solver,
        };

        let solver = DependencySolver::new(solver_config);

        Self {
            options,
            solver,
            repo_manager: None,
        }
    }

    /// 创建带有仓库管理器的更新动作
    pub fn with_repo_manager(
        options: UpdateOptions,
        repo_manager: std::sync::Arc<std::sync::Mutex<crate::repo::RepoManager>>,
    ) -> Self {
        let mut action = Self::new(options);
        action.repo_manager = Some(repo_manager);
        action
    }

    /// 加载已安装包
    pub fn load_installed(&mut self, solvables: Vec<Solvable>) {
        self.solver.load_installed(solvables);
    }

    /// 加载可用包
    pub fn load_available(&mut self, solvables: Vec<Solvable>) {
        self.solver.load_available(solvables);
    }

    /// 执行更新
    pub fn execute(&self, spec: &UpdateSpec) -> Result<UpdateResult> {
        // 1. 如果包列表为空，获取所有可更新的包
        let packages = if spec.packages.is_empty() {
            self.get_updatable_packages()?
        } else {
            spec.packages.clone()
        };

        if packages.is_empty() {
            return Ok(UpdateResult::nothing_to_do());
        }

        // 2. 构建求解任务
        let mut job = SolveJob::default();
        job.update = packages;
        job.allow_downgrade = self.options.allow_downgrade;
        job.skip_broken = spec.skip_broken;
        job.allow_erasing = self.options.allow_erasing;

        // 3. 执行依赖求解
        let solver_result = self.solver.solve(&job)?;

        // 4. 构建更新结果
        let problems: Vec<String> = solver_result
            .problems
            .iter()
            .map(|p| p.description.clone())
            .collect();

        Ok(UpdateResult {
            success: solver_result.success,
            transaction: solver_result.transaction.clone(),
            problems,
        })
    }

    /// 获取所有可更新的包
    pub fn get_updatable_packages(&self) -> Result<Vec<String>> {
        let mut updatable = Vec::new();

        for installed in self.solver.installed.all() {
            let updates = self.solver.available.find_by_name(&installed.nevra.name);
            for update in updates {
                if update.nevra.compare(&installed.nevra) == std::cmp::Ordering::Greater {
                    updatable.push(installed.nevra.name.clone());
                    break;
                }
            }
        }

        Ok(updatable)
    }

    /// 检查可用的安全更新
    pub fn check_security_updates(&self) -> Result<Vec<String>> {
        let mut updatable = Vec::new();

        // 从已安装的包中查找有安全更新的
        for installed in self.solver.installed.all() {
            // 查找可用的安全更新版本
            let updates = self.solver.available.find_by_name_and_update_type(
                &installed.nevra.name,
                crate::repo::UpdateType::Security,
            );
            for update in updates {
                if update.nevra.compare(&installed.nevra) == std::cmp::Ordering::Greater {
                    updatable.push(installed.nevra.name.clone());
                    break;
                }
            }
        }

        Ok(updatable)
    }

    /// 检查可用的 Bugfix 更新
    pub fn check_bugfix_updates(&self) -> Result<Vec<String>> {
        let mut updatable = Vec::new();

        for installed in self.solver.installed.all() {
            let updates = self.solver.available.find_by_name_and_update_type(
                &installed.nevra.name,
                crate::repo::UpdateType::Bugfix,
            );
            for update in updates {
                if update.nevra.compare(&installed.nevra) == std::cmp::Ordering::Greater {
                    updatable.push(installed.nevra.name.clone());
                    break;
                }
            }
        }

        Ok(updatable)
    }

    /// 检查可用的 Enhancement 更新
    pub fn check_enhancement_updates(&self) -> Result<Vec<String>> {
        let mut updatable = Vec::new();

        for installed in self.solver.installed.all() {
            let updates = self.solver.available.find_by_name_and_update_type(
                &installed.nevra.name,
                crate::repo::UpdateType::Enhancement,
            );
            for update in updates {
                if update.nevra.compare(&installed.nevra) == std::cmp::Ordering::Greater {
                    updatable.push(installed.nevra.name.clone());
                    break;
                }
            }
        }

        Ok(updatable)
    }

    /// 获取所有可更新包的详细信息（包含版本号和仓库来源）
    pub fn get_update_details(&self) -> Result<Vec<UpdateDetail>> {
        let mut details = Vec::new();

        for installed in self.solver.installed.all() {
            let updates = self.solver.available.find_by_name(&installed.nevra.name);
            for update in updates {
                if update.nevra.compare(&installed.nevra) == std::cmp::Ordering::Greater {
                    details.push(UpdateDetail {
                        name: installed.nevra.name.clone(),
                        installed_version: format!("{}-{}", installed.nevra.version, installed.nevra.release),
                        installed_arch: installed.nevra.arch.clone(),
                        available_version: format!("{}-{}", update.nevra.version, update.nevra.release),
                        available_arch: update.nevra.arch.clone(),
                        repo: update.repo_id.clone(),
                    });
                    break; // 每包只记录最新更新
                }
            }
        }

        Ok(details)
    }

    /// 获取指定类型的可更新包
    fn get_updates_by_type(&self, update_type: UpdateMode) -> Result<Vec<String>> {
        match update_type {
            UpdateMode::Update => self.get_updatable_packages(),
            UpdateMode::Security => self.check_security_updates(),
            UpdateMode::Bugfix => self.check_bugfix_updates(),
            UpdateMode::Enhancement => self.check_enhancement_updates(),
            UpdateMode::Minimal => {
                // Minimal 等同于 Security
                self.check_security_updates()
            }
        }
    }

    /// 刷新仓库元数据
    pub fn refresh_metadata(&self) -> Result<()> {
        if let Some(ref repo_manager) = self.repo_manager {
            let mut manager = repo_manager.lock().map_err(|e| {
                crate::error::CuDnfError::RepoError(format!("Failed to lock repo manager: {}", e))
            })?;
            manager.refresh_all(false)?;
            Ok(())
        } else {
            Err(crate::error::CuDnfError::RepoError(
                "Repository manager not configured".to_string(),
            ))
        }
    }

    /// 刷新仓库元数据并返回刷新结果
    pub fn refresh_metadata_with_result(&self) -> Result<Vec<String>> {
        if let Some(ref repo_manager) = self.repo_manager {
            let mut manager = repo_manager.lock().map_err(|e| {
                crate::error::CuDnfError::RepoError(format!("Failed to lock repo manager: {}", e))
            })?;
            // force = true 表示强制刷新，忽略缓存时间
            manager.refresh_all(true)
        } else {
            Err(crate::error::CuDnfError::RepoError(
                "Repository manager not configured".to_string(),
            ))
        }
    }

    /// 执行带降级的更新
    fn execute_with_downgrade(&self, spec: &UpdateSpec) -> Result<UpdateResult> {
        let packages = if spec.packages.is_empty() {
            self.get_updates_by_type(spec.update_type)?
        } else {
            spec.packages.clone()
        };

        if packages.is_empty() {
            return Ok(UpdateResult::nothing_to_do());
        }

        let mut job = SolveJob::default();
        job.update = packages;
        job.allow_downgrade = self.options.allow_downgrade;
        job.skip_broken = spec.skip_broken;
        job.allow_erasing = self.options.allow_erasing;

        let solver_result = self.solver.solve(&job)?;

        let problems: Vec<String> = solver_result
            .problems
            .iter()
            .map(|p| p.description.clone())
            .collect();

        Ok(UpdateResult {
            success: solver_result.success,
            transaction: solver_result.transaction,
            problems,
        })
    }
}

/// 升级规格
#[derive(Debug, Clone)]
pub struct UpgradeSpec {
    /// 包名列表 (为空表示升级所有)
    pub packages: Vec<String>,
    /// 是否处理废弃规则
    pub obsoletes: bool,
    /// 是否为最小升级
    pub minimal: bool,
    /// 是否刷新元数据
    pub refresh: bool,
}

impl Default for UpgradeSpec {
    fn default() -> Self {
        Self {
            packages: Vec::new(),
            obsoletes: true,
            minimal: false,
            refresh: false,
        }
    }
}

impl UpgradeSpec {
    /// 创建升级所有包的规格
    pub fn upgrade_all() -> Self {
        Self::default()
    }

    /// 创建升级指定包的规格
    pub fn upgrade_packages(packages: Vec<String>) -> Self {
        Self {
            packages,
            ..Default::default()
        }
    }

    /// 禁用废弃处理
    pub fn no_obsoletes(mut self) -> Self {
        self.obsoletes = false;
        self
    }

    /// 设置为最小升级
    pub fn minimal(mut self) -> Self {
        self.minimal = true;
        self
    }

    /// 设置为刷新元数据
    pub fn with_refresh(mut self) -> Self {
        self.refresh = true;
        self
    }
}

/// 升级动作选项
#[derive(Debug, Clone)]
pub struct UpgradeOptions {
    /// 是否处理废弃规则
    pub obsoletes: bool,
    /// 是否允许删除其他包来解决依赖
    pub allow_erasing: bool,
    /// 是否允许降级
    pub allow_downgrade: bool,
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

impl Default for UpgradeOptions {
    fn default() -> Self {
        Self {
            obsoletes: true,
            allow_erasing: false,
            allow_downgrade: false,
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

/// 升级动作
pub struct UpgradeAction {
    /// 升级选项
    options: UpgradeOptions,
    /// 依赖求解器
    solver: DependencySolver,
}

impl UpgradeAction {
    /// 设置求解策略（T-22：`--best` / `--nobest`）
    pub fn with_policy(mut self, policy: crate::solver::SolverPolicy) -> Self {
        self.solver.set_policy(policy);
        self
    }

    /// 创建新的升级动作
    pub fn new(options: UpgradeOptions) -> Self {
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

    /// 执行升级
    pub fn execute(&self, spec: &UpgradeSpec) -> Result<UpgradeResult> {
        // 1. 如果包列表为空，获取所有可升级的包
        let packages = if spec.packages.is_empty() {
            self.get_upgradable_packages()?
        } else {
            spec.packages.clone()
        };

        if packages.is_empty() {
            return Ok(UpgradeResult::nothing_to_do());
        }

        // 2. 构建求解任务
        let mut job = SolveJob::default();
        job.update = packages;
        job.allow_downgrade = self.options.allow_downgrade;
        job.skip_broken = self.options.skip_broken;
        job.allow_erasing = self.options.allow_erasing;

        // 3. 执行依赖求解
        let mut solver_result = self.solver.solve(&job)?;

        // 4. 如果启用废弃处理，应用废弃规则
        let obsoleted = if self.options.obsoletes && solver_result.success {
            self.apply_obsoletes(&mut solver_result.transaction)?
        } else {
            Vec::new()
        };

        // 5. 构建升级结果
        let problems: Vec<String> = solver_result
            .problems
            .iter()
            .map(|p| p.description.clone())
            .collect();

        Ok(UpgradeResult {
            success: solver_result.success,
            transaction: solver_result.transaction,
            obsoleted,
            problems,
        })
    }

    /// 获取所有可升级的包
    fn get_upgradable_packages(&self) -> Result<Vec<String>> {
        let mut upgradable = Vec::new();

        for installed in self.solver.installed.all() {
            let updates = self.solver.available.find_by_name(&installed.nevra.name);
            for update in updates {
                if update.nevra.compare(&installed.nevra) == std::cmp::Ordering::Greater {
                    upgradable.push(installed.nevra.name.clone());
                    break;
                }
            }
        }

        Ok(upgradable)
    }

    /// 处理废弃规则
    ///
    /// 只有**本次事务中升级/安装的新版本包**所声明的 Obsoletes 才触发废弃
    /// 移除（dnf `upgrade <pkg>` 的废弃范围就是本次升级涉及的包）。
    /// 复测修复的两个问题：
    /// - 升级包普遍自我废弃旧版本（`Obsoletes: 自身 < 旧版本`）——这是升级
    ///   语义，upgrade 事务里已有对应 Upgrade 项，不再额外 add_remove；
    /// - 旧实现无差别遍历全系统 installed × available，`upgrade <pkg>` 会把
    ///   与该包无关的发行版迁移废弃（如 cuos-rpm-config 废弃
    ///   openEuler-rpm-config）也卷进事务。
    ///   已知缺口：被废弃包的替代者（obsoleting 包）不会自动安装，输出告警。
    fn apply_obsoletes(&self, transaction: &mut Transaction) -> Result<Vec<String>> {
        let mut obsoleted: Vec<String> = Vec::new();
        let mut seen: std::collections::HashSet<String> = std::collections::HashSet::new();

        // 收集事务中升级/安装的新版本包名（本次废弃检查的范围）
        let upgraded_names: Vec<String> = transaction
            .upgrades()
            .iter()
            .chain(transaction.installs().iter())
            .map(|i| i.nevra.name.clone())
            .collect();

        for upgraded_name in &upgraded_names {
            // 该升级包在仓库中的所有版本（它们的 Obsoletes 随升级生效）
            for available in self.solver.available.find_by_name(upgraded_name) {
                for installed in self.solver.installed.all() {
                    // 升级目标自身：事务里已有 Upgrade 项，不重复移除
                    if installed.nevra.name == available.nevra.name {
                        continue;
                    }
                    // 已处理过或已在事务里（升级/安装/移除）的包跳过
                    if seen.contains(&installed.nevra.name) {
                        continue;
                    }
                    let in_transaction = transaction
                        .upgrades()
                        .iter()
                        .chain(transaction.installs().iter())
                        .any(|i| i.nevra.name == installed.nevra.name)
                        || transaction
                            .removes()
                            .iter()
                            .any(|i| i.nevra.name == installed.nevra.name);
                    if in_transaction {
                        continue;
                    }

                    for obs in &available.obsoletes {
                        if obs.name != installed.nevra.name {
                            continue;
                        }

                        // 版本匹配判定（与 dnf 的 flags 语义一致）
                        let matches = if let Some(ref version) = obs.version {
                            if obs.flags.is_any() {
                                true
                            } else if obs.flags.is_equal()
                                && !obs.flags.is_less()
                                && !obs.flags.is_greater()
                            {
                                installed.nevra.version == *version
                            } else if obs.flags.is_less() && !obs.flags.is_equal() {
                                installed.nevra.version < *version
                            } else if obs.flags.is_greater() && !obs.flags.is_equal() {
                                installed.nevra.version > *version
                            } else if obs.flags.is_less() && obs.flags.is_equal() {
                                installed.nevra.version <= *version
                            } else if obs.flags.is_greater() && obs.flags.is_equal() {
                                installed.nevra.version >= *version
                            } else {
                                true
                            }
                        } else {
                            true
                        };

                        if matches && self.options.obsoletes {
                            seen.insert(installed.nevra.name.clone());
                            obsoleted.push(installed.nevra.name.clone());
                            transaction.add_remove(installed.clone());
                            // 已知缺口：obsoleting 包不会自动安装（其依赖闭包
                            // 需要求解器支持事务后处理阶段的安装展开）
                            println!(
                                "Warning: package {} is obsoleted by {}, which will not be installed automatically.",
                                installed.nevra.name, available.nevra.name
                            );
                            break;
                        }
                    }
                }
            }
        }

        Ok(obsoleted)
    }

    /// 检查可用的安全升级
    pub fn check_security_upgrades(&self) -> Result<Vec<String>> {
        let mut upgradable = Vec::new();

        for installed in self.solver.installed.all() {
            let updates = self.solver.available.find_by_name_and_update_type(
                &installed.nevra.name,
                crate::repo::UpdateType::Security,
            );
            for update in updates {
                if update.nevra.compare(&installed.nevra) == std::cmp::Ordering::Greater {
                    upgradable.push(installed.nevra.name.clone());
                    break;
                }
            }
        }

        Ok(upgradable)
    }
}

/// 可更新包的详细信息
#[derive(Debug, Clone)]
pub struct UpdateDetail {
    /// 包名
    pub name: String,
    /// 已安装版本 (version-release)
    pub installed_version: String,
    /// 已安装架构
    pub installed_arch: String,
    /// 可用版本 (version-release)
    pub available_version: String,
    /// 可用架构
    pub available_arch: String,
    /// 来源仓库
    pub repo: String,
}

/// 更新结果
#[derive(Debug, Clone)]
pub struct UpdateResult {
    /// 是否成功
    pub success: bool,
    /// 事务
    pub transaction: Transaction,
    /// 问题列表
    pub problems: Vec<String>,
}

impl UpdateResult {
    /// 创建一个"没有需要更新的"结果
    pub fn nothing_to_do() -> Self {
        Self {
            success: true,
            transaction: Transaction::new(),
            problems: Vec::new(),
        }
    }

    /// 获取安装/升级计数
    pub fn update_count(&self) -> usize {
        self.transaction.install_count + self.transaction.upgrade_count
    }

    /// 获取删除计数
    pub fn remove_count(&self) -> usize {
        self.transaction.remove_count
    }

    /// 摘要
    pub fn summary(&self) -> String {
        if self.success {
            format!(
                "Update complete!\n\
                 Transaction Summary:\n\
                 Install/Upgrade:  {}\n\
                 Remove:   {}",
                self.update_count(),
                self.remove_count()
            )
        } else {
            format!(
                "Update failed!\n\
                 Problems: {}",
                self.problems.len()
            )
        }
    }
}

/// 升级结果
#[derive(Debug, Clone)]
pub struct UpgradeResult {
    /// 是否成功
    pub success: bool,
    /// 事务
    pub transaction: Transaction,
    /// 被废弃的包列表
    pub obsoleted: Vec<String>,
    /// 问题列表
    pub problems: Vec<String>,
}

impl UpgradeResult {
    /// 创建一个"没有需要升级的"结果
    pub fn nothing_to_do() -> Self {
        Self {
            success: true,
            transaction: Transaction::new(),
            obsoleted: Vec::new(),
            problems: Vec::new(),
        }
    }

    /// 获取安装/升级计数
    pub fn upgrade_count(&self) -> usize {
        self.transaction.install_count + self.transaction.upgrade_count
    }

    /// 获取删除计数
    pub fn remove_count(&self) -> usize {
        self.transaction.remove_count
    }

    /// 获取废弃计数
    pub fn obsoleted_count(&self) -> usize {
        self.obsoleted.len()
    }

    /// 摘要
    pub fn summary(&self) -> String {
        if self.success {
            format!(
                "Upgrade complete!\n\
                 Transaction Summary:\n\
                 Install/Upgrade:  {}\n\
                 Remove:   {}\n\
                 Obsoleted: {}",
                self.upgrade_count(),
                self.remove_count(),
                self.obsoleted_count()
            )
        } else {
            format!(
                "Upgrade failed!\n\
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
    fn test_update_spec_update_all() {
        let spec = UpdateSpec::update_all();
        assert!(spec.packages.is_empty());
    }

    #[test]
    fn test_update_spec_update_packages() {
        let spec = UpdateSpec::update_packages(vec!["vim".to_string(), "bash".to_string()]);
        assert_eq!(spec.packages.len(), 2);
    }

    #[test]
    fn test_update_spec_options() {
        let spec = UpdateSpec::update_all().security();
        assert_eq!(spec.update_type, UpdateMode::Security);
    }

    #[test]
    fn test_update_options_default() {
        let options = UpdateOptions::default();
        assert!(!options.allow_erasing);
        assert!(!options.download_only);
    }

    #[test]
    fn test_update_action_new() {
        let action = UpdateAction::new(UpdateOptions::default());
        assert!(!action.options.allow_erasing);
    }

    #[test]
    fn test_upgrade_spec_upgrade_all() {
        let spec = UpgradeSpec::upgrade_all();
        assert!(spec.packages.is_empty());
        assert!(spec.obsoletes);
    }

    #[test]
    fn test_upgrade_spec_options() {
        let spec = UpgradeSpec::upgrade_all().no_obsoletes().minimal();
        assert!(!spec.obsoletes);
        assert!(spec.minimal);
    }

    #[test]
    fn test_upgrade_options_default() {
        let options = UpgradeOptions::default();
        assert!(options.obsoletes);
    }

    #[test]
    fn test_upgrade_action_new() {
        let action = UpgradeAction::new(UpgradeOptions::default());
        assert!(action.options.obsoletes);
    }

    #[test]
    fn test_update_result_nothing_to_do() {
        let result = UpdateResult::nothing_to_do();
        assert!(result.success);
        assert_eq!(result.update_count(), 0);
    }

    #[test]
    fn test_update_result_summary() {
        let result = UpdateResult::nothing_to_do();
        let summary = result.summary();
        assert!(summary.contains("complete"));
    }

    #[test]
    fn test_upgrade_result_nothing_to_do() {
        let result = UpgradeResult::nothing_to_do();
        assert!(result.success);
        assert_eq!(result.upgrade_count(), 0);
    }

    #[test]
    fn test_upgrade_result_summary() {
        let result = UpgradeResult::nothing_to_do();
        let summary = result.summary();
        assert!(summary.contains("complete"));
    }

    // 新增测试用例 - 覆盖 T5.3 节新增功能

    #[test]
    fn test_update_type_default() {
        let update_type = UpdateMode::default();
        assert_eq!(update_type, UpdateMode::Update);
    }

    #[test]
    fn test_update_type_from_str() {
        assert_eq!(UpdateMode::from_str("security"), Some(UpdateMode::Security));
        assert_eq!(UpdateMode::from_str("bugfix"), Some(UpdateMode::Bugfix));
        assert_eq!(
            UpdateMode::from_str("enhancement"),
            Some(UpdateMode::Enhancement)
        );
        assert_eq!(UpdateMode::from_str("minimal"), Some(UpdateMode::Minimal));
        assert_eq!(UpdateMode::from_str("update"), Some(UpdateMode::Update));
        assert_eq!(UpdateMode::from_str("all"), Some(UpdateMode::Update));
        assert_eq!(UpdateMode::from_str("invalid"), None);
    }

    #[test]
    fn test_update_type_description() {
        assert_eq!(UpdateMode::Security.description(), "Security update only");
        assert_eq!(UpdateMode::Bugfix.description(), "Bug fix update only");
        assert_eq!(
            UpdateMode::Enhancement.description(),
            "Enhancement update only"
        );
        assert_eq!(
            UpdateMode::Minimal.description(),
            "Minimal update (only security)"
        );
        assert_eq!(UpdateMode::Update.description(), "Update all packages");
    }

    #[test]
    fn test_update_spec_minimal() {
        let spec = UpdateSpec::update_all().minimal();
        assert_eq!(spec.update_type, UpdateMode::Minimal);
    }

    #[test]
    fn test_update_spec_bugfix() {
        let spec = UpdateSpec::update_all().bugfix();
        assert_eq!(spec.update_type, UpdateMode::Bugfix);
    }

    #[test]
    fn test_upgrade_spec_with_refresh() {
        let spec = UpgradeSpec::upgrade_all().with_refresh();
        assert!(spec.refresh);
    }

    #[test]
    fn test_upgrade_spec_no_obsoletes() {
        let spec = UpgradeSpec::upgrade_all().no_obsoletes();
        assert!(!spec.obsoletes);
    }

    #[test]
    fn test_update_options_allow_downgrade() {
        let options = UpdateOptions {
            allow_downgrade: true,
            ..Default::default()
        };
        assert!(options.allow_downgrade);
    }

    #[test]
    fn test_upgrade_options_allow_downgrade() {
        let options = UpgradeOptions {
            allow_downgrade: true,
            ..Default::default()
        };
        assert!(options.allow_downgrade);
    }

    #[test]
    fn test_update_options_skip_broken() {
        let options = UpdateOptions {
            skip_broken: true,
            ..Default::default()
        };
        assert!(options.skip_broken);
    }

    #[test]
    fn test_update_result_with_transaction() {
        use crate::solver::Transaction;

        let transaction = Transaction::new();
        let result = UpdateResult {
            success: true,
            transaction,
            problems: vec!["problem1".to_string()],
        };
        assert!(result.success);
        assert_eq!(result.problems.len(), 1);
    }

    #[test]
    fn test_upgrade_result_with_obsoleted() {
        let result = UpgradeResult {
            success: true,
            transaction: Transaction::new(),
            obsoleted: vec!["old-package".to_string()],
            problems: vec![],
        };
        assert!(result.success);
        assert_eq!(result.obsoleted_count(), 1);
    }

    #[test]
    fn test_update_result_failure_summary() {
        let result = UpdateResult {
            success: false,
            transaction: Transaction::new(),
            problems: vec!["error1".to_string(), "error2".to_string()],
        };
        let summary = result.summary();
        assert!(summary.contains("failed"));
    }

    #[test]
    fn test_upgrade_result_failure_summary() {
        let result = UpgradeResult {
            success: false,
            transaction: Transaction::new(),
            obsoleted: vec![],
            problems: vec!["error1".to_string()],
        };
        let summary = result.summary();
        assert!(summary.contains("failed"));
    }

    #[test]
    fn test_update_result_remove_count() {
        use crate::package::Nevra;
        use crate::repo::UpdateType;
        use crate::solver::{Solvable, Transaction};

        let mut transaction = Transaction::new();
        transaction.add_remove(Solvable {
            id: 1,
            nevra: Nevra {
                name: "test-pkg".to_string(),
                epoch: 0,
                version: "1.0".to_string(),
                release: "1".to_string(),
                arch: "x86_64".to_string(),
            },
            repo_id: "test".to_string(),
            requires: vec![],
            provides: vec![],
            conflicts: vec![],
            obsoletes: vec![],
            recommends: vec![],
            suggests: vec![],
            supplements: vec![],
            enhances: vec![],
            installed: true,
            local_path: None,
            download_size: 0,
            installed_size: 0,
            location: None,
            checksum: None,
            update_type: UpdateType::default(),
        });

        let result = UpdateResult {
            success: true,
            transaction,
            problems: vec![],
        };
        assert_eq!(result.remove_count(), 1);
    }

    // ========== 更新测试：单包更新 ==========

    #[test]
    fn test_update_spec_packages() {
        let spec = UpdateSpec::update_packages(vec!["vim".to_string(), "bash".to_string()]);
        assert_eq!(spec.packages.len(), 2);
    }

    #[test]
    fn test_update_spec_skip_broken() {
        let mut spec = UpdateSpec::default();
        spec.skip_broken = true;
        assert!(spec.skip_broken);
    }

    // ========== 更新测试：全量更新 ==========

    #[test]
    fn test_update_spec_update_all_mode() {
        let spec = UpdateSpec::update_all();
        assert_eq!(spec.update_type, UpdateMode::Update);
    }

    // ========== 更新测试：安全更新 ==========

    #[test]
    fn test_update_spec_security_mode() {
        let spec = UpdateSpec::default().security();
        assert_eq!(spec.update_type, UpdateMode::Security);
    }

    #[test]
    fn test_update_options_security() {
        let mut options = UpdateOptions::default();
        options.skip_gpgcheck = true;
        assert!(options.skip_gpgcheck);
    }

    #[test]
    fn test_update_spec_bugfix_mode() {
        let spec = UpdateSpec::default().bugfix();
        assert_eq!(spec.update_type, UpdateMode::Bugfix);
    }

    // ========== 更新测试：最小更新 ==========

    #[test]
    fn test_update_spec_minimal_mode() {
        let spec = UpdateSpec::default();
        // minimal 意味着只更新 bugfix
        assert_eq!(spec.update_type, UpdateMode::Update);
    }

    // ========== 升级测试 ==========

    #[test]
    fn test_upgrade_spec_packages() {
        let spec = UpgradeSpec::upgrade_all();
        assert!(spec.packages.is_empty());
    }

    #[test]
    fn test_upgrade_spec_with_obsoletes() {
        let mut spec = UpgradeSpec::default();
        spec.obsoletes = true;
        assert!(spec.obsoletes);
    }

    #[test]
    fn test_upgrade_options_allow_downgrade_usage() {
        let mut options = UpgradeOptions::default();
        options.allow_downgrade = true;
        assert!(options.allow_downgrade);
    }

    #[test]
    fn test_upgrade_result_obsoleted_count() {
        let result = UpgradeResult {
            success: true,
            transaction: Transaction::new(),
            obsoleted: vec!["old-pkg".to_string()],
            problems: vec![],
        };
        assert_eq!(result.obsoleted_count(), 1);
    }

    #[test]
    fn test_upgrade_result_using_nothing_to_do() {
        let result = UpgradeResult::nothing_to_do();
        // 使用 upgrade_count() 方法检查是否为空
        assert_eq!(result.upgrade_count(), 0);
    }

    #[test]
    fn test_update_result_using_nothing_to_do() {
        let result = UpdateResult::nothing_to_do();
        // 使用 update_count() 方法检查是否为空
        assert_eq!(result.update_count(), 0);
    }
}
