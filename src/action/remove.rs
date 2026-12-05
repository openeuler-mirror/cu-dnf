//! Remove action implementation
//!
//! This module implements the `dnf remove` command functionality.

use crate::error::{CuDnfError, Result};
use crate::solver::{
    DependencySolver, Solvable, SolveJob, SolverConfig, SolverResult, Transaction,
};
use std::collections::{HashMap, HashSet, VecDeque};

/// 卸载规格
/// 描述要卸载的包
#[derive(Debug, Clone)]
pub struct RemoveSpec {
    /// 包名
    pub package: String,
    /// 是否级联删除依赖
    pub cascade: bool,
    /// 是否保留依赖
    pub noautoremove: bool,
    /// 是否不检查依赖
    pub nodeps: bool,
    /// 是否不检查 epoch
    pub noeps: bool,
}

impl RemoveSpec {
    /// 创建新的卸载规格
    pub fn new(package: impl Into<String>) -> Self {
        Self {
            package: package.into(),
            cascade: false,
            noautoremove: false,
            nodeps: false,
            noeps: false,
        }
    }

    /// 设置级联删除
    pub fn with_cascade(mut self, cascade: bool) -> Self {
        self.cascade = cascade;
        self
    }

    /// 设置不自动删除依赖
    pub fn with_noautoremove(mut self, noauto: bool) -> Self {
        self.noautoremove = noauto;
        self
    }

    /// 设置不检查依赖
    pub fn with_nodeps(mut self, nodeps: bool) -> Self {
        self.nodeps = nodeps;
        self
    }

    /// 设置不检查 epoch
    pub fn with_noeps(mut self, noeps: bool) -> Self {
        self.noeps = noeps;
        self
    }
}

/// 卸载动作选项
#[derive(Debug, Clone)]
pub struct RemoveOptions {
    /// 是否自动删除不需要的依赖
    pub autoremove: bool,
    /// 是否允许删除其他包来解决冲突（`--allowerasing`）
    pub allow_erasing: bool,
    /// 是否允许删除保护包
    pub allow_protected: bool,
    /// 是否不检查依赖
    pub nodeps: bool,
    /// 是否不检查 epoch
    pub noeps: bool,
    /// 是否级联删除
    pub cascade: bool,
    /// 是否输出求解器调试信息
    pub debug_solver: bool,
}

impl Default for RemoveOptions {
    fn default() -> Self {
        Self {
            autoremove: false,
            allow_erasing: false,
            allow_protected: true,
            nodeps: false,
            noeps: false,
            cascade: false,
            debug_solver: false,
        }
    }
}

/// 卸载动作
/// 负责处理包卸载的完整流程
/// 兜底护栏（保守默认的纵深防御）：`autoremove --remove` 计划删除数超过
/// 已安装总数一半时拒绝执行——reason 记录损坏或被误标时，保守默认挡不住
/// 「大量包被错误记成 dependency」的场景，这是不可逆操作的最后防线。
/// 返回 Err(原因) 表示拒绝执行。
pub fn autoremove_guardrail(
    remove_count: usize,
    installed_total: usize,
) -> std::result::Result<(), String> {
    if installed_total == 0 || remove_count == 0 {
        return Ok(());
    }
    if remove_count * 2 > installed_total {
        let pct = remove_count * 100 / installed_total;
        return Err(format!(
            "Refusing to autoremove {} packages ({}% of {} installed): the package reason database may be incomplete. Run 'autoremove' without --remove to review the list first.",
            remove_count, pct, installed_total
        ));
    }
    Ok(())
}

pub struct RemoveAction {
    /// 卸载选项
    options: RemoveOptions,
    /// 依赖求解器
    solver: DependencySolver,
    /// 被标记为用户安装的包名集合（不应被自动移除）
    user_installed_packages: std::collections::HashSet<String>,
    /// reason 记录为 dependency 的包（保守默认：只有这些包可能被自动清理）
    dependency_packages: std::collections::HashSet<String>,
}

impl RemoveAction {
    /// 设置求解策略（T-22：`--best` / `--nobest`）
    pub fn with_policy(mut self, policy: crate::solver::SolverPolicy) -> Self {
        self.solver.set_policy(policy);
        self
    }

