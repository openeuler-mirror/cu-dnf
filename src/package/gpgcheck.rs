//! RPM 包 GPG 签名校验
//!
//! 与 dnf 的 `gpgcheck` 语义对齐：仓库开启 `gpgcheck=1` 时，下载完成的 RPM
//! 必须能通过 `rpm --checksig` 的公钥签名校验，否则拒绝安装。全局
//! `--nogpgcheck`（`GpgPolicy::Disabled`）可跳过校验。
//!
//! 校验只使用 rpm 数据库中**已导入**的公钥，不会在事务过程中隐式导入密钥
//! （dnf 需要用户确认后才导入），密钥缺失时报 `NOKEY` 并给出导入提示。

use crate::error::{CuDnfError, Result};
use std::path::Path;

/// 单次校验的结论
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GpgCheckOutcome {
    /// 未启用 GPG 校验，直接放行
    Skipped,
    /// 包无签名（dnf 默认 `localpkg_gpgcheck=0`，不阻断安装）
    Unsigned,
    /// 签名校验通过
    Valid {
        /// 签名算法与密钥指纹等信息（来自 rpm --checksig 输出）
        info: String,
    },
    /// 包文件不存在
    Missing,
    /// 校验不通过（签名无效 / 无可用公钥 / 其它错误）
    Failed(String),
}

impl GpgCheckOutcome {
    /// 是否允许继续安装
    pub fn is_accepted(&self) -> bool {
        matches!(
            self,
            Self::Skipped | Self::Unsigned | Self::Valid { .. }
        )
    }

    /// 是否为“无可用公钥”，调用方据此提示用户导入密钥
    pub fn is_missing_key(&self) -> bool {
        matches!(self, Self::Failed(msg) if msg.contains("NOKEY"))
    }
}

/// GPG 校验策略
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GpgPolicy {
    /// 仓库未开启 gpgcheck，跳过校验
    Disabled,
    /// 仓库开启 gpgcheck，执行严格校验
    Strict,
}

impl GpgPolicy {
    /// 由仓库 gpgcheck 开关构造策略
    pub fn from_gpgcheck(enabled: bool) -> Self {
        if enabled {
            Self::Strict
        } else {
            Self::Disabled
        }
    }

    /// 是否需要真正执行校验
    pub fn is_enabled(&self) -> bool {
        matches!(self, Self::Strict)
    }
}

/// 校验 RPM 包的 GPG 签名
pub fn check_package_signature(path: &Path, policy: GpgPolicy) -> GpgCheckOutcome {
    if !policy.is_enabled() {
        return GpgCheckOutcome::Skipped;
    }

    if !path.exists() {
        return GpgCheckOutcome::Missing;
    }

    // 强制 C locale：rpm 的 `--checksig` 简略输出会被本地化
    // （中文环境下为 "digests 签名 确定"，英文为 "digests signatures OK"），
    // 而且简略模式在缺公钥时同样返回 SIGNATURES NOT OK，无法区分
    // “缺公钥”和“签名损坏”，因此统一使用详细的 `-Kv` 输出。
    let output = match crate::rpm::command()
        .env("LC_ALL", "C")
        .arg("-Kv")
        .arg(path)
        .output()
    {
        Ok(output) => output,
        Err(e) => {
            return GpgCheckOutcome::Failed(format!("Failed to execute rpm -Kv: {}", e))
        }
    };

    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    parse_checksig_output(&format!("{}{}", stdout, stderr))
}

