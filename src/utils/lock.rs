//! 事务锁
//!
//! `dnf`（实际为 `librpm` / `dnf` 的 `_RPMDB_LOCK`）在执行事务期间会独占 rpmdb，
//! 防止两个包管理进程并发修改系统状态。cu-dnf 通过 `TransactionExecutor` 调用
//! 外部 `rpm` 命令，`rpm` 自身只会短暂加锁，无法覆盖整个“下载 + 逐包执行”窗口，
//! 因此需要一层进程级的独占锁。
//!
//! 锁的实现要点：
//! - **原子创建**：使用 `create_new` 创建锁文件，已存在即视为加锁失败，
//!   避免“检查后创建”的竞态；
//! - **内容可诊断**：锁文件写入 `pid` / 程序名 / 时间戳，便于用户排查是谁占着锁；
//! - **陈旧锁自动回收**：记录 PID，若持有者进程已不存在（`kill(pid, 0)` 返回
//!   `ESRCH`，或 `/proc/<pid>` 已消失），则认为是异常退出遗留的陈旧锁，自动清理后重试；
//! - **RAII 释放**：`TransactionLock` 析构时删除锁文件，异常路径由 `std::process::abort`
//!   之外的正常 unwind 或进程退出后的陈旧锁回收兜底。

use crate::error::{CuDnfError, Result};
use std::fs::{self, OpenOptions};
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};

/// 默认锁文件路径（与 dnf 的 `/var/run/dnf.pid` 语义一致）
pub const DEFAULT_LOCK_PATH: &str = "/var/run/cu-dnf.lock";

/// 事务锁
#[derive(Debug)]
pub struct TransactionLock {
    /// 锁文件路径
    path: PathBuf,
    /// 当前进程 PID
    pid: u32,
}

impl TransactionLock {
    /// 获取事务锁
    ///
    /// - `path` 为 `None` 时使用 [`DEFAULT_LOCK_PATH`]（`--installroot` 生效
    ///   时自动放到根目录下，见 P6）；
    /// - 目录不存在时会尝试创建父目录；
    /// - 若锁被其它存活进程持有，返回 [`CuDnfError::LockError`]；
    /// - 陈旧锁（持有者已退出）会被自动清理后重新尝试获取。
    pub fn acquire(path: Option<&Path>) -> Result<Self> {
        let path = path
            .map(Path::to_path_buf)
            .unwrap_or_else(|| crate::rpm::under_root(DEFAULT_LOCK_PATH));
        let pid = std::process::id();

        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() && !parent.exists() {
                fs::create_dir_all(parent).map_err(|e| {
                    CuDnfError::LockError(format!(
                        "Cannot create lock directory {}: {}",
                        parent.display(),
                        e
                    ))
                })?;
            }
        }

        // 最多尝试两次：第一次可能因陈旧锁失败，清理后重试
        for attempt in 0..2 {
            match Self::try_create(&path, pid) {
                Ok(lock) => return Ok(lock),
                Err(CuDnfError::LockError(msg)) if attempt == 0 && msg.contains("stale") => {
                    tracing::warn!("Removing stale lock file {}: {}", path.display(), msg);
                    // 清理陈旧锁后重试
                    if let Err(e) = fs::remove_file(&path) {
                        if e.kind() != ErrorKind::NotFound {
                            return Err(CuDnfError::LockError(format!(
                                "Cannot remove stale lock file {}: {}",
                                path.display(),
                                e
                            )));
                        }
                    }
                }
                Err(e) => return Err(e),
            }
        }