    /// 创建新的卸载动作
    pub fn new(options: RemoveOptions) -> Self {
        let solver_config = SolverConfig {
            policy: crate::solver::SolverPolicy::Best,
            install_recommends: true,
            install_weak_deps: false,
            max_steps: 10000,
            allow_protected: options.allow_protected,
            debug_solver: options.debug_solver,
        };

        let solver = DependencySolver::new(solver_config);

        Self {
            options,
            solver,
            user_installed_packages: std::collections::HashSet::new(),
            dependency_packages: std::collections::HashSet::new(),
        }
    }

    /// 加载已安装包
    pub fn load_installed(&mut self, solvables: Vec<Solvable>) {
        self.solver.load_installed(solvables);
    }

    /// 设置被标记为用户安装的包名列表（不应被自动移除）
    pub fn set_user_installed_packages(&mut self, packages: Vec<String>) {
        self.user_installed_packages = packages.into_iter().collect();
    }

    /// 设置 reason 记录为 dependency 的包集合（保守默认的可清理白名单）
    pub fn set_dependency_packages(&mut self, packages: Vec<String>) {
        self.dependency_packages = packages.into_iter().collect();
    }

    /// 加载可用包
    pub fn load_available(&mut self, solvables: Vec<Solvable>) {
        self.solver.load_available(solvables);
    }

    /// 执行卸载
    pub fn execute(&self, specs: &[RemoveSpec]) -> Result<RemoveResult> {
        // 1. 检查包是否已安装
        let packages: Vec<String> = specs.iter().map(|s| s.package.clone()).collect();

        if packages.is_empty() {
            return Err(CuDnfError::PackageError(
                "No packages specified for removal".to_string(),
            ));
        }

        // 2. 构建求解任务
        let mut job = SolveJob::default();
        job.remove = packages.clone();
        // `--allowerasing`：允许求解器删掉挡路的已安装包
        job.allow_erasing = self.options.allow_erasing;

        // 3. `--autoremove`：删除之后级联清理不再被任何包需要的依赖
        let autoremoved = if self.options.autoremove {
            let requested: HashSet<String> = packages.iter().cloned().collect();
            let unneeded = self.find_unneeded_after(&requested);
            job.remove.extend(unneeded.iter().cloned());
            unneeded
        } else {
            Vec::new()
        };

        // 4. 执行依赖求解
        let solver_result = self.solver.solve(&job)?;

        // 5. 构建卸载结果
        let mut result = self.build_remove_result(&solver_result)?;
        result.transaction.autoremoved = autoremoved.into_iter().collect();
        Ok(result)
    }

    /// 构建卸载结果
    fn build_remove_result(&self, solver_result: &SolverResult) -> Result<RemoveResult> {
        let problems: Vec<String> = solver_result
            .problems
            .iter()
            .map(|p| p.description.clone())
            .collect();

        Ok(RemoveResult {
            success: solver_result.success,
            transaction: solver_result.transaction.clone(),
            skipped: Vec::new(),
            problems,
        })
    }

    /// 执行级联卸载
    /// 分析依赖图，找出不再被任何包依赖的包
    pub fn execute_cascade(&self, specs: &[RemoveSpec]) -> Result<CascadeResult> {
        // 收集所有需要删除的包及其依赖
        let mut to_remove: HashSet<String> = HashSet::new();
        let mut to_keep: HashSet<String> = HashSet::new();
        let mut processed: HashSet<String> = HashSet::new();

        // 1. 首先添加用户明确要求删除的包
        let user_packages: Vec<String> = specs.iter().map(|s| s.package.clone()).collect();
        for pkg in &user_packages {
            to_remove.insert(pkg.clone());
        }

        // 2. 递归收集所有依赖
        for pkg in &user_packages {
            self.collect_dependencies(pkg, &mut to_remove, &processed)?;
        }

        // 3. 检查每个要删除的包，找出哪些依赖也需要删除
        //    以及哪些是被其他包依赖的
        let mut final_remove: Vec<String> = Vec::new();
        let mut final_keep: Vec<String> = Vec::new();

        // 构建依赖图：包名 -> 依赖它的包列表
        let mut reverse_deps: HashMap<String, Vec<String>> = HashMap::new();

        // 收集所有已安装包的反向依赖
        for solvable in self.solver.installed.all() {
            for req in &solvable.requires {
                reverse_deps
                    .entry(req.name.clone())
                    .or_default()
                    .push(solvable.nevra.name.clone());
            }
        }

        // 4. 对每个要删除的包，分析是否应该删除
        for pkg_name in &to_remove {
            if let Some(deps) = reverse_deps.get(pkg_name) {
                // 检查依赖这个包的包是否也要被删除
                let kept_by: Vec<String> = deps
                    .iter()
                    .filter(|d| !to_remove.contains(*d))
                    .cloned()
                    .collect();

                if kept_by.is_empty() {
                    // 没有被保留的包，可以安全删除
                    final_remove.push(pkg_name.clone());
                } else {
                    // 有其他包依赖它，保留它
                    final_keep.push(pkg_name.clone());
                }
            } else {
                // 没有反向依赖，可以删除
                final_remove.push(pkg_name.clone());
            }
        }

        Ok(CascadeResult {
            to_remove: final_remove,
            to_keep: final_keep,
        })
    }

