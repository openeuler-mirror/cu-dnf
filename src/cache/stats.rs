//! Cache statistics module
//!
//! This module provides cache statistics functionality,
//! including tracking cache size by type.

use std::path::PathBuf;

/// Cache type enumeration
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CacheType {
    /// Metadata cache (repomd.xml, primary.xml, etc.)
    Metadata,
    /// Package file cache (downloaded RPM files)
    Packages,
    /// Database cache (SQLite databases)
    Db,
    /// Temporary cache
    Temp,
}

impl std::fmt::Display for CacheType {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            CacheType::Metadata => write!(f, "metadata"),
            CacheType::Packages => write!(f, "packages"),
            CacheType::Db => write!(f, "dbcache"),
            CacheType::Temp => write!(f, "temp"),
        }
    }
}

/// Cache statistics for a repository
#[derive(Debug, Clone, Default)]
pub struct RepoCacheStats {
    /// Repository ID
    pub repo_id: String,
    /// Metadata cache size in bytes
    pub metadata_size: u64,
    /// Package cache size in bytes
    pub package_size: u64,
    /// Database cache size in bytes
    pub db_size: u64,
    /// Number of metadata files
    pub metadata_files: u32,
    /// Number of package files
    pub package_files: u32,
}

impl RepoCacheStats {
    /// Create new repository cache stats
    pub fn new(repo_id: &str) -> Self {
        Self {
            repo_id: repo_id.to_string(),
            ..Default::default()
        }
    }

    /// Get total cache size
    pub fn total_size(&self) -> u64 {
        self.metadata_size + self.package_size + self.db_size
    }
}

/// Overall cache statistics
#[derive(Debug, Clone, Default)]
pub struct CacheStats {
    /// Base cache directory
    pub cache_dir: PathBuf,
    /// Statistics for each repository
    pub repos: Vec<RepoCacheStats>,
    /// Total metadata cache size
    pub total_metadata_size: u64,
    /// Total package cache size
    pub total_package_size: u64,
    /// Total database cache size
    pub total_db_size: u64,
    /// Number of enabled repos with cache
    pub repos_with_cache: u32,
}

impl CacheStats {
    /// Create new cache stats
    pub fn new(cache_dir: PathBuf) -> Self {
        Self {
            cache_dir,
            ..Default::default()
        }
    }

    /// Get total cache size across all types
    pub fn total_size(&self) -> u64 {
        self.total_metadata_size + self.total_package_size + self.total_db_size
    }

    /// Get total size formatted as human-readable string
    pub fn total_size_formatted(&self) -> String {
        format_size(self.total_size())
    }

    /// Add repository stats
    pub fn add_repo(&mut self, stats: RepoCacheStats) {
        self.total_metadata_size += stats.metadata_size;
        self.total_package_size += stats.package_size;
        self.total_db_size += stats.db_size;
        if stats.total_size() > 0 {
            self.repos_with_cache += 1;
        }
        self.repos.push(stats);
    }
}

/// Format size in bytes as human-readable string
pub fn format_size(bytes: u64) -> String {
    const KB: u64 = 1024;
    const MB: u64 = KB * 1024;
    const GB: u64 = MB * 1024;

    if bytes >= GB {
        format!("{:.2} G", bytes as f64 / GB as f64)
    } else if bytes >= MB {
        format!("{:.2} M", bytes as f64 / MB as f64)
    } else if bytes >= KB {
        format!("{:.2} K", bytes as f64 / KB as f64)
    } else {
        format!("{} B", bytes)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_format_size() {
        assert_eq!(format_size(500), "500 B");
        assert_eq!(format_size(1024), "1.00 K");
        assert_eq!(format_size(1048576), "1.00 M");
        assert_eq!(format_size(1073741824), "1.00 G");
    }

    #[test]
    fn test_cache_stats_new() {
        let stats = CacheStats::new(PathBuf::from("/var/cache/dnf"));
        assert_eq!(stats.total_size(), 0);
    }

    #[test]
    fn test_repo_cache_stats() {
        let mut stats = RepoCacheStats::new("test-repo");
        stats.metadata_size = 1024 * 1024; // 1 MB
        stats.package_size = 10 * 1024 * 1024; // 10 MB

        assert_eq!(stats.total_size(), 11 * 1024 * 1024);
    }

    #[test]
    fn test_cache_type_display() {
        assert_eq!(CacheType::Metadata.to_string(), "metadata");
        assert_eq!(CacheType::Packages.to_string(), "packages");
        assert_eq!(CacheType::Db.to_string(), "dbcache");
    }
}
