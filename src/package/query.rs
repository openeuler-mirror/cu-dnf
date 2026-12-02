//! Package query module - provides query functionality for packages

use std::cell::RefCell;
use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};

use crate::config::Config;
use crate::error::Result;
use crate::package::rpmdb::{
    self, InstalledPackage, ObsoletedPackage, INSTALLED_REPO_ID,
};
use crate::repo::{DepFlags, Dependency, Nevra, PackageInfo, RepoManager};

/// `--installed` / `--available` 都没指定时，命令默认的数据范围
///
/// dnf 各命令的默认值并不统一：`repoquery` 默认只看仓库里的可用包，
/// 而 `info` / `provides` 默认把已安装包和可用包一起列出来。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DefaultScope {
    /// 与 `dnf repoquery` 一致：只看仓库里的可用包
    Available,
    /// 与 `dnf info` / `dnf provides` 一致：已安装 + 可用
    All,
}

/// Query filter for package searches
#[derive(Debug, Clone, Default)]
pub struct QueryFilter {
    /// Package name pattern (supports wildcards)
    pub name_pattern: Option<String>,
    /// Architecture filter
    pub arch: Option<String>,
    /// Repository ID filter
    pub repo: Option<String>,
    /// Only show installed packages
    pub installed: bool,
    /// Only show available packages
    pub available: bool,
    /// Only show updatable packages
    pub updates: bool,
    /// Only show recently added packages
    pub recent: bool,
    /// Description filter
    pub description: Option<String>,
    /// Only show installed packages not present in any repository
    pub extras: bool,
    /// Only show installed packages obsoleted by a repository package
    pub obsoletes: bool,
    /// Only show installed packages that can be auto-removed
    pub autoremovable: bool,
}

impl QueryFilter {
    /// Create a new QueryFilter
    pub fn new() -> Self {
        Self::default()
    }

    /// Set name pattern filter
    pub fn with_name(mut self, pattern: impl Into<String>) -> Self {
        self.name_pattern = Some(pattern.into());
        self
    }

    /// Set architecture filter
    pub fn with_arch(mut self, arch: impl Into<String>) -> Self {
        self.arch = Some(arch.into());
        self
    }

    /// Set repository filter
    pub fn with_repo(mut self, repo: impl Into<String>) -> Self {
        self.repo = Some(repo.into());
        self
    }

    /// Only show installed packages
    pub fn with_installed(mut self) -> Self {
        self.installed = true;
        self
    }

    /// Only show available packages
    pub fn with_available(mut self) -> Self {
        self.available = true;
        self
    }

    /// Only show updatable packages
    pub fn with_updates(mut self) -> Self {
        self.updates = true;
        self
    }

    /// Only show recent packages
    pub fn with_recent(mut self) -> Self {
        self.recent = true;
        self
    }

    /// Only show installed packages missing from the repositories
    pub fn with_extras(mut self) -> Self {
        self.extras = true;
        self
    }

    /// Only show installed packages obsoleted by a repository package
    pub fn with_obsoletes(mut self) -> Self {
        self.obsoletes = true;
        self
    }

    /// Only show installed packages that can be auto-removed
    pub fn with_autoremovable(mut self) -> Self {
        self.autoremovable = true;
        self
    }

    /// Check if filter requires all packages
    pub fn is_empty(&self) -> bool {
        self.name_pattern.is_none()
            && self.arch.is_none()
            && self.repo.is_none()
            && !self.installed
            && !self.available
            && !self.updates
            && !self.recent
            && self.description.is_none()
            && !self.extras
            && !self.obsoletes
            && !self.autoremovable
    }
}

/// Query result containing matched packages
#[derive(Debug, Clone, Default)]
pub struct QueryResult {
    /// List of matching packages
    pub packages: Vec<PackageInfo>,
    /// Total number of packages matched
    pub total: usize,
    /// Number of available packages
    pub available_count: usize,
    /// Number of installed packages
    pub installed_count: usize,
    /// `--obsoletes`：被废弃的已安装包及其废弃者
    pub obsoleted: Vec<ObsoletedPackage>,
}

impl QueryResult {
    /// Create a new QueryResult
    pub fn new(packages: Vec<PackageInfo>) -> Self {
        let total = packages.len();
        // Note: is_installed tracking would require comparing with system RPMDB
        // For now, all packages from repos are considered available
        let installed_count = 0;
        let available_count = total;

        Self {
            packages,
            total,
            available_count,
            installed_count,
            obsoleted: Vec::new(),
        }
    }

    /// Check if query returned any results
    pub fn is_empty(&self) -> bool {
        self.packages.is_empty()
    }

    /// Get the first package if available
    pub fn first(&self) -> Option<&PackageInfo> {
        self.packages.first()
    }
}

/// `search` 匹配到的字段，顺序与 dnf 的 `MatchCounter` 一致
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SearchField {
    Name,
    Summary,
    Description,
    Url,
}

impl SearchField {
    /// 段标题里用的名字（`Name` / `Summary` / `Description` / `URL`）
    pub fn label(&self) -> &'static str {
        match self {
            SearchField::Name => "Name",
            SearchField::Summary => "Summary",
            SearchField::Description => "Description",
            SearchField::Url => "URL",
        }
    }

    /// dnf `match_counter.WEIGHTS`：名字权重最高，URL 最低
    fn weight(&self) -> i32 {
        match self {
            SearchField::Name => 7,
            SearchField::Summary => 4,
            SearchField::Description => 2,
            SearchField::Url => 1,
        }
    }

    fn value<'a>(&self, pkg: &'a PackageInfo) -> &'a str {
        match self {
            SearchField::Name => &pkg.name,
            SearchField::Summary => &pkg.summary,
            SearchField::Description => &pkg.description,
            SearchField::Url => &pkg.url,
        }
    }
}

