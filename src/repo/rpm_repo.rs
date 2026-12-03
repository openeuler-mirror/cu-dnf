//! RPM repository implementation and repository manager

use crate::config::{Config, RepoConfig};
use crate::error::{CuDnfError, Result};
use crate::repo::PackageInfo;
use crate::repo::{
    index_path, parse_changelogs, CacheConfig, CacheManager, ChangelogEntry, ChangelogKey,
    FilelistsIndex, MetadataParser, MetadataType, RepoMetadata, Repository,
};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::PathBuf;

#[cfg(feature = "reqwest")]
use flate2::read::GzDecoder;
#[cfg(feature = "reqwest")]
use reqwest::blocking::Client;
#[cfg(feature = "reqwest")]
use std::io::{BufRead, Read};

/// 把相对路径拼到 baseurl 后面
fn join_url(baseurl: &str, path: &str) -> String {
    if baseurl.ends_with('/') {
        format!("{}{}", baseurl, path)
    } else {
        format!("{}/{}", baseurl, path)
    }
}

/// 解压仓库元数据（自动检测 gzip/zstd 压缩格式）
/// gzip magic: 1f 8b | zstd magic: 28 b5 2f fd
#[cfg(feature = "reqwest")]
pub fn decompress_metadata(data: &[u8]) -> crate::error::Result<Vec<u8>> {
    if data.len() >= 4 && data[0] == 0x28 && data[1] == 0xb5 && data[2] == 0x2f && data[3] == 0xfd {
        Ok(zstd::decode_all(data)?)
    } else {
        let mut decoder = GzDecoder::new(data);
        let mut xml = Vec::new();
        decoder.read_to_end(&mut xml)?;
        Ok(xml)
    }
}

/// RPM 仓库实现
pub struct RpmRepository {
    config: RepoConfig,
    metadata: Option<RepoMetadata>,
    cache_manager: CacheManager,
    /// 仓库中的包列表
    packages: Vec<PackageInfo>,
}

impl RpmRepository {
    /// 从配置创建仓库
    pub fn from_config(config: RepoConfig, cache_manager: CacheManager) -> Self {
        Self {
            config,
            metadata: None,
            cache_manager,
            packages: Vec::new(),
        }
    }

    /// 获取仓库中的所有包
    pub fn packages(&self) -> &[PackageInfo] {
        &self.packages
    }

    /// 从 repomd.xml 取某类元数据的下载地址与校验和
    ///
    /// 这些文件很大（压缩后十几 MB、解压后几百 MB），只在真正需要时才拉取；
    /// repomd.xml 只有几 KB，每次重新拉取即可拿到最新的位置与校验和。
    #[cfg(feature = "reqwest")]
    fn metadata_location(&self, kind: MetadataType) -> Result<(String, String)> {
        let baseurl = self.get_available_baseurl().ok_or_else(|| {
            CuDnfError::RepoError(format!("No available baseurl for repo {}", self.id()))
        })?;

        let repomd_url = join_url(&baseurl, "repodata/repomd.xml");
        let repomd_content = Client::new()
            .get(&repomd_url)
            .send()?
            .error_for_status()?
            .bytes()?;
        let locations = MetadataParser::parse_repomd(&repomd_content)?;

        let location =
            MetadataParser::get_location(&locations, kind).ok_or_else(|| {
                CuDnfError::RepoError(format!("No {:?} metadata for repo {}", kind, self.id()))
            })?;

        Ok((join_url(&baseurl, &location.path), location.checksum.clone()))
    }

    /// 下载某类元数据到仓库缓存目录（覆盖旧文件）
    #[cfg(feature = "reqwest")]
    fn download_metadata(&self, kind: MetadataType, url: &str) -> Result<PathBuf> {
        let cache_dir = self.cache_manager.ensure_cache_dir(&self.config.id)?;
        let path = cache_dir.join(kind.filename());

        let content = Client::new()
            .get(url)
            .send()?
            .error_for_status()?
            .bytes()?;
        fs::write(&path, &content)?;

        Ok(path)
    }

    /// 元数据缓存是否还能用（T-21）
    ///
    /// dnf 默认用 `SYNC_LAZY`：本地缓存没超过 `metadata_expire` 就不去联网，
    /// 只有 `--refresh`（`freshest_metadata`）才强制重新拉取。
    fn cache_is_fresh(&self) -> bool {
        self.cache_manager
            .is_cache_valid(&self.config.id, MetadataType::Primary)
    }

