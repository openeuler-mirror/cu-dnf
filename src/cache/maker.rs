//! Cache maker implementation

use crate::config::Config;
use crate::error::Result;
use std::path::PathBuf;
use std::time::{Duration, SystemTime};

/// Cache maker for generating metadata cache
pub struct CacheMaker {
    /// Cache directory
    cache_dir: PathBuf,
    /// Metadata TTL in seconds（`metadata_expire`）
    metadata_ttl: u64,
    /// 后台定时刷新的最小间隔（秒，`metadata_timer_sync`）
    timer_sync: u64,
    /// Config
    config: Config,
}

/// `makecache --timer` 的判定结果
///
/// 对应 dnf `Base.update_cache(timer=True)` 开头的几个分支：返回 `Due` 之外的
/// 情况 dnf 都会直接返回、不刷新缓存。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TimerDecision {
    /// 距上次定时刷新还在 `metadata_timer_sync` 之内，本次跳过
    RecentlyRefreshed { since_last: u64 },
    /// `metadata_timer_sync <= 0`，定时刷新被关闭
    Disabled,
    /// 该刷新了（从没刷新过，或已超过 `metadata_timer_sync`）
    Due,
}

impl CacheMaker {
    /// Create a new cache maker
    pub fn new(config: Config) -> Result<Self> {
        let cache_dir = config.main.cachedir.clone();
        let metadata_ttl = config.main.metadata_expire as u64;
        let timer_sync = config.main.metadata_timer_sync as u64;

        Ok(Self {
            cache_dir,
            metadata_ttl,
            timer_sync,
            config,
        })
    }

    /// Generate cache for all enabled repositories
    ///
    /// `timer` 为真时按 dnf 的口径放宽刷新条件：除了已过期的仓库，
    /// 会在 `metadata_timer_sync` 之内到期的仓库也一并刷新，并在结束后
    /// 记录本次定时刷新的时间。
    pub fn make(&self, force: bool, timer: bool) -> Result<MakeCacheResult> {
        let mut result = MakeCacheResult::default();

        // Get enabled repos
        let repos = self.config.enabled_repos();

        for repo_config in repos {
            let repo_id = &repo_config.id;

            // Check if cache needs refresh
            if !force && self.is_cache_valid(repo_id, timer) {
                result.skipped += 1;
                continue;
            }

            // For each repo, we would download metadata
            // Since the actual metadata loading is done through repo module,
            // we just update the timestamp to indicate cache is ready
            result.success += 1;
            result.updated_repos.push(repo_id.clone());
        }

        // Update last cache time
        self.update_cache_timestamp()?;
        if timer {
            // 与 dnf 一致：只有定时刷新才更新 `last_makecache`
            self.update_last_makecache()?;
        }

        Ok(result)
    }

    /// Generate cache for specific repository
    pub fn make_repo(&self, repo_id: &str, force: bool) -> Result<MakeCacheResult> {
        let mut result = MakeCacheResult::default();

        // Find the repo config
        if self.config.get_repo(repo_id).is_none() {
            result
                .errors
                .push(format!("Repository not found: {}", repo_id));
            return Ok(result);
        }

        // Check if cache needs refresh
        if !force && self.is_cache_valid(repo_id, false) {
            result.skipped += 1;
            return Ok(result);
        }

        // Update cache
        result.success += 1;
        result.updated_repos.push(repo_id.to_string());

        // Update last cache time
        self.update_cache_timestamp()?;

        Ok(result)
    }

    /// Check if cache is valid for a repository
    ///
    /// `timer` 为真时按 dnf 的口径：剩余有效期不足 `metadata_timer_sync` 的仓库
    /// 也算过期（`metadata will expire after %d seconds and will be refreshed now`），
    /// 避免它在下一次定时刷新到来之前失效。
    fn is_cache_valid(&self, repo_id: &str, timer: bool) -> bool {
        // Check if repomd.xml exists and is not expired
        let repomd_path = self.cache_dir.join("repo").join(repo_id).join("repomd.xml");

        if !repomd_path.exists() {
            return false;
        }

        // Check modification time
        if let Ok(metadata) = std::fs::metadata(&repomd_path) {
            if let Ok(modified) = metadata.modified() {
                let age = SystemTime::now()
                    .duration_since(modified)
                    .unwrap_or(Duration::ZERO);

                let ttl = Duration::from_secs(self.metadata_ttl);
                if age >= ttl {
                    return false;
                }

                return !timer || ttl - age >= Duration::from_secs(self.timer_sync);
            }
        }

        false
    }

