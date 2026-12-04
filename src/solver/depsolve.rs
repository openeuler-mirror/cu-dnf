//! 依赖求解主逻辑

use super::{Solvable, SolvableSet, SolverPolicy, Transaction, TransactionAction};
use crate::config::Config;
use crate::error::{CuDnfError, Result};
use crate::package::{DepFlags, Dependency, Nevra};
use crate::solver::{Problem, ProblemSeverity};
use std::collections::{HashMap, HashSet};

/// 求解任务
#[derive(Debug, Clone)]
pub struct SolveJob {
    /// 要安装的包
    pub install: Vec<String>,
    /// 要安装的本地 RPM 包名（`install ./x.rpm` / `--local`）
    ///
    /// 这些包来自 `@commandline` 仓库，求解时优先选用带本地文件路径的候选，
    /// 与 dnf 用 `sack.add_cmdline_package()` 后再标记安装的行为一致。
    pub install_local: Vec<String>,
    /// 要删除的包
    pub remove: Vec<String>,
    /// 要更新的包
    pub update: Vec<String>,
    /// 要降级的包
    pub downgrade: Vec<String>,
    /// 降级目标版本（`dnf downgrade pkg-1.0`）：包名 -> `version[-release]`
    ///
    /// 留空表示降到「低于已安装版本的最高版本」，即 dnf 默认的降一级。
    pub downgrade_targets: HashMap<String, String>,
    /// 要重装的包
    pub reinstall: Vec<String>,
    /// 要发行版同步的包
    pub distrosync: Vec<String>,
    /// 是否允许降级
    pub allow_downgrade: bool,
    /// 是否允许删除核心包
    pub allow_protected: bool,
    /// 跳过破坏的包
    pub skip_broken: bool,
    /// 是否允许删除包来解决冲突（`--allowerasing`，T-22）
    ///
    /// 为假时，被冲突挡住的安装直接报 problem，与 dnf 不带该选项的行为一致。
    pub allow_erasing: bool,
    /// 是否检查 `Conflicts:` 关系（T-22）
    ///
    /// 只有「已安装包来自 rpmdb」的命令（如 `install`）才能开：update/upgrade
    /// 目前把仓库包同时当作已安装包加载，开启会误判出大量冲突。
    pub check_conflicts: bool,
}

impl Default for SolveJob {
    fn default() -> Self {
        Self {
            install: Vec::new(),
            install_local: Vec::new(),
            remove: Vec::new(),
            update: Vec::new(),
            downgrade: Vec::new(),
            downgrade_targets: HashMap::new(),
            reinstall: Vec::new(),
            distrosync: Vec::new(),
            allow_downgrade: false,
            allow_protected: true,
            skip_broken: false,
            allow_erasing: false,
            check_conflicts: false,
        }
    }
}

/// 求解结果
#[derive(Debug, Clone)]
pub struct SolverResult {
    /// 事务
    pub transaction: Transaction,
    /// 问题列表
    pub problems: Vec<Problem>,
    /// 是否成功
    pub success: bool,
}

/// 求解器配置
#[derive(Debug, Clone)]
pub struct SolverConfig {
    /// 求解策略
    pub policy: SolverPolicy,
    /// 是否安装建议的依赖
    pub install_recommends: bool,
    /// 是否安装弱依赖
    pub install_weak_deps: bool,
    /// 最大求解步数 (防止无限循环)
    pub max_steps: u32,
    /// 是否允许删除保护包
    pub allow_protected: bool,
    /// 是否输出求解器调试信息
    pub debug_solver: bool,
}

impl Default for SolverConfig {
    fn default() -> Self {
        Self {
            policy: SolverPolicy::Best,
            install_recommends: true,
            install_weak_deps: false,
            max_steps: 10000,
            allow_protected: true,
            debug_solver: false,
        }
    }
}

/// 依赖求解器
pub struct DependencySolver {
    config: SolverConfig,
    pub(crate) installed: SolvableSet,
    pub(crate) available: SolvableSet,
}

impl DependencySolver {
    /// 创建新的求解器
    pub fn new(config: SolverConfig) -> Self {
        Self {
            config,
            installed: SolvableSet::new(),
            available: SolvableSet::new(),
        }
    }

    /// 从配置创建求解器 (已废弃，请使用 new)
    #[deprecated(since = "0.1.0", note = "Use DependencySolver::new instead")]
    pub fn from_config(_config: &crate::config::Config, solver_config: SolverConfig) -> Self {
        Self {
            config: solver_config,
            installed: SolvableSet::new(),
            available: SolvableSet::new(),
        }
    }

    /// 设置求解策略（T-22：`--best` / `--nobest`）
    ///
    /// 与 dnf 一致：默认取最佳候选，`--nobest` 时不再要求「必须是最高版本」。
    pub fn set_policy(&mut self, policy: SolverPolicy) {
        self.config.policy = policy;
    }

    /// 加载已安装包
    pub fn load_installed(&mut self, solvables: Vec<Solvable>) {
        self.installed = SolvableSet::new();
        for mut s in solvables {
            s.installed = true;
            self.installed.add(s);
        }
    }

    /// 加载可用包
    pub fn load_available(&mut self, solvables: Vec<Solvable>) {
        self.available = SolvableSet::new();
        for s in solvables {
            self.available.add(s);
        }
    }

    /// 求解依赖
    pub fn solve(&self, job: &SolveJob) -> Result<SolverResult> {
        // 构建问题图
        let mut problem_graph = ProblemGraph::new();

        // 添加安装请求
        for name in &job.install {
            problem_graph.add_install(name.clone());
        }

        // 添加本地 RPM 安装请求（`install ./x.rpm` / `--local`）
        for name in &job.install_local {
            problem_graph.add_install_local(name.clone());
        }

        // 添加删除请求
        for name in &job.remove {
            problem_graph.add_remove(name.clone());
        }

        // 添加更新请求
        for name in &job.update {
            problem_graph.add_update(name.clone());
        }

        // 添加降级请求
        for name in &job.downgrade {
            problem_graph.add_downgrade(name.clone());
        }
        problem_graph.downgrade_targets = job.downgrade_targets.clone();

        // 添加重装请求
        for name in &job.reinstall {
            problem_graph.add_reinstall(name.clone());
        }

        // 添加发行版同步请求
        for name in &job.distrosync {
            problem_graph.add_distrosync(name.clone());
        }

        // 求解
        let mut transaction = self.resolve_dependencies(&problem_graph)?;
        // 去重：同一个包可能通过不同依赖链被多次加入事务
        transaction.deduplicate();

        // `Conflicts:` 检查与 `--allowerasing` 处理（T-22）
        let problems = if job.check_conflicts {
            self.resolve_conflicts(&mut transaction, job.allow_erasing)
        } else {
            Vec::new()
        };

        // 记录用户显式请求的包名，用于输出时区分用户请求与依赖
        transaction.user_requested = problem_graph
            .required
            .iter()
            .chain(&problem_graph.reinstall)
            .chain(&problem_graph.distrosync)
            .cloned()
            .collect();

        let result = SolverResult {
            transaction,
            success: problems.is_empty(),
            problems,
        };

        // 调试输出
        if self.config.debug_solver {
            self.debug_dump(job, &result);
        }

        Ok(result)
    }

