//! Cache management for repository metadata

use crate::repo::repository::MetadataType;
use std::fs;
use std::path::PathBuf;
use std::time::{Duration, SystemTime};

/// 缓存配置
#[derive(Debug, Clone)]
pub struct CacheConfig {
    /// 缓存目录
    pub cache_dir: PathBuf,
    /// 元数据过期时间 (秒)
    pub metadata_ttl: u64,
    /// 是否保持缓存
    pub keep_cache: bool,
}

impl Default for CacheConfig {
    fn default() -> Self {
        Self {
            cache_dir: PathBuf::from("/var/cache/dnf"),
            metadata_ttl: 172800, // 48小时
            keep_cache: false,
        }
    }
}

/// 缓存管理器
#[derive(Clone)]
pub struct CacheManager {
    config: CacheConfig,
}

impl CacheManager {
    /// 创建新的缓存管理器
    pub fn new(config: CacheConfig) -> Self {
        Self { config }
    }

    /// 获取仓库缓存目录
    pub fn get_repo_cache_dir(&self, repo_id: &str) -> PathBuf {
        self.config.cache_dir.join("repo").join(repo_id)
    }

    /// 获取元数据缓存路径
    pub fn get_metadata_path(&self, repo_id: &str, kind: MetadataType) -> PathBuf {
        self.get_repo_cache_dir(repo_id).join(kind.filename())
    }

    /// 检查缓存是否有效
    pub fn is_cache_valid(&self, repo_id: &str, kind: MetadataType) -> bool {
        let path = self.get_metadata_path(repo_id, kind);
        if !path.exists() {
            return false;
        }

        // 检查修改时间
        if let Ok(metadata) = fs::metadata(&path) {
            if let Ok(modified) = metadata.modified() {
                let age = SystemTime::now()
                    .duration_since(modified)
                    .unwrap_or(Duration::ZERO);
                return age < Duration::from_secs(self.config.metadata_ttl);
            }
        }
        false
    }

    /// 清理仓库缓存
    pub fn clean_repo(&self, repo_id: &str) -> std::io::Result<()> {
        let cache_dir = self.get_repo_cache_dir(repo_id);
        if cache_dir.exists() {
            fs::remove_dir_all(cache_dir)?;
        }
        Ok(())
    }

    /// 清理所有缓存
    pub fn clean_all(&self) -> std::io::Result<()> {
        let repo_cache = self.config.cache_dir.join("repo");
        if repo_cache.exists() {
            fs::remove_dir_all(repo_cache)?;
        }
        Ok(())
    }

    /// 确保缓存目录存在
    pub fn ensure_cache_dir(&self, repo_id: &str) -> std::io::Result<PathBuf> {
        let cache_dir = self.get_repo_cache_dir(repo_id);
        if !cache_dir.exists() {
            fs::create_dir_all(&cache_dir)?;
        }
        Ok(cache_dir)
    }

    /// 获取缓存文件大小
    pub fn get_cache_size(&self, repo_id: &str) -> std::io::Result<u64> {
        let cache_dir = self.get_repo_cache_dir(repo_id);
        if !cache_dir.exists() {
            return Ok(0);
        }

        let mut total_size = 0u64;
        for entry in fs::read_dir(cache_dir)? {
            let entry = entry?;
            if entry.file_type()?.is_file() {
                total_size += entry.metadata()?.len();
            }
        }
        Ok(total_size)
    }
}

impl Default for CacheManager {
    fn default() -> Self {
        Self::new(CacheConfig::default())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn test_cache_config_default() {
        let config = CacheConfig::default();
        assert_eq!(config.cache_dir, PathBuf::from("/var/cache/dnf"));
        assert_eq!(config.metadata_ttl, 172800);
    }

    #[test]
    fn test_cache_manager() {
        let temp_dir = TempDir::new().unwrap();
        let config = CacheConfig {
            cache_dir: temp_dir.path().to_path_buf(),
            metadata_ttl: 3600,
            keep_cache: false,
        };
        let manager = CacheManager::new(config);

        let repo_cache = manager.get_repo_cache_dir("test-repo");
        assert!(repo_cache.ends_with("repo/test-repo"));
    }

    #[test]
    fn test_metadata_path() {
        let temp_dir = TempDir::new().unwrap();
        let config = CacheConfig {
            cache_dir: temp_dir.path().to_path_buf(),
            metadata_ttl: 3600,
            keep_cache: false,
        };
        let manager = CacheManager::new(config);

        let path = manager.get_metadata_path("test-repo", MetadataType::Primary);
        assert!(path.to_string_lossy().ends_with("primary.xml.gz"));
    }
}