    /// 从本地缓存加载 primary 元数据
    #[cfg(feature = "reqwest")]
    fn load_from_cache(&mut self) -> Result<()> {
        let path = self
            .cache_manager
            .get_metadata_path(&self.config.id, MetadataType::Primary);
        let content = fs::read(&path).map_err(|e| {
            CuDnfError::RepoError(format!("Failed to read {}: {}", path.display(), e))
        })?;
        let timestamp = fs::metadata(&path)
            .and_then(|meta| meta.modified())
            .map(|modified| {
                modified
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap_or_default()
                    .as_secs()
            })
            .unwrap_or_default();

        self.store_primary(&content, timestamp)
    }

    /// 解压并解析 primary 元数据（下载或读缓存后共用）
    #[cfg(feature = "reqwest")]
    fn store_primary(&mut self, content: &[u8], timestamp: u64) -> Result<()> {
        let primary_xml = decompress_metadata(content)?;
        let mut packages = MetadataParser::parse_primary(&primary_xml)?;

        let repo_id = self.id().to_string();
        for pkg in &mut packages {
            pkg.repo_id = repo_id.clone();
        }
        tracing::info!("Parsed {} packages from repo {}", packages.len(), self.id());
        self.packages = packages;

        self.metadata = Some(RepoMetadata {
            repo_id,
            checksum: String::new(),
            timestamp,
        });

        Ok(())
    }

    /// 获取可用的 baseurl
    pub fn get_available_baseurl(&self) -> Option<String> {
        for url in &self.config.baseurl {
            if !url.is_empty() {
                return Some(url.clone());
            }
        }
        if let Some(ref metalink) = self.config.metalink {
            return Some(metalink.clone());
        }
        if let Some(ref mirrorlist) = self.config.mirrorlist {
            return Some(mirrorlist.clone());
        }
        None
    }
}

impl Repository for RpmRepository {
    fn id(&self) -> &str {
        &self.config.id
    }

    fn config(&self) -> &RepoConfig {
        &self.config
    }

    fn metadata(&self) -> Option<&RepoMetadata> {
        self.metadata.as_ref()
    }

    fn is_available(&self) -> bool {
        self.get_available_baseurl().is_some()
    }

    fn refresh(&mut self) -> Result<()> {
        #[cfg(feature = "reqwest")]
        {
            // 1. 获取可用的 baseurl
            let baseurl = self.get_available_baseurl().ok_or_else(|| {
                CuDnfError::RepoError(format!("No available baseurl for repo {}", self.id()))
            })?;

            let client = Client::new();

            // 2. 构建 repomd.xml URL
            let repomd_url = if baseurl.ends_with('/') {
                format!("{}repodata/repomd.xml", baseurl)
            } else {
                format!("{}/repodata/repomd.xml", baseurl)
            };

            // 3. 下载 repomd.xml
            let repomd_content = client
                .get(&repomd_url)
                .send()?
                .error_for_status()?
                .bytes()?;

            // 4. 解析 repomd.xml 获取元数据位置
            let metadata_locations = MetadataParser::parse_repomd(&repomd_content)?;

            // 5. 下载并缓存 primary.xml.gz
            if let Some(primary_location) =
                MetadataParser::get_location(&metadata_locations, MetadataType::Primary)
            {
                let primary_url = if baseurl.ends_with('/') {
                    format!("{}{}", baseurl, primary_location.path)
                } else {
                    format!("{}/{}", baseurl, primary_location.path)
                };

                // 确保缓存目录存在
                let cache_dir = self.cache_manager.ensure_cache_dir(&self.config.id)?;
                let primary_path = cache_dir.join(MetadataType::Primary.filename());

                // 下载 primary.xml.gz
                let primary_content = client
                    .get(&primary_url)
                    .send()?
                    .error_for_status()?
                    .bytes()?;

                // 保存到缓存
                fs::write(&primary_path, &primary_content)?;

                // 6. 解压 primary.xml.* (自动检测 gzip/zstd) 并入库
                self.store_primary(
                    &primary_content,
                    std::time::SystemTime::now()
                        .duration_since(std::time::UNIX_EPOCH)
                        .unwrap_or_default()
                        .as_secs(),
                )?;

                // filelists 的缓存与索引不在这里清理：它们按 repomd 里的校验和判断
                // 是否过期，否则每次启动都要重建一次索引（几分钟）
            }
        }

        #[cfg(not(feature = "reqwest"))]
        {
            return Err(CuDnfError::RepoError(
                "Network feature not enabled".to_string(),
            ));
        }

        Ok(())
    }