/// `search` 的一条结果（对应 dnf `MatchCounter` 里的一个包）
#[derive(Debug, Clone)]
pub struct SearchMatch {
    /// 命中的包
    pub package: PackageInfo,
    /// 命中的字段，顺序为 name / summary / description / url
    pub fields: Vec<SearchField>,
    /// 命中的关键字，按输入顺序去重
    pub needles: Vec<String>,
    /// 字段原文与关键字完全一致（dnf 的 `Exactly Matched`）
    pub exact: bool,
    /// dnf 的排序权重（权重相同时按包名升序）
    pub weight: i32,
}

impl SearchMatch {
    /// dnf 的段标题：`Name & Summary Matched: bash`
    pub fn section_title(&self) -> String {
        let attrs: Vec<&str> = self.fields.iter().map(|f| f.label()).collect();
        let attrs = attrs.join(" & ");
        let needles = self.needles.join(", ");

        if self.exact {
            format!("{attrs} Exactly Matched: {needles}")
        } else {
            format!("{attrs} Matched: {needles}")
        }
    }

    /// dnf 的结果行：`name.arch : summary`
    pub fn format_line(&self) -> String {
        format!(
            "{}.{} : {}",
            self.package.name, self.package.nevra.arch, self.package.summary
        )
    }
}

/// Package query engine
#[allow(dead_code)]
pub struct PackageQuery {
    config: Config,
    repo_manager: RepoManager,
    /// 被标记为用户安装的包（`--autoremovable` 时排除）
    user_installed: HashSet<String>,
    /// reason 记录为 dependency 的包（`--autoremovable` 的保守默认白名单）
    autoremovable_candidates: HashSet<String>,
    /// 仓库 ID -> priority（数字越小优先级越高）
    repo_priority: HashMap<String, u8>,
    /// 包名 -> 来源仓库（历史事务记录，等价 dnf 的 yumdb `from_repo`）
    from_repo: HashMap<String, String>,
    /// rpmdb 快照：`--installed` 等需要时读取一次后缓存，避免重复调用 rpm
    installed: RefCell<Option<Vec<InstalledPackage>>>,
}

impl PackageQuery {
    /// Create a new PackageQuery instance
    pub fn new(config: Config) -> Result<Self> {
        let mut repo_manager = RepoManager::new(&config);
        // `--refresh` 时强制重新下载，否则缓存没过期就复用本地的（dnf SYNC_LAZY）
        repo_manager.load_all(config.refresh)?;

        let repo_priority = repo_manager
            .repos()
            .iter()
            .map(|repo| (repo.id().to_string(), repo.config().priority))
            .collect();

        // 来源仓库记录缺失不影响其它查询，读不到就当作没有
        let from_repo = crate::history::HistoryDB::with_default_path(config.cache_dir())
            .and_then(|db| db.package_from_repos())
            .unwrap_or_default();

        Ok(Self {
            config,
            repo_manager,
            user_installed: HashSet::new(),
            autoremovable_candidates: HashSet::new(),
            repo_priority,
            from_repo,
            installed: RefCell::new(None),
        })
    }

    /// 设置被标记为用户安装的包，这些包不参与 `--autoremovable`
    pub fn set_user_installed(&mut self, packages: Vec<String>) {
        self.user_installed = packages.into_iter().collect();
    }

    /// 设置 reason 记录为 dependency 的包集合（`--autoremovable` 白名单）
    pub fn set_autoremovable_candidates(&mut self, packages: Vec<String>) {
        self.autoremovable_candidates = packages.into_iter().collect();
    }

    /// 仓库中所有可用包
    ///
    /// excludepkgs（T-23/P3）在这里统一生效：`[main] exclude` 与各仓库的
    /// `excludepkgs` 命中的包不进入候选，查询（list/info/provides/…）与
    /// 事务求解（install/update/… 的 load_available 候选池）共用这一份结果；
    /// `--disableexcludes` 可按 dnf 口径按范围停用。已安装包不受影响。
    pub fn available_packages(&self) -> Vec<PackageInfo> {
        let mut packages = Vec::new();
        for repo in self.repo_manager.repos() {
            for pkg in repo.list_packages() {
                packages.push((*pkg).clone());
            }
        }

        let repo_exclude = |repo_id: &str| -> Vec<String> {
            self.config
                .get_repo(repo_id)
                .map(|r| r.excludepkgs.clone())
                .unwrap_or_default()
        };
        packages.retain(|pkg| {
            !crate::config::package_is_excluded(
                &pkg.name,
                &pkg.repo_id,
                &self.config.main.exclude,
                &repo_exclude(&pkg.repo_id),
                &self.config.disable_excludes,
            )
        });

        packages
    }

    /// rpmdb 中的已安装包，已转成统一的 `PackageInfo`
    pub fn installed_packages(&self) -> Result<Vec<PackageInfo>> {
        let installed = self.load_installed()?;
        Ok(installed.iter().map(installed_to_package_info).collect())
    }

    /// 读取 rpmdb，同一进程内只读取一次
    fn load_installed(&self) -> Result<Vec<InstalledPackage>> {
        if let Some(cached) = self.installed.borrow().as_ref() {
            return Ok(cached.clone());
        }
        let packages = rpmdb::load_installed()?;
        *self.installed.borrow_mut() = Some(packages.clone());
        Ok(packages)
    }