        Err(CuDnfError::LockError(format!(
            "Cannot acquire lock {}: unknown reason",
            path.display()
        )))
    }

    /// 尝试创建锁文件（原子操作）
    fn try_create(path: &Path, pid: u32) -> Result<Self> {
        match OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(path)
        {
            Ok(mut file) => {
                let content = format!(
                    "pid={}\nprogram=cu-dnf\nstarted={}\n",
                    pid,
                    chrono::Local::now().format("%Y-%m-%d %H:%M:%S")
                );
                // 写失败时清理锁文件，避免留下无法使用的锁
                if let Err(e) = file.write_all(content.as_bytes()) {
                    let _ = fs::remove_file(path);
                    return Err(CuDnfError::LockError(format!(
                        "Cannot write lock file {}: {}",
                        path.display(),
                        e
                    )));
                }
                let _ = file.flush();

                Ok(Self {
                    path: path.to_path_buf(),
                    pid,
                })
            }
            Err(e) if e.kind() == ErrorKind::AlreadyExists => {
                let owner = Self::read_owner_pid(path);
                match owner {
                    Some(owner_pid) => {
                        if is_process_alive(owner_pid) {
                            Err(CuDnfError::LockError(format!(
                                "Waiting for process {} to release the lock on {}",
                                owner_pid,
                                path.display()
                            )))
                        } else {
                            Err(CuDnfError::LockError(format!(
                                "stale lock held by dead pid {}",
                                owner_pid
                            )))
                        }
                    }
                    None => Err(CuDnfError::LockError(format!(
                        "stale lock (lock file {} is unreadable), owner unknown",
                        path.display()
                    ))),
                }
            }
            Err(e) => Err(CuDnfError::LockError(format!(
                "Cannot create lock file {}: {}",
                path.display(),
                e
            ))),
        }
    }

    /// 从锁文件中解析持有者 PID
    pub fn read_owner_pid(path: &Path) -> Option<u32> {
        let content = fs::read_to_string(path).ok()?;
        parse_owner_pid(&content)
    }

    /// 锁文件路径
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// 当前持有者 PID
    pub fn pid(&self) -> u32 {
        self.pid
    }

    /// 是否仍然持有锁（外部误删锁文件时为 `false`）
    pub fn is_held(&self) -> bool {
        matches!(Self::read_owner_pid(&self.path), Some(pid) if pid == self.pid)
    }

    /// 主动释放锁
    pub fn release(mut self) {
        self.remove_file();
    }

    /// 删除锁文件
    fn remove_file(&mut self) {
        // 只有仍由本进程持有时才删除，避免误删他人锁
        if self.is_held() {
            if let Err(e) = fs::remove_file(&self.path) {
                if e.kind() != ErrorKind::NotFound {
                    tracing::warn!("Cannot remove lock file {}: {}", self.path.display(), e);
                }
            }
        }
    }
}

impl Drop for TransactionLock {
    fn drop(&mut self) {
        self.remove_file();
    }
}

/// 解析锁文件中的 `pid=` 字段
pub fn parse_owner_pid(content: &str) -> Option<u32> {
    content.lines().find_map(|line| {
        line.trim()
            .strip_prefix("pid=")
            .and_then(|value| value.trim().parse::<u32>().ok())
    })
}

