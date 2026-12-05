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
        // 1. 解析包规格
        let packages: Vec<String> = specs
            .iter()
            .map(|spec| spec.package_name().to_string())
            .collect();

        if packages.is_empty() {
            return Err(CuDnfError::PackageError(
                "No packages specified for installation".to_string(),
            ));
        }

        // 2. 处理本地包（`install ./x.rpm` / `install --local`）
        //
        // 包名由 `rpm -qp` 解析后填在 `spec` 里；求解时把它们放进
        // `job.install_local`，求解器会优先选用带本地文件路径的候选
        // （即 dnf 的 `@commandline` 包），依赖仍按常规方式求解。
        for local in specs.iter().filter(|s| s.is_local()) {
            let Some(path) = local.local_path.as_ref() else {
                continue;
            };

            if !path.is_file() {
                return Err(CuDnfError::PackageError(format!(
                    "Can not load RPM file: {}.",
                    path.display()
                )));
            }

            tracing::debug!("Processing local package: {:?} ({})", path, local.spec);
        }

        let local_packages: Vec<String> = specs
            .iter()
            .filter(|s| s.is_local())
            .map(|s| s.spec.clone())
            .filter(|name| !name.is_empty())
            .collect();

        // 3. 处理远程包
        let remote_packages: Vec<String> = specs
            .iter()
            .filter(|s| s.is_remote())
            .map(|s| s.spec.clone())
            .collect();

        // 4. 构建求解任务
        let mut job = SolveJob::default();
        job.install = remote_packages;
        job.install_local = local_packages;
        job.allow_downgrade = self.options.allow_downgrade;
        job.skip_broken = self.options.skip_broken;
        // `--allowerasing`：允许删掉冲突的已安装包（T-22）
        job.allow_erasing = self.options.allow_erasing;
        // install 的已安装包来自 rpmdb，可以做 Conflicts 检查
        job.check_conflicts = true;

        // 5. 执行依赖求解
        let solver_result = self.solver.solve(&job)?;

        // 6. 如果仅下载模式，构建下载任务
        if self.options.download_only {
            return self.build_download_result(&solver_result, specs);
        }

        // 7. 构建安装结果
        self.build_install_result(&solver_result)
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
        Self {
            success: true,
            transaction: Transaction::new(),
            downloaded: Vec::new(),
            skipped: Vec::new(),
            problems: Vec::new(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_install_spec_remote() {
        let spec = InstallSpec::remote("vim");
        assert_eq!(spec.spec, "vim");
        assert!(spec.is_remote());
        assert!(!spec.is_local());
        assert!(!spec.is_installed());
    }

    #[test]
    fn test_install_spec_local() {
        let spec = InstallSpec::local("/path/to/vim.rpm");
        assert!(spec.is_local());
        assert!(!spec.is_remote());
        assert!(!spec.is_installed());
        assert!(spec.local_path.is_some());
    }

    #[test]
    fn test_install_spec_installed() {
        let spec = InstallSpec::installed("bash");
        assert!(spec.is_installed());
        assert!(!spec.is_remote());
        assert!(!spec.is_local());
    }

    #[test]
    fn test_install_spec_package_name() {
        let spec = InstallSpec::remote("vim");
        assert_eq!(spec.package_name(), "vim");

        let spec = InstallSpec::local("/path/to/bash-5.1-1.x86_64.rpm");
        let name = spec.package_name();
        assert!(name.contains("bash") || name.is_empty());
    }

    #[test]
    fn test_install_options_default() {
        let options = InstallOptions::default();
        assert!(!options.allow_erasing);
        assert!(!options.allow_downgrade);
        assert!(!options.skip_broken);
        assert!(!options.download_only);
        assert!(options.install_recommends);
        assert!(!options.install_weak_deps);
        assert!(!options.skip_gpgcheck);
        assert!(!options.force);
    }

    #[test]
    fn test_install_action_new() {
        let action = InstallAction::new(InstallOptions::default());
        assert!(!action.options.allow_erasing);
    }

    #[test]
    fn test_install_action_parse_spec() {
        // 测试包名解析
        let spec = InstallAction::parse_spec("vim");
        assert!(spec.is_remote());
        assert_eq!(spec.package_name(), "vim");

        // 测试本地文件解析
        let spec = InstallAction::parse_spec("/tmp/vim.rpm");
        assert!(spec.is_local());

        // 测试版本规范解析
        let spec = InstallAction::parse_spec("bash-5.1.8");
        assert!(spec.is_remote());
        assert!(spec.version_spec.is_some());
    }

    #[test]
    fn test_install_action_parse_specs() {
        let specs = vec![
            "vim".to_string(),
            "bash-5.1".to_string(),
            "/tmp/test.rpm".to_string(),
        ];
        let parsed = InstallAction::parse_specs(&specs);
        assert_eq!(parsed.len(), 3);
    }

    #[test]
    fn test_download_task_destination_path() {
        let task = DownloadTask {
            package_name: "vim".to_string(),
            version: "9.0".to_string(),
            repo_id: "baseos".to_string(),
            url: "http://example.com/vim.rpm".to_string(),
            destination: PathBuf::from("/tmp/downloads"),
            size: 1024,
            checksum: None,
        };

        let path = task.destination_path();
        assert!(path.to_string_lossy().contains("vim"));
    }

    #[test]
    fn test_download_task_size_human() {
        let task = DownloadTask {
            package_name: "test".to_string(),
            version: "1.0".to_string(),
            repo_id: "test".to_string(),
            url: "".to_string(),
            destination: PathBuf::from("."),
            size: 1024,
            checksum: None,
        };

        assert!(task.size_human().contains("KB"));
    }

    #[test]
    fn test_download_task_format_size() {
        assert_eq!(DownloadTask::format_size(500), "500 B");
        assert_eq!(DownloadTask::format_size(1024), "1.00 KB");
        assert_eq!(DownloadTask::format_size(1024 * 1024), "1.00 MB");
        assert_eq!(DownloadTask::format_size(1024 * 1024 * 1024), "1.00 GB");
    }

    #[test]
    fn test_install_result_success() {
        let result = InstallResult::test_success();
        assert!(result.success);
        assert_eq!(result.install_count(), 0);
    }

    #[test]
    fn test_install_result_summary() {
        let result = InstallResult::test_success();
        let summary = result.summary();
        assert!(summary.contains("complete"));
    }

    // ========== 安装测试：版本安装 ==========

    #[test]
    fn test_install_spec_with_version() {
        let spec = InstallSpec::remote("vim");
        let spec_with_version = InstallSpec {
            spec: "vim".to_string(),
            source_type: InstallSourceType::Remote,
            local_path: None,
            version_spec: Some("9.0.0".to_string()),
            repo_id: None,
        };
        assert_eq!(spec_with_version.version_spec, Some("9.0.0".to_string()));
    }

    #[test]
    fn test_install_spec_with_repo() {
        let spec_with_repo = InstallSpec {
            spec: "vim".to_string(),
            source_type: InstallSourceType::Remote,
            local_path: None,
            version_spec: None,
            repo_id: Some("baseos".to_string()),
        };
        assert_eq!(spec_with_repo.repo_id, Some("baseos".to_string()));
    }

    #[test]
    fn test_install_spec_version_with_release() {
        let spec = InstallSpec {
            spec: "bash".to_string(),
            source_type: InstallSourceType::Remote,
            local_path: None,
            version_spec: Some("5.1.8-3.oe2203".to_string()),
            repo_id: None,
        };
        assert!(spec.version_spec.is_some());
    }

    // ========== 安装测试：本地包安装 ==========

    #[test]
    fn test_install_local_with_version_from_filename() {
        let spec = InstallSpec::local("/tmp/vim-9.0.0-1.x86_64.rpm");
        let name = spec.package_name();
        assert!(name.contains("vim"));
    }

    #[test]
    fn test_install_local_path_validation() {
        let spec = InstallSpec::local("/path/to/package.rpm");
        assert!(spec.is_local());
        assert!(spec.local_path.is_some());
        let path = spec.local_path.unwrap();
        assert!(path.to_string_lossy().ends_with(".rpm"));
    }

    /// `local_named` 携带 `rpm -qp` 解析出的包名，
    /// `package_name()` 直接返回该名（而不是从文件名提取）
    #[test]
    fn test_install_local_named_uses_parsed_name() {
        let spec = InstallSpec::local_named("vim", "/tmp/vim-9.0-1.x86_64.rpm");
        assert_eq!(spec.package_name(), "vim");
        assert!(spec.is_local());
        assert_eq!(
            spec.local_path.as_deref(),
            Some(std::path::Path::new("/tmp/vim-9.0-1.x86_64.rpm"))
        );
    }

    // ========== 安装测试：依赖安装 (通过 InstallOptions) ==========

    #[test]
    fn test_install_options_allow_erasing() {
        let mut options = InstallOptions::default();
        options.allow_erasing = true;
        assert!(options.allow_erasing);
    }

    #[test]
    fn test_install_options_force() {
        let mut options = InstallOptions::default();
        options.force = true;
        assert!(options.force);
    }

    #[test]
    fn test_install_options_skip_broken() {
        let mut options = InstallOptions::default();
        options.skip_broken = true;
        assert!(options.skip_broken);
    }
}
