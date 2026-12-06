//! Cache cleaner implementation

use crate::error::Result;
use std::fs;
use std::path::PathBuf;

/// Clean command types
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CleanCommand {
    /// Clean all cache
    All,
    /// Clean metadata cache only
    Metadata,
    /// Clean package files cache only
    Packages,
    /// Clean database cache only
    DbCache,
    /// Clean expired cache only
    ExpireCache,
}

impl CleanCommand {
    /// Determine clean command from CLI flags
    pub fn from_flags(
        all: bool,
        metadata: bool,
        packages: bool,
        dbcache: bool,
        expire_cache: bool,
    ) -> Self {
        if all {
            CleanCommand::All
        } else if metadata {
            CleanCommand::Metadata
        } else if packages {
            CleanCommand::Packages
        } else if dbcache {
            CleanCommand::DbCache
        } else if expire_cache {
            CleanCommand::ExpireCache
        } else {
            // Default to all if no specific option is provided
            CleanCommand::All
        }
    }
}

/// Clean result
#[derive(Debug, Clone, Default)]
pub struct CleanResult {
    /// Number of files removed
    pub files_removed: u64,
    /// Number of directories removed
    pub dirs_removed: u64,
    /// Number of bytes freed
    pub bytes_freed: u64,
    /// Error messages
    pub errors: Vec<String>,
}

impl CleanResult {
    /// Add a result from cleaning a single item
    pub fn add(&mut self, other: CleanResult) {
        self.files_removed += other.files_removed;
        self.dirs_removed += other.dirs_removed;
        self.bytes_freed += other.bytes_freed;
        self.errors.extend(other.errors);
    }
}

/// Cache cleaner
pub struct CacheCleaner {
    /// Cache directory
    cache_dir: PathBuf,
}

impl CacheCleaner {
    /// Create a new cache cleaner
    pub fn new(cache_dir: PathBuf) -> Self {
        Self { cache_dir }
    }

    /// Execute clean operation
    pub fn clean(&self, command: CleanCommand) -> Result<CleanResult> {
        match command {
            CleanCommand::All => self.clean_all(),
            CleanCommand::Metadata => self.clean_metadata(),
            CleanCommand::Packages => self.clean_packages(),
            CleanCommand::DbCache => self.clean_dbcache(),
            CleanCommand::ExpireCache => self.clean_expire_cache(),
        }
    }

    /// Clean all cache
    fn clean_all(&self) -> Result<CleanResult> {
        let mut result = CleanResult::default();

        // Clean metadata cache
        result.add(self.clean_metadata()?);

        // Clean package cache
        result.add(self.clean_packages()?);

        // Clean db cache
        result.add(self.clean_dbcache()?);

        // Clean expire cache marker
        result.add(self.clean_expire_cache()?);

        Ok(result)
    }

    /// Clean metadata cache
    fn clean_metadata(&self) -> Result<CleanResult> {
        let mut result = CleanResult::default();
        let metadata_dir = self.cache_dir.join("repo");

        if metadata_dir.exists() {
            // Remove all subdirectories (each repo has its own directory)
            if let Ok(entries) = fs::read_dir(&metadata_dir) {
                for entry in entries.flatten() {
                    if entry.file_type().map(|ft| ft.is_dir()).unwrap_or(false) {
                        let path = entry.path();
                        let size = Self::dir_size(&path);
                        if let Err(e) = fs::remove_dir_all(&path) {
                            result.errors.push(format!(
                                "Failed to remove {}: {}",
                                path.display(),
                                e
                            ));
                        } else {
                            result.dirs_removed += 1;
                            result.bytes_freed += size;
                        }
                    }
                }
            }

            // Clean repomd.xml itself
            let repomd_path = metadata_dir.join("repomd.xml");
            if repomd_path.exists() {
                if let Ok(meta) = fs::metadata(&repomd_path) {
                    let size = meta.len();
                    if fs::remove_file(&repomd_path).is_ok() {
                        result.files_removed += 1;
                        result.bytes_freed += size;
                    }
                }
            }
        }

        // Also clean the root metadata files
        for item in &[
            "repomd.xml",
            "primary.xml.gz",
            "filelists.xml.gz",
            "other.xml.gz",
        ] {
            let path = self.cache_dir.join(item);
            if path.exists() {
                if let Ok(meta) = fs::metadata(&path) {
                    let size = meta.len();
                    if fs::remove_file(&path).is_ok() {
                        result.files_removed += 1;
                        result.bytes_freed += size;
                    }
                }
            }
        }

        Ok(result)
    }

