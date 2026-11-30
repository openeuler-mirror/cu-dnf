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