    /// 按 `--installed` / `--available` 选择数据源
    ///
    /// - 只给 `--installed`：仅 rpmdb；
    /// - 只给 `--available`：仅仓库；
    /// - 两个都给、或都没给且默认范围是 `All`：两者合并。
    fn collect_packages(
        &self,
        filter: &QueryFilter,
        default: DefaultScope,
    ) -> Result<Vec<PackageInfo>> {
        let (want_installed, want_available) = resolve_scope(filter, default);

        let mut packages = Vec::new();
        if want_installed {
            packages.extend(self.installed_packages()?);
        }
        if want_available {
            packages.extend(self.available_packages());
        }

        Ok(dedupe_packages(packages))
    }

    /// Execute a query with the given filter
    ///
    /// 与 `dnf repoquery` 一致：两个范围参数都没给时只返回仓库里的可用包。
    pub fn query(&self, filter: &QueryFilter) -> Result<QueryResult> {
        self.query_with_scope(filter, DefaultScope::Available)
    }

    /// 与 `query()` 相同，但两个范围参数都没给时返回「已安装 + 可用」
    pub fn query_all(&self, filter: &QueryFilter) -> Result<QueryResult> {
        self.query_with_scope(filter, DefaultScope::All)
    }

    /// 指定仓库范围内的包（`repo-pkgs` / `repository-packages <repo> list`）
    ///
    /// `--installed` 时 rpmdb 里没有「来自哪个仓库」的记录，退化为
    /// 「该仓库提供了同名包、且系统已安装」。
    pub fn query_repo(&self, repo_id: &str, filter: &QueryFilter) -> Result<QueryResult> {
        let available: Vec<PackageInfo> = self
            .available_packages()
            .into_iter()
            .filter(|p| p.repo_id == repo_id)
            .collect();

        if filter.installed && !filter.available {
            let installed = self.installed_packages()?;
            return Ok(build_result(select_installed_from_repo(
                &installed, &available, &self.from_repo, repo_id,
            )));
        }

        Ok(build_result(available))
    }

    fn query_with_scope(
        &self,
        filter: &QueryFilter,
        default: DefaultScope,
    ) -> Result<QueryResult> {
        // `--extras` / `--obsoletes` / `--autoremovable` 都作用在已安装包上
        if filter.extras || filter.obsoletes || filter.autoremovable {
            let available = self.available_packages();
            return self.query_installed(filter, &available);
        }

        // `--updates`（复测修复）：`updates` 标志此前从未实现，
        // 退化成与 available 相同的查询（count --updates 恒等于 Available）
        if filter.updates {
            let available = self.available_packages();
            return self.query_updates(filter, &available);
        }

        let packages = self.apply_filter(&self.collect_packages(filter, default)?, filter);
        Ok(build_result(packages))
    }

    /// `--updates`：已安装包中存在更高仓库版本的升级候选（dnf `list updates`）
    ///
    /// 对每个已安装包，在仓库里找同名且 NEVRA 更高的版本；同名多个候选时
    /// 只取最高的一个（dnf 的 latest 语义）。返回的是仓库侧的新版本。
    fn query_updates(
        &self,
        filter: &QueryFilter,
        available: &[PackageInfo],
    ) -> Result<QueryResult> {
        let installed = self.installed_packages()?;

        let mut selected: Vec<PackageInfo> = Vec::new();
        for inst in &installed {
            // repo::Nevra 没有 rpm 语义比较，转成 package::Nevra 复用其
            // compare（epoch + rpmvercmp，与求解器同口径）
            let inst_nevra = crate::package::Nevra {
                name: inst.name.clone(),
                epoch: inst.nevra.epoch,
                version: inst.nevra.version.clone(),
                release: inst.nevra.release.clone(),
                arch: inst.nevra.arch.clone(),
            };
            let mut best: Option<&PackageInfo> = None;
            for a in available {
                let a_nevra = crate::package::Nevra {
                    name: a.name.clone(),
                    epoch: a.nevra.epoch,
                    version: a.nevra.version.clone(),
                    release: a.nevra.release.clone(),
                    arch: a.nevra.arch.clone(),
                };
                if a_nevra.name != inst_nevra.name {
                    continue;
                }
                if a_nevra.compare(&inst_nevra) != std::cmp::Ordering::Greater {
                    continue;
                }
                best = match best {
                    Some(b) if {
                        let b_nevra = crate::package::Nevra {
                            name: b.name.clone(),
                            epoch: b.nevra.epoch,
                            version: b.nevra.version.clone(),
                            release: b.nevra.release.clone(),
                            arch: b.nevra.arch.clone(),
                        };
                        a_nevra.compare(&b_nevra) != std::cmp::Ordering::Greater
                    } => best,
                    _ => Some(a),
                };
            }
            if let Some(b) = best {
                selected.push(b.clone());
            }
        }

        // 与其它路径一致：支持 name / arch 过滤
        if let Some(ref pattern) = filter.name_pattern {
            selected.retain(|p| matches_pattern(&p.name, pattern));
        }
        if let Some(ref arch) = filter.arch {
            selected.retain(|p| &p.nevra.arch == arch);
        }

        Ok(build_result(selected))
    }