    /// 递归收集包的依赖
    fn collect_dependencies(
        &self,
        package: &str,
        to_remove: &mut HashSet<String>,
        processed: &HashSet<String>,
    ) -> Result<()> {
        if processed.contains(package) {
            return Ok(());
        }

        // 查找这个包
        if let Some(solvable) = self.find_installed(package) {
            // 添加到这个包的所有依赖
            for req in &solvable.requires {
                if !to_remove.contains(&req.name) {
                    to_remove.insert(req.name.clone());
                    // 递归处理依赖的依赖
                    let mut new_processed = processed.clone();
                    new_processed.insert(package.to_string());
                    self.collect_dependencies(&req.name, to_remove, &new_processed)?;
                }
            }
        }

        Ok(())
    }

    /// 查找已安装的包
    pub fn find_installed(&self, name: &str) -> Option<&Solvable> {
        // 先按名称精确查找
        let exact = self.solver.installed.find_by_name(name);
        if !exact.is_empty() {
            return Some(exact[0]);
        }

        // 再按 provides 查找
        for solvable in self.solver.installed.all() {
            for provide in &solvable.provides {
                if provide.name == name {
                    return Some(solvable);
                }
            }
        }

        None
    }

    /// 解析卸载规格
    pub fn parse_spec(spec: &str) -> RemoveSpec {
        RemoveSpec::new(spec)
    }

    /// 批量解析卸载规格
    pub fn parse_specs(specs: &[String]) -> Vec<RemoveSpec> {
        specs.iter().map(|s| Self::parse_spec(s)).collect()
    }

    /// 查找所有可自动移除的叶子包（不被任何其他包依赖的包）
    /// 排除被标记为用户安装的包
    pub fn find_autoremovable(&self) -> Vec<String> {
        let mut reverse_deps: HashMap<String, Vec<String>> = HashMap::new();

        // 构建反向依赖图：包名 -> 依赖它的包列表
        for solvable in self.solver.installed.all() {
            for req in &solvable.requires {
                reverse_deps
                    .entry(req.name.clone())
                    .or_default()
                    .push(solvable.nevra.name.clone());
            }
        }

        // 找出叶子包：未被任何其他包依赖的包，且 reason 记录为 dependency
        //
        // 保守默认：reason 记录只覆盖 cu-dnf 自己安装的包，其它工具/镜像预装
        // 的包没有记录——若沿用旧的「不在 user 集合即可清理」口径，会把全系统
        // 绝大多数包算成可清理（复测时曾报 18224 个）。无记录的包一律视为
        // 用户安装，只有明确记录为 dependency 的包才进入候选。
        let mut autoremovable: Vec<String> = Vec::new();
        for solvable in self.solver.installed.all() {
            // 保守门卫：无 reason 记录（或记录为 user）的包不清理
            if !self.dependency_packages.contains(&solvable.nevra.name) {
                continue;
            }
            // 双保险：即使被标记为 dependency 后又 mark --install，也不清理
            if self.user_installed_packages.contains(&solvable.nevra.name) {
                continue;
            }
            let deps = reverse_deps.get(&solvable.nevra.name);
            if deps.is_none() || deps.unwrap().is_empty() {
                autoremovable.push(solvable.nevra.name.clone());
            }
        }

        autoremovable.sort();
        autoremovable
    }