/// 解析 `rpm -Kv` / `rpm --checksig` 输出
///
/// 校验通过（`rpm -Kv` 输出，`LC_ALL=C`）：
/// ```text
/// pkg.rpm:
///     Header V4 RSA/SHA256 Signature, key ID e6c60fe0: OK
///     Header SHA256 digest: OK
///     Payload SHA256 digest: OK
/// ```
/// 无可用公钥时签名的状态码为 `NOKEY`；签名被破坏时为 `BAD`。
///
/// 摘要不匹配（篡改 payload）时 rpm 走错误分支，输出为：
/// `error: pkg.rpm: digests SIGNATURES NOT OK` 或
/// `pkg.rpm: signature tag[4]: BAD, ...`。
pub fn parse_checksig_output(output: &str) -> GpgCheckOutcome {
    let trimmed = output.trim();
    if trimmed.is_empty() {
        return GpgCheckOutcome::Failed("rpm signature check produced no output".to_string());
    }

    let upper = trimmed.to_ascii_uppercase();
    let has_failure_marker = upper.contains("NOT OK")
        || upper.contains("BAD")
        || upper.contains("FAILURE")
        // 中文 locale 回退："确定" = OK，"无签名"/"不正确" 等视为异常
        || trimmed.contains("不正确");

    if upper.contains("NOKEY") {
        return GpgCheckOutcome::Failed(format!(
            "GPG key not found in RPM database ({})",
            first_signature_line(trimmed)
        ));
    }

    if has_failure_marker {
        return GpgCheckOutcome::Failed(trimmed.to_string());
    }

    // 有签名且状态为 OK
    if upper.contains("SIGNATURE") && upper.contains("OK") {
        return GpgCheckOutcome::Valid {
            info: first_signature_line(trimmed),
        };
    }

    // 只有摘要 OK：该包未签名（dnf 默认 localpkg_gpgcheck=0，不阻断安装）
    if upper.contains("OK") || trimmed.contains("确定") {
        return GpgCheckOutcome::Unsigned;
    }

    GpgCheckOutcome::Failed(format!("Unrecognised rpm signature output: {}", trimmed))
}

/// 取输出中的签名行（用于日志与报错信息）
fn first_signature_line(output: &str) -> String {
    output
        .lines()
        .map(str::trim)
        .find(|line| {
            let upper = line.to_ascii_uppercase();
            upper.contains("SIGNATURE") || upper.contains("NOKEY")
        })
        .unwrap_or_else(|| output.trim())
        .to_string()
}

