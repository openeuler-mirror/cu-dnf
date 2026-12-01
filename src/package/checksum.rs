//! RPM 包校验和计算与验证
//!
//! 仓库元数据 `primary.xml` 的 `<checksum type="sha256" pkgid="YES">…</checksum>`
//! 给出了每个 RPM 的摘要值。下载完成后必须与实际文件内容比对，否则损坏或
//! 被篡改的包会被直接安装（dnf 在下载阶段即校验，失败则中止事务）。
//!
//! 摘要算法由校验和字符串的长度推断（md5=32 / sha1=40 / sha256=64 / sha512=128
//! 位十六进制），这样即使元数据未记录 `type` 属性也能正确校验。

use crate::error::{CuDnfError, Result};
use sha2::Digest;
use std::fs::File;
use std::io::Read;
use std::path::Path;

/// 校验和算法
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChecksumType {
    /// MD5（32 位十六进制）
    Md5,
    /// SHA-1（40 位十六进制）
    Sha1,
    /// SHA-256（64 位十六进制，当前主流）
    Sha256,
    /// SHA-512（128 位十六进制）
    Sha512,
}

impl ChecksumType {
    /// 按元数据中的算法名解析
    pub fn from_name(name: &str) -> Option<Self> {
        match name.trim().to_ascii_lowercase().as_str() {
            "md5" => Some(Self::Md5),
            "sha" | "sha1" => Some(Self::Sha1),
            "sha256" => Some(Self::Sha256),
            "sha512" => Some(Self::Sha512),
            _ => None,
        }
    }

    /// 按十六进制串长度推断算法
    pub fn from_hex_len(len: usize) -> Option<Self> {
        match len {
            32 => Some(Self::Md5),
            40 => Some(Self::Sha1),
            64 => Some(Self::Sha256),
            128 => Some(Self::Sha512),
            _ => None,
        }
    }

    /// 算法名（用于日志与报错）
    pub fn name(&self) -> &'static str {
        match self {
            Self::Md5 => "md5",
            Self::Sha1 => "sha1",
            Self::Sha256 => "sha256",
            Self::Sha512 => "sha512",
        }
    }

    /// 摘要对应的十六进制长度
    pub fn hex_len(&self) -> usize {
        match self {
            Self::Md5 => 32,
            Self::Sha1 => 40,
            Self::Sha256 => 64,
            Self::Sha512 => 128,
        }
    }
}

impl std::fmt::Display for ChecksumType {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.name())
    }
}

/// 归一化校验和字符串：去空白、去算法前缀、转小写
pub fn normalize(value: &str) -> String {
    let trimmed = value.trim();
    let without_prefix = trimmed
        .rsplit_once(':')
        .map(|(_, rest)| rest)
        .unwrap_or(trimmed);
    without_prefix.trim().to_ascii_lowercase()
}

/// 推断校验和使用的算法（无法识别时返回 `None`）
pub fn detect_type(expected: &str) -> Option<ChecksumType> {
    let normalized = normalize(expected);
    if normalized.is_empty() || !normalized.chars().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    ChecksumType::from_hex_len(normalized.len())
}

/// 计算文件的校验和（十六进制小写）
pub fn file_checksum(path: &Path, kind: ChecksumType) -> Result<String> {
    let mut file = File::open(path).map_err(|e| {
        CuDnfError::PackageError(format!(
            "Cannot open {} to compute {} checksum: {}",
            path.display(),
            kind,
            e
        ))
    })?;

    let mut buf = [0u8; 64 * 1024];
    match kind {
        ChecksumType::Md5 => {
            let mut hasher = md5::Md5::new();
            loop {
                let n = file.read(&mut buf)?;
                if n == 0 {
                    break;
                }
                hasher.update(&buf[..n]);
            }
            Ok(hex(&hasher.finalize()))
        }
        ChecksumType::Sha1 => {
            let mut hasher = sha1::Sha1::new();
            loop {
                let n = file.read(&mut buf)?;
                if n == 0 {
                    break;
                }
                hasher.update(&buf[..n]);
            }
            Ok(hex(&hasher.finalize()))
        }
        ChecksumType::Sha256 => {
            let mut hasher = sha2::Sha256::new();
            loop {
                let n = file.read(&mut buf)?;
                if n == 0 {
                    break;
                }
                hasher.update(&buf[..n]);
            }
            Ok(hex(&hasher.finalize()))
        }
        ChecksumType::Sha512 => {
            let mut hasher = sha2::Sha512::new();
            loop {
                let n = file.read(&mut buf)?;
                if n == 0 {
                    break;
                }
                hasher.update(&buf[..n]);
            }
            Ok(hex(&hasher.finalize()))
        }
    }
}