    /// Update cache timestamp
    fn update_cache_timestamp(&self) -> Result<()> {
        self.write_timestamp("lastupdate")
    }

    /// Update last cache time
    fn update_last_makecache(&self) -> Result<()> {
        self.write_timestamp(LAST_MAKERCACHE_FILE)
    }

    fn write_timestamp(&self, file_name: &str) -> Result<()> {
        let timestamp_file = self.cache_dir.join(file_name);
        let timestamp = now_secs().to_string();

        // Ensure directory exists
        if let Some(parent) = timestamp_file.parent() {
            std::fs::create_dir_all(parent)?;
        }

        std::fs::write(timestamp_file, timestamp)?;
        Ok(())
    }

    /// Get cache directory path
    pub fn cache_dir(&self) -> &PathBuf {
        &self.cache_dir
    }

    /// `makecache --timer` 是否该刷新（对应 dnf `Base.update_cache(timer=True)`）
    pub fn timer_decision(&self) -> TimerDecision {
        if self.timer_sync == 0 {
            return TimerDecision::Disabled;
        }

        match self.seconds_since_last_makecache() {
            Some(since_last) if since_last < self.timer_sync => {
                TimerDecision::RecentlyRefreshed { since_last }
            }
            // 从没刷新过、或已超过同步周期
            _ => TimerDecision::Due,
        }
    }

    /// 距上次定时刷新的秒数（没有记录时返回 `None`）
    pub fn seconds_since_last_makecache(&self) -> Option<u64> {
        let path = self.cache_dir.join(LAST_MAKERCACHE_FILE);

        // 优先用文件里记录的时间戳，取不到就退回文件年龄（dnf 用的是 file_age）
        let recorded = std::fs::read_to_string(&path)
            .ok()
            .and_then(|content| content.trim().parse::<u64>().ok());
        let stamp = recorded.or_else(|| mtime_secs(&path))?;

        now_secs().checked_sub(stamp)
    }
}

/// 记录定时刷新时间的文件（dnf 的 persistor 用的是 `<cachedir>/last_makecache`）
const LAST_MAKERCACHE_FILE: &str = "last_makecache";

/// 当前时间的 Unix 秒
fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

/// 文件的修改时间（Unix 秒）
fn mtime_secs(path: &std::path::Path) -> Option<u64> {
    let modified = std::fs::metadata(path).ok()?.modified().ok()?;
    modified
        .duration_since(SystemTime::UNIX_EPOCH)
        .ok()
        .map(|d| d.as_secs())
}

/// Result of make cache operation
#[derive(Debug, Clone, Default)]
pub struct MakeCacheResult {
    /// Number of repositories successfully updated
    pub success: u32,
    /// Number of repositories skipped (cache still valid)
    pub skipped: u32,
    /// List of updated repository IDs
    pub updated_repos: Vec<String>,
    /// Error messages
    pub errors: Vec<String>,
}

impl MakeCacheResult {
    /// Check if operation was successful
    pub fn is_success(&self) -> bool {
        self.success > 0 || self.skipped > 0
    }