    /// 按需加载元数据：`--refresh` 强制重新下载，否则优先用未过期的本地缓存
    fn load_metadata(&mut self, force: bool) -> Result<()> {
        #[cfg(feature = "reqwest")]
        {
            if !force && self.cache_is_fresh() {
                match self.load_from_cache() {
                    Ok(()) => {
                        tracing::debug!("Reusing cached metadata for repo {}", self.id());
                        return Ok(());
                    }
                    Err(e) => tracing::warn!(
                        "Failed to load cached metadata for repo {}: {}",
                        self.id(),
                        e
                    ),
                }
            }

            self.refresh()
        }

        #[cfg(not(feature = "reqwest"))]
        {
            let _ = force;
            Err(CuDnfError::RepoError(
                "Network feature not enabled".to_string(),
            ))
        }
    }

    fn cache_path(&self) -> PathBuf {
        self.cache_manager.get_repo_cache_dir(&self.config.id)
    }

    fn list_packages(&self) -> Vec<&PackageInfo> {
        self.packages.iter().collect()
    }

    fn find_file_providers(&self, path: &str) -> Result<Vec<PackageInfo>> {
        #[cfg(feature = "reqwest")]
        {
            // `/bin` 等目录是 usrmerge 后的符号链接，rpm 记录的都是 `/usr/bin/...`，
            // 因此 `/bin/ls` 这类写法要同时查 `/usr/bin/ls`（与 dnf 一致）
            let mut wanted: Vec<String> = Vec::new();
            if !path.starts_with("/usr/") {
                wanted.push(format!("/usr{}", path));
            }
            wanted.push(path.to_string());

            let cache_dir = self.cache_manager.ensure_cache_dir(&self.config.id)?;
            let mut index = FilelistsIndex::open(&index_path(&cache_dir))?;

            let (url, checksum) = self.metadata_location(MetadataType::Filelists)?;
            if !index.is_current(&checksum)? {
                let cache_path = self.download_metadata(MetadataType::Filelists, &url)?;
                let reader = open_metadata_reader(&cache_path)?;
                tracing::info!("Building file index for repo {}", self.id());
                index.build(reader)?;
                index.set_checksum(&checksum)?;
            }

            let mut matches = Vec::new();
            for candidate in &wanted {
                matches.extend(index.find(candidate)?);
            }
            if matches.is_empty() {
                return Ok(Vec::new());
            }

            // 索引里只有 NEVRA，需回到 primary 的结果里取完整的包信息
            let keys: std::collections::HashSet<(String, u32, String, String, String)> =
                matches.iter().map(|m| m.nevra_key()).collect();

            Ok(self
                .packages
                .iter()
                .filter(|p| {
                    keys.contains(&(
                        p.name.clone(),
                        p.nevra.epoch,
                        p.nevra.version.clone(),
                        p.nevra.release.clone(),
                        p.nevra.arch.clone(),
                    ))
                })
                .cloned()
                .collect())
        }

        #[cfg(not(feature = "reqwest"))]
        {
            let _ = path;
            Err(CuDnfError::RepoError(
                "Network feature not enabled".to_string(),
            ))
        }
    }

    /// 从 other.xml 取 changelog（`check-update --changelog` 的数据源）
    ///
    /// other.xml 解压后同样很大，因此按需下载一次并留在缓存里，
    /// 用 repomd 登记的校验和判断是否过期（仓库刷新时校验和会变）。
    fn changelogs(
        &self,
        wanted: &HashSet<ChangelogKey>,
    ) -> Result<HashMap<ChangelogKey, Vec<ChangelogEntry>>> {
        #[cfg(feature = "reqwest")]
        {
            if wanted.is_empty() {
                return Ok(HashMap::new());
            }

            let cache_dir = self.cache_manager.ensure_cache_dir(&self.config.id)?;
            let path = cache_dir.join(MetadataType::Other.filename());
            let checksum_path =
                cache_dir.join(format!("{}.checksum", MetadataType::Other.filename()));

            let (url, checksum) = self.metadata_location(MetadataType::Other)?;
            let cached = fs::read_to_string(&checksum_path).unwrap_or_default();
            if !path.exists() || cached.trim() != checksum {
                self.download_metadata(MetadataType::Other, &url)?;
                fs::write(&checksum_path, &checksum)?;
            }

            let reader = open_metadata_reader(&path)?;
            parse_changelogs(reader, wanted)
        }

        #[cfg(not(feature = "reqwest"))]
        {
            let _ = wanted;
            Err(CuDnfError::RepoError(
                "Network feature not enabled".to_string(),
            ))
        }
    }
}