    /// 输出求解器调试信息
    fn debug_dump(&self, job: &SolveJob, result: &SolverResult) {
        eprintln!("\n=== Debug Solver Output ===");

        // 求解器配置
        eprintln!("\nSolver Configuration:");
        eprintln!("  policy: {:?}", self.config.policy);
        eprintln!("  install_recommends: {}", self.config.install_recommends);
        eprintln!("  install_weak_deps: {}", self.config.install_weak_deps);
        eprintln!("  max_steps: {}", self.config.max_steps);
        eprintln!("  allow_protected: {}", self.config.allow_protected);

        // 已加载数据
        eprintln!("\nLoaded Data:");
        eprintln!("  installed packages: {}", self.installed.all().len());
        eprintln!("  available packages: {}", self.available.all().len());

        // Job 详情
        eprintln!("\nJob:");
        if !job.install.is_empty() {
            eprintln!("  install: [{}]", job.install.join(", "));
        }
        if !job.remove.is_empty() {
            eprintln!("  remove: [{}]", job.remove.join(", "));
        }
        if !job.update.is_empty() {
            eprintln!("  update: [{}]", job.update.join(", "));
        }
        if !job.downgrade.is_empty() {
            eprintln!("  downgrade: [{}]", job.downgrade.join(", "));
        }
        if !job.reinstall.is_empty() {
            eprintln!("  reinstall: [{}]", job.reinstall.join(", "));
        }
        if !job.distrosync.is_empty() {
            eprintln!("  distrosync: [{}]", job.distrosync.join(", "));
        }
        if job.allow_downgrade {
            eprintln!("  allow_downgrade: true");
        }
        if job.allow_protected {
            eprintln!("  allow_protected: true");
        }
        if job.skip_broken {
            eprintln!("  skip_broken: true");
        }

        // 结果事务详情
        eprintln!("\nResulting Transaction:");
        let t = &result.transaction;
        if t.install_count > 0 {
            eprintln!("  Install:   {} package(s)", t.install_count);
        }
        if t.remove_count > 0 {
            eprintln!("  Remove:    {} package(s)", t.remove_count);
        }
        if t.upgrade_count > 0 {
            eprintln!("  Upgrade:   {} package(s)", t.upgrade_count);
        }
        if t.downgrade_count > 0 {
            eprintln!("  Downgrade: {} package(s)", t.downgrade_count);
        }
        if t.reinstall_count > 0 {
            eprintln!("  Reinstall: {} package(s)", t.reinstall_count);
        }
        if t.distrosync_count > 0 {
            eprintln!("  DistroSync: {} package(s)", t.distrosync_count);
        }

        // 事务项详情
        if !t.items.is_empty() {
            eprintln!("\nTransaction Items:");
            for item in &t.items {
                eprintln!(
                    "  {:12} {} (repo: {}) [{}]",
                    format!("{:?}:", item.action).to_lowercase(),
                    item.nevra,
                    item.repo_id,
                    item.reason,
                );
            }
        }

        // 问题列表
        if !result.problems.is_empty() {
            eprintln!("\nProblems:");
            for p in &result.problems {
                eprintln!("  - {}", p.description);
            }
        } else {
            eprintln!("\nProblems: none");
        }

        eprintln!("=============================\n");
    }