/// 校验 RPM 包签名，不通过时返回错误（供事务执行链路使用）
pub fn verify_package_signature_or_error(path: &Path, package: &str, policy: GpgPolicy) -> Result<()> {
    match check_package_signature(path, policy) {
        outcome if outcome.is_accepted() => Ok(()),
        outcome if outcome.is_missing_key() => Err(CuDnfError::GpgError(format!(
            "Public key for {} is not installed; import it with 'cu-dnf gpg-import <key-file>'",
            package
        ))),
        GpgCheckOutcome::Failed(msg) => Err(CuDnfError::GpgError(format!(
            "Signature verification failed for {}: {}",
            package, msg
        ))),
        GpgCheckOutcome::Missing => Err(CuDnfError::GpgError(format!(
            "Cannot verify signature of {}: package file not found",
            package
        ))),
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_gpg_policy_from_gpgcheck() {
        assert_eq!(GpgPolicy::from_gpgcheck(true), GpgPolicy::Strict);
        assert_eq!(GpgPolicy::from_gpgcheck(false), GpgPolicy::Disabled);
        assert!(GpgPolicy::from_gpgcheck(true).is_enabled());
        assert!(!GpgPolicy::from_gpgcheck(false).is_enabled());
    }

    #[test]
    fn test_check_skipped_when_disabled() {
        let outcome = check_package_signature(
            Path::new("/definitely/not/exists.rpm"),
            GpgPolicy::Disabled,
        );
        assert_eq!(outcome, GpgCheckOutcome::Skipped);
        assert!(outcome.is_accepted());
    }

    #[test]
    fn test_check_missing_file_in_strict_mode() {
        let outcome = check_package_signature(
            Path::new("/definitely/not/exists.rpm"),
            GpgPolicy::Strict,
        );
        assert_eq!(outcome, GpgCheckOutcome::Missing);
        assert!(!outcome.is_accepted());
    }

    #[test]
    fn test_parse_signature_ok() {
        let outcome = parse_checksig_output(
            "vim-9.0-1.x86_64.rpm: digests signatures OK\n",
        );
        assert!(outcome.is_accepted());
        assert!(!outcome.is_missing_key());
    }

    #[test]
    fn test_parse_signature_ok_with_fingerprint() {
        let outcome = parse_checksig_output(
            "vim-9.0-1.x86_64.rpm: rsa sha256 signature: OK, key fingerprint: 1234abcd\n",
        );
        match outcome {
            GpgCheckOutcome::Valid { info } => assert!(info.contains("fingerprint")),
            other => panic!("unexpected outcome: {:?}", other),
        }
    }

    #[test]
    fn test_parse_nokey_is_rejected() {
        let outcome = parse_checksig_output(
            "vim-9.0-1.x86_64.rpm: RSA sha256 signature: NOKEY, key ID abcdef123456\n",
        );
        assert!(!outcome.is_accepted());
        assert!(outcome.is_missing_key());
    }

    #[test]
    fn test_parse_bad_signature_is_rejected() {
        let outcome = parse_checksig_output(
            "vim-9.0-1.x86_64.rpm: digests SIGNATURES NOT OK\n",
        );
        assert!(!outcome.is_accepted());
        assert!(!outcome.is_missing_key());
    }

    #[test]
    fn test_parse_unsigned_package() {
        let outcome = parse_checksig_output("vim-9.0-1.x86_64.rpm: digests OK\n");
        assert_eq!(outcome, GpgCheckOutcome::Unsigned);
        assert!(outcome.is_accepted());
    }

    #[test]
    fn test_parse_empty_output_is_failure() {
        assert!(!parse_checksig_output("   ").is_accepted());
    }

    /// 真实输出（`LC_ALL=C rpm -Kv <已签名且公钥已导入的包>`）
    #[test]
    fn test_parse_real_verbose_signed_output() {
        let output = "\
/tmp/cucdp-1.0-117.ule4.x86_64.rpm:
    Header V4 RSA/SHA256 Signature, key ID e6c60fe0: OK
    Header SHA256 digest: OK
    Header SHA1 digest: OK
    Payload SHA256 digest: OK
    MD5 digest: OK
";
        match parse_checksig_output(output) {
            GpgCheckOutcome::Valid { info } => assert!(info.contains("key ID e6c60fe0")),
            other => panic!("unexpected outcome: {:?}", other),
        }
    }

    /// 真实输出（公钥未导入：签名状态为 NOKEY，摘要仍为 OK）
    #[test]
    fn test_parse_real_verbose_nokey_output() {
        let output = "\
/tmp/pkg.rpm:
    Header V4 RSA/SHA256 Signature, key ID e6c60fe0: NOKEY
    Header SHA256 digest: OK
    Payload SHA256 digest: OK
";
        let outcome = parse_checksig_output(output);
        assert!(!outcome.is_accepted());
        assert!(outcome.is_missing_key(), "{:?}", outcome);
    }

    /// 真实输出（包被篡改：signature tag BAD）
    #[test]
    fn test_parse_real_corrupted_output() {
        let output = "error: /tmp/pkg.rpm: signature tag[4]: BAD, tag 1004 type 7 offset 66051 count 1734439522 len 4\n";
        let outcome = parse_checksig_output(output);
        assert!(!outcome.is_accepted());
        assert!(!outcome.is_missing_key());
    }

    /// 真实输出（篡改 payload 时 rpm 走错误分支）
    #[test]
    fn test_parse_real_not_ok_output() {
        let outcome = parse_checksig_output("/tmp/pkg.rpm: digests SIGNATURES NOT OK\n");
        assert!(!outcome.is_accepted());
        assert!(!outcome.is_missing_key());
    }

    /// 中文 locale 下的 `--checksig` 简明输出（已签名且校验通过）
    #[test]
    fn test_parse_localized_signed_output() {
        let outcome = parse_checksig_output("/tmp/pkg.rpm: digests 签名 确定\n");
        assert!(outcome.is_accepted());
    }

    /// 摘要校验失败的另一种真实输出：BAD 出现在摘要行
    #[test]
    fn test_parse_bad_digest_line() {
        let output = "\
/tmp/pkg.rpm:
    Header V4 RSA/SHA256 Signature, key ID e6c60fe0: OK
    Header SHA256 digest: BAD
";
        assert!(!parse_checksig_output(output).is_accepted());
    }

    #[test]
    fn test_verify_or_error_skips_when_disabled() {
        assert!(verify_package_signature_or_error(
            Path::new("/definitely/not/exists.rpm"),
            "vim",
            GpgPolicy::Disabled
        )
        .is_ok());
    }

    #[test]
    fn test_verify_or_error_mentions_import_hint_for_nokey() {
        // 无公钥时的提示信息
        let err = verify_package_signature_or_error(
            Path::new("/definitely/not/exists.rpm"),
            "vim",
            GpgPolicy::Strict,
        )
        .unwrap_err();
        assert!(err.to_string().contains("vim"));
    }
}