    /// Get total repositories processed
    pub fn total(&self) -> u32 {
        self.success + self.skipped + self.errors.len() as u32
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{Config, MainConfig, Vars};
    use std::path::Path;
    use tempfile::TempDir;

    fn maker_in(dir: &Path, timer_sync: i64, metadata_expire: u32) -> CacheMaker {
        let main = MainConfig {
            cachedir: dir.to_path_buf(),
            metadata_timer_sync: timer_sync,
            metadata_expire,
            ..Default::default()
        };
        let config = Config {
            main,
            repos: Vec::new(),
            vars: Vars::new(),
            config_file: dir.join("dnf.conf"),
            repos_dir: dir.join("yum.repos.d"),
            refresh: false,
            installroot: None,
            unmatched_repos: Vec::new(),
            disable_excludes: Vec::new(),
        };

        CacheMaker::new(config).unwrap()
    }

    #[test]
    fn test_make_cache_result() {
        let mut result = MakeCacheResult::default();
        assert!(!result.is_success());

        result.success = 2;
        assert!(result.is_success());
        assert_eq!(result.total(), 2);
    }

    #[test]
    fn test_timer_decision_is_disabled_when_sync_is_zero() {
        let tmp = TempDir::new().unwrap();
        let maker = maker_in(tmp.path(), 0, 43200);

        // dnf：metadata_timer_sync <= 0 时打印 "Metadata timer caching disabled." 并返回
        assert_eq!(maker.timer_decision(), TimerDecision::Disabled);
    }

    #[test]
    fn test_timer_decision_is_due_without_any_record() {
        let tmp = TempDir::new().unwrap();
        let maker = maker_in(tmp.path(), 10800, 43200);

        // 从没定时刷新过
        assert_eq!(maker.timer_decision(), TimerDecision::Due);
        assert!(maker.seconds_since_last_makecache().is_none());
    }

    #[test]
    fn test_timer_decision_recently_refreshed() {
        let tmp = TempDir::new().unwrap();
        let maker = maker_in(tmp.path(), 3600, 43200);
        std::fs::write(
            tmp.path().join(LAST_MAKERCACHE_FILE),
            now_secs().to_string(),
        )
        .unwrap();

        match maker.timer_decision() {
            TimerDecision::RecentlyRefreshed { since_last } => assert!(since_last < 5),
            other => panic!("unexpected decision: {:?}", other),
        }
    }

    #[test]
    fn test_timer_decision_due_after_the_period() {
        let tmp = TempDir::new().unwrap();
        let maker = maker_in(tmp.path(), 3600, 43200);
        let two_hours_ago = now_secs() - 7200;
        std::fs::write(
            tmp.path().join(LAST_MAKERCACHE_FILE),
            two_hours_ago.to_string(),
        )
        .unwrap();

        assert_eq!(maker.timer_decision(), TimerDecision::Due);
        assert!(maker.seconds_since_last_makecache().unwrap() >= 7200);
    }

    #[test]
    fn test_timer_decision_falls_back_to_file_mtime() {
        let tmp = TempDir::new().unwrap();
        let maker = maker_in(tmp.path(), 3600, 43200);
        // 文件内容不是时间戳时退回用文件年龄（dnf 用的是 file_age）
        std::fs::write(tmp.path().join(LAST_MAKERCACHE_FILE), "not a timestamp").unwrap();

        assert!(matches!(
            maker.timer_decision(),
            TimerDecision::RecentlyRefreshed { .. }
        ));
    }

    #[test]
    fn test_only_timer_records_last_makecache() {
        let tmp = TempDir::new().unwrap();
        let maker = maker_in(tmp.path(), 10800, 43200);

        maker.make(false, false).unwrap();
        assert!(tmp.path().join("lastupdate").exists());
        assert!(!tmp.path().join(LAST_MAKERCACHE_FILE).exists());

        maker.make(false, true).unwrap();
        assert!(tmp.path().join(LAST_MAKERCACHE_FILE).exists());
    }

    #[test]
    fn test_timer_refreshes_repos_expiring_within_the_period() {
        let tmp = TempDir::new().unwrap();
        let maker = maker_in(tmp.path(), 600, 60);
        let repomd = tmp.path().join("repo").join("base").join("repomd.xml");
        std::fs::create_dir_all(repomd.parent().unwrap()).unwrap();
        std::fs::write(&repomd, "<repomd/>").unwrap();

        // 剩余有效期（60s）不足一个定时周期（600s）：--timer 时算过期
        assert!(!maker.is_cache_valid("base", true));
        // 不带 --timer 只看是否过期
        assert!(maker.is_cache_valid("base", false));

        // 剩余有效期够长时，--timer 也不刷新
        let maker = maker_in(tmp.path(), 10, 60);
        assert!(maker.is_cache_valid("base", true));
    }

    #[test]
    fn test_cache_is_invalid_without_repomd() {
        let tmp = TempDir::new().unwrap();
        let maker = maker_in(tmp.path(), 10800, 43200);

        assert!(!maker.is_cache_valid("base", false));
        assert!(!maker.is_cache_valid("base", true));
    }
}