    /// 解析依赖
    fn resolve_dependencies(&self, graph: &ProblemGraph) -> Result<Transaction> {
        let mut transaction = Transaction::new();
        let mut resolved = std::collections::HashSet::new();
        let mut queue: Vec<String> = graph.required.clone();

        // 降级包集合
        let downgrade_set: std::collections::HashSet<&str> =
            graph.downgrade.iter().map(|s| s.as_str()).collect();

        // 重装包集合
        let reinstall_set: std::collections::HashSet<&str> =
            graph.reinstall.iter().map(|s| s.as_str()).collect();

        // 发行版同步包集合
        let distrosync_set: std::collections::HashSet<&str> =
            graph.distrosync.iter().map(|s| s.as_str()).collect();

        // 命令行 RPM 文件包集合（`install ./x.rpm`）：命中时强制使用本地文件对应的候选
        let local_set: std::collections::HashSet<&str> =
            graph.local.iter().map(|s| s.as_str()).collect();

        // 用户显式请求的包集合（required + reinstall + distrosync）
        // 用于区分：用户请求的包允许升级，依赖包如果已安装则跳过
        let user_requested: std::collections::HashSet<&str> = {
            let mut s: std::collections::HashSet<&str> = graph.required.iter().map(|s| s.as_str()).collect();
            for name in &graph.reinstall { s.insert(name.as_str()); }
            for name in &graph.distrosync { s.insert(name.as_str()); }
            // update/upgrade 请求的包允许"已安装 → 仓库更高版本"的升级
            for name in &graph.update { s.insert(name.as_str()); }
            s
        };

        // 将降级包加入队列（如果不在 required 中）
        for name in &graph.downgrade {
            if !queue.contains(name) {
                queue.push(name.clone());
            }
        }

        // 将重装包加入队列（如果不在 required 中）
        for name in &graph.reinstall {
            if !queue.contains(name) {
                queue.push(name.clone());
            }
        }

        // 将发行版同步包加入队列（如果不在 required 中）
        for name in &graph.distrosync {
            if !queue.contains(name) {
                queue.push(name.clone());
            }
        }

        // 将更新包加入队列（如果不在 required 中）
        //
        // 复测修复：graph.update 此前从未入队，update/upgrade 的更新请求
        // 根本不会被求解——`update sqlite` 静默输出 Nothing to do、
        // `upgrade` 只剩 obsoletes 移除项而没有升级项
        for name in &graph.update {
            if !queue.contains(name) {
                queue.push(name.clone());
            }
        }

        // BFS 解析依赖
        let mut steps = 0;
        while let Some(name) = queue.pop() {
            steps += 1;
            if steps > self.config.max_steps {
                return Err(CuDnfError::DependencyError(
                    "Max resolution steps exceeded".to_string(),
                ));
            }

            if resolved.contains(&name) {
                continue;
            }

            // rpm 自身提供的伪依赖（`rpmlib(...)`、自依赖 `config(<pkg>)`、
            // 布尔依赖 `(a and b)`）没有对应的包，dnf 由 libsolv 内部满足，
            // 仓库里查不到，跳过而不是报「找不到包」
            if Self::is_synthetic_requirement(&name) {
                continue;
            }

            // 查找满足的包
            //
            // 降级与 dnf `query.downgrades()` 同口径：候选只取仓库里版本低于已安装
            // 版本的包；指定目标版本时（`downgrade pkg-1.0`）再按该 EVR 过滤。
            // 其余场景沿用 find_satisfying_package（已安装优先）。
            let is_downgrade = downgrade_set.contains(name.as_str());
            let is_distrosync = distrosync_set.contains(name.as_str());
            let candidates = if is_downgrade {
                self.find_downgrade_candidates(
                    &name,
                    graph.downgrade_targets.get(name.as_str()).map(String::as_str),
                )
            } else if is_distrosync {
                // 同步目标是**仓库版本**（复测修复）：已安装版本不参与候选。
                // 此前沿用 find_satisfying_package 的「已安装优先且仅返回已安装」，
                // distro-sync 永远只能"重装当前版本"，升级/降级方向完全失效。
                // 仓库里没有的已安装包（无法同步）按 dnf 语义静默保留
                self.available.find_by_name(&name)
            } else {
                self.find_satisfying_package(&name)?
            };

            if candidates.is_empty() {
                if is_distrosync {
                    continue;
                }
                if !graph.optional.contains(&name) {
                    return Err(CuDnfError::PackageNotFound(name));
                }
                continue;
            }

            // 选择最佳候选
            let is_reinstall = reinstall_set.contains(name.as_str());
            let is_user_requested = user_requested.contains(name.as_str());
            let best = if is_downgrade {
                self.select_downgrade_candidate(&candidates)?
            } else if is_reinstall {
                self.select_reinstall_candidate(&candidates)?
            } else if is_distrosync {
                self.select_distrosync_candidate(&candidates)?
            } else {
                self.select_best_candidate(&candidates)?
            };

            // 命令行 RPM 文件优先：仓库里同名的其它版本不参与竞争，
            // 否则 `install ./x.rpm` 可能装到仓库里的另一个版本
            let best = if local_set.contains(name.as_str()) {
                candidates
                    .iter()
                    .find(|c| c.local_path.is_some())
                    .copied()
                    .unwrap_or(best)
            } else {
                best
            };
            resolved.insert(name.clone());

            // 添加到事务
            if is_downgrade {
                if let Some(installed_pkg) = self.find_installed(&name) {
                    transaction
                        .add_downgrade(installed_pkg.clone(), best.clone());
                }
            } else if is_reinstall {
                if let Some(installed_pkg) = self.find_installed(&name) {
                    transaction
                        .add_reinstall(installed_pkg.clone(), best.clone());
                }
            } else if is_distrosync {
                if let Some(installed_pkg) = self.find_installed(&name) {
                    transaction
                        .add_distrosync(installed_pkg.clone(), best.clone());
                } else {
                    // 包未安装，则安装仓库中的最佳版本
                    transaction.add_install(best.clone());
                }
            } else if best.installed && !is_user_requested {
                // 依赖已被已安装包满足 → 跳过，不升级，不解析子依赖
                // dnf 行为：依赖如果已由已安装包提供，不会触发仓库版本升级
                continue;
            } else if !best.installed {
                // 候选来自可用仓库，但需要检查是否已安装旧版本
                if let Some(installed_pkg) = self.find_installed(&best.nevra.name) {
                    // 已安装旧版本 -> 升级（仅当用户显式请求或名称匹配时）
                    if is_user_requested {
                        transaction.add_upgrade(installed_pkg.clone(), best.clone());
                    } else {
                        // 依赖解析：已安装版本可能不满足新版依赖，但当前已安装
                        // 跳过，不触发升级
                        continue;
                    }
                } else {
                    transaction.add_install(best.clone());
                }
            } else {
                // 包已安装，检查仓库中是否有更高版本（仅用户请求的包才升级）
                if is_user_requested {
                    let available = self.available.find_by_name(&name);
                    if let Some(repo_best) = available
                        .iter()
                        .max_by(|a, b| a.nevra.compare(&b.nevra))
                        .copied()
                    {
                        if repo_best.nevra.compare(&best.nevra) == std::cmp::Ordering::Greater {
                            transaction.add_upgrade(best.clone(), repo_best.clone());
                            // 使用新版本的依赖继续解析
                            for dep in &repo_best.requires {
                                if !resolved.contains(&dep.name) {
                                    queue.push(dep.name.clone());
                                }
                            }

                            // 扫描同版本已安装包，一起升级（处理同源 rpm 子包）
                            let old_evr = (
                                best.nevra.epoch,
                                best.nevra.version.clone(),
                                best.nevra.release.clone(),
                            );
                            for installed_pkg in self.installed.all() {
                                let pkg_name = &installed_pkg.nevra.name;
                                if pkg_name == &name || resolved.contains(pkg_name) {
                                    continue;
                                }
                                let pkg_evr = (
                                    installed_pkg.nevra.epoch,
                                    installed_pkg.nevra.version.clone(),
                                    installed_pkg.nevra.release.clone(),
                                );
                                if pkg_evr == old_evr {
                                    // 同版本兄弟包，检查仓库是否有更高版本
                                    if let Some(pkg_repo_best) = self
                                        .available
                                        .find_by_name(pkg_name)
                                        .iter()
                                        .max_by(|a, b| a.nevra.compare(&b.nevra))
                                        .copied()
                                    {
                                        if pkg_repo_best.nevra.compare(&installed_pkg.nevra)
                                            == std::cmp::Ordering::Greater
                                        {
                                            queue.push(pkg_name.clone());
                                        }
                                    }
                                }
                            }
                            continue;
                        }
                    }
                }
                // 已安装版本 >= 仓库版本，或非用户请求包 → 跳过
                continue;
            }

            // 收集该包的依赖继续解析
            for dep in &best.requires {
                if !resolved.contains(&dep.name) {
                    queue.push(dep.name.clone());
                }
            }
        }

        // 处理删除
        for name in &graph.remove {
            if let Some(installed) = self.find_installed(name) {
                transaction.add_remove(installed.clone());
            }
        }

        Ok(transaction)
    }

