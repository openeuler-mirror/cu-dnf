//! Install action implementation
//!
//! This module implements the `dnf install` command functionality.

use crate::error::{CuDnfError, Result};
use crate::solver::{
    DependencySolver, Solvable, SolveJob, SolverConfig, SolverResult, Transaction,
};
use std::path::PathBuf;

/// 安装规格类型
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InstallSourceType {
    /// 远程仓库包
    Remote,
    /// 本地 RPM 文件
    Local,
    /// 已安装的包
    Installed,
}

/// 安装规格
/// 描述要安装的包及其来源
#[derive(Debug, Clone)]
pub struct InstallSpec {
    /// 包名或规格
    pub spec: String,
    /// 来源类型
    pub source_type: InstallSourceType,
    /// 本地文件路径 (仅 Local 类型有效)
    pub local_path: Option<PathBuf>,
    /// 版本要求 (可选)
    pub version_spec: Option<String>,
    /// 仓库 ID (可选)
    pub repo_id: Option<String>,
}

impl InstallSpec {
    /// 从包名创建远程安装规格
    pub fn remote(package: impl Into<String>) -> Self {
        Self {
            spec: package.into(),
            source_type: InstallSourceType::Remote,
            local_path: None,
            version_spec: None,
            repo_id: None,
        }
    }

    /// 从本地文件创建安装规格
    ///
    /// `spec` 里放的是包名（由 `rpm -qp` 解析得到），`local_path` 是 RPM 文件路径。
    pub fn local(path: impl Into<PathBuf>) -> Self {
        Self {
            spec: String::new(),
            source_type: InstallSourceType::Local,
            local_path: Some(path.into()),
            version_spec: None,
            repo_id: None,
        }
    }

    /// 从本地文件创建安装规格，并带上已解析出的包名
    pub fn local_named(name: impl Into<String>, path: impl Into<PathBuf>) -> Self {
        Self {
            spec: name.into(),
            source_type: InstallSourceType::Local,
            local_path: Some(path.into()),
            version_spec: None,
            repo_id: None,
        }
    }

    /// 从已安装包创建安装规格
    pub fn installed(package: impl Into<String>) -> Self {
        Self {
            spec: package.into(),
            source_type: InstallSourceType::Installed,
            local_path: None,
            version_spec: None,
            repo_id: None,
        }
    }

    /// 检查是否来自本地文件
    pub fn is_local(&self) -> bool {
        self.source_type == InstallSourceType::Local
    }

    /// 检查是否来自远程仓库
    pub fn is_remote(&self) -> bool {
        self.source_type == InstallSourceType::Remote
    }

    /// 检查是否已安装
    pub fn is_installed(&self) -> bool {
        self.source_type == InstallSourceType::Installed
    }

    /// 获取包名
    pub fn package_name(&self) -> &str {
        if self.is_local() {
            // 已由 `rpm -qp` 解析出包名时直接用，否则退回文件名
            if !self.spec.is_empty() {
                return &self.spec;
            }
            if let Some(ref path) = self.local_path {
                // 从文件名提取包名
                path.file_stem()
                    .and_then(|s| s.to_str())
                    .unwrap_or(&self.spec)
            } else {
                &self.spec
            }
        } else {
            &self.spec
        }
    }
}

/// 安装动作选项
#[derive(Debug, Clone)]
pub struct InstallOptions {
    /// 是否允许删除其他包来解决依赖
    pub allow_erasing: bool,
    /// 是否允许降级
    pub allow_downgrade: bool,
    /// 是否跳过损坏的包
    pub skip_broken: bool,
    /// 是否仅下载不安装
    pub download_only: bool,
    /// 下载目录
    pub destdir: Option<PathBuf>,
    /// 是否安装建议的依赖
    pub install_recommends: bool,
    /// 是否安装弱依赖
    pub install_weak_deps: bool,
    /// 是否跳过 GPG 检查
    pub skip_gpgcheck: bool,
    /// 是否强制安装 (覆盖现有文件)
    pub force: bool,
    /// 是否输出求解器调试信息
    pub debug_solver: bool,
}

impl Default for InstallOptions {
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
            force: false,
            debug_solver: false,
        }
    }
}

/// 安装动作
/// 负责处理包安装的完整流程
pub struct InstallAction {
    /// 安装选项
    options: InstallOptions,
    /// 依赖求解器
    solver: DependencySolver,
}

impl InstallAction {
    /// 设置求解策略（T-22：`--best` / `--nobest`）
    pub fn with_policy(mut self, policy: crate::solver::SolverPolicy) -> Self {
        self.solver.set_policy(policy);
        self
    }

