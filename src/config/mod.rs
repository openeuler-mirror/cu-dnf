//! Configuration management

mod main_config;
mod repo_config;
mod repo_file;
mod vars;

pub use main_config::MainConfig;
pub use repo_config::RepoConfig;
pub use repo_file::{set_repo_enabled, set_repo_option};
pub use vars::Vars;

use crate::cli::Cli;
use anyhow::Result;
use std::path::{Path, PathBuf};

/// 默认仓库配置目录（installroot 生效时会被放到根目录下）
const DEFAULT_REPOS_DIR: &str = "/etc/yum.repos.d";

/// dnf `conf._search_inside_installroot()`：installroot 下有这份配置就用它，
/// 没有则回退宿主的（P6）
///
/// 这样 `--installroot` 指向一个还没放配置文件的空根目录时，仍然能用宿主的
/// `/etc/dnf/dnf.conf` 与 `/etc/yum.repos.d` 工作，和 dnf 一致。
fn inside_installroot_or_host(path: &str) -> PathBuf {
    let inside = crate::rpm::under_root(path);
    if crate::rpm::installroot().is_none() || inside.exists() {
        return inside;
    }
    PathBuf::from(path)
}

/// 统一配置
#[derive(Debug, Clone)]
pub struct Config {
    /// 主配置
    pub main: MainConfig,

    /// 仓库配置列表
    pub repos: Vec<RepoConfig>,

    /// 变量系统
    pub vars: Vars,

    /// 配置文件路径
    pub config_file: PathBuf,

    /// 仓库配置目录
    pub repos_dir: PathBuf,

    /// `--refresh`：本次执行把元数据当作已过期，强制重新下载
    ///
    /// 对应 dnf 的 `demands.freshest_metadata`（`dnf --refresh`）。
    pub refresh: bool,

    /// `--installroot`：把整棵目录树换到该目录下（P6）
    ///
    /// 生效后 rpm 调用带 `--root`，`cachedir` / `repos_dir` / 配置文件 / 锁文件
    /// 等系统路径都相对它解析（与 dnf 的 `conf.installroot` 同口径）。
    pub installroot: Option<PathBuf>,

    /// `--repo` / `--enablerepo` / `--disablerepo` 里没匹配到任何仓库的项
    ///
    /// dnf 对两种情况处理不同：禁用没匹配上只打印 `No repository match: <id>`
    /// 警告后继续，启用没匹配上则报 `Unknown repo: '<id>'` 并以 1 退出。
    pub unmatched_repos: Vec<UnmatchedRepo>,

    /// `--disableexcludes`（T-23/P3）：本次执行要停用的 exclude 范围
    ///
    /// 取值与 dnf 一致：`main`（跳过 `[main] exclude`）、`all`（全部不排除）、
    /// 或仓库 ID / 通配符（跳过对应仓库的 `excludepkgs`）。
    pub disable_excludes: Vec<String>,
}

/// 一次没匹配上任何仓库的筛选操作（T-21）
///
/// 与 dnf `cli.py::_configure_repos` 一致：禁用没匹配上只是告警，启用没匹配
/// 上要报错退出，所以这里连「当时是启用还是禁用」一起记住。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnmatchedRepo {
    /// 用户写的仓库 ID 或通配符
    pub pattern: String,
    /// 这次操作是启用（true）还是禁用（false）
    pub enable: bool,
}

/// 一条仓库启用/禁用操作，对应 dnf `opts.repos_ed` 里的 `(repo, operation)`
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RepoEdit {
    /// 仓库 ID 或通配符
    pub pattern: String,
    /// 真为启用，假为禁用
    pub enable: bool,
}

impl RepoEdit {
    /// 启用匹配 `pattern` 的仓库
    pub fn enable(pattern: impl Into<String>) -> Self {
        Self {
            pattern: pattern.into(),
            enable: true,
        }
    }

    /// 禁用匹配 `pattern` 的仓库
    pub fn disable(pattern: impl Into<String>) -> Self {
        Self {
            pattern: pattern.into(),
            enable: false,
        }
    }
}

/// 把 `--repo` / `--enablerepo` / `--disablerepo` 展开成操作序列
///
/// dnf 按参数在命令行里的出现顺序处理（`dnf/cli/cli.py::_configure_repos`），
/// `--repo` 等价于在最前面插入 `--disablerepo=*`。clap 拿不到「出现顺序」，
/// 这里固定为「先禁用后启用」：`--disablerepo=* --enablerepo=x` 得到 x 一个仓库。
pub fn repo_edits(cli: &Cli) -> Vec<RepoEdit> {
    let mut edits = Vec::new();

    if !cli.repo.is_empty() {
        edits.push(RepoEdit::disable("*"));
        edits.extend(split_repo_ids(&cli.repo).map(RepoEdit::enable));
    }
    edits.extend(split_repo_ids(&cli.disablerepo).map(RepoEdit::disable));
    edits.extend(split_repo_ids(&cli.enablerepo).map(RepoEdit::enable));

    edits
}

/// 与 dnf 一致：这几个参数的值按逗号或空白再拆一次（`option_parser._SplitCallback`）
fn split_repo_ids(values: &[String]) -> impl Iterator<Item = String> + '_ {
    values
        .iter()
        .flat_map(|value| value.split([',', ' ', '\t', '\n']))
        .filter(|id| !id.is_empty())
        .map(|id| id.to_string())
}