    /// 冲突检查与 `--allowerasing` 处理（T-22）
    ///
    /// 逐个比对「事务执行完会同时存在」的包之间的 `Conflicts:` 关系：
    /// - 冲突涉及已安装包且 `allow_erasing` 为真 → 把该包作为 Remove 项加入事务，
    ///   对应 dnf 的 `--allowerasing`（`dnf` 会在事务里多出 `Removing:` 分组）；
    /// - 否则记为 problem，由上层按 dnf 的口径打印
    ///   `Problem: package A conflicts with B provided by C` 并终止事务；
    /// - 冲突双方都是待安装的包时删除无意义，始终是 problem。
    fn resolve_conflicts(
        &self,
        transaction: &mut Transaction,
        allow_erasing: bool,
    ) -> Vec<Problem> {
        // 迭代上限：删掉一个冲突包可能暴露下一个冲突，但要防止死循环
        const MAX_ROUNDS: usize = 8;

        // 事务里被删除 / 被替换掉的已安装包名（升级、降级、重装都换掉旧包）
        let mut outgoing: HashSet<String> = HashSet::new();
        for item in &transaction.items {
            match item.action {
                TransactionAction::Remove
                | TransactionAction::Upgrade
                | TransactionAction::Downgrade
                | TransactionAction::Reinstall => {
                    outgoing.insert(item.nevra.name.clone());
                    if let Some(old) = &item.old_nevra {
                        outgoing.insert(old.name.clone());
                    }
                }
                _ => {}
            }
        }

        // 事务执行后会新出现在系统里的包
        let incoming: Vec<&Solvable> = transaction
            .items
            .iter()
            .filter(|i| {
                matches!(
                    i.action,
                    TransactionAction::Install
                        | TransactionAction::Upgrade
                        | TransactionAction::Downgrade
                        | TransactionAction::Reinstall
                )
            })
            .filter_map(|i| self.find_solvable(&i.nevra))
            .collect();

        // 事务执行后仍然保留在系统里的已安装包
        let mut kept: Vec<&Solvable> = self
            .installed
            .all()
            .iter()
            .filter(|s| !outgoing.contains(&s.nevra.name))
            .collect();

        let mut problems = Vec::new();

        for _ in 0..MAX_ROUNDS {
            // 参与冲突检查的候选：(是否为待安装包, 包)
            let entries: Vec<(bool, &Solvable)> = incoming
                .iter()
                .map(|s| (true, *s))
                .chain(kept.iter().map(|s| (false, *s)))
                .collect();

            let mut conflict: Option<(usize, usize, Dependency)> = None;
            'search: for (ai, (_, a)) in entries.iter().enumerate() {
                for dep in &a.conflicts {
                    for (bi, (_, b)) in entries.iter().enumerate() {
                        if ai == bi {
                            continue;
                        }
                        if Self::matches_capability(b, dep) {
                            conflict = Some((ai, bi, dep.clone()));
                            break 'search;
                        }
                    }
                }
            }

            let Some((ai, bi, dep)) = conflict else {
                break;
            };

            let (a_incoming, a) = entries[ai];
            let (b_incoming, b) = entries[bi];

            // 只有已安装包才能被删除（待安装的包是用户请求的，不能反过来删）
            let victim: Option<(bool, &Solvable)> = if !b_incoming {
                Some((false, b))
            } else if !a_incoming {
                Some((true, a))
            } else {
                None
            };

            if let Some((victim_is_a, v)) = victim {
                if allow_erasing {
                    let already_removed = transaction
                        .removes()
                        .iter()
                        .any(|i| i.nevra.name == v.nevra.name);
                    if !already_removed {
                        let other = if victim_is_a { b } else { a };
                        transaction.add_remove_with_reason(
                            v.clone(),
                            format!("Removed to resolve conflict with {}", other.nevra),
                        );
                    }
                    kept.retain(|s| s.nevra.name != v.nevra.name);
                    continue;
                }
            }

            problems.push(Problem {
                description: format!(
                    "package {} conflicts with {} provided by {}",
                    a.nevra,
                    Self::format_dependency(&dep),
                    b.nevra
                ),
                rules: Vec::new(),
                severity: ProblemSeverity::Error,
            });
            break;
        }