    /// 创建新的安装动作
    pub fn new(options: InstallOptions) -> Self {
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

    /// 执行安装
    pub fn execute(&self, specs: &[InstallSpec]) -> Result<InstallResult> {
        todo!()
    }

    /// 构建下载结果
    fn build_download_result(
        &self,
        solver_result: &SolverResult,
        _specs: &[InstallSpec],
    ) -> Result<InstallResult> {
        let mut download_tasks = Vec::new();

        for item in solver_result.transaction.installs() {
            let task = DownloadTask {
                package_name: item.nevra.name.clone(),
                version: item.nevra.version.clone(),
                repo_id: item.repo_id.clone(),
                url: format!(
                    "https://example.com/packages/{}-{}-{}.{}.rpm",
                    item.nevra.name, item.nevra.version, item.nevra.release, item.nevra.arch
                ),
                destination: self
                    .options
                    .destdir
                    .clone()
                    .unwrap_or_else(|| PathBuf::from(".")),
                size: item.size_change as u64,
                checksum: None,
            };
            download_tasks.push(task);
        }

        Ok(InstallResult {
            success: true,
            transaction: solver_result.transaction.clone(),
            downloaded: download_tasks,
            skipped: Vec::new(),
            problems: Vec::new(),
        })
    }

    /// 构建安装结果
    fn build_install_result(&self, solver_result: &SolverResult) -> Result<InstallResult> {
        let problems: Vec<String> = solver_result
            .problems
            .iter()
            .map(|p| p.description.clone())
            .collect();

        Ok(InstallResult {
            success: solver_result.success,
            transaction: solver_result.transaction.clone(),
            downloaded: Vec::new(),
            skipped: Vec::new(),
            problems,
        })
    }

    /// 解析包规格字符串
    ///
    /// 与 dnf `util._parse_specs()` 对齐：以 `.rpm` 结尾或是 `http(s)/ftp/file`
    /// URL 的参数都当作（本地或远程）RPM 文件路径；cu-dnf 额外把 `/`、`./`、`../`
    /// 开头的参数也当作路径。
    pub fn parse_spec(spec: &str) -> InstallSpec {
        // 检查是否为本地文件路径
        if crate::package::LocalRpm::is_local_spec(spec) {
            return InstallSpec::local(spec);
        }

        // 检查是否包含版本号
        if spec.contains('-') && !spec.contains('=') {
            // 可能是版本规范，如 "vim-9.0" 或 "bash-5.1.8-3.oe2203"
            return InstallSpec {
                spec: spec.to_string(),
                source_type: InstallSourceType::Remote,
                local_path: None,
                version_spec: Some(spec.to_string()),
                repo_id: None,
            };
        }

        // 默认作为远程包处理
        InstallSpec::remote(spec)
    }

    /// 批量解析包规格
    pub fn parse_specs(specs: &[String]) -> Vec<InstallSpec> {
        specs.iter().map(|s| Self::parse_spec(s)).collect()
    }
}

/// 下载任务
#[derive(Debug, Clone)]
pub struct DownloadTask {
    /// 包名
    pub package_name: String,
    /// 版本
    pub version: String,
    /// 仓库 ID
    pub repo_id: String,
    /// 下载 URL
    pub url: String,
    /// 下载目标目录
    pub destination: PathBuf,
    /// 文件大小 (字节)
    pub size: u64,
    /// 校验和
    pub checksum: Option<String>,
}

impl DownloadTask {
    /// 获取目标文件路径
    pub fn destination_path(&self) -> PathBuf {
        let filename = format!(
            "{}-{}-{}.{}.rpm",
            self.package_name, self.version, "1", "x86_64"
        );
        self.destination.join(filename)
    }

    /// 获取文件大小 (人类可读)
    pub fn size_human(&self) -> String {
        Self::format_size(self.size)
    }

    /// 格式化大小
    pub fn format_size(bytes: u64) -> String {
        const KB: u64 = 1024;
        const MB: u64 = KB * 1024;
        const GB: u64 = MB * 1024;

        if bytes >= GB {
            format!("{:.2} GB", bytes as f64 / GB as f64)
        } else if bytes >= MB {
            format!("{:.2} MB", bytes as f64 / MB as f64)
        } else if bytes >= KB {
            format!("{:.2} KB", bytes as f64 / KB as f64)
        } else {
            format!("{} B", bytes)
        }
    }
}

/// 安装结果
#[derive(Debug, Clone)]
pub struct InstallResult {
    /// 是否成功
    pub success: bool,
    /// 事务
    pub transaction: Transaction,
    /// 下载任务列表 (仅 download_only 模式有效)
    pub downloaded: Vec<DownloadTask>,
    /// 跳过的包列表
    pub skipped: Vec<String>,
    /// 问题列表
    pub problems: Vec<String>,
}

impl InstallResult {
    /// 获取安装计数
    pub fn install_count(&self) -> usize {
        self.transaction.install_count
    }

    /// 获取删除计数
    pub fn remove_count(&self) -> usize {
        self.transaction.remove_count
    }

    /// 获取升级计数
    pub fn upgrade_count(&self) -> usize {
        self.transaction.upgrade_count
    }

    /// 获取总下载大小
    pub fn total_download_size(&self) -> u64 {
        self.downloaded.iter().map(|t| t.size).sum()
    }

    /// 获取总下载大小 (人类可读)
    pub fn total_download_size_human(&self) -> String {
        DownloadTask::format_size(self.total_download_size())
    }

    /// 摘要
    pub fn summary(&self) -> String {
        if self.success {
            format!(
                "Install complete!\n\
                 Installing:\n\
                 \n\
                 Transaction Summary:\n\
                 Install:  {}\n\
                 Remove:   {}\n\
                 Upgrade:  {}",
                self.install_count(),
                self.remove_count(),
                self.upgrade_count()
            )
        } else {
            format!(
                "Install failed!\n\
                 Problems: {}",
                self.problems.len()
            )
        }
    }
}

/// 创建简单的安装结果用于测试
#[cfg(test)]
impl InstallResult {
    pub fn test_success() -> Self {
        todo!()
    }
}