    /// Clean package cache
    fn clean_packages(&self) -> Result<CleanResult> {
        let mut result = CleanResult::default();
        let packages_dir = self.cache_dir.join("packages");

        if packages_dir.exists() {
            let size = Self::dir_size(&packages_dir);
            match fs::remove_dir_all(&packages_dir) {
                Ok(_) => {
                    result.dirs_removed += 1;
                    result.bytes_freed += size;
                }
                Err(e) => {
                    result.errors.push(format!(
                        "Failed to remove {}: {}",
                        packages_dir.display(),
                        e
                    ));
                }
            }
        }

        // Also check for downloaded packages in individual repo directories
        let repo_dir = self.cache_dir.join("repo");
        if repo_dir.exists() {
            if let Ok(entries) = fs::read_dir(&repo_dir) {
                for entry in entries.flatten() {
                    let path = entry.path();
                    if path.is_dir() {
                        // Check for packages subdirectory in each repo
                        let pkg_subdir = path.join("packages");
                        if pkg_subdir.exists() {
                            let size = Self::dir_size(&pkg_subdir);
                            if let Err(e) = fs::remove_dir_all(&pkg_subdir) {
                                result.errors.push(format!(
                                    "Failed to remove {}: {}",
                                    pkg_subdir.display(),
                                    e
                                ));
                            } else {
                                result.dirs_removed += 1;
                                result.bytes_freed += size;
                            }
                        }
                    }
                }
            }
        }

        Ok(result)
    }

    /// Clean database cache
    fn clean_dbcache(&self) -> Result<CleanResult> {
        let mut result = CleanResult::default();

        // Look for SQLite database files in the cache
        for ext in &["db", "db-journal", "db-wal", "db-shm"] {
            // Check for db files in cache root
            let pattern = format!("*.{}", ext);
            let cache_files = self.cache_dir.join("cache").join(pattern);
            // Note: globbing would require additional crate, so we check known locations

            // Check solv cache
            let solv_dir = self.cache_dir.join("solv");
            if solv_dir.exists() {
                let size = Self::dir_size(&solv_dir);
                match fs::remove_dir_all(&solv_dir) {
                    Ok(_) => {
                        result.dirs_removed += 1;
                        result.bytes_freed += size;
                    }
                    Err(e) => {
                        result.errors.push(format!(
                            "Failed to remove {}: {}",
                            solv_dir.display(),
                            e
                        ));
                    }
                }
            }
        }

        // Remove cacheExpired marker files
        if let Ok(entries) = fs::read_dir(&self.cache_dir) {
            for entry in entries.flatten() {
                let filename = entry.file_name();
                if filename.to_string_lossy().contains("cacheExpired") {
                    if let Ok(meta) = fs::metadata(entry.path()) {
                        let size = meta.len();
                        if fs::remove_file(entry.path()).is_ok() {
                            result.files_removed += 1;
                            result.bytes_freed += size;
                        }
                    }
                }
            }
        }

        Ok(result)
    }