        problems
    }

    /// 包是否命中某个能力（包名或 provides 相同，且版本满足约束）
    ///
    /// 不能直接用 `Solvable::satisfies()`：它拿 provide 条目的 flags 与包自身
    /// 版本做「自证」，对带版本的 `Conflicts: filesystem < 3` 会一律判成命中。
    /// 这里改成用 dep 的版本约束去比对 provide（或包自身）的版本。
    fn matches_capability(pkg: &Solvable, dep: &Dependency) -> bool {
        // RPM 里包名隐含等同 provides 自身
        if pkg.nevra.name == dep.name {
            return dep.satisfies(&dep.name, Some(&pkg.nevra));
        }

        for provide in &pkg.provides {
            if provide.name != dep.name {
                continue;
            }

            // rpmdb 读出来的 provides 只带名字，此时退回包自身版本
            let provide_nevra = match &provide.version {
                Some(version) => Nevra {
                    name: dep.name.clone(),
                    epoch: provide.epoch.unwrap_or(pkg.nevra.epoch),
                    version: version.clone(),
                    release: provide.release.clone().unwrap_or_default(),
                    arch: pkg.nevra.arch.clone(),
                },
                None => pkg.nevra.clone(),
            };

            if dep.satisfies(&dep.name, Some(&provide_nevra)) {
                return true;
            }
        }

        false
    }

    /// 依赖的可读形式（带版本时输出 `name <op> version-release`）
    fn format_dependency(dep: &Dependency) -> String {
        let (Some(version), false) = (&dep.version, dep.flags.is_any()) else {
            return dep.name.clone();
        };

        let op = if dep.flags.is_less() && dep.flags.is_equal() {
            "<="
        } else if dep.flags.is_greater() && dep.flags.is_equal() {
            ">="
        } else if dep.flags.is_less() {
            "<"
        } else if dep.flags.is_greater() {
            ">"
        } else if dep.flags.is_equal() {
            "="
        } else {
            ""
        };

        match &dep.release {
            Some(release) if !release.is_empty() => {
                format!("{} {} {}-{}", dep.name, op, version, release)
            }
            _ => format!("{} {} {}", dep.name, op, version),
        }
    }

    /// 按 NEVRA 找到对应的 Solvable（先找仓库，再找已安装）
    fn find_solvable(&self, nevra: &Nevra) -> Option<&Solvable> {
        self.available
            .find_by_name(&nevra.name)
            .into_iter()
            .chain(self.installed.find_by_name(&nevra.name))
            .find(|s| {
                s.nevra.epoch == nevra.epoch
                    && s.nevra.version == nevra.version
                    && s.nevra.release == nevra.release
            })
    }

    /// 查找满足依赖的包（已安装优先，对齐 dnf 行为：依赖已满足则不再安装）
    fn find_satisfying_package(&self, name: &str) -> Result<Vec<&Solvable>> {
        // 1. 按包名精确匹配：已安装优先
        let by_name_installed = self.installed.find_by_name(name);
        if !by_name_installed.is_empty() {
            return Ok(by_name_installed);
        }
        let by_name_available = self.available.find_by_name(name);
        if !by_name_available.is_empty() {
            return Ok(by_name_available);
        }

        // 2. 通过 provides 匹配：已安装优先
        //    dnf 行为：如果已安装包提供了所需能力，则不再从仓库安装/升级
        let simple_dep = Dependency {
            name: name.to_string(),
            flags: DepFlags::default(),
            epoch: None,
            version: None,
            release: None,
            pre: false,
        };
        let provided_by_installed = self.installed.find_satisfying(&simple_dep);
        if !provided_by_installed.is_empty() {
            return Ok(provided_by_installed);
        }

        // 3. 通过 provides 在可用包中查找
        let provided_by_available = self.available.find_satisfying(&simple_dep);
        if !provided_by_available.is_empty() {
            return Ok(provided_by_available);
        }

        // 4. 兜底：遍历 available 的 provides（处理 find_satisfying 边界情况）
        for solvable in self.available.all() {
            for provide in &solvable.provides {
                if provide.name == name {
                    return Ok(vec![solvable]);
                }
            }
        }

        // 5. 文件路径依赖兜底（如 /sbin/ldconfig）
        //    RPM 通过文件列表解析文件路径依赖，非 provides。cu-dnf 通过
        //    rpm -q --whatprovides 查询哪个已安装包提供该文件。
        if name.starts_with('/') {
            if let Some(pkg_name) = query_rpm_file_provider(name) {
                let installed_candidates: Vec<&Solvable> =
                    self.installed.find_by_name(&pkg_name);
                if !installed_candidates.is_empty() {
                    return Ok(installed_candidates);
                }
            }
        }

        Ok(Vec::new())
    }

    /// 选择最佳候选
    fn select_best_candidate<'a>(&self, candidates: &[&'a Solvable]) -> Result<&'a Solvable> {
        if candidates.is_empty() {
            return Err(CuDnfError::PackageNotFound("No candidates".to_string()));
        }

        match self.config.policy {
            SolverPolicy::Best => {
                // 选择版本最高的
                let mut best = candidates[0];
                for candidate in candidates {
                    if candidate.nevra.compare(&best.nevra) == std::cmp::Ordering::Greater {
                        best = candidate;
                    }
                }
                Ok(best)
            }
            SolverPolicy::FirstMatch => Ok(candidates[0]),
            SolverPolicy::KeepInstalled => {
                // 优先选择已安装的
                for candidate in candidates {
                    if candidate.installed {
                        return Ok(candidate);
                    }
                }
                Ok(candidates[0])
            }
        }
    }

    /// 是否是求解器按包名无法解析的伪依赖
    ///
    /// `rpmlib(...)` 由 rpm 自身提供，`config(<pkg>)` 是包对自己的依赖，
    /// 布尔依赖（`(pkg-a or pkg-b)`）要先展开才能求解——都直接跳过。
    fn is_synthetic_requirement(name: &str) -> bool {
        name.starts_with("rpmlib(") || name.starts_with("config(") || name.starts_with('(')
    }

    /// 查找降级候选：仓库中版本低于已安装版本的包
    ///
    /// 对齐 dnf 的 `available_pkgs.downgrades()`；`target` 为 `downgrade pkg-1.0`
    /// 指定的版本时只保留 EVR 一致的候选。包未安装或没有更低的版本时返回空，
    /// 由调用方报「无法降级」。
    fn find_downgrade_candidates(&self, name: &str, target: Option<&str>) -> Vec<&Solvable> {
        let Some(installed) = self.find_installed(name) else {
            return Vec::new();
        };

        self.available
            .find_by_name(name)
            .into_iter()
            .filter(|candidate| {
                candidate.nevra.compare(&installed.nevra) == std::cmp::Ordering::Less
            })
            .filter(|candidate| target.map_or(true, |t| candidate.nevra.matches_evr(t)))
            .collect()
    }

    /// 选择降级候选（在 `find_downgrade_candidates()` 给出的低于当前版本的候选中，
    /// 选版本最高的一个，即 dnf 默认的「降一级」；指定目标版本时候选已唯一）
    fn select_downgrade_candidate<'a>(&self, candidates: &[&'a Solvable]) -> Result<&'a Solvable> {
        if candidates.is_empty() {
            return Err(CuDnfError::PackageNotFound("No candidates".to_string()));
        }

        let mut best = candidates[0];
        for candidate in candidates {
            if candidate.nevra.compare(&best.nevra) == std::cmp::Ordering::Greater {
                best = candidate;
            }
        }
        Ok(best)
    }

    /// 选择重装候选（优先同版本，否则选最佳可用）
    fn select_reinstall_candidate<'a>(&self, candidates: &[&'a Solvable]) -> Result<&'a Solvable> {
        if candidates.is_empty() {
            return Err(CuDnfError::PackageNotFound("No candidates".to_string()));
        }

        // 优先选择与已安装版本相同的候选
        for candidate in candidates {
            // 查找已安装的版本
            if let Some(installed) = self.find_installed(&candidate.nevra.name) {
                if candidate.nevra.compare(&installed.nevra) == std::cmp::Ordering::Equal {
                    return Ok(candidate);
                }
            }
        }

        // 回退：选择最佳候选
        self.select_best_candidate(candidates)
    }

    /// 选择发行版同步候选（选仓库中最佳版本 — 可能升级也可能降级）
    fn select_distrosync_candidate<'a>(&self, candidates: &[&'a Solvable]) -> Result<&'a Solvable> {
        if candidates.is_empty() {
            return Err(CuDnfError::PackageNotFound("No candidates".to_string()));
        }

        // 选仓库中最新的候选作为同步目标
        self.select_best_candidate(candidates)
    }

    /// 查找已安装的包
    fn find_installed(&self, name: &str) -> Option<&Solvable> {
        self.installed.find_by_name(name).first().copied()
    }

    /// 求解更新
    pub fn solve_update(&self, packages: Option<Vec<String>>) -> Result<SolverResult> {
        let mut job = SolveJob::default();

        if let Some(pkgs) = packages {
            // 更新指定包
            job.update = pkgs;
        } else {
            // 更新所有可更新的包
            for installed in self.installed.all() {
                let updates = self.available.find_by_name(&installed.nevra.name);
                for update in updates {
                    if update.nevra.compare(&installed.nevra) == std::cmp::Ordering::Greater {
                        job.update.push(installed.nevra.name.clone());
                        break;
                    }
                }
            }
        }

        self.solve(&job)
    }

    /// 求解升级整个系统
    pub fn solve_upgrade(&self) -> Result<SolverResult> {
        let mut job = SolveJob::default();

        // 获取所有可升级的包
        for installed in self.installed.all() {
            let updates = self.available.find_by_name(&installed.nevra.name);
            for update in updates {
                if update.nevra.compare(&installed.nevra) == std::cmp::Ordering::Greater {
                    job.update.push(installed.nevra.name.clone());
                    break;
                }
            }
        }

        self.solve(&job)
    }

    /// 求解降级指定包
    pub fn solve_downgrade(&self, packages: Vec<String>) -> Result<SolverResult> {
        let mut job = SolveJob::default();
        job.downgrade = packages;
        job.allow_downgrade = true;
        self.solve(&job)
    }

    /// 求解重装指定包
    pub fn solve_reinstall(&self, packages: Vec<String>) -> Result<SolverResult> {
        let mut job = SolveJob::default();
        job.reinstall = packages;
        self.solve(&job)
    }

    /// 求解发行版同步指定包
    pub fn solve_distrosync(&self, packages: Vec<String>) -> Result<SolverResult> {
        let mut job = SolveJob::default();
        job.distrosync = packages;
        job.allow_downgrade = true;
        self.solve(&job)
    }
}