    /// 按 rpmdb 计算 `--extras` / `--obsoletes` / `--autoremovable`
    fn query_installed(
        &self,
        filter: &QueryFilter,
        available: &[PackageInfo],
    ) -> Result<QueryResult> {
        let mut selected = self.load_installed()?;
        let mut obsoleted = Vec::new();

        if filter.extras {
            let repo_names: HashSet<String> =
                available.iter().map(|p| p.name.clone()).collect();
            selected = rpmdb::select_extras(&selected, &repo_names);
        }

        if filter.obsoletes {
            // 与 dnf 一致：同名包只取优先级最高的仓库里的版本
            let candidates = rpmdb::keep_highest_priority_repos(available, &self.repo_priority);
            obsoleted = rpmdb::select_obsoletes(&selected, &candidates);
            selected = dedupe_obsoleted(&obsoleted);
        }

        if filter.autoremovable {
            selected = rpmdb::select_autoremovable(
                &selected,
                &self.user_installed,
                &self.autoremovable_candidates,
            );
        }

        if let Some(ref pattern) = filter.name_pattern {
            selected.retain(|p| matches_pattern(&p.name, pattern));
            obsoleted.retain(|o| matches_pattern(&o.installed.name, pattern));
        }
        if let Some(ref arch) = filter.arch {
            selected.retain(|p| &p.arch == arch);
        }

        let total = selected.len();
        let packages: Vec<PackageInfo> = selected.iter().map(installed_to_package_info).collect();

        Ok(QueryResult {
            packages,
            total,
            available_count: 0,
            installed_count: total,
            obsoleted,
        })
    }

    /// Apply filters to package list
    fn apply_filter(&self, packages: &[PackageInfo], filter: &QueryFilter) -> Vec<PackageInfo> {
        packages
            .iter()
            .filter(|p| self.matches_filter(p, filter))
            .cloned()
            .collect()
    }

    /// Check if a package matches the filter
    fn matches_filter(&self, pkg: &PackageInfo, filter: &QueryFilter) -> bool {
        // Name pattern filter
        if let Some(ref pattern) = filter.name_pattern {
            if !matches_pattern(&pkg.name, pattern) {
                return false;
            }
        }

        // Architecture filter
        if let Some(ref arch) = filter.arch {
            if &pkg.nevra.arch != arch {
                return false;
            }
        }

        // Repository filter
        if let Some(ref repo) = filter.repo {
            if &pkg.repo_id != repo {
                return false;
            }
        }

        // `--installed` / `--available` 由数据源选择（`collect_packages`）完成，
        // 这里不再重复判断：来自 rpmdb 的包 `repo_id` 恒为 `installed`。

        // Description filter (for search)
        if let Some(ref desc_pattern) = filter.description {
            let search_text =
                format!("{} {} {}", pkg.name, pkg.summary, pkg.description).to_lowercase();

            if !search_text.contains(&desc_pattern.to_lowercase()) {
                return false;
            }
        }

        true
    }

    /// Execute list command
    pub fn list(&self, filter: &QueryFilter) -> Result<QueryResult> {
        self.query(filter)
    }

    /// Execute search command
    ///
    /// 与 dnf 一致：默认只匹配 name / summary，`--all` 时再加上 description / URL；
    /// 已安装包和仓库包都参与匹配（dnf 的 sack 里包含 @System）。
    pub fn search(&self, patterns: &[String], all: bool) -> Result<Vec<SearchMatch>> {
        if all {
            self.fill_installed_details()?;
        }

        let filter = QueryFilter {
            installed: true,
            available: true,
            ..Default::default()
        };
        let packages = self.collect_packages(&filter, DefaultScope::All)?;

        Ok(search_packages(&packages, patterns, all))
    }

    /// `--all` 需要已安装包的 description / URL，这里按需从 rpmdb 补读一次
    fn fill_installed_details(&self) -> Result<()> {
        let mut installed = self.load_installed()?;

        if installed
            .iter()
            .all(|p| p.description.is_empty() && p.url.is_empty())
        {
            rpmdb::fill_details(&mut installed)?;
            *self.installed.borrow_mut() = Some(installed);
        }

        Ok(())
    }

    /// Execute info command - get detailed info for a package
    ///
    /// `filter` 里的 `--installed` / `--available` 决定查 rpmdb 还是仓库，
    /// 两个都没给时与 dnf 一致，两者都查。
    pub fn info(&self, package_name: &str, filter: &QueryFilter) -> Result<Vec<PackageInfo>> {
        let filter = QueryFilter {
            name_pattern: Some(package_name.to_string()),
            ..filter.clone()
        };

        Ok(self.query_all(&filter)?.packages)
    }

    /// Execute provides command - find which package provides a capability
    ///
    /// 数据源与 `info` 一致，受 `--installed` / `--available` 控制。
    /// `capability` 以 `/` 开头时按**文件路径**匹配（dnf 的 file provides）。
    pub fn provides(&self, capability: &str, filter: &QueryFilter) -> Result<QueryResult> {
        if capability.starts_with('/') {
            return self.provides_file(capability, filter);
        }

        let packages = self
            .collect_packages(filter, DefaultScope::All)?
            .into_iter()
            .filter(|pkg| {
                // rpm 的包隐式提供自己的名字，`provides bash` 也要能命中 bash
                pkg.name == capability || pkg.provides.iter().any(|p| p.name == capability)
            })
            .collect();

        Ok(build_result(packages))
    }

    /// 按文件路径查找提供者：已安装侧查 rpmdb 的 FILENAMES，可用侧查 filelists.xml
    fn provides_file(&self, path: &str, filter: &QueryFilter) -> Result<QueryResult> {
        let (want_installed, want_available) = resolve_scope(filter, DefaultScope::All);
        let mut packages = Vec::new();

        if want_installed {
            let mut installed = self.load_installed()?;
            rpmdb::fill_files(&mut installed)?;
            packages.extend(
                rpmdb::select_by_file(&installed, path)
                    .into_iter()
                    .map(installed_to_package_info),
            );
        }

        if want_available {
            packages.extend(self.repo_manager.find_file_providers(path)?);
        }

        Ok(build_result(dedupe_packages(packages)))
    }
}

