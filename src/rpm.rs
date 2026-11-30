//! 外部 `rpm` 命令的构造与 `--installroot` 支持（P6）
//!
//! dnf 的 `--installroot` 语义是“把整棵目录树搬到别处”：
//! * 所有涉及 rpmdb 的 rpm 调用（`rpm -qa` / `-i` / `-U` / `-e` …）都要带
//!   `--root <path>`，否则读写的是宿主系统的 rpmdb；
//! * `cachedir` / `repos` 目录 / `history` / 锁文件这些系统路径都要放到
//!   根目录之下。
//!
//! 库里的 rpm 调用点分散在 `package` / `solver` / `history` / `offline` 等模块，
//! 逐个透传配置不现实，因此这里用一个进程级变量保存 installroot，由
//! [`crate::config::Config::load`] 在解析出 `--installroot` 后设置
//! （dnf 同样是全局的 `base.conf.installroot`）。

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::RwLock;

/// 进程级 installroot，`None` 表示根就是 `/`
static INSTALLROOT: RwLock<Option<PathBuf>> = RwLock::new(None);

/// 设置 installroot（`None` / `/` 都表示宿主根目录）
///
/// 生效后 [`command()`] 构造的 rpm 命令会自动带 `--root`。
pub fn set_installroot(root: Option<&Path>) {
    if let Ok(mut guard) = INSTALLROOT.write() {
        *guard = root.map(normalize_root).filter(|p| p != Path::new("/"));
    }
}

/// 当前 installroot，没给 `--installroot` 时为 `None`
pub fn installroot() -> Option<PathBuf> {
    INSTALLROOT
        .read()
        .ok()
        .and_then(|guard| guard.as_ref().map(|p| p.clone()))
        .filter(|p| p != Path::new("/"))
}

/// 把系统绝对路径放到 installroot 之下
///
/// `/var/cache/dnf` 在 `--installroot=/mnt/sysroot` 时变成
/// `/mnt/sysroot/var/cache/dnf`；没给 installroot 时原样返回。
pub fn under_root(path: impl AsRef<Path>) -> PathBuf {
    join_root(installroot().as_deref(), path)
}

/// [`under_root`] 的显式版本：直接用给定的根目录做前缀
///
/// 供不依赖进程级 installroot 的场合（含测试）使用。
pub fn join_root(root: Option<&Path>, path: impl AsRef<Path>) -> PathBuf {
    let path = path.as_ref();

    // 相对路径不存在“放到根下”的说法，原样返回
    if !path.is_absolute() {
        return path.to_path_buf();
    }

    match root {
        Some(root) if root != Path::new("/") => {
            root.join(path.strip_prefix("/").unwrap_or(path))
        }
        _ => path.to_path_buf(),
    }
}

/// 构造 `rpm` 命令
///
/// installroot 生效时自动追加 `--root <path>`，使 rpm 读写指定根下的 rpmdb。
pub fn command() -> Command {
    let mut cmd = Command::new("rpm");
    if let Some(root) = installroot() {
        cmd.arg("--root").arg(&root);
    }
    cmd
}

/// 规范化 installroot：去尾部斜杠，`/` 视为没有 installroot
fn normalize_root(root: &Path) -> PathBuf {
    let text = root.to_string_lossy();
    let trimmed = text.trim_end_matches('/');
    if trimmed.is_empty() {
        PathBuf::from("/")
    } else {
        PathBuf::from(trimmed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    /// 进程级 installroot 是全局状态，碰它的测试必须串行
    static TEST_LOCK: Mutex<()> = Mutex::new(());

    /// 在给定 installroot 下执行 `body`，结束后还原
    fn with_root(root: Option<&str>, body: impl FnOnce()) {
        let _guard = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        set_installroot(root.map(PathBuf::from).as_deref());
        body();
        set_installroot(None);
    }

    #[test]
    fn test_join_root_without_root_keeps_paths() {
        assert_eq!(
            join_root(None, "/var/cache/dnf"),
            PathBuf::from("/var/cache/dnf")
        );
    }

    #[test]
    fn test_join_root_slash_is_no_op() {
        assert_eq!(
            join_root(Some(Path::new("/")), "/var/cache/dnf"),
            PathBuf::from("/var/cache/dnf")
        );
    }

    #[test]
    fn test_join_root_prefixes_absolute_paths() {
        let root = Path::new("/mnt/sysroot");
        assert_eq!(
            join_root(Some(root), "/var/cache/dnf"),
            PathBuf::from("/mnt/sysroot/var/cache/dnf")
        );
        assert_eq!(
            join_root(Some(root), "/etc/yum.repos.d"),
            PathBuf::from("/mnt/sysroot/etc/yum.repos.d")
        );
    }

    #[test]
    fn test_join_root_keeps_relative_paths() {
        assert_eq!(
            join_root(Some(Path::new("/mnt/sysroot")), "var/cache"),
            PathBuf::from("var/cache")
        );
    }

    #[test]
    fn test_no_installroot_keeps_paths() {
        with_root(None, || {
            assert_eq!(installroot(), None);
            assert_eq!(under_root("/var/cache/dnf"), PathBuf::from("/var/cache/dnf"));
        });
    }

    #[test]
    fn test_root_slash_is_treated_as_no_root() {
        with_root(Some("/"), || {
            assert_eq!(installroot(), None);
            assert_eq!(under_root("/var/cache/dnf"), PathBuf::from("/var/cache/dnf"));
        });
    }

    #[test]
    fn test_trailing_slash_is_trimmed() {
        with_root(Some("/mnt/sysroot/"), || {
            assert_eq!(installroot(), Some(PathBuf::from("/mnt/sysroot")));
            assert_eq!(
                under_root("/var/cache/dnf"),
                PathBuf::from("/mnt/sysroot/var/cache/dnf")
            );
        });
    }

    #[test]
    fn test_command_carries_root_option() {
        with_root(Some("/mnt/sysroot"), || {
            let cmd = command();
            let program = cmd.get_program().to_string_lossy().to_string();
            let args: Vec<String> = cmd
                .get_args()
                .map(|a| a.to_string_lossy().to_string())
                .collect();
            assert_eq!(program, "rpm");
            assert_eq!(args, vec!["--root".to_string(), "/mnt/sysroot".to_string()]);
        });
    }

    #[test]
    fn test_command_without_root_has_no_args() {
        with_root(None, || {
            let args: Vec<String> = command()
                .get_args()
                .map(|a| a.to_string_lossy().to_string())
                .collect();
            assert!(args.is_empty());
        });
    }
}