/// 问题图
#[derive(Debug, Clone, Default)]
struct ProblemGraph {
    /// 必须安装
    required: Vec<String>,
    /// 可选安装
    optional: Vec<String>,
    /// 必须删除
    remove: Vec<String>,
    /// 需要更新
    update: Vec<String>,
    /// 需要降级
    downgrade: Vec<String>,
    /// 降级目标版本（`downgrade pkg-1.0`）：包名 -> `version[-release]`
    downgrade_targets: HashMap<String, String>,
    /// 需要重装
    reinstall: Vec<String>,
    /// 需要发行版同步
    distrosync: Vec<String>,
    /// 来自命令行 RPM 文件（`install ./x.rpm`）的安装请求
    local: Vec<String>,
}

impl ProblemGraph {
    fn new() -> Self {
        Self::default()
    }

    fn add_install(&mut self, name: String) {
        self.required.push(name);
    }

    /// 本地 RPM 文件：既是用户显式请求，也要求求解时优先匹配命令行包
    fn add_install_local(&mut self, name: String) {
        self.required.push(name.clone());
        self.local.push(name);
    }

    fn add_remove(&mut self, name: String) {
        self.remove.push(name);
    }

    fn add_update(&mut self, name: String) {
        self.update.push(name);
    }

    fn add_downgrade(&mut self, name: String) {
        self.downgrade.push(name);
    }

    fn add_reinstall(&mut self, name: String) {
        self.reinstall.push(name);
    }

    fn add_distrosync(&mut self, name: String) {
        self.distrosync.push(name);
    }
}

/// 依赖解析结果
#[derive(Debug, Clone)]
pub struct ResolveResult {
    /// 成功解析的包列表
    pub resolved: Vec<Solvable>,
    /// 未能解析的依赖
    pub unresolved: Vec<UnresolvedDep>,
    /// 循环依赖检测
    pub circular_deps: Vec<CircularDep>,
}

/// 未解析的依赖
#[derive(Debug, Clone)]
pub struct UnresolvedDep {
    /// 依赖名称
    pub name: String,
    /// 来源包
    pub from: String,
    /// 原因
    pub reason: String,
}

/// 循环依赖
#[derive(Debug, Clone)]
pub struct CircularDep {
    /// 涉及的包
    pub packages: Vec<String>,
    /// 依赖链
    pub chain: Vec<String>,
}

/// 依赖树节点
#[derive(Debug, Clone)]
pub struct DepNode {
    /// 包名
    pub name: String,
    /// 版本
    pub version: Option<String>,
    /// 子依赖
    pub children: Vec<DepNode>,
}

impl DependencySolver {
    /// 解析依赖 - 核心求解方法
    pub fn resolve(&self, job: &SolveJob) -> Result<ResolveResult> {
        let mut resolved = Vec::new();
        let mut unresolved = Vec::new();
        let mut circular_deps = Vec::new();
        let mut visited: std::collections::HashSet<String> = std::collections::HashSet::new();
        let mut in_progress: std::collections::HashSet<String> = std::collections::HashSet::new();

        // 处理安装请求
        for pkg_name in &job.install {
            self.resolve_one(
                pkg_name,
                &mut visited,
                &mut in_progress,
                &mut resolved,
                &mut unresolved,
                &mut circular_deps,
            )?;
        }

        Ok(ResolveResult {
            resolved,
            unresolved,
            circular_deps,
        })
    }

    /// 递归解析单个包的依赖
    fn resolve_one(
        &self,
        name: &str,
        visited: &mut std::collections::HashSet<String>,
        in_progress: &mut std::collections::HashSet<String>,
        resolved: &mut Vec<Solvable>,
        unresolved: &mut Vec<UnresolvedDep>,
        circular_deps: &mut Vec<CircularDep>,
    ) -> Result<()> {
        // 检查是否已在求解图中（检测循环）
        if in_progress.contains(name) {
            circular_deps.push(CircularDep {
                packages: vec![name.to_string()],
                chain: vec![name.to_string()],
            });
            return Ok(());
        }

        // 检查是否已完全解析
        if visited.contains(name) {
            return Ok(());
        }

        // 标记为正在求解
        in_progress.insert(name.to_string());

        // 查找满足的包
        let candidates = self.find_candidates(name)?;

        if candidates.is_empty() {
            unresolved.push(UnresolvedDep {
                name: name.to_string(),
                from: String::new(),
                reason: "No package provides this dependency".to_string(),
            });
            visited.insert(name.to_string());
            in_progress.remove(name);
            return Ok(());
        }

        // 选择最佳候选
        let best = self.select_best_candidate(&candidates)?;

        // 递归求解依赖
        for dep in &best.requires {
            self.resolve_one(
                &dep.name,
                visited,
                in_progress,
                resolved,
                unresolved,
                circular_deps,
            )?;
        }

        // 标记为已完全解析
        visited.insert(name.to_string());
        in_progress.remove(name);

        // 添加到已解析列表
        resolved.push(best.clone());

        Ok(())
    }

    /// 查找候选包
    fn find_candidates(&self, name: &str) -> Result<Vec<&Solvable>> {
        // 1. 首先在已安装包中查找
        let installed = self.installed.find_by_name(name);
        if !installed.is_empty() {
            return Ok(installed);
        }

        // 2. 在可用包中按名称查找
        let available = self.available.find_by_name(name);
        if !available.is_empty() {
            return Ok(available);
        }

        // 3. 检查 provides（提供的能力）
        let dep = Dependency {
            name: name.to_string(),
            flags: DepFlags::default(),
            epoch: None,
            version: None,
            release: None,
            pre: false,
        };
        let provided = self.available.find_satisfying(&dep);
        if !provided.is_empty() {
            return Ok(provided);
        }

        Ok(Vec::new())
    }

    /// 检查依赖是否可满足
    pub fn check_satisfiable(&self, name: &str) -> bool {
        self.find_candidates(name)
            .map(|c| !c.is_empty())
            .unwrap_or(false)
    }