/// 打开压缩的元数据文件，返回流式解压后的读取器
///
/// 自动识别 zstd / gzip，按流式解压，避免把解压后的几百 MB 一次性读入内存。
#[cfg(feature = "reqwest")]
fn open_metadata_reader(path: &std::path::Path) -> Result<Box<dyn std::io::BufRead>> {
    use std::fs::File;
    use std::io::BufReader;

    let file = File::open(path)
        .map_err(|e| CuDnfError::RepoError(format!("Failed to open {}: {}", path.display(), e)))?;
    let mut reader = BufReader::new(file);

    let magic = {
        let buf = reader.fill_buf().map_err(|e| {
            CuDnfError::RepoError(format!("Failed to read {}: {}", path.display(), e))
        })?;
        [buf.first().copied().unwrap_or(0), buf.get(1).copied().unwrap_or(0), buf.get(2).copied().unwrap_or(0), buf.get(3).copied().unwrap_or(0)]
    };

    // zstd magic: 28 b5 2f fd
    if magic == [0x28, 0xb5, 0x2f, 0xfd] {
        let decoder = zstd::stream::read::Decoder::new(reader)
            .map_err(|e| CuDnfError::RepoError(format!("zstd decode error: {}", e)))?;
        Ok(Box::new(BufReader::with_capacity(1 << 16, decoder)))
    } else {
        let decoder = flate2::bufread::GzDecoder::new(reader);
        Ok(Box::new(BufReader::with_capacity(1 << 16, decoder)))
    }
}

/// 仓库管理器
pub struct RepoManager {
    repos: Vec<Box<dyn Repository>>,
    cache_manager: CacheManager,
}

impl RepoManager {
    /// 创建新的仓库管理器
    pub fn new(config: &Config) -> Self {
        tracing::debug!(
            "Creating RepoManager with {} repos configured",
            config.repos.len()
        );

        let cache_config = CacheConfig {
            cache_dir: config.main.cachedir.clone(),
            metadata_ttl: 172800,
            keep_cache: config.main.keepcache,
        };
        let cache_manager = CacheManager::new(cache_config);

        let enabled_repos: Vec<_> = config.enabled_repos();
        tracing::debug!("Found {} enabled repos", enabled_repos.len());

        let mut repos = Vec::new();
        for repo_config in enabled_repos {
            tracing::debug!(
                "Adding enabled repo: {} (baseurl: {:?})",
                repo_config.id,
                repo_config.baseurl
            );
            repos.push(Box::new(RpmRepository::from_config(
                repo_config.clone(),
                cache_manager.clone(),
            )) as Box<dyn Repository>);
        }

        // 按优先级排序 (数字越小优先级越高)
        repos.sort_by(|a, b| {
            let pa = a.config().priority;
            let pb = b.config().priority;
            pa.cmp(&pb)
        });

        Self {
            repos,
            cache_manager,
        }
    }

    /// 获取所有仓库
    pub fn repos(&self) -> &[Box<dyn Repository>] {
        &self.repos
    }

    /// 根据 ID 获取仓库
    pub fn get_repo(&self, id: &str) -> Option<&dyn Repository> {
        self.repos.iter().find(|r| r.id() == id).map(|v| &**v)
    }

    /// 找出所有仓库中包含指定文件路径的包（`provides <path>`）
    ///
    /// 单个仓库失败不影响其它仓库，只在全部失败时才报错。
    pub fn find_file_providers(&self, path: &str) -> Result<Vec<PackageInfo>> {
        let mut found = Vec::new();
        let mut last_error: Option<CuDnfError> = None;

        for repo in &self.repos {
            match repo.find_file_providers(path) {
                Ok(packages) => found.extend(packages),
                Err(e) => last_error = Some(e),
            }
        }

        if found.is_empty() {
            if let Some(e) = last_error {
                return Err(e);
            }
        }

        Ok(found)
    }