    /// 找出删除 `removed` 这批包之后不再被任何包需要的依赖（级联清理）
    ///
    /// 对齐 dnf 的 `clean_requirements_on_remove`（`remove --autoremove`）：
    /// 1. 只把被删除包的**依赖闭包**作为候选 —— 只有这些包才可能因为本次删除
    ///    变成无用依赖，避免把系统里本来就孤立存在的包一并删掉；
    /// 2. 在「剩余已安装包」上反复挑出没有任何包依赖它、且未被标记为用户安装的
    ///    候选，挑出的包继续参与下一轮，直到不再产生新的候选（级联）。
    pub fn find_unneeded_after(&self, removed: &HashSet<String>) -> Vec<String> {
        let mut gone: HashSet<String> = removed.iter().cloned().collect();

        // 1. 依赖闭包：从被删除的包出发按 requires 逐层展开
        let mut candidates: Vec<String> = Vec::new();
        let mut queue: VecDeque<String> = removed.iter().cloned().collect();
        let mut seen: HashSet<String> = removed.iter().cloned().collect();

        while let Some(name) = queue.pop_front() {
            let Some(solvable) = self.find_installed(&name) else {
                continue;
            };
            for req in &solvable.requires {
                if gone.contains(&req.name) || !seen.insert(req.name.clone()) {
                    continue;
                }
                // 只在确实被安装（而非仅被 provides 匹配）时才纳入候选
                if self.solver.installed.find_by_name(&req.name).is_empty() {
                    continue;
                }
                candidates.push(req.name.clone());
                queue.push_back(req.name.clone());
            }
        }

        if candidates.is_empty() {
            return Vec::new();
        }

        // 2. 级联清理：反复挑出不再被任何剩余包依赖的候选
        let mut unneeded: Vec<String> = Vec::new();
        loop {
            // 反向依赖图（只在「仍然保留」的包之间构建）
            let mut reverse_deps: HashMap<String, Vec<String>> = HashMap::new();
            for solvable in self.solver.installed.all() {
                if gone.contains(&solvable.nevra.name) {
                    continue;
                }
                for req in &solvable.requires {
                    if gone.contains(&req.name) {
                        continue;
                    }
                    reverse_deps
                        .entry(req.name.clone())
                        .or_default()
                        .push(solvable.nevra.name.clone());
                }
            }

            let mut newly: Vec<String> = Vec::new();
            for name in &candidates {
                // 保守默认：级联清理同样只动 reason 记录为 dependency 的包
                if gone.contains(name)
                    || self.user_installed_packages.contains(name)
                    || !self.dependency_packages.contains(name)
                {
                    continue;
                }
                let deps = reverse_deps.get(name);
                if deps.map_or(true, |d| d.is_empty()) {
                    newly.push(name.clone());
                }
            }

            if newly.is_empty() {
                break;
            }

            newly.sort();
            for name in &newly {
                gone.insert(name.clone());
            }
            unneeded.extend(newly);
        }

        unneeded
    }

    /// 执行自动移除操作
    pub fn autoremove(&self) -> Result<RemoveResult> {
        let packages = self.find_autoremovable();

        if packages.is_empty() {
            return Ok(RemoveResult {
                success: true,
                transaction: Transaction::new(),
                skipped: Vec::new(),
                problems: Vec::new(),
            });
        }

        let specs: Vec<RemoveSpec> = packages
            .iter()
            .map(|p| RemoveSpec::new(p))
            .collect();

        self.execute(&specs)
    }
}

/// 级联卸载结果
#[derive(Debug, Clone)]
pub struct CascadeResult {
    /// 要删除的包列表
    pub to_remove: Vec<String>,
    /// 要保留的包列表
    pub to_keep: Vec<String>,
}

impl CascadeResult {
    /// 获取要删除的包数量
    pub fn remove_count(&self) -> usize {
        self.to_remove.len()
    }

    /// 获取要保留的包数量
    pub fn keep_count(&self) -> usize {
        self.to_keep.len()
    }

    /// 是否为空
    pub fn is_empty(&self) -> bool {
        self.to_remove.is_empty()
    }
}

/// 卸载结果
#[derive(Debug, Clone)]
pub struct RemoveResult {
    /// 是否成功
    pub success: bool,
    /// 事务
    pub transaction: Transaction,
    /// 跳过的包列表
    pub skipped: Vec<String>,
    /// 问题列表
    pub problems: Vec<String>,
}