    /// 获取依赖树
    pub fn get_dependency_tree(&self, name: &str) -> Result<DepNode> {
        let mut visited = std::collections::HashSet::new();
        self.build_dep_tree(name, &mut visited)
    }

    /// 递归构建依赖树
    fn build_dep_tree(
        &self,
        name: &str,
        visited: &mut std::collections::HashSet<String>,
    ) -> Result<DepNode> {
        let node = DepNode {
            name: name.to_string(),
            version: None,
            children: Vec::new(),
        };

        if visited.contains(name) {
            return Ok(node);
        }

        visited.insert(name.to_string());

        let candidates = self.find_candidates(name)?;
        if let Some(best) = candidates.first() {
            let mut node = DepNode {
                name: name.to_string(),
                version: Some(best.nevra.version.clone()),
                children: Vec::new(),
            };

            for dep in &best.requires {
                if let Ok(child) = self.build_dep_tree(&dep.name, visited) {
                    node.children.push(child);
                }
            }

            return Ok(node);
        }

        Ok(node)
    }

    /// 对已解析的包进行拓扑排序
    pub fn topological_sort<'a>(&'a self, packages: &'a [Solvable]) -> Vec<&'a Solvable> {
        let mut result: Vec<&'a Solvable> = Vec::new();
        let mut visited = std::collections::HashSet::new();
        let mut temp_mark = std::collections::HashSet::new();

        for pkg in packages {
            self.topological_sort_visit(pkg, &mut visited, &mut temp_mark, &mut result);
        }

        result
    }

    fn topological_sort_visit<'a>(
        &'a self,
        pkg: &'a Solvable,
        visited: &mut std::collections::HashSet<String>,
        temp_mark: &mut std::collections::HashSet<String>,
        result: &mut Vec<&'a Solvable>,
    ) {
        let name = &pkg.nevra.name;

        if temp_mark.contains(name) {
            // 检测到循环依赖，跳过
            return;
        }

        if visited.contains(name) {
            return;
        }

        temp_mark.insert(name.to_string());

        // 递归访问依赖
        for dep in &pkg.requires {
            if let Ok(candidates) = self.find_candidates(&dep.name) {
                if let Some(dep_pkg) = candidates.first() {
                    self.topological_sort_visit(dep_pkg, visited, temp_mark, result);
                }
            }
        }

        temp_mark.remove(name);
        visited.insert(name.to_string());
        result.push(pkg);
    }
}

/// 求解统计信息
#[derive(Debug, Clone, Default)]
#[allow(dead_code)]
pub struct SolveStats {
    /// 搜索的包数量
    pub packages_visited: usize,
    /// 解析的依赖数量
    pub dependencies_resolved: usize,
    /// 失败的依赖数量
    pub dependencies_failed: usize,
    /// 循环依赖数量
    pub circular_deps: usize,
    /// 求解步数
    pub steps: usize,
    /// 求解耗时 (毫秒)
    pub duration_ms: u64,
}