/// 按顺序把启用/禁用操作应用到仓库列表，返回没有匹配到任何仓库的操作
///
/// 返回顺序与 `edits` 一致，调用方据此复现 dnf 的输出顺序：
/// 禁用的没匹配上是 `No repository match`，启用的没匹配上是 `Unknown repo`。
pub fn apply_repo_edits(repos: &mut [RepoConfig], edits: &[RepoEdit]) -> Vec<UnmatchedRepo> {
    let mut unmatched: Vec<UnmatchedRepo> = Vec::new();

    for edit in edits {
        let mut matched = false;
        for repo in repos.iter_mut() {
            if repo_id_matches(&repo.id, &edit.pattern) {
                repo.enabled = edit.enable;
                matched = true;
            }
        }

        // dnf 里 `--repo` 展开出的 `*` 只用来清空，没有仓库时不必报警
        if !matched
            && edit.pattern != "*"
            && !unmatched.iter().any(|u| u.pattern == edit.pattern)
        {
            unmatched.push(UnmatchedRepo {
                pattern: edit.pattern.clone(),
                enable: edit.enable,
            });
        }
    }

    unmatched
}

/// `--best` / `--nobest` 覆盖配置里的 `best`（T-22）
///
/// 与 dnf 一致：命令行上后出现的那个生效（clap 的 `overrides_with` 保证
/// 两个不会同时为真），都没给时沿用配置文件里 `best` 的值。
pub fn best_from_cli(cli: &Cli, configured: bool) -> bool {
    if cli.nobest {
        false
    } else if cli.best {
        true
    } else {
        configured
    }
}

/// 仓库 ID 是否匹配 key（精确相等或通配符）
pub fn repo_id_matches(id: &str, key: &str) -> bool {
    if is_glob_pattern(key) {
        glob_matches(id, key)
    } else {
        id == key
    }
}

/// `--setvar=KEY=VALUE`（T-23/P1）：设置会话级变量
///
/// 与 dnf 的 `conf.substitutions[name] = value` 同口径：只影响本次执行，
/// 仓库配置里 `$KEY` / `$releasever` 之类的占位符会被替换。
/// CLI 的 `--releasever` 等价于 `--setvar=releasever=...` 的特例，在
/// setvar 之后应用，因此显式参数的优先级更高。
/// 格式非法时按 dnf 报 `Invalid setvar argument` 并退出。
pub fn apply_setvar(vars: &mut Vars, items: &[String]) -> anyhow::Result<()> {
    for item in items {
        let Some((key, value)) = item.split_once('=') else {
            anyhow::bail!("Invalid setvar argument: {}", item);
        };
        let key = key.trim();
        if key.is_empty() {
            anyhow::bail!("Invalid setvar argument: {}", item);
        }
        vars.set(key, value.to_string());
    }
    Ok(())
}

/// `--setopt=[REPO.]KEY=VALUE`（T-23/P2）：覆盖本次执行的配置项
///
/// 与 dnf 同口径：
/// - `main.<key>=<value>` 覆盖主配置；不带作用域前缀时也视为主配置；
/// - `<repoid>.<key>=<value>` 按 ID（或通配符）匹配仓库后覆盖仓库配置；
/// - 未知 key 只告警不中止（与 dnf 的 `Main config did not have a X attr.`
///   / `Repo X did not have a Y attr.` 一致）；没有仓库匹配时同样只告警；
/// - 值里可以再出现 `=`（如 URL），只有第一个 `=` 是分隔符。
///
/// 格式非法（缺 `=`）时按 dnf 报错并退出，与 `--setvar` 的处理一致。
pub fn apply_setopt(
    main: &mut MainConfig,
    repos: &mut [RepoConfig],
    items: &[String],
) -> anyhow::Result<()> {
    for item in items {
        let Some((target, value)) = item.split_once('=') else {
            anyhow::bail!("Invalid setopt argument: {}", item);
        };

        // 第一段是作用域：`main` / repoid（可含通配符）；不带前缀视为主配置
        let (scope, key) = match target.split_once('.') {
            Some((scope, key)) if !scope.is_empty() && !key.is_empty() => (scope, key),
            _ => ("main", target),
        };

        if scope == "main" {
            if !main.set(key, value)? {
                eprintln!("Warning: Main config did not have a {} attr. -- ignoring", key);
            }
            continue;
        }

        let mut matched = 0;
        for repo in repos.iter_mut().filter(|r| repo_id_matches(&r.id, scope)) {
            if !repo.set(key, value)? {
                eprintln!(
                    "Warning: Repo {} did not have a {} attr. -- ignoring",
                    repo.id, key
                );
            } else {
                matched += 1;
            }
        }
        if matched == 0 {
            eprintln!("No matching repo to modify: {}", scope);
        }
    }
    Ok(())
}