/// `--obsoletes`：同一个已安装包可能被多个仓库包废弃，列表去重后只保留一份
fn dedupe_obsoleted(obsoleted: &[ObsoletedPackage]) -> Vec<InstalledPackage> {
    let mut seen: HashSet<String> = HashSet::new();
    let mut packages = Vec::new();

    for entry in obsoleted {
        let key = format!("{}.{}-{}", entry.installed.name, entry.installed.arch, entry.installed.evr());
        if seen.insert(key) {
            packages.push(entry.installed.clone());
        }
    }

    packages
}

/// 把 rpmdb 中的已安装包转换为统一的 PackageInfo
pub fn installed_to_package_info(pkg: &InstalledPackage) -> PackageInfo {
    PackageInfo {
        name: pkg.name.clone(),
        nevra: Nevra {
            name: pkg.name.clone(),
            epoch: pkg.epoch,
            version: pkg.version.clone(),
            release: pkg.release.clone(),
            arch: pkg.arch.clone(),
        },
        summary: pkg.summary.clone(),
        description: pkg.description.clone(),
        url: pkg.url.clone(),
        // rpmdb 只取到能力名，没有版本约束，flags/epoch/version 保持默认
        provides: pkg.provides.iter().map(name_only_dep).collect(),
        requires: pkg.requires.iter().map(name_only_dep).collect(),
        files: pkg.files.clone(),
        repo_id: INSTALLED_REPO_ID.to_string(),
        ..Default::default()
    }
}

/// 只有名字、没有版本约束的依赖
fn name_only_dep(name: &String) -> Dependency {
    Dependency {
        name: name.clone(),
        flags: DepFlags::default(),
        epoch: 0,
        version: String::new(),
        release: String::new(),
    }
}

/// 由 `--installed` / `--available` 推出「要不要查 rpmdb」和「要不要查仓库」
///
/// 返回 `(want_installed, want_available)`。
pub fn resolve_scope(filter: &QueryFilter, default: DefaultScope) -> (bool, bool) {
    match (filter.installed, filter.available) {
        // 两个都给：等价于不过滤
        (true, true) => (true, true),
        (true, false) => (true, false),
        (false, true) => (false, true),
        // 两个都没给：按命令的默认范围
        (false, false) => match default {
            DefaultScope::All => (true, true),
            DefaultScope::Available => (false, true),
        },
    }
}

/// 指定仓库范围内的已安装包
///
/// dnf 用 yumdb 的 `from_repo` 记录来源仓库，但那个记录只覆盖 dnf 自己装过的包。
/// 这里的判据按优先级：
/// 1. 有事务记录（`from_repo`）的包：以记录为准，与 dnf 一致；
/// 2. 没有记录的包：退化为 NEVRA 精确匹配——系统里装的正是该仓库中的这个版本。
pub fn select_installed_from_repo(
    installed: &[PackageInfo],
    available: &[PackageInfo],
    from_repo: &HashMap<String, String>,
    repo_id: &str,
) -> Vec<PackageInfo> {
    let keys: HashSet<(String, u32, String, String, String)> =
        available.iter().map(nevra_key).collect();

    installed
        .iter()
        .filter(|p| match from_repo.get(&p.name) {
            Some(recorded) => recorded == repo_id,
            // 无记录时才回退到版本比对
            None => keys.contains(&nevra_key(p)),
        })
        .cloned()
        .collect()
}

/// 统计结果里的已安装 / 可用数量
fn build_result(packages: Vec<PackageInfo>) -> QueryResult {
    let total = packages.len();
    let installed_count = packages
        .iter()
        .filter(|p| p.repo_id == INSTALLED_REPO_ID)
        .count();

    QueryResult {
        packages,
        total,
        available_count: total - installed_count,
        installed_count,
        obsoleted: Vec::new(),
    }
}

/// 包的去重/比对键：name + epoch + version + release + arch
fn nevra_key(pkg: &PackageInfo) -> (String, u32, String, String, String) {
    (
        pkg.name.clone(),
        pkg.nevra.epoch,
        pkg.nevra.version.clone(),
        pkg.nevra.release.clone(),
        pkg.nevra.arch.clone(),
    )
}

/// 已安装与可用包合并后按 NEVRA 去重（同一个包在系统和仓库里同时存在时只留一份）
fn dedupe_packages(packages: Vec<PackageInfo>) -> Vec<PackageInfo> {
    let mut seen: HashSet<(String, u32, String, String, String)> = HashSet::new();

    packages
        .into_iter()
        .filter(|p| seen.insert(nevra_key(p)))
        .collect()
}

/// `search` 的匹配与排序
///
/// 与 dnf 一致：
/// - 默认只匹配 name / summary，`--all` 时再加上 description / URL；
/// - 默认要求包命中**每一个**关键字（多关键字是「与」），`--all` 时不要求；
/// - 同名同架构的包只保留版本最高的一个（dnf 的 `latest`）；
/// - 结果按 dnf 的权重降序、包名升序排列。
pub fn search_packages(
    packages: &[PackageInfo],
    patterns: &[String],
    all: bool,
) -> Vec<SearchMatch> {
    let fields: Vec<SearchField> = if all {
        vec![
            SearchField::Name,
            SearchField::Summary,
            SearchField::Description,
            SearchField::Url,
        ]
    } else {
        vec![SearchField::Name, SearchField::Summary]
    };

    let mut matches = Vec::new();

    for pkg in keep_latest(packages).iter() {
        let mut hits: Vec<(SearchField, String)> = Vec::new();
        for field in &fields {
            let value = field.value(pkg);
            if value.is_empty() {
                continue;
            }
            for pattern in patterns {
                if field_contains(value, pattern) {
                    hits.push((*field, pattern.clone()));
                }
            }
        }

        if hits.is_empty() {
            continue;
        }

        // 不带 --all 时每个关键字都要命中，否则 `search a b` 会退化成「或」
        if !all && !patterns.iter().all(|p| hits.iter().any(|(_, n)| n == p)) {
            continue;
        }

        let mut fields_hit: Vec<SearchField> = Vec::new();
        for (field, _) in &hits {
            if !fields_hit.contains(field) {
                fields_hit.push(*field);
            }
        }

        let mut needles: Vec<String> = Vec::new();
        for pattern in patterns {
            if hits.iter().any(|(_, n)| n == pattern) && !needles.contains(pattern) {
                needles.push(pattern.clone());
            }
        }

        // dnf 的 `matched_haystacks(pkg) == matched_needles(pkg)`：字段原文就是关键字
        let haystacks: HashSet<&str> = hits.iter().map(|(f, _)| f.value(pkg)).collect();
        let needle_set: HashSet<&str> = hits.iter().map(|(_, n)| n.as_str()).collect();
        let exact = haystacks == needle_set;

        let weight: i32 = hits
            .iter()
            .map(|(field, needle)| {
                if *field == SearchField::Name && pkg.name == *needle {
                    2 * field.weight()
                } else {
                    field.weight()
                }
            })
            .sum();

        matches.push(SearchMatch {
            package: pkg.clone(),
            fields: fields_hit,
            needles,
            exact,
            weight,
        });
    }

    matches.sort_by(|a, b| {
        b.weight
            .cmp(&a.weight)
            .then_with(|| a.package.name.cmp(&b.package.name))
    });

    matches
}

