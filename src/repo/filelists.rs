//! filelists.xml 的本地索引
//!
//! filelists 解压后有几百 MB，每次 `provides <path>` 都重新解析一次要一分多钟。
//! 这里把「文件路径 → 包 NEVRA」落到 SQLite 里（与 dnf 把 filelists 转成 sqlite 缓存的做法一致），
//! 首次构建较慢，之后按路径查询是毫秒级。索引与 filelists 缓存同生命周期：
//! 仓库刷新时两者一起被删掉重建。

use std::collections::HashSet;
use std::io::BufRead;
use std::path::{Path, PathBuf};

use rusqlite::Connection;

use crate::error::{CuDnfError, Result};
use crate::repo::{FilelistMatch, MetadataParser};

/// 单个仓库的文件索引
pub struct FilelistsIndex {
    conn: Connection,
}

impl FilelistsIndex {
    /// 打开（不存在则创建）指定路径的索引库
    pub fn open(path: &Path) -> Result<Self> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|e| {
                CuDnfError::RepoError(format!("Failed to create {}: {}", parent.display(), e))
            })?;
        }

        let conn = Connection::open(path)
            .map_err(|e| CuDnfError::RepoError(format!("Failed to open index: {}", e)))?;

        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS files (
                path TEXT NOT NULL,
                name TEXT NOT NULL,
                epoch INTEGER NOT NULL,
                version TEXT NOT NULL,
                release TEXT NOT NULL,
                arch TEXT NOT NULL
            );
            CREATE INDEX IF NOT EXISTS idx_files_path ON files(path);
            CREATE TABLE IF NOT EXISTS meta (key TEXT PRIMARY KEY, value TEXT NOT NULL);",
        )
        .map_err(|e| CuDnfError::RepoError(format!("Failed to init index: {}", e)))?;

        Ok(Self { conn })
    }

    /// 索引是否可用：已构建，且来自与 `checksum` 相同的 filelists
    ///
    /// 仓库每次 refresh 都会重新下载 filelists，靠校验和判断索引是否还有效，
    /// 避免每次启动都重建（重建一次要几分钟）。
    pub fn is_current(&self, checksum: &str) -> Result<bool> {
        if !self.is_built()? {
            return Ok(false);
        }

        let stored: Option<String> = self
            .conn
            .query_row(
                "SELECT value FROM meta WHERE key = 'filelists_checksum'",
                [],
                |row| row.get(0),
            )
            .ok();

        // 校验和缺失时不比对，按可用处理
        match (stored, checksum) {
            (Some(s), c) if !c.is_empty() => Ok(s == c),
            _ => Ok(true),
        }
    }

    /// 记录索引对应的 filelists 校验和
    pub fn set_checksum(&self, checksum: &str) -> Result<()> {
        self.conn
            .execute(
                "INSERT INTO meta (key, value) VALUES ('filelists_checksum', ?1)
                 ON CONFLICT(key) DO UPDATE SET value = excluded.value",
                [checksum],
            )
            .map_err(|e| CuDnfError::RepoError(format!("Failed to record checksum: {}", e)))?;
        Ok(())
    }

    /// 索引文件是否已构建过
    pub fn is_built(&self) -> Result<bool> {
        let count: i64 = self
            .conn
            .query_row("SELECT COUNT(*) FROM files", [], |row| row.get(0))
            .unwrap_or(0);
        Ok(count > 0)
    }

    /// 从 filelists.xml 的流式读取器构建索引，返回入库的行数
    ///
    /// 几百万行写进一个事务，因此关掉日志与同步写：这是可重建的缓存，
    /// 构建中断时宁可整体重来，也不要让回滚日志膨胀到几百 MB。
    pub fn build<R: BufRead>(&mut self, reader: R) -> Result<usize> {
        self.conn
            .execute_batch("PRAGMA synchronous = OFF; PRAGMA journal_mode = OFF;")
            .map_err(|e| CuDnfError::RepoError(format!("Failed to tune index db: {}", e)))?;

        let tx = self
            .conn
            .transaction()
            .map_err(|e| CuDnfError::RepoError(format!("Failed to start transaction: {}", e)))?;

        let mut rows = 0usize;
        {
            let mut stmt = tx
                .prepare(
                    "INSERT INTO files (path, name, epoch, version, release, arch)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                )
                .map_err(|e| CuDnfError::RepoError(format!("Failed to prepare insert: {}", e)))?;

            MetadataParser::parse_filelists_all(reader, |path, m| {
                if stmt
                    .execute(rusqlite::params![
                        path,
                        m.name,
                        m.epoch,
                        m.version,
                        m.release,
                        m.arch,
                    ])
                    .is_ok()
                {
                    rows += 1;
                }
            })?;
        }

        tx.commit()
            .map_err(|e| CuDnfError::RepoError(format!("Failed to commit index: {}", e)))?;

        // 建完索引再补上路径索引，比边插边维护快得多
        self.conn
            .execute_batch("CREATE INDEX IF NOT EXISTS idx_files_path ON files(path);")
            .map_err(|e| CuDnfError::RepoError(format!("Failed to index paths: {}", e)))?;

        Ok(rows)
    }

    /// 查包含指定路径的包
    pub fn find(&self, path: &str) -> Result<Vec<FilelistMatch>> {
        let mut stmt = self
            .conn
            .prepare(
                "SELECT DISTINCT name, epoch, version, release, arch FROM files WHERE path = ?1",
            )
            .map_err(|e| CuDnfError::RepoError(format!("Failed to prepare query: {}", e)))?;

        let rows = stmt
            .query_map([path], |row| {
                Ok(FilelistMatch {
                    name: row.get(0)?,
                    epoch: row.get(1)?,
                    version: row.get(2)?,
                    release: row.get(3)?,
                    arch: row.get(4)?,
                })
            })
            .map_err(|e| CuDnfError::RepoError(format!("Failed to query index: {}", e)))?;

        let mut matches = Vec::new();
        let mut seen = HashSet::new();
        for row in rows {
            let m = row.map_err(|e| CuDnfError::RepoError(format!("Failed to read row: {}", e)))?;
            if seen.insert(m.nevra_key()) {
                matches.push(m);
            }
        }

        Ok(matches)
    }
}