    /// 取指定包的 changelog，跨仓库合并（先命中的仓库优先）
    ///
    /// 只有带 `--changelog` 时才需要 other.xml，没提供这份元数据的仓库直接跳过。
    pub fn changelogs(
        &self,
        wanted: &HashSet<ChangelogKey>,
    ) -> Result<HashMap<ChangelogKey, Vec<ChangelogEntry>>> {
        let mut merged: HashMap<ChangelogKey, Vec<ChangelogEntry>> = HashMap::new();

        for repo in &self.repos {
            if !repo.is_available() || merged.len() >= wanted.len() {
                continue;
            }

            if let Ok(found) = repo.changelogs(wanted) {
                for (key, entries) in found {
                    merged.entry(key).or_insert(entries);
                }
            }
        }

        Ok(merged)
    }

    /// 刷新所有仓库
    /// 返回成功刷新的仓库 ID 列表
    pub fn refresh_all(&mut self, force: bool) -> Result<Vec<String>> {
        let mut refreshed_repos = Vec::new();

        for repo in &mut self.repos {
            if repo.is_available() {
                tracing::info!("Refreshing repository: {}", repo.id());

                // 如果不是强制刷新，先检查是否需要刷新
                if !force {
                    if let Some(metadata) = repo.metadata() {
                        let now = std::time::SystemTime::now()
                            .duration_since(std::time::UNIX_EPOCH)
                            .unwrap_or_default()
                            .as_secs();
                        // 如果元数据在 24 小时内，跳过刷新
                        if now - metadata.timestamp < 86400 {
                            tracing::debug!("Skipping repo {} - metadata still fresh", repo.id());
                            continue;
                        }
                    }
                }

                match repo.refresh() {
                    Ok(_) => {
                        tracing::info!("Successfully refreshed repo: {}", repo.id());
                        refreshed_repos.push(repo.id().to_string());
                    }
                    Err(e) => tracing::warn!("Failed to refresh repo {}: {}", repo.id(), e),
                }
            } else {
                tracing::debug!("Skipping unavailable repo: {}", repo.id());
            }
        }

        Ok(refreshed_repos)
    }

    /// 按需加载所有仓库的元数据（T-21）
    ///
    /// `--refresh` 时强制重新下载，否则缓存没过期就直接用本地的，
    /// 对应 dnf 的 `SYNC_LAZY` 与 `--refresh` 的 `freshest_metadata`。
    pub fn load_all(&mut self, force: bool) -> Result<Vec<String>> {
        let mut loaded = Vec::new();

        for repo in &mut self.repos {
            if !repo.is_available() {
                tracing::debug!("Skipping unavailable repo: {}", repo.id());
                continue;
            }

            match repo.load_metadata(force) {
                Ok(()) => loaded.push(repo.id().to_string()),
                Err(e) => tracing::warn!("Failed to load metadata for repo {}: {}", repo.id(), e),
            }
        }

        Ok(loaded)
    }

    /// 强制刷新所有仓库（忽略缓存时间）
    /// 返回成功刷新的仓库 ID 列表
    pub fn refresh_all_forced(&mut self) -> Result<Vec<String>> {
        self.refresh_all(true)
    }

    /// 获取缓存管理器
    pub fn cache_manager(&self) -> &CacheManager {
        &self.cache_manager
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_rpm_repository_creation() {
        let config = RepoConfig {
            id: "test-repo".to_string(),
            name: "Test Repository".to_string(),
            baseurl: vec!["http://example.com/".to_string()],
            enabled: true,
            ..Default::default()
        };
        let cache_manager = CacheManager::default();
        let repo = RpmRepository::from_config(config.clone(), cache_manager);

        assert_eq!(repo.id(), "test-repo");
        assert!(repo.is_available());
    }

    #[test]
    fn test_repo_manager_priority_sorting() {
        // 创建模拟的配置
        let main_config = crate::config::MainConfig::default();
        let repo1 = RepoConfig {
            id: "repo1".to_string(),
            name: "Repo 1".to_string(),
            priority: 2,
            ..Default::default()
        };
        let repo2 = RepoConfig {
            id: "repo2".to_string(),
            name: "Repo 2".to_string(),
            priority: 1,
            ..Default::default()
        };

        let config = Config {
            main: main_config,
            repos: vec![repo1, repo2],
            vars: crate::config::Vars::new(),
            config_file: PathBuf::from("/etc/dnf/dnf.conf"),
            repos_dir: PathBuf::from("/etc/yum.repos.d"),
            refresh: false,
            installroot: None,
            unmatched_repos: Vec::new(),
            disable_excludes: Vec::new(),
        };

        let manager = RepoManager::new(&config);
        assert_eq!(manager.repos()[0].id(), "repo2");
        assert_eq!(manager.repos()[1].id(), "repo1");
    }
}