/// exclude 判定（T-23/P3）：仓库里的这个包是否要被排除
///
/// 与 dnf 的 sack 语义一致——exclude 只作用于仓库候选，不影响已安装包，
/// 查询与事务求解共用同一份结果。规则：
/// - `[main] exclude` / `excludepkgs` 与仓库 `excludepkgs` 都按 glob 匹配包名；
/// - `--disableexcludes=all` 关闭全部排除；
/// - `--disableexcludes=main` 只关 `[main]` 的；
/// - `--disableexcludes=<repoid>`（支持通配符）只关对应仓库的。
pub fn package_is_excluded(
    name: &str,
    repo_id: &str,
    main_exclude: &[String],
    repo_exclude: &[String],
    disable_excludes: &[String],
) -> bool {
    if disable_excludes.iter().any(|v| v == "all") {
        return false;
    }

    let matches_any = |patterns: &[String]| patterns.iter().any(|pat| glob_matches(name, pat));

    if !disable_excludes.iter().any(|v| v == "main") && matches_any(main_exclude) {
        return true;
    }

    // `<repoid>` 之外再放行通配符，与 dnf `get_matching()` 一致
    let repo_disabled = disable_excludes
        .iter()
        .any(|v| v != "main" && v != "all" && repo_id_matches(repo_id, v));
    if !repo_disabled && matches_any(repo_exclude) {
        return true;
    }

    false
}

impl Config {
    /// 加载配置
    pub fn load(cli: &Cli) -> Result<Self> {
        // `--installroot`（P6）：先按命令行给出的根目录定位配置文件，
        // dnf 也是先拿到 installroot 再去读 `<root>/etc/dnf/dnf.conf`
        crate::rpm::set_installroot(cli.installroot.as_deref().map(Path::new));

        // 确定配置文件路径
        let config_file = cli
            .config
            .as_ref()
            .map(PathBuf::from)
            .unwrap_or_else(|| inside_installroot_or_host("/etc/dnf/dnf.conf"));

        // 加载主配置
        let mut main = if config_file.exists() {
            MainConfig::from_file(&config_file)?
        } else {
            MainConfig::default()
        };

        // installroot 命令行优先，其次配置文件里的 `installroot`（与 dnf 的
        // 选项优先级一致）；确定后设置全局，rpm 调用会带上 `--root`
        let installroot = cli
            .installroot
            .as_ref()
            .map(PathBuf::from)
            .or_else(|| main.installroot.clone());
        crate::rpm::set_installroot(installroot.as_deref());
        main.installroot = installroot.clone();

        // 缓存目录与日志同样在根目录下（dnf：`os.path.join(installroot, cachedir)`）
        if installroot.is_some() {
            main.cachedir = crate::rpm::under_root(&main.cachedir);
            main.logfile = crate::rpm::under_root(&main.logfile);
        }

        // 确定仓库配置目录（installroot 生效时优先 `<root>/etc/yum.repos.d`）
        let repos_dir = if cli.config.is_some() {
            config_file
                .parent()
                .and_then(|p| p.parent()) // /etc/dnf -> /etc
                .map(|p| p.join("yum.repos.d"))
                .unwrap_or_else(|| inside_installroot_or_host(DEFAULT_REPOS_DIR))
        } else {
            inside_installroot_or_host(DEFAULT_REPOS_DIR)
        };

        // 加载变量系统（`os-release` 与 `/etc/dnf/vars` 也读 installroot 下的）
        let mut vars = Vars::with_root(installroot.as_deref());

        // `--setvar=KEY=VALUE`（T-23/P1）：会话级变量，在仓库 URL 做变量替换
        // 之前生效；`--releasever` 在其后应用，保持更高的优先级
        apply_setvar(&mut vars, &cli.setvar)?;

        // CLI 参数覆盖变量
        if let Some(ref releasever) = cli.releasever {
            vars.set("releasever", releasever.clone());
        }

        // `--best` / `--nobest` 覆盖配置里的 `best`（命令行上后出现的那个生效）
        main.best = best_from_cli(cli, main.best);

        // 加载仓库配置（按文件名排序，保证重复 ID 时后加载者稳定覆盖前者，与 dnf 一致）
        let mut repos = Vec::new();
        if repos_dir.exists() {
            let mut paths: Vec<PathBuf> = Vec::new();
            for entry in std::fs::read_dir(&repos_dir)? {
                let path = entry?.path();
                if path.extension().map(|e| e == "repo").unwrap_or(false) {
                    paths.push(path);
                }
            }
            paths.sort();

            for path in paths {
                if let Ok(repo_list) = RepoConfig::from_file(&path) {
                    for mut repo in repo_list {
                        // 记住来源文件，`repolist --enable/--disable` 要写回它
                        repo.source_file = Some(path.clone());
                        repos.push(repo);
                    }
                }
            }
        }

        // 应用变量替换
        for repo in &mut repos {
            repo.name = vars.substitute(&repo.name);
            repo.baseurl = repo
                .baseurl
                .iter()
                .map(|url| vars.substitute(url))
                .collect();
            repo.gpgkey = repo.gpgkey.iter().map(|url| vars.substitute(url)).collect();
            if let Some(ref metalink) = repo.metalink {
                repo.metalink = Some(vars.substitute(metalink));
            }
            if let Some(ref mirrorlist) = repo.mirrorlist {
                repo.mirrorlist = Some(vars.substitute(mirrorlist));
            }
        }

        // `--setopt=[REPO.]KEY=VALUE`（T-23/P2）：在变量替换之后应用，
        // 因此 setopt 给出的值按原样生效、不会再被 `$KEY` 改写
        apply_setopt(&mut main, &mut repos, &cli.setopt)?;

        // `--repo` / `--enablerepo` / `--disablerepo`：按 dnf `repos_ed` 的顺序
        // 先禁用后启用，没匹配上任何仓库的 ID 记下来，等命令执行时告警
        let unmatched_repos = apply_repo_edits(&mut repos, &repo_edits(cli));

        Ok(Self {
            main,
            repos,
            vars,
            config_file,
            repos_dir,
            refresh: cli.refresh,
            installroot,
            unmatched_repos,
            // `--disableexcludes=main,Base` 支持一项里写多个值（逗号分隔）
            disable_excludes: cli
                .disableexcludes
                .iter()
                .flat_map(|v| v.split(','))
                .map(|v| v.trim().to_string())
                .filter(|v| !v.is_empty())
                .collect(),
        })
    }