/// 通过 rpm -q --whatprovides 查询哪个已安装包提供指定文件路径
/// 用于解析文件路径依赖（如 /sbin/ldconfig），RPM 通过文件列表而非 provides 匹配
fn query_rpm_file_provider(file_path: &str) -> Option<String> {
    crate::rpm::command()
        .args(["-q", "--whatprovides", "--queryformat", "%{NAME}", file_path])
        .output()
        .ok()
        .and_then(|out| {
            if out.status.success() {
                let name = String::from_utf8_lossy(&out.stdout).trim().to_string();
                if !name.is_empty() {
                    return Some(name);
                }
            }
            None
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::package::Nevra;

    /// 创建测试用求解器
    fn create_test_solver() -> DependencySolver {
        let solver_config = SolverConfig::default();
        // 手动创建，避免依赖 Config 的 Default 实现
        DependencySolver {
            config: solver_config,
            installed: SolvableSet::new(),
            available: SolvableSet::new(),
        }
    }

    /// 创建测试用 Solvable
    fn create_test_solvable(name: &str, version: &str, installed: bool) -> super::Solvable {
        super::Solvable {
            id: 0,
            nevra: Nevra {
                name: name.to_string(),
                epoch: 0,
                version: version.to_string(),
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
            installed,
            local_path: None,
            download_size: 0,
            installed_size: 0,
            location: None,
            checksum: None,
            update_type: crate::repo::UpdateType::default(),
        }
    }

    #[test]
    fn test_solver_config_default() {
        let config = SolverConfig::default();
        assert_eq!(config.policy, SolverPolicy::Best);
        assert!(config.install_recommends);
        assert!(!config.install_weak_deps);
        assert_eq!(config.max_steps, 10000);
    }

    /// `--best` / `--nobest`：候选选择随策略变化（T-22）
    #[test]
    fn test_select_best_candidate_honors_policy() {
        let mut solver = create_test_solver();
        let low = create_test_solvable("vim", "9.0", false);
        let high = create_test_solvable("vim", "9.1", false);
        let candidates = vec![&low, &high];

        solver.set_policy(SolverPolicy::Best);
        assert_eq!(
            solver
                .select_best_candidate(&candidates)
                .unwrap()
                .nevra
                .version,
            "9.1"
        );

        // `--nobest`：不再要求最高版本，取第一个满足的
        solver.set_policy(SolverPolicy::FirstMatch);
        assert_eq!(
            solver
                .select_best_candidate(&candidates)
                .unwrap()
                .nevra
                .version,
            "9.0"
        );
    }

    #[test]
    fn test_solve_job_default() {
        let job = SolveJob::default();
        assert!(job.install.is_empty());
        assert!(job.remove.is_empty());
        assert!(job.update.is_empty());
        assert!(!job.allow_downgrade);
        assert!(job.allow_protected);
    }

    #[test]
    fn test_solve_job_default_local_empty() {
        let job = SolveJob::default();
        assert!(job.install_local.is_empty());
    }

    /// 构造「待装 foo 与已装 bar 冲突」的求解器
    fn conflicting_solver(installed_version: &str, conflict: Dependency) -> DependencySolver {
        let mut solver = create_test_solver();

        let installed_bar = create_test_solvable("bar", installed_version, true);
        let mut available_foo = create_test_solvable("foo", "1.0", false);
        available_foo.conflicts.push(conflict);

        solver.load_installed(vec![installed_bar]);
        solver.load_available(vec![available_foo]);
        solver
    }

    fn dependency(name: &str, version: Option<&str>, flags: DepFlags) -> Dependency {
        Dependency {
            name: name.to_string(),
            flags,
            epoch: None,
            version: version.map(|v| v.to_string()),
            release: None,
            pre: false,
        }
    }

    /// `Conflicts:` 挡住安装：不带 `--allowerasing` 时报 problem（dnf 同口径）
    #[test]
    fn test_conflict_blocks_install_without_allowerasing() {
        let solver = conflicting_solver("1.0", dependency("bar", None, DepFlags::ANY));

        let mut job = SolveJob::default();
        job.install = vec!["foo".to_string()];
        job.check_conflicts = true;

        let result = solver.solve(&job).unwrap();
        assert!(!result.success);
        assert_eq!(result.problems.len(), 1);
        assert!(result.problems[0].description.contains("foo"));
        assert!(result.problems[0].description.contains("bar"));
        // 不允许删除 → 事务里不该出现删除项
        assert!(result.transaction.removes().is_empty());
    }

    /// `--allowerasing`：冲突的已安装包作为 Remove 项进入事务
    #[test]
    fn test_allowerasing_erases_conflicting_package() {
        let solver = conflicting_solver("1.0", dependency("bar", None, DepFlags::ANY));

        let mut job = SolveJob::default();
        job.install = vec!["foo".to_string()];
        job.check_conflicts = true;
        job.allow_erasing = true;

        let result = solver.solve(&job).unwrap();
        assert!(result.success);
        assert!(result.problems.is_empty());

        let removes = result.transaction.removes();
        assert_eq!(removes.len(), 1);
        assert_eq!(removes[0].nevra.name, "bar");
        assert!(removes[0].reason.contains("conflict"));
        // 用户要装的包还在
        assert!(result
            .transaction
            .installs()
            .iter()
            .any(|i| i.nevra.name == "foo"));
    }

    /// 带版本约束的 Conflicts 不该误伤（`bar < 3` 对已装的 bar-3.16 不成立）
    #[test]
    fn test_versioned_conflict_out_of_range_is_no_problem() {
        let solver = conflicting_solver("3.16", dependency("bar", Some("3"), DepFlags::LESS));

        let mut job = SolveJob::default();
        job.install = vec!["foo".to_string()];
        job.check_conflicts = true;

        let result = solver.solve(&job).unwrap();
        assert!(result.success);
        assert!(result.problems.is_empty());
    }

    /// `install ./x.rpm` 时必须选中带本地文件路径的候选，
    /// 而不是仓库里版本更高的同名包（dnf `@commandline` 的语义）
    #[test]
    fn test_install_local_prefers_cmdline_candidate() {
        let mut solver = create_test_solver();

        let repo_pkg = create_test_solvable("vim", "9.1", false);
        let mut local_pkg = create_test_solvable("vim", "9.0", false);
        local_pkg.repo_id = crate::package::CMDLINE_REPO_ID.to_string();
        local_pkg.local_path = Some(std::path::PathBuf::from("/tmp/vim-9.0-1.x86_64.rpm"));

        solver.load_available(vec![repo_pkg, local_pkg]);

        let mut job = SolveJob::default();
        job.install_local = vec!["vim".to_string()];

        let result = solver.solve(&job).unwrap();
        let items: Vec<_> = result
            .transaction
            .items
            .iter()
            .filter(|i| i.nevra.name == "vim")
            .collect();

        assert_eq!(items.len(), 1);
        assert_eq!(items[0].nevra.version, "9.0");
        assert_eq!(items[0].repo_id, crate::package::CMDLINE_REPO_ID);
        assert!(items[0].is_local());
    }

    #[test]
    fn test_solver_result_creation() {
        let result = SolverResult {
            transaction: Transaction::new(),
            problems: vec![],
            success: true,
        };
        assert!(result.transaction.is_empty());
        assert!(result.problems.is_empty());
        assert!(result.success);
    }

    #[test]
    fn test_dependency_solver_from_config() {
        let solver_config = SolverConfig::default();
        let solver = DependencySolver {
            config: solver_config,
            installed: SolvableSet::new(),
            available: SolvableSet::new(),
        };

        assert_eq!(solver.config.policy, SolverPolicy::Best);
    }

    #[test]
    fn test_load_installed() {
        let mut solver = create_test_solver();

        let solvable = create_test_solvable("test-pkg", "1.0", false);
        solver.load_installed(vec![solvable]);

        // 验证已安装包被正确加载
        let installed = solver.installed.all();
        assert_eq!(installed.len(), 1);
        assert!(installed[0].installed);
    }

    #[test]
    fn test_load_available() {
        let mut solver = create_test_solver();

        let solvable = create_test_solvable("test-pkg", "1.0", false);
        solver.load_available(vec![solvable]);

        // 验证可用包被正确加载
        let available = solver.available.all();
        assert_eq!(available.len(), 1);
    }

    #[test]
    fn test_check_satisfiable() {
        let mut solver = create_test_solver();

        // 添加一个包
        let solvable = create_test_solvable("vim", "9.0", false);
        solver.load_available(vec![solvable]);

        // 测试可满足
        assert!(solver.check_satisfiable("vim"));

        // 测试不可满足
        assert!(!solver.check_satisfiable("nonexistent"));
    }

    #[test]
    fn test_resolve_result_creation() {
        let result = ResolveResult {
            resolved: vec![],
            unresolved: vec![],
            circular_deps: vec![],
        };
        assert!(result.resolved.is_empty());
        assert!(result.unresolved.is_empty());
        assert!(result.circular_deps.is_empty());
    }

    #[test]
    fn test_unresolved_dep() {
        let dep = UnresolvedDep {
            name: "missing-dep".to_string(),
            from: "test-pkg".to_string(),
            reason: "No package provides this dependency".to_string(),
        };

        assert_eq!(dep.name, "missing-dep");
        assert_eq!(dep.from, "test-pkg");
    }

    #[test]
    fn test_circular_dep() {
        let circ = CircularDep {
            packages: vec!["pkg-a".to_string(), "pkg-b".to_string()],
            chain: vec![
                "pkg-a".to_string(),
                "pkg-b".to_string(),
                "pkg-a".to_string(),
            ],
        };

        assert_eq!(circ.packages.len(), 2);
        assert_eq!(circ.chain.len(), 3);
    }

    #[test]
    fn test_dep_node() {
        let node = DepNode {
            name: "test-pkg".to_string(),
            version: Some("1.0".to_string()),
            children: vec![DepNode {
                name: "dep1".to_string(),
                version: Some("2.0".to_string()),
                children: vec![],
            }],
        };

        assert_eq!(node.name, "test-pkg");
        assert_eq!(node.version, Some("1.0".to_string()));
        assert_eq!(node.children.len(), 1);
    }

    #[test]
    fn test_solve_stats_default() {
        let stats = SolveStats::default();
        assert_eq!(stats.packages_visited, 0);
        assert_eq!(stats.dependencies_resolved, 0);
        assert_eq!(stats.dependencies_failed, 0);
        assert_eq!(stats.circular_deps, 0);
        assert_eq!(stats.steps, 0);
        assert_eq!(stats.duration_ms, 0);
    }
}