/// 判断进程是否存活
///
/// 优先查看 `/proc/<pid>`（Linux），失败时退回 `kill(pid, 0)`。
/// 只有明确的 `ESRCH`（进程不存在）才判定为已退出：`EPERM` 表示进程存在
/// 但属于其它用户，而 `EINVAL`（PID 超出内核上限）说明锁文件内容被破坏，
/// 两者都按“存活”处理，避免误删他人的锁。
pub fn is_process_alive(pid: u32) -> bool {
    if pid == 0 {
        return false;
    }

    #[cfg(target_os = "linux")]
    {
        if Path::new(&format!("/proc/{}", pid)).exists() {
            return true;
        }
        // /proc 未挂载时退回 kill 探测
    }

    #[cfg(unix)]
    {
        // SAFETY: kill 只读取信号，无内存安全风险
        let result = unsafe { libc::kill(pid as libc::pid_t, 0) };
        if result == 0 {
            return true;
        }
        match std::io::Error::last_os_error().raw_os_error() {
            Some(libc::EPERM) => true,
            Some(libc::ESRCH) => false,
            // EINVAL / 其它错误：无法确认进程状态，保守认为仍存活
            _ => true,
        }
    }

    #[cfg(not(unix))]
    {
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Read;

    fn temp_lock_path(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("cu-dnf-lock-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        dir.join(format!("{}.lock", tag))
    }

    #[test]
    fn test_acquire_creates_lock_with_pid() {
        let path = temp_lock_path("acquire");
        let _ = fs::remove_file(&path);

        let lock = TransactionLock::acquire(Some(&path)).unwrap();
        assert!(path.exists());
        assert!(lock.is_held());
        assert_eq!(lock.pid(), std::process::id());

        let mut content = String::new();
        fs::File::open(&path)
            .unwrap()
            .read_to_string(&mut content)
            .unwrap();
        assert_eq!(
            TransactionLock::read_owner_pid(&path),
            Some(std::process::id())
        );
        assert!(content.contains("program=cu-dnf"));

        drop(lock);
        assert!(!path.exists(), "lock file should be removed on drop");
    }

    #[test]
    fn test_second_acquire_fails_while_held() {
        let path = temp_lock_path("held");
        let _ = fs::remove_file(&path);

        let _first = TransactionLock::acquire(Some(&path)).unwrap();
        let err = TransactionLock::acquire(Some(&path)).unwrap_err();
        let msg = err.to_string();
        assert!(msg.contains("Lock error"), "{}", msg);
        assert!(
            msg.contains(&std::process::id().to_string()),
            "message should name the holder pid: {}",
            msg
        );

        drop(_first);
        assert!(TransactionLock::acquire(Some(&path)).is_ok());
    }

    #[test]
    fn test_stale_lock_is_reclaimed() {
        let path = temp_lock_path("stale");
        let _ = fs::remove_file(&path);

        // 构造一个持有者已不存在的锁文件（PID 0 恒不存在）
        fs::write(&path, "pid=0\nprogram=cu-dnf\n").unwrap();
        assert_eq!(TransactionLock::read_owner_pid(&path), Some(0));
        assert!(!is_process_alive(0));

        let lock = TransactionLock::acquire(Some(&path)).unwrap();
        assert!(lock.is_held());
        assert_eq!(TransactionLock::read_owner_pid(&path), Some(std::process::id()));
        drop(lock);
        assert!(!path.exists());
    }

    #[test]
    fn test_unreadable_lock_is_treated_as_stale() {
        let path = temp_lock_path("unreadable");
        let _ = fs::remove_file(&path);
        fs::write(&path, "garbage without pid field\n").unwrap();

        let lock = TransactionLock::acquire(Some(&path)).unwrap();
        assert!(lock.is_held());
        drop(lock);
        assert!(!path.exists());
    }

    #[test]
    fn test_release_removes_file() {
        let path = temp_lock_path("release");
        let _ = fs::remove_file(&path);

        let lock = TransactionLock::acquire(Some(&path)).unwrap();
        assert!(path.exists());
        lock.release();
        assert!(!path.exists());
    }

    #[test]
    fn test_explicit_release_keeps_other_owner_file() {
        let path = temp_lock_path("other-owner");
        let _ = fs::remove_file(&path);

        let lock = TransactionLock::acquire(Some(&path)).unwrap();
        // 模拟锁文件被其它进程接管
        fs::write(&path, "pid=1\nprogram=other\n").unwrap();
        assert!(!lock.is_held());
        drop(lock);
        // 不应删除他人的锁文件
        assert!(path.exists());
        let _ = fs::remove_file(&path);
    }

    #[test]
    fn test_parse_owner_pid() {
        assert_eq!(parse_owner_pid("pid=1234\nprogram=cu-dnf\n"), Some(1234));
        assert_eq!(parse_owner_pid("  pid= 42 \n"), Some(42));
        assert_eq!(parse_owner_pid("program=cu-dnf\n"), None);
        assert_eq!(parse_owner_pid(""), None);
    }

    #[test]
    fn test_is_process_alive_current_process() {
        assert!(is_process_alive(std::process::id()));
        // PID 0 恒不存在
        assert!(!is_process_alive(0));
    }

    #[test]
    fn test_is_process_alive_unknown_pid_never_panics() {
        // 无法确认的 PID 只能返回布尔值，不得 panic（保守返回 true 以避免误删他人锁）
        let _ = is_process_alive(u32::MAX);
        let _ = is_process_alive(999_999);
    }
}