    /// 获取启用的仓库
    pub fn enabled_repos(&self) -> Vec<&RepoConfig> {
        self.repos.iter().filter(|r| r.enabled).collect()
    }

    /// 根据 ID 获取仓库
    pub fn get_repo(&self, id: &str) -> Option<&RepoConfig> {
        self.repos.iter().find(|r| r.id == id)
    }

    /// 按 ID 或通配符匹配仓库（对应 dnf `RepoDict.get_matching()`）
    ///
    /// 同一个 ID 在多个 `.repo` 文件里出现时只保留最后加载的那个，与 dnf 的
    /// `RepoDict`（后者覆盖前者）一致，写回也只改生效的那份文件。
    pub fn matching_repos(&self, key: &str) -> Vec<&RepoConfig> {
        let matched: Vec<&RepoConfig> = self
            .repos
            .iter()
            .filter(|r| repo_id_matches(&r.id, key))
            .collect();

        let mut result: Vec<&RepoConfig> = Vec::new();
        for repo in matched {
            match result.iter().position(|r| r.id == repo.id) {
                Some(pos) => result[pos] = repo,
                None => result.push(repo),
            }
        }

        result
    }

    /// 把仓库的 `enabled` 写回配置文件，返回被修改的文件
    ///
    /// 与 dnf 的 `config-manager --set-enabled/--set-disabled` 同源同口径：
    /// 按 ID（或通配符）匹配，写回该仓库所在的 `.repo` 文件。
    pub fn set_repo_enabled(&self, key: &str, enabled: bool) -> Result<Vec<PathBuf>> {
        let repos = self.matching_repos(key);
        if repos.is_empty() {
            anyhow::bail!("No matching repo to modify: {}", key);
        }

        let mut touched: Vec<PathBuf> = Vec::new();
        for repo in repos {
            let path = repo.source_file.clone().ok_or_else(|| {
                anyhow::anyhow!(
                    "Repository {} is not defined under {}",
                    repo.id,
                    self.repos_dir.display()
                )
            })?;

            repo_file::set_repo_enabled(&path, &repo.id, enabled)?;
            if !touched.contains(&path) {
                touched.push(path);
            }
        }

        Ok(touched)
    }

    /// 获取缓存目录
    pub fn cache_dir(&self) -> &PathBuf {
        &self.main.cachedir
    }

    /// `--source`（T-26b）：为每个已启用的二进制仓库启用对应的源码仓库
    ///
    /// 与 dnf `repos.enable_source_repos()`（repodict.py）同口径：
    /// - 子仓库名规则：id 以 `-rpms` 结尾时为 `<id 去后缀>-source-rpms`，
    ///   否则为 `<id>-source`；
    /// - 只在全部已定义仓库里查找，找不到则静默忽略（dnf 的
    ///   `_enable_sub_repos` 对 get_matching 空结果不做任何事）；
    /// - 返回本次新启用的仓库 ID（供日志/测试使用）。
    pub fn enable_source_repos(&mut self) -> Vec<String> {
        let enabled_ids: Vec<String> = self
            .repos
            .iter()
            .filter(|r| r.enabled)
            .map(|r| r.id.clone())
            .collect();

        let mut newly_enabled = Vec::new();
        for id in enabled_ids {
            let sub = if let Some(base) = id.strip_suffix("-rpms") {
                format!("{}-source-rpms", base)
            } else {
                format!("{}-source", id)
            };
            if let Some(repo) = self.repos.iter_mut().find(|r| r.id == sub) {
                if !repo.enabled {
                    repo.enabled = true;
                    newly_enabled.push(repo.id.clone());
                }
            }
        }
        newly_enabled
    }
}

/// 是否含通配符（dnf `util.is_glob_pattern()`）
fn is_glob_pattern(pattern: &str) -> bool {
    pattern.contains(['*', '?', '['])
}