impl RemoveResult {
    /// 获取删除计数
    pub fn remove_count(&self) -> usize {
        self.transaction.remove_count
    }

    /// 摘要
    pub fn summary(&self) -> String {
        if self.success {
            format!(
                "Remove complete!\n\
                 Transaction Summary:\n\
                 Remove:   {}",
                self.remove_count()
            )
        } else {
            format!(
                "Remove failed!\n\
                 Problems: {}",
                self.problems.len()
            )
        }
    }
}

/// 创建简单的卸载结果用于测试
#[cfg(test)]
impl RemoveResult {
    pub fn test_success() -> Self {
        Self {
            success: true,
            transaction: Transaction::new(),
            skipped: Vec::new(),
            problems: Vec::new(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::package::{DepFlags, Dependency, Nevra};

    #[test]
    fn test_remove_spec_new() {
        let spec = RemoveSpec::new("vim");
        assert_eq!(spec.package, "vim");
        assert!(!spec.cascade);
        assert!(!spec.noautoremove);
        assert!(!spec.nodeps);
        assert!(!spec.noeps);
    }

    #[test]
    fn test_remove_spec_with_options() {
        let spec = RemoveSpec::new("vim")
            .with_cascade(true)
            .with_noautoremove(true)
            .with_nodeps(true);

        assert!(spec.cascade);
        assert!(spec.noautoremove);
        assert!(spec.nodeps);
    }

    #[test]
    fn test_remove_options_default() {
        let options = RemoveOptions::default();
        assert!(!options.autoremove);
        assert!(options.allow_protected);
        assert!(!options.nodeps);
        assert!(!options.noeps);
        assert!(!options.cascade);
    }

    #[test]
    fn test_remove_action_new() {
        let action = RemoveAction::new(RemoveOptions::default());
        assert!(action.options.autoremove == false);
    }

    #[test]
    fn test_remove_action_parse_spec() {
        let spec = RemoveAction::parse_spec("vim");
        assert_eq!(spec.package, "vim");
    }

    #[test]
    fn test_remove_action_parse_specs() {
        let specs = vec!["vim".to_string(), "bash".to_string()];
        let parsed = RemoveAction::parse_specs(&specs);
        assert_eq!(parsed.len(), 2);
    }

    #[test]
    fn test_cascade_result() {
        let result = CascadeResult {
            to_remove: vec!["pkg1".to_string(), "pkg2".to_string()],
            to_keep: vec!["pkg3".to_string()],
        };

        assert_eq!(result.remove_count(), 2);
        assert_eq!(result.keep_count(), 1);
        assert!(!result.is_empty());
    }

    #[test]
    fn test_remove_result() {
        let result = RemoveResult::test_success();
        assert!(result.success);
        assert_eq!(result.remove_count(), 0);
    }

    // ========== 卸载测试：正常卸载 ==========

    #[test]
    fn test_remove_spec_with_nodeps() {
        let spec = RemoveSpec::new("vim").with_nodeps(true);
        assert!(spec.nodeps);
    }

    #[test]
    fn test_remove_spec_with_noeps() {
        let spec = RemoveSpec::new("vim").with_noeps(true);
        assert!(spec.noeps);
    }

    #[test]
    fn test_remove_spec_multiple_packages() {
        let specs =
            RemoveAction::parse_specs(&["vim".to_string(), "bash".to_string(), "gcc".to_string()]);
        assert_eq!(specs.len(), 3);
        assert_eq!(specs[0].package, "vim");
        assert_eq!(specs[1].package, "bash");
        assert_eq!(specs[2].package, "gcc");
    }

    // ========== 卸载测试：级联卸载 ==========

    #[test]
    fn test_remove_spec_cascade() {
        let spec = RemoveSpec::new("vim").with_cascade(true);
        assert!(spec.cascade);
    }

    #[test]
    fn test_remove_spec_no_autoremove() {
        let spec = RemoveSpec::new("vim").with_noautoremove(true);
        assert!(spec.noautoremove);
    }

    #[test]
    fn test_cascade_result_empty() {
        let result = CascadeResult {
            to_remove: vec![],
            to_keep: vec![],
        };
        assert!(result.is_empty());
    }

    #[test]
    fn test_cascade_result_all_kept() {
        let result = CascadeResult {
            to_remove: vec![],
            to_keep: vec!["pkg1".to_string(), "pkg2".to_string()],
        };
        assert_eq!(result.remove_count(), 0);
        assert_eq!(result.keep_count(), 2);
    }

    // ========== 卸载测试：保护依赖 ==========

    #[test]
    fn test_remove_options_allow_protected() {
        let mut options = RemoveOptions::default();
        options.allow_protected = false;
        assert!(!options.allow_protected);
    }

    #[test]
    fn test_remove_options_autoremove() {
        let mut options = RemoveOptions::default();
        options.autoremove = true;
        assert!(options.autoremove);
    }

    #[test]
    fn test_remove_options_nodeps() {
        let mut options = RemoveOptions::default();
        options.nodeps = true;
        assert!(options.nodeps);
    }

    // ========== 卸载测试：强制卸载 ==========

    #[test]
    fn test_remove_options_cascade() {
        let mut options = RemoveOptions::default();
        options.cascade = true;
        assert!(options.cascade);
    }

    #[test]
    fn test_remove_options_noeps() {
        let mut options = RemoveOptions::default();
        options.noeps = true;
        assert!(options.noeps);
    }

    #[test]
    fn test_remove_result_with_problems() {
        let result = RemoveResult {
            success: false,
            transaction: Transaction::new(),
            skipped: vec!["pkg1".to_string()],
            problems: vec!["Cannot remove protected package".to_string()],
        };
        assert!(!result.success);
        assert_eq!(result.problems.len(), 1);
    }

    #[test]
    fn test_remove_result_summary_failure() {
        let result = RemoveResult {
            success: false,
            transaction: Transaction::new(),
            skipped: vec![],
            problems: vec!["Error: package not found".to_string()],
        };
        let summary = result.summary();
        assert!(summary.contains("failed"));
    }

    // ========== 卸载测试：`--autoremove` 级联清理 ==========

    fn autoremove_solvable(name: &str, requires: &[&str]) -> Solvable {
        Solvable {
            id: 0,
            nevra: Nevra {
                name: name.to_string(),
                epoch: 0,
                version: "1".to_string(),
                release: "1".to_string(),
                arch: "x86_64".to_string(),
            },
            repo_id: "@System".to_string(),
            requires: requires
                .iter()
                .map(|r| Dependency {
                    name: r.to_string(),
                    flags: DepFlags::default(),
                    epoch: None,
                    version: None,
                    release: None,
                    pre: false,
                })
                .collect(),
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

    /// `packages`: `(包名, 依赖列表)`；`user_installed`: 被标记为用户安装的包；
    /// `dependency`: reason 记录为 dependency 的包（保守默认的可清理白名单）
    fn autoremove_action(
        packages: &[(&str, &[&str])],
        user_installed: &[&str],
        dependency: &[&str],
    ) -> RemoveAction {
        let options = RemoveOptions {
            autoremove: true,
            ..Default::default()
        };
        let mut action = RemoveAction::new(options);
        action.load_installed(
            packages
                .iter()
                .map(|(name, requires)| autoremove_solvable(name, requires))
                .collect(),
        );
        action.set_user_installed_packages(user_installed.iter().map(|s| s.to_string()).collect());
        action.set_dependency_packages(dependency.iter().map(|s| s.to_string()).collect());
        action
    }

    /// 删除顶层包后，它独占的整条依赖链都会被级联清理
    #[test]
    fn test_find_unneeded_after_cascades() {
        let action = autoremove_action(
            &[("app", &["libA"]), ("libA", &["libB"]), ("libB", &[])],
            &[],
            &["libA", "libB"],
        );

        let removed: HashSet<String> = ["app".to_string()].into_iter().collect();
        let unneeded = action.find_unneeded_after(&removed);

        assert_eq!(unneeded, vec!["libA".to_string(), "libB".to_string()]);
    }

    /// 其它包还在用的依赖不能被清理
    #[test]
    fn test_find_unneeded_after_keeps_shared_dependency() {
        let action = autoremove_action(
            &[("app1", &["libX"]), ("app2", &["libX"]), ("libX", &[])],
            &[],
            &["libX"],
        );

        let removed: HashSet<String> = ["app1".to_string()].into_iter().collect();
        let unneeded = action.find_unneeded_after(&removed);

        assert!(unneeded.is_empty());
    }

    /// 被标记为用户安装的包不会被级联清理（对应 dnf `reason=user`）
    #[test]
    fn test_find_unneeded_after_protects_user_installed() {
        let action = autoremove_action(&[("app", &["libA"]), ("libA", &[])], &["libA"], &["libA"]);

        let removed: HashSet<String> = ["app".to_string()].into_iter().collect();
        let unneeded = action.find_unneeded_after(&removed);

        assert!(unneeded.is_empty());
    }

    /// 不在被删除包依赖闭包里的孤立包不会被顺手清理
    #[test]
    fn test_find_unneeded_after_limited_to_closure() {
        let action = autoremove_action(&[("app", &[]), ("orphan", &[])], &[], &[]);

        let removed: HashSet<String> = ["app".to_string()].into_iter().collect();
        let unneeded = action.find_unneeded_after(&removed);

        assert!(unneeded.is_empty());
    }

    /// `remove --autoremove` 把级联清理出来的包放进同一事务，并标记为 autoremoved
    #[test]
    fn test_remove_execute_with_autoremove() {
        let action = autoremove_action(
            &[("app", &["libA"]), ("libA", &["libB"]), ("libB", &[])],
            &[],
            &["libA", "libB"],
        );

        let specs = RemoveAction::parse_specs(&["app".to_string()]);
        let result = action.execute(&specs).unwrap();

        let names: Vec<String> = result
            .transaction
            .items
            .iter()
            .map(|i| i.nevra.name.clone())
            .collect();
        assert_eq!(names.len(), 3);
        assert_eq!(result.remove_count(), 3);
        // 用户显式指定的包不在 autoremoved 集合里，级联清理的两个依赖在里面
        assert_eq!(
            result.transaction.autoremoved,
            ["libA".to_string(), "libB".to_string()]
                .into_iter()
                .collect()
        );
    }

    /// 不带 `--autoremove` 时只删除显式指定的包
    #[test]
    fn test_remove_execute_without_autoremove() {
        let options = RemoveOptions::default();
        let mut action = RemoveAction::new(options);
        action.load_installed(vec![
            autoremove_solvable("app", &["libA"]),
            autoremove_solvable("libA", &[]),
        ]);

        let specs = RemoveAction::parse_specs(&["app".to_string()]);
        let result = action.execute(&specs).unwrap();

        assert_eq!(result.remove_count(), 1);
        assert!(result.transaction.autoremoved.is_empty());
    }

    /// 保守默认：叶子包但没有 reason=dependency 记录 → 不进入自动清理
    #[test]
    fn test_find_autoremovable_conservative_untracked() {
        let action = autoremove_action(&[("app", &[]), ("untracked", &[])], &[], &[]);

        // 两个包都是叶子，但都无 dependency 记录 → 保守默认下一个都不清
        assert!(action.find_autoremovable().is_empty());
    }

    /// 保守默认：记录为 dependency 的叶子包进入候选；user 记录的即使误在
    /// dependency 集合里也被 user 双保险挡住
    #[test]
    fn test_find_autoremovable_conservative_dependency() {
        let action = autoremove_action(
            &[("tracked-dep", &[]), ("marked-user", &[])],
            &["marked-user"],
            &["tracked-dep", "marked-user"],
        );

        assert_eq!(action.find_autoremovable(), vec!["tracked-dep".to_string()]);
    }

    /// 兜底护栏：计划删除数超过已安装总数一半时拒绝
    #[test]
    fn test_autoremove_guardrail_refuses_mass_removal() {
        let err = autoremove_guardrail(18224, 20000).unwrap_err();
        assert!(err.contains("Refusing to autoremove 18224 packages"));
        assert!(err.contains("91%"));
    }

    /// 兜底护栏：正常规模（少量无用依赖）放行
    #[test]
    fn test_autoremove_guardrail_allows_normal() {
        assert!(autoremove_guardrail(10, 900).is_ok());
        assert!(autoremove_guardrail(0, 900).is_ok());
        assert!(autoremove_guardrail(4, 10).is_ok()); // 40% 未过半
        // 60% 超过一半 → 拒绝
        assert!(autoremove_guardrail(6, 10).is_err());
        assert!(autoremove_guardrail(3, 5).is_err());
    }
}