    /// Clean expired cache (markers only)
    fn clean_expire_cache(&self) -> Result<CleanResult> {
        let mut result = CleanResult::default();

        // Remove cacheExpired marker files
        if let Ok(entries) = fs::read_dir(&self.cache_dir) {
            for entry in entries.flatten() {
                let path = entry.path();
                let filename = path.file_name().and_then(|n| n.to_str()).unwrap_or("");

                if filename.contains("cacheExpired") || filename == "lastupdate" {
                    if let Ok(meta) = fs::metadata(&path) {
                        let size = if meta.is_file() { meta.len() } else { 0 };
                        let remove_fn = if meta.is_dir() {
                            fs::remove_dir_all
                        } else {
                            fs::remove_file
                        };
                        if remove_fn(&path).is_ok() {
                            if meta.is_dir() {
                                result.dirs_removed += 1;
                            } else {
                                result.files_removed += 1;
                            }
                            result.bytes_freed += size;
                        }
                    }
                }
            }
        }

        // Also check in repo subdirectories
        let repo_dir = self.cache_dir.join("repo");
        if repo_dir.exists() {
            if let Ok(entries) = fs::read_dir(&repo_dir) {
                for entry in entries.flatten() {
                    let path = entry.path();
                    if path.is_dir() {
                        if let Ok(subentries) = fs::read_dir(&path) {
                            for subentry in subentries.flatten() {
                                let filename = subentry.file_name().to_string_lossy().to_string();
                                if filename.contains("cacheExpired") || filename == "lastupdate" {
                                    if let Ok(meta) = fs::metadata(subentry.path()) {
                                        let size = if meta.is_file() { meta.len() } else { 0 };
                                        if fs::remove_file(subentry.path()).is_ok() {
                                            result.files_removed += 1;
                                            result.bytes_freed += size;
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }

        Ok(result)
    }

    /// Calculate directory size
    fn dir_size(path: &PathBuf) -> u64 {
        let mut total = 0u64;
        if let Ok(entries) = fs::read_dir(path) {
            for entry in entries.flatten() {
                if let Ok(meta) = entry.metadata() {
                    if meta.is_file() {
                        total += meta.len();
                    } else if meta.is_dir() {
                        total += Self::dir_size(&entry.path());
                    }
                }
            }
        }
        total
    }

    /// Get cache statistics
    pub fn get_stats(&self) -> Result<CleanResult> {
        let mut result = CleanResult::default();

        if self.cache_dir.exists() {
            result.bytes_freed = Self::dir_size(&self.cache_dir);

            // Count files and directories
            if let Ok(entries) = fs::read_dir(&self.cache_dir) {
                for entry in entries.flatten() {
                    if let Ok(meta) = entry.metadata() {
                        if meta.is_file() {
                            result.files_removed += 1;
                        } else if meta.is_dir() {
                            result.dirs_removed += 1;
                        }
                    }
                }
            }
        }

        Ok(result)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn test_clean_command_from_flags() {
        assert_eq!(
            CleanCommand::from_flags(true, false, false, false, false),
            CleanCommand::All
        );
        assert_eq!(
            CleanCommand::from_flags(false, true, false, false, false),
            CleanCommand::Metadata
        );
        assert_eq!(
            CleanCommand::from_flags(false, false, true, false, false),
            CleanCommand::Packages
        );
        assert_eq!(
            CleanCommand::from_flags(false, false, false, true, false),
            CleanCommand::DbCache
        );
        assert_eq!(
            CleanCommand::from_flags(false, false, false, false, true),
            CleanCommand::ExpireCache
        );
        assert_eq!(
            CleanCommand::from_flags(false, false, false, false, false),
            CleanCommand::All
        );
    }

    #[test]
    fn test_cache_cleaner() {
        let temp_dir = TempDir::new().unwrap();
        let cleaner = CacheCleaner::new(temp_dir.path().to_path_buf());

        let result = cleaner.clean(CleanCommand::All);
        assert!(result.is_ok());
    }

    #[test]
    fn test_dir_size() {
        let temp_dir = TempDir::new().unwrap();
        let test_file = temp_dir.path().join("test.txt");
        std::fs::write(&test_file, "test content").unwrap();

        let size = CacheCleaner::dir_size(&temp_dir.path().to_path_buf());
        assert!(size > 0);
    }
}