/// 通配符匹配仓库 ID（dnf 用 `fnmatch.fnmatch(repo_id, key)`）
fn glob_matches(id: &str, pattern: &str) -> bool {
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
        .map(|re| re.is_match(id))
        .unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn config_with(repos: Vec<RepoConfig>) -> Config {
        Config {
            main: MainConfig::default(),
            repos,
            vars: Vars::new(),
            config_file: PathBuf::from("/etc/dnf/dnf.conf"),
            repos_dir: PathBuf::from("/etc/yum.repos.d"),
            refresh: false,
            installroot: None,
            unmatched_repos: Vec::new(),
            disable_excludes: Vec::new(),
        }
    }

    /// `--installroot`：配置文件 / 仓库目录 / 缓存目录都相对根目录解析（P6）
    #[test]
    fn test_installroot_prefixes_paths() {
        use clap::Parser;
        use tempfile::TempDir;

        let root = TempDir::new().unwrap();
        std::fs::create_dir_all(root.path().join("etc/dnf")).unwrap();
        std::fs::create_dir_all(root.path().join("etc/yum.repos.d")).unwrap();
        std::fs::write(root.path().join("etc/dnf/dnf.conf"), "[main]\n").unwrap();

        let root_str = root.path().to_string_lossy().to_string();
        let cli = Cli::parse_from(["cu-dnf", "--installroot", &root_str, "list"]);
        let config = Config::load(&cli).unwrap();
        // 全局 installroot 是进程级状态，用完立刻还原，避免影响其它测试
        crate::rpm::set_installroot(None);

        assert_eq!(config.installroot, Some(root.path().to_path_buf()));
        assert!(config.config_file.starts_with(root.path()));
        assert!(config.repos_dir.starts_with(root.path()));
        assert!(config.main.cachedir.starts_with(root.path()));
        assert!(config.main.logfile.starts_with(root.path()));
    }

    /// `--setvar`（T-23/P1）：会话级变量被注入并参与替换
    #[test]
    fn test_setvar_sets_session_variables() {
        use clap::Parser;

        let cli = Cli::parse_from([
            "cu-dnf",
            "--setvar",
            "myver=9",
            "--setvar",
            "mirror=http://m/$myver",
            "list",
        ]);
        let config = Config::load(&cli).unwrap();

        assert_eq!(config.vars.get("myver"), Some(&"9".to_string()));
        assert_eq!(
            config.vars.get("mirror"),
            Some(&"http://m/$myver".to_string())
        );
    }

    /// `--releasever` 在 `--setvar` 之后应用，显式参数优先级更高
    #[test]
    fn test_setvar_releasever_cli_wins() {
        use clap::Parser;

        let cli = Cli::parse_from([
            "cu-dnf",
            "--setvar",
            "releasever=1",
            "--releasever",
            "2",
            "list",
        ]);
        let config = Config::load(&cli).unwrap();

        assert_eq!(config.vars.get("releasever"), Some(&"2".to_string()));
    }

    /// `--setvar` 的变量替换进仓库 URL（对应 dnf 的 substitutions）
    #[test]
    fn test_setvar_substitutes_repo_urls() {
        use clap::Parser;
        use tempfile::TempDir;

        let root = TempDir::new().unwrap();
        std::fs::create_dir_all(root.path().join("etc/dnf")).unwrap();
        std::fs::create_dir_all(root.path().join("etc/yum.repos.d")).unwrap();
        std::fs::write(root.path().join("etc/dnf/dnf.conf"), "[main]\n").unwrap();
        std::fs::write(
            root.path().join("etc/yum.repos.d/t.repo"),
            "[t]\nname=T\nbaseurl=http://mirror/$myver/os\nenabled=1\n",
        )
        .unwrap();

        let root_str = root.path().to_string_lossy().to_string();
        let cli = Cli::parse_from([
            "cu-dnf",
            "--installroot",
            &root_str,
            "--setvar",
            "myver=9",
            "list",
        ]);
        let config = Config::load(&cli).unwrap();
        // 全局 installroot 是进程级状态，用完立刻还原，避免影响其它测试
        crate::rpm::set_installroot(None);

        assert_eq!(config.repos[0].baseurl, vec!["http://mirror/9/os"]);
    }

    /// 非法的 `--setvar` 参数（缺 `=` 或 key 为空）按 dnf 报错
    #[test]
    fn test_apply_setvar_rejects_invalid() {
        let mut vars = Vars::new();

        assert!(apply_setvar(&mut vars, &["myver=9".to_string()]).is_ok());
        assert_eq!(vars.get("myver"), Some(&"9".to_string()));

        let err = apply_setvar(&mut vars, &["noequal".to_string()]).unwrap_err();
        assert!(err.to_string().contains("Invalid setvar argument"));

        let err = apply_setvar(&mut vars, &["=9".to_string()]).unwrap_err();
        assert!(err.to_string().contains("Invalid setvar argument"));

        // 失败的条目不影响之前已成功的设置
        assert_eq!(vars.get("myver"), Some(&"9".to_string()));
    }

    /// `--setopt`（T-23/P2）：`main.` 前缀覆盖主配置，不带前缀也视为主配置
    #[test]
    fn test_setopt_overrides_main_config() {
        let mut main = MainConfig::default();
        let mut repos = Vec::new();

        apply_setopt(
            &mut main,
            &mut repos,
            &[
                "main.best=false".to_string(),
                "keepcache=0".to_string(),
                "excludepkgs=vim emacs".to_string(),
            ],
        )
        .unwrap();

        assert!(!main.best);
        assert!(!main.keepcache);
        assert_eq!(main.exclude, ["vim", "emacs"]);
    }

    /// `--setopt` 值里可以再出现 `=`，只有第一个 `=` 是分隔符
    #[test]
    fn test_setopt_value_may_contain_equal() {
        let mut main = MainConfig::default();
        let mut repos = Vec::new();

        apply_setopt(
            &mut main,
            &mut repos,
            &["main.logfile=/var/log/a=b.log".to_string()],
        )
        .unwrap();

        assert_eq!(main.logfile, PathBuf::from("/var/log/a=b.log"));
    }

    /// `--setopt` 按 ID 与通配符匹配仓库并覆盖仓库配置
    #[test]
    fn test_setopt_overrides_repo_by_id_and_glob() {
        let mut main = MainConfig::default();
        let mut repos = vec![
            RepoConfig {
                id: "Base".to_string(),
                ..Default::default()
            },
            RepoConfig {
                id: "Base-debug".to_string(),
                ..Default::default()
            },
        ];

        apply_setopt(
            &mut main,
            &mut repos,
            &["Base.priority=1".to_string(), "Ba*.cost=100".to_string()],
        )
        .unwrap();

        assert_eq!(repos[0].priority, 1);
        assert_eq!(repos[1].priority, 99); // 未被 Base. 精确匹配命中
        assert_eq!(repos[0].cost, 100);
        assert_eq!(repos[1].cost, 100);
    }

    /// 未知 key / 没有仓库匹配时只告警，不中止、不改值
    #[test]
    fn test_setopt_unknown_key_or_repo_warns_without_failing() {
        let mut main = MainConfig::default();
        let mut repos = vec![RepoConfig {
            id: "Base".to_string(),
            ..Default::default()
        }];

        apply_setopt(
            &mut main,
            &mut repos,
            &[
                "main.nosuchkey=1".to_string(),
                "Base.nosuchkey=1".to_string(),
                "NoSuchRepo.gpgcheck=0".to_string(),
            ],
        )
        .unwrap();

        assert!(!repos[0].gpgcheck);
    }

    /// 格式非法（缺 `=`）按 dnf 报错，与 `--setvar` 同款文案风格
    #[test]
    fn test_setopt_invalid_format_errors() {
        let mut main = MainConfig::default();
        let mut repos = Vec::new();

        let err = apply_setopt(&mut main, &mut repos, &["nonsense".to_string()]).unwrap_err();
        assert!(err.to_string().contains("Invalid setopt argument"));
    }

    /// `Config::load()` 端到端：setopt 覆盖主配置与仓库配置
    #[test]
    fn test_setopt_applied_by_config_load() {
        use clap::Parser;
        use tempfile::TempDir;

        let root = TempDir::new().unwrap();
        std::fs::create_dir_all(root.path().join("etc/dnf")).unwrap();
        std::fs::create_dir_all(root.path().join("etc/yum.repos.d")).unwrap();
        std::fs::write(root.path().join("etc/dnf/dnf.conf"), "[main]\n").unwrap();
        std::fs::write(
            root.path().join("etc/yum.repos.d/base.repo"),
            "[Base]\nname=Base\nenabled=1\n",
        )
        .unwrap();

        let root_str = root.path().to_string_lossy().to_string();
        let cli = Cli::parse_from([
            "cu-dnf",
            "--installroot",
            &root_str,
            "--setopt",
            "main.keepcache=false",
            "--setopt",
            "Base.priority=1",
            "list",
        ]);
        let config = Config::load(&cli).unwrap();
        // 全局 installroot 是进程级状态，用完立刻还原，避免影响其它测试
        crate::rpm::set_installroot(None);

        assert!(!config.main.keepcache);
        assert_eq!(config.repos[0].priority, 1);
    }

    /// `excludepkgs`（T-23/P3）：主配置与仓库配置的 glob 都能命中
    ///
    /// 函数按「调用方已传入该包所属仓库的 excludepkgs」设计（query 层按
    /// `pkg.repo_id` 取对应仓库的列表），仓库隔离由调用方保证。
    #[test]
    fn test_package_is_excluded_matches_globs() {
        let main = ["vim*".to_string()];
        let repo = ["tree".to_string()];

        assert!(package_is_excluded("vim-enhanced", "Base", &main, &[], &[]));
        assert!(!package_is_excluded("bash", "Base", &main, &[], &[]));
        assert!(package_is_excluded("tree", "Base", &[], &repo, &[]));
        // 仓库 A 的 excludepkgs 只作用于 A 的包（调用方传 A 的列表）
        assert!(package_is_excluded("tree", "Extras", &[], &["tree".to_string()], &[]));
        assert!(!package_is_excluded("tree", "Extras", &[], &[], &[]));
    }

    /// `--disableexcludes` 三种取值的生效范围（T-23/P3）
    #[test]
    fn test_package_is_excluded_respects_disable() {
        let main = ["vim*".to_string()];
        let repo = ["tree".to_string()];
        let disable = ["main".to_string(), "Ba*".to_string()];

        // main 被停用；Base 被 Ba* 通配符命中，其 excludepkgs 也一并停用
        assert!(!package_is_excluded("vim-enhanced", "Base", &main, &[], &disable));
        assert!(!package_is_excluded("tree", "Base", &[], &repo, &disable));
        // 通配符不匹配的仓库不受影响
        assert!(package_is_excluded("tree", "Extras", &[], &repo, &disable));

        // all 全部放行
        assert!(!package_is_excluded(
            "tree",
            "Base",
            &main,
            &repo,
            &["all".to_string()]
        ));
    }

    /// `Config::load()` 端到端：`--disableexcludes` 的取值（含逗号分隔）进入配置
    #[test]
    fn test_disable_excludes_parsed_by_config_load() {
        use clap::Parser;

        let cli = Cli::parse_from([
            "cu-dnf",
            "--disableexcludes",
            "main,Base",
            "--disableexcludes",
            "Up*",
            "list",
        ]);
        let config = Config::load(&cli).unwrap();

        assert_eq!(config.disable_excludes, ["main", "Base", "Up*"]);
    }

    /// `enable_source_repos`（T-26b）：`-rpms` 后缀与普通 id 的子仓库规则，
    /// 缺失的源仓库静默忽略、已启用的不重复计数
    #[test]
    fn test_enable_source_repos() {
        let tmp = tempfile::TempDir::new().unwrap();
        let mut config = config_with(vec![
            repo("Base", true, &tmp.path().join("a.repo")),
            repo("Base-source", false, &tmp.path().join("a.repo")),
            repo("os-rpms", true, &tmp.path().join("b.repo")),
            repo("os-source-rpms", false, &tmp.path().join("b.repo")),
            repo("Update", true, &tmp.path().join("a.repo")),
        ]);

        let newly = config.enable_source_repos();

        assert_eq!(newly, ["Base-source", "os-source-rpms"]);
        assert!(config.get_repo("Base-source").unwrap().enabled);
        assert!(config.get_repo("os-source-rpms").unwrap().enabled);
        // Update 没有对应源仓库：静默忽略
        assert!(config.get_repo("Update-source").is_none());
    }

    /// 造一个只填了仓库筛选参数的 Cli
    ///
    /// `Cli` 是 clap 的 derive 结构，测试里直接构造太啰嗦，这里借用
    /// clap 自己的解析器：只解析全局参数 + 一个不做事的子命令。
    fn cli_with(repo: &[&str], enable: &[&str], disable: &[&str], refresh: bool) -> Cli {
        let mut args = vec!["cu-dnf"];
        if refresh {
            args.push("--refresh");
        }
        for id in repo {
            args.push("--repo");
            args.push(id);
        }
        for id in enable {
            args.push("--enablerepo");
            args.push(id);
        }
        for id in disable {
            args.push("--disablerepo");
            args.push(id);
        }
        args.push("version");

        use clap::Parser;
        Cli::try_parse_from(args).expect("cli should parse")
    }

    fn ids(config: &Config) -> Vec<&str> {
        config
            .repos
            .iter()
            .filter(|r| r.enabled)
            .map(|r| r.id.as_str())
            .collect()
    }

    fn repo(id: &str, enabled: bool, source_file: &std::path::Path) -> RepoConfig {
        RepoConfig {
            id: id.to_string(),
            name: id.to_string(),
            enabled,
            source_file: Some(source_file.to_path_buf()),
            ..Default::default()
        }
    }

    #[test]
    fn test_matching_repos_by_exact_id() {
        let tmp = tempfile::TempDir::new().unwrap();
        let config = config_with(vec![
            repo("base", true, &tmp.path().join("a.repo")),
            repo("extra", false, &tmp.path().join("b.repo")),
        ]);

        let matched = config.matching_repos("extra");
        assert_eq!(matched.len(), 1);
        assert_eq!(matched[0].id, "extra");
        assert!(config.matching_repos("nosuch").is_empty());
    }

    #[test]
    fn test_matching_repos_by_glob() {
        let tmp = tempfile::TempDir::new().unwrap();
        let config = config_with(vec![
            repo("os", true, &tmp.path().join("a.repo")),
            repo("os-update", true, &tmp.path().join("a.repo")),
        ]);

        let ids: Vec<&str> = config
            .matching_repos("os*")
            .iter()
            .map(|r| r.id.as_str())
            .collect();
        assert_eq!(ids, ["os", "os-update"]);
    }

    #[test]
    fn test_set_repo_enabled_writes_back_and_reports_file() {
        let tmp = tempfile::TempDir::new().unwrap();
        let path = tmp.path().join("test.repo");
        std::fs::write(&path, "[base]\nname=Base\nenabled=1\n").unwrap();
        let config = config_with(vec![repo("base", true, &path)]);

        let touched = config.set_repo_enabled("base", false).unwrap();
        assert_eq!(touched, vec![path.clone()]);
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            "[base]\nname=Base\nenabled=0\n"
        );
    }

    #[test]
    fn test_matching_repos_keeps_the_last_definition() {
        let tmp = tempfile::TempDir::new().unwrap();
        let first = tmp.path().join("a.repo");
        let second = tmp.path().join("b.repo");
        let config = config_with(vec![
            repo("base", true, &first),
            repo("base", false, &second),
        ]);

        // 重复 ID 以最后加载的文件为准
        let matched = config.matching_repos("base");
        assert_eq!(matched.len(), 1);
        assert_eq!(matched[0].source_file.as_deref(), Some(second.as_path()));
    }

    #[test]
    fn test_set_repo_enabled_reports_unknown_repo() {
        let tmp = tempfile::TempDir::new().unwrap();
        let config = config_with(vec![repo("base", true, &tmp.path().join("a.repo"))]);

        let err = config.set_repo_enabled("nosuch", true).unwrap_err();
        assert!(err
            .to_string()
            .contains("No matching repo to modify: nosuch"));
    }

    // === T-21：`--repo` / `--enablerepo` / `--disablerepo` ===

    #[test]
    fn test_repo_edits_expands_repo_to_disable_all_then_enable() {
        let cli = cli_with(&["extra"], &[], &[], false);

        assert_eq!(
            repo_edits(&cli),
            vec![RepoEdit::disable("*"), RepoEdit::enable("extra")]
        );
    }

    #[test]
    fn test_repo_edits_splits_comma_separated_ids() {
        let cli = cli_with(&[], &["a,b c"], &[], false);

        assert_eq!(
            repo_edits(&cli),
            vec![RepoEdit::enable("a"), RepoEdit::enable("b"), RepoEdit::enable("c")]
        );
    }

    #[test]
    fn test_repo_edits_applies_disables_before_enables() {
        // 与 dnf 同一种写法：先关掉全部，再打开一个
        let cli = cli_with(&[], &["extra"], &["*"], false);

        assert_eq!(
            repo_edits(&cli),
            vec![RepoEdit::disable("*"), RepoEdit::enable("extra")]
        );
    }

    #[test]
    fn test_apply_repo_edits_enables_disabled_repo() {
        let tmp = tempfile::TempDir::new().unwrap();
        let mut repos = vec![
            repo("base", true, &tmp.path().join("a.repo")),
            repo("extra", false, &tmp.path().join("a.repo")),
        ];

        let unmatched = apply_repo_edits(&mut repos, &[RepoEdit::enable("extra")]);

        assert!(unmatched.is_empty());
        assert!(repos[1].enabled);
        assert!(repos[0].enabled);
    }

    #[test]
    fn test_apply_repo_edits_supports_glob_and_reports_unmatched() {
        let tmp = tempfile::TempDir::new().unwrap();
        let mut repos = vec![
            repo("os", true, &tmp.path().join("a.repo")),
            repo("os-update", true, &tmp.path().join("a.repo")),
            repo("extra", true, &tmp.path().join("a.repo")),
        ];

        let unmatched = apply_repo_edits(
            &mut repos,
            &[RepoEdit::disable("os*"), RepoEdit::disable("nosuch")],
        );

        assert_eq!(
            unmatched,
            vec![UnmatchedRepo {
                pattern: "nosuch".to_string(),
                enable: false
            }]
        );
        assert!(!repos[0].enabled);
        assert!(!repos[1].enabled);
        assert!(repos[2].enabled);
    }

    #[test]
    fn test_apply_repo_edits_marks_unmatched_enable_as_error() {
        let tmp = tempfile::TempDir::new().unwrap();
        let mut repos = vec![repo("base", true, &tmp.path().join("a.repo"))];

        // `--repo` 展开出的启用操作没匹配上时，dnf 报 `Unknown repo` 而不是告警
        let unmatched = apply_repo_edits(
            &mut repos,
            &repo_edits(&cli_with(&["nosuch"], &[], &[], false)),
        );

        assert_eq!(
            unmatched,
            vec![UnmatchedRepo {
                pattern: "nosuch".to_string(),
                enable: true
            }]
        );
        assert!(!repos[0].enabled);
    }

    #[test]
    fn test_apply_repo_edits_of_repo_keeps_only_requested() {
        let tmp = tempfile::TempDir::new().unwrap();
        let mut repos = vec![
            repo("base", true, &tmp.path().join("a.repo")),
            repo("extra", true, &tmp.path().join("a.repo")),
        ];

        let edits = repo_edits(&cli_with(&["extra"], &[], &[], false));
        let unmatched = apply_repo_edits(&mut repos, &edits);

        assert!(unmatched.is_empty());
        assert_eq!(
            repos
                .iter()
                .filter(|r| r.enabled)
                .map(|r| r.id.as_str())
                .collect::<Vec<_>>(),
            vec!["extra"]
        );
    }

    #[test]
    fn test_refresh_flag_is_carried_into_cli() {
        assert!(cli_with(&[], &[], &[], true).refresh);
        assert!(!cli_with(&[], &[], &[], false).refresh);
    }

    #[test]
    fn test_best_flags_override_the_configured_value() {
        use clap::Parser;

        let parse = |args: &[&str]| {
            let mut argv = vec!["cu-dnf"];
            argv.extend_from_slice(args);
            argv.push("version");
            Cli::try_parse_from(argv).expect("cli should parse")
        };

        // 没给参数时沿用配置文件里的 `best`
        assert!(best_from_cli(&parse(&[]), true));
        assert!(!best_from_cli(&parse(&[]), false));

        assert!(best_from_cli(&parse(&["--best"]), false));
        assert!(!best_from_cli(&parse(&["--nobest"]), true));

        // 命令行上后出现的那个生效
        assert!(!best_from_cli(&parse(&["--best", "--nobest"]), true));
        assert!(best_from_cli(&parse(&["--nobest", "--best"]), false));
    }

    #[test]
    fn test_repo_id_matches_exact_and_glob() {
        assert!(repo_id_matches("base", "base"));
        assert!(!repo_id_matches("base", "bas"));
        assert!(repo_id_matches("os-update", "os*"));
    }

    #[test]
    fn test_enabled_repos_follows_applied_edits() {
        let tmp = tempfile::TempDir::new().unwrap();
        let mut repos = vec![
            repo("base", true, &tmp.path().join("a.repo")),
            repo("extra", false, &tmp.path().join("a.repo")),
        ];
        apply_repo_edits(&mut repos, &repo_edits(&cli_with(&[], &["extra"], &["base"], false)));

        let config = config_with(repos);
        assert_eq!(ids(&config), vec!["extra"]);
    }
}