/// 同名同架构的包只保留版本最高的一个（对应 dnf 的 `latest` 过滤）
fn keep_latest(packages: &[PackageInfo]) -> Vec<PackageInfo> {
    let mut best: HashMap<(String, String), PackageInfo> = HashMap::new();

    for pkg in packages {
        let key = (pkg.name.clone(), pkg.nevra.arch.clone());
        match best.get(&key) {
            Some(current) if comparable(current).compare(&comparable(pkg)) != Ordering::Less => {}
            _ => {
                best.insert(key, pkg.clone());
            }
        }
    }

    best.into_values().collect()
}

/// 转成带 rpm 版本比较能力的 NEVRA
fn comparable(pkg: &PackageInfo) -> crate::package::Nevra {
    crate::package::Nevra::new(
        pkg.nevra.name.clone(),
        pkg.nevra.epoch,
        pkg.nevra.version.clone(),
        pkg.nevra.release.clone(),
        pkg.nevra.arch.clone(),
    )
}

/// 字段是否命中关键字：普通关键字按子串匹配，含 `*`/`?` 时按通配匹配（都与 dnf 一致）
fn field_contains(value: &str, needle: &str) -> bool {
    let value = value.to_lowercase();
    let needle = needle.to_lowercase();

    if needle.contains('*') || needle.contains('?') {
        matches_pattern(&value, &needle)
    } else {
        value.contains(&needle)
    }
}