/// 索引文件的路径（与 filelists 缓存放同一个目录）
pub fn index_path(cache_dir: &Path) -> PathBuf {
    cache_dir.join("filelists.db")
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 两个包的最小 filelists.xml
    const SAMPLE: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<filelists xmlns="http://linux.duke.edu/metadata/filelists" packages="2">
<package pkgid="aaa" name="coreutils" arch="x86_64">
  <version epoch="0" ver="9.4" rel="11.ule4"/>
  <file type="dir">/usr/bin</file>
  <file>/usr/bin/ls</file>
</package>
<package pkgid="bbb" name="bash" arch="x86_64">
  <version epoch="1" ver="5.2" rel="1.ule4"/>
  <file>/usr/bin/bash</file>
</package>
</filelists>
"#;

    fn temp_index(name: &str) -> (tempfile::TempDir, FilelistsIndex) {
        let dir = tempfile::tempdir().expect("tempdir");
        let index = FilelistsIndex::open(&index_path(dir.path())).expect("open index");
        let _ = name;
        (dir, index)
    }

    #[test]
    fn test_build_and_find() {
        let (_dir, mut index) = temp_index("build");
        let rows = index
            .build(std::io::BufReader::new(SAMPLE.as_bytes()))
            .expect("build");
        // 3 个 file 元素（含一个 dir）
        assert_eq!(rows, 3);

        let found = index.find("/usr/bin/ls").expect("find");
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].name, "coreutils");
        assert_eq!(found[0].version, "9.4");
        assert_eq!(found[0].release, "11.ule4");
    }

    #[test]
    fn test_find_respects_epoch_and_arch() {
        let (_dir, mut index) = temp_index("epoch");
        index
            .build(std::io::BufReader::new(SAMPLE.as_bytes()))
            .expect("build");

        let found = index.find("/usr/bin/bash").expect("find");
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].epoch, 1);
        assert_eq!(found[0].arch, "x86_64");
    }

    #[test]
    fn test_find_unknown_path_is_empty() {
        let (_dir, mut index) = temp_index("missing");
        index
            .build(std::io::BufReader::new(SAMPLE.as_bytes()))
            .expect("build");

        assert!(index.find("/usr/bin/nope").expect("find").is_empty());
    }

    #[test]
    fn test_is_built_before_and_after() {
        let (_dir, mut index) = temp_index("empty");
        assert!(!index.is_built().expect("is_built"));

        index
            .build(std::io::BufReader::new(SAMPLE.as_bytes()))
            .expect("build");
        assert!(index.is_built().expect("is_built"));
    }
}