/// 校验文件与期望的校验和是否一致
///
/// - `expected` 为空时视为无需校验，直接返回 `Ok`；
/// - 校验和格式无法识别（非十六进制或长度不匹配已知算法）时跳过校验并告警；
/// - 比对失败返回 `CuDnfError::PackageError`，调用方应中止事务并删除损坏文件。
pub fn verify_file_checksum(path: &Path, expected: Option<&str>) -> Result<()> {
    let Some(expected) = expected else {
        return Ok(());
    };

    let normalized = normalize(expected);
    if normalized.is_empty() {
        return Ok(());
    }

    let Some(kind) = detect_type(&normalized) else {
        tracing::warn!(
            "Skipping checksum verification for {}: unsupported checksum value '{}'",
            path.display(),
            expected
        );
        return Ok(());
    };

    let actual = file_checksum(path, kind)?;
    if actual == normalized {
        return Ok(());
    }

    Err(CuDnfError::PackageError(format!(
        "Checksum mismatch for {}: expected {} ({}), got {}",
        path.display(),
        normalized,
        kind,
        actual
    )))
}

/// 字节数组转十六进制字符串
fn hex(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        use std::fmt::Write;
        let _ = write!(out, "{:02x}", b);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    /// 每个用例使用独立文件名，避免并行测试相互删除对方的临时文件
    fn write_temp(tag: &str, content: &[u8]) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("cu-dnf-checksum-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join(format!("sample-{}.bin", tag));
        let mut file = File::create(&path).unwrap();
        file.write_all(content).unwrap();
        path
    }

    #[test]
    fn test_checksum_type_from_name() {
        assert_eq!(ChecksumType::from_name("sha256"), Some(ChecksumType::Sha256));
        assert_eq!(ChecksumType::from_name("SHA512"), Some(ChecksumType::Sha512));
        assert_eq!(ChecksumType::from_name("md5"), Some(ChecksumType::Md5));
        assert_eq!(ChecksumType::from_name("sha1"), Some(ChecksumType::Sha1));
        assert_eq!(ChecksumType::from_name("crc32"), None);
    }

    #[test]
    fn test_detect_type_by_hex_len() {
        assert_eq!(detect_type(&"0".repeat(32)), Some(ChecksumType::Md5));
        assert_eq!(detect_type(&"a".repeat(40)), Some(ChecksumType::Sha1));
        assert_eq!(detect_type(&"A".repeat(64)), Some(ChecksumType::Sha256));
        assert_eq!(detect_type(&"f".repeat(128)), Some(ChecksumType::Sha512));
        assert_eq!(detect_type("deadbeef"), None);
        assert_eq!(detect_type(""), None);
        assert_eq!(detect_type("zz"), None);
    }

    #[test]
    fn test_normalize_strips_prefix_and_case() {
        assert_eq!(normalize(" sha256:ABCDEF "), "abcdef");
        assert_eq!(normalize("ABCDEF"), "abcdef");
    }

    #[test]
    fn test_file_checksum_known_vectors() {
        let path = write_temp("known-vectors", b"abc");
        assert_eq!(
            file_checksum(&path, ChecksumType::Md5).unwrap(),
            "900150983cd24fb0d6963f7d28e17f72"
        );
        assert_eq!(
            file_checksum(&path, ChecksumType::Sha1).unwrap(),
            "a9993e364706816aba3e25717850c26c9cd0d89d"
        );
        assert_eq!(
            file_checksum(&path, ChecksumType::Sha256).unwrap(),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert!(file_checksum(&path, ChecksumType::Sha512)
            .unwrap()
            .starts_with("ddaf35a193617aba"));
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn test_verify_file_checksum_ok() {
        let path = write_temp("verify-ok", b"payload");
        let expected = file_checksum(&path, ChecksumType::Sha256).unwrap();
        assert!(verify_file_checksum(&path, Some(&expected)).is_ok());
        // 大小写与上前缀不影响比对
        assert!(verify_file_checksum(&path, Some(&expected.to_uppercase())).is_ok());
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn test_verify_file_checksum_mismatch() {
        let path = write_temp("verify-mismatch", b"payload");
        let err = verify_file_checksum(&path, Some(&"0".repeat(64))).unwrap_err();
        let msg = err.to_string();
        assert!(msg.contains("Checksum mismatch"), "{}", msg);
        assert!(msg.contains("sha256"), "{}", msg);
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn test_verify_file_checksum_skips_unknown_or_empty() {
        let path = write_temp("verify-skip", b"payload");
        assert!(verify_file_checksum(&path, None).is_ok());
        assert!(verify_file_checksum(&path, Some("")).is_ok());
        assert!(verify_file_checksum(&path, Some("deadbeef")).is_ok());
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn test_file_checksum_missing_file() {
        let path = std::path::PathBuf::from("/definitely/not/exists.rpm");
        assert!(file_checksum(&path, ChecksumType::Sha256).is_err());
    }
}