/// Match a name against a pattern (supports wildcards)
fn matches_pattern(name: &str, pattern: &str) -> bool {
    if pattern.contains('*') || pattern.contains('?') {
        // Simple wildcard matching - escape special regex chars first
        let mut regex_pattern = String::new();
        for ch in pattern.chars() {
            match ch {
                '*' => regex_pattern.push_str(".*"),
                '?' => regex_pattern.push('.'),
                '.' | '+' | '(' | ')' | '[' | ']' | '^' | '$' | '|' | '\\' => {
                    regex_pattern.push('\\');
                    regex_pattern.push(ch);
                }
                _ => regex_pattern.push(ch),
            }
        }

        regex::Regex::new(&format!("^{}$", regex_pattern))
            .map(|re| re.is_match(name))
            .unwrap_or(false)
    } else {
        // Exact match
        name == pattern
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_query_filter_empty() {
        let filter = QueryFilter::default();
        assert!(filter.is_empty());
    }

    #[test]
    fn test_query_filter_with_name() {
        let filter = QueryFilter::new().with_name("vim");
        assert!(!filter.is_empty());
        assert_eq!(filter.name_pattern, Some("vim".to_string()));
    }

    #[test]
    fn test_query_filter_chaining() {
        let filter = QueryFilter::new()
            .with_name("bash")
            .with_arch("x86_64")
            .with_installed();

        assert_eq!(filter.name_pattern, Some("bash".to_string()));
        assert_eq!(filter.arch, Some("x86_64".to_string()));
        assert!(filter.installed);
    }

    fn scope_filter(installed: bool, available: bool) -> QueryFilter {
        QueryFilter {
            installed,
            available,
            ..Default::default()
        }
    }

    #[test]
    fn test_resolve_scope_explicit_flags_win() {
        // 只给 --installed：只查 rpmdb
        assert_eq!(
            resolve_scope(&scope_filter(true, false), DefaultScope::Available),
            (true, false)
        );
        // 只给 --available：只查仓库
        assert_eq!(
            resolve_scope(&scope_filter(false, true), DefaultScope::All),
            (false, true)
        );
        // 两个都给：都查
        assert_eq!(
            resolve_scope(&scope_filter(true, true), DefaultScope::Available),
            (true, true)
        );
    }

    #[test]
    fn test_resolve_scope_defaults_differ_per_command() {
        // `dnf repoquery` 默认只查仓库
        assert_eq!(
            resolve_scope(&scope_filter(false, false), DefaultScope::Available),
            (false, true)
        );
        // `dnf info` / `dnf provides` 默认两个都查
        assert_eq!(
            resolve_scope(&scope_filter(false, false), DefaultScope::All),
            (true, true)
        );
    }

    #[test]
    fn test_select_installed_from_repo_requires_an_exact_nevra_match() {
        let installed = vec![
            installed_info("bash", "5.2", "14.ule4"),
            installed_info("bash", "5.2", "14.oe2403sp1"),
            installed_info("vim", "9.0", "1.ule4"),
        ];
        // 仓库里只有 bash 的 ule4 版本
        let available = vec![available_info("bash", "5.2", "14.ule4", "Base")];

        let selected = select_installed_from_repo(&installed, &available, &HashMap::new(), "Base");
        let releases: Vec<&str> = selected.iter().map(|p| p.nevra.release.as_str()).collect();

        assert_eq!(selected.len(), 1);
        assert_eq!(releases, ["14.ule4"]);
    }

    #[test]
    fn test_select_installed_from_repo_prefers_the_recorded_repo() {
        let installed = vec![
            installed_info("bash", "5.2", "14.ule4"),
            installed_info("vim", "9.0", "1.ule4"),
        ];
        let available = vec![
            available_info("bash", "5.2", "14.ule4", "Base"),
            available_info("vim", "9.0", "1.ule4", "Base"),
        ];
        // 两个包的版本都与 Base 一致，但事务记录里 vim 来自另一个仓库
        let from_repo: HashMap<String, String> = [
            ("bash".to_string(), "Base".to_string()),
            ("vim".to_string(), "Update".to_string()),
        ]
        .into_iter()
        .collect();

        let selected = select_installed_from_repo(&installed, &available, &from_repo, "Base");
        let names: Vec<&str> = selected.iter().map(|p| p.name.as_str()).collect();

        assert_eq!(names, ["bash"]);
    }

    fn installed_info(name: &str, version: &str, release: &str) -> PackageInfo {
        installed_to_package_info(&InstalledPackage {
            name: name.to_string(),
            version: version.to_string(),
            release: release.to_string(),
            arch: "x86_64".to_string(),
            ..Default::default()
        })
    }

    fn available_info(name: &str, version: &str, release: &str, repo_id: &str) -> PackageInfo {
        PackageInfo {
            name: name.to_string(),
            nevra: Nevra {
                name: name.to_string(),
                epoch: 0,
                version: version.to_string(),
                release: release.to_string(),
                arch: "x86_64".to_string(),
            },
            repo_id: repo_id.to_string(),
            ..Default::default()
        }
    }

    #[test]
    fn test_installed_to_package_info_keeps_provides_and_repo() {
        let pkg = InstalledPackage {
            name: "bash".to_string(),
            version: "5.2".to_string(),
            release: "1".to_string(),
            arch: "x86_64".to_string(),
            provides: vec!["bash".to_string(), "sh".to_string()],
            requires: vec!["glibc".to_string()],
            ..Default::default()
        };

        let info = installed_to_package_info(&pkg);
        assert_eq!(info.repo_id, INSTALLED_REPO_ID);
        assert_eq!(
            info.provides.iter().map(|d| d.name.as_str()).collect::<Vec<_>>(),
            ["bash", "sh"]
        );
        assert_eq!(
            info.requires.iter().map(|d| d.name.as_str()).collect::<Vec<_>>(),
            ["glibc"]
        );
    }

    #[test]
    fn test_dedupe_packages_merges_identical_nevra() {
        let mut packages = available_info("bash", "5.2", "1", "Base");
        packages.repo_id = INSTALLED_REPO_ID.to_string();
        let duplicate = available_info("bash", "5.2", "1", "Base");
        let other = available_info("bash", "5.3", "1", "Base");

        let deduped = dedupe_packages(vec![packages, duplicate, other]);
        assert_eq!(deduped.len(), 2);
    }

    #[test]
    fn test_query_filter_installed_based_flags() {
        let filter = QueryFilter::new()
            .with_extras()
            .with_obsoletes()
            .with_autoremovable();

        assert!(filter.extras);
        assert!(filter.obsoletes);
        assert!(filter.autoremovable);
        assert!(!filter.is_empty());
    }

    #[test]
    fn test_matches_pattern_exact() {
        assert!(matches_pattern("bash", "bash"));
        assert!(!matches_pattern("bash", "vim"));
    }

    #[test]
    fn test_matches_pattern_wildcard() {
        assert!(matches_pattern("bash", "ba*"));
        assert!(matches_pattern("bash", "*sh"));
        // "bash" doesn't match "b*s" because it ends with "h" not "s"
        // But it does match "ba*" since "bash" starts with "ba"
        assert!(matches_pattern("bash", "ba*"));
        assert!(!matches_pattern("bash", "v*"));
    }

    #[test]
    fn test_matches_pattern_question() {
        assert!(matches_pattern("bash", "b?sh"));
        assert!(matches_pattern("bash", "???h"));
        assert!(!matches_pattern("bash", "b??s"));
    }

    #[test]
    fn test_query_result_counts() {
        // Note: PackageInfo does not have is_installed field in current implementation
        // This test verifies the counting logic with the actual struct
        let pkg1_nevra = crate::repo::Nevra::from_filename("pkg1-1.0-1.el8.x86_64.rpm").unwrap();
        let pkg2_nevra = crate::repo::Nevra::from_filename("pkg2-2.0-1.el8.x86_64.rpm").unwrap();

        let packages = vec![
            PackageInfo {
                name: "pkg1".to_string(),
                nevra: pkg1_nevra,
                summary: "Test package 1".to_string(),
                description: "".to_string(),
                url: "".to_string(),
                license: "".to_string(),
                vendor: "".to_string(),
                group: "".to_string(),
                size: Default::default(),
                files: vec![],
                provides: vec![],
                requires: vec![],
                conflicts: vec![],
                obsoletes: vec![],
                sourcerpm: None,
                buildhost: None,
                location: "".to_string(),
                checksum: "".to_string(),
                update_type: crate::repo::UpdateType::default(),
                repo_id: String::new(),
            },
            PackageInfo {
                name: "pkg2".to_string(),
                nevra: pkg2_nevra,
                summary: "Test package 2".to_string(),
                description: "".to_string(),
                url: "".to_string(),
                license: "".to_string(),
                vendor: "".to_string(),
                group: "".to_string(),
                size: Default::default(),
                files: vec![],
                provides: vec![],
                requires: vec![],
                conflicts: vec![],
                obsoletes: vec![],
                sourcerpm: None,
                buildhost: None,
                location: "".to_string(),
                checksum: "".to_string(),
                update_type: crate::repo::UpdateType::default(),
                repo_id: String::new(),
            },
        ];

        let result = QueryResult::new(packages);
        assert_eq!(result.total, 2);
        // All packages from repos are considered available (installed_count = 0)
        assert_eq!(result.installed_count, 0);
        assert_eq!(result.available_count, 2);
    }

    #[test]
    fn test_query_result_empty() {
        let result = QueryResult::default();
        assert!(result.is_empty());
        assert_eq!(result.total, 0);
    }

    fn search_pkg(name: &str, summary: &str, description: &str, url: &str) -> PackageInfo {
        let mut pkg = available_info(name, "1.0", "1", "Base");
        pkg.summary = summary.to_string();
        pkg.description = description.to_string();
        pkg.url = url.to_string();
        pkg
    }

    fn needles(items: &[&str]) -> Vec<String> {
        items.iter().map(|s| s.to_string()).collect()
    }

    fn search_sample() -> Vec<PackageInfo> {
        vec![
            // 与本机 openEuler 的 bash 一致：summary 里并没有 "bash"
            search_pkg(
                "bash",
                "It is the Bourne Again Shell",
                "The bash package provides the GNU Bourne Again shell",
                "https://www.gnu.org/software/bash/",
            ),
            search_pkg(
                "bash-completion",
                "Completion for bash command",
                "Programmable completion for the bash shell",
                "",
            ),
            search_pkg(
                "zsh",
                "A shell designed for interactive use",
                "zsh is a shell with bash compatible syntax",
                "https://www.zsh.org/",
            ),
        ]
    }

    #[test]
    fn test_search_matches_only_name_and_summary_by_default() {
        let matches = search_packages(&search_sample(), &needles(&["bash"]), false);
        let names: Vec<&str> = matches.iter().map(|m| m.package.name.as_str()).collect();

        // description / URL 里的 "bash" 不算命中
        assert_eq!(names, ["bash", "bash-completion"]);
        // summary 不含关键字时只命中 name，dnf 这时输出 "Name Exactly Matched"
        assert_eq!(matches[0].fields, vec![SearchField::Name]);
        assert!(matches[0].exact);
        assert_eq!(matches[0].section_title(), "Name Exactly Matched: bash");
        assert_eq!(matches[1].fields, vec![SearchField::Name, SearchField::Summary]);
        assert!(!matches[1].exact);
        assert_eq!(matches[1].section_title(), "Name & Summary Matched: bash");
    }

    #[test]
    fn test_search_all_adds_description_and_url() {
        let matches = search_packages(&search_sample(), &needles(&["bash"]), true);
        let names: Vec<&str> = matches.iter().map(|m| m.package.name.as_str()).collect();

        // zsh 只有 description 里提到 bash，--all 之前不会出现
        assert_eq!(names, ["bash", "bash-completion", "zsh"]);
        assert_eq!(
            matches[0].fields,
            vec![SearchField::Name, SearchField::Description, SearchField::Url]
        );
        assert_eq!(
            matches[1].fields,
            vec![SearchField::Name, SearchField::Summary, SearchField::Description]
        );
        assert_eq!(matches[2].fields, vec![SearchField::Description]);
        assert_eq!(matches[2].section_title(), "Description Matched: bash");
    }

    #[test]
    fn test_search_without_all_requires_every_keyword() {
        let packages = search_sample();

        // 默认语义是「与」：bash 只命中其中一个关键字
        let matches = search_packages(&packages, &needles(&["bash", "completion"]), false);
        let names: Vec<&str> = matches.iter().map(|m| m.package.name.as_str()).collect();
        assert_eq!(names, ["bash-completion"]);
        assert_eq!(matches[0].needles, vec!["bash", "completion"]);

        // --all 放宽为「或」：只命中一个关键字的包也会出现
        let matches = search_packages(&packages, &needles(&["bash", "completion"]), true);
        let names: Vec<&str> = matches.iter().map(|m| m.package.name.as_str()).collect();
        assert_eq!(names, ["bash-completion", "bash", "zsh"]);
    }

    #[test]
    fn test_search_keeps_only_the_newest_version() {
        let mut older = search_pkg("bash", "Bourne Again shell", "", "");
        older.nevra.version = "5.1".to_string();
        let mut newer = search_pkg("bash", "Bourne Again shell", "", "");
        newer.nevra.version = "5.2".to_string();

        let matches = search_packages(&[older, newer], &needles(&["bash"]), false);
        assert_eq!(matches.len(), 1);
        assert_eq!(matches[0].package.nevra.version, "5.2");
    }

    #[test]
    fn test_search_supports_glob_patterns() {
        let matches = search_packages(&search_sample(), &needles(&["bash-*"]), false);
        let names: Vec<&str> = matches.iter().map(|m| m.package.name.as_str()).collect();
        assert_eq!(names, ["bash-completion"]);
    }

    #[test]
    fn test_search_formats_a_dnf_style_line() {
        let matches = search_packages(&search_sample(), &needles(&["bash"]), false);
        assert_eq!(
            matches[0].format_line(),
            "bash.x86_64 : It is the Bourne Again Shell"
        );
    }
}
