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
        todo!()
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
        todo!()
    }
}


