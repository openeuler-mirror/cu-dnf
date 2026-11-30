//! NEVRA (Name, Epoch, Version, Release, Architecture) parsing and comparison

use serde::{Deserialize, Serialize};
use std::cmp::Ordering;

/// Comparison flag for version comparison
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum CompareFlag {
    /// Less than
    Less,
    /// Greater than
    Greater,
    /// Equal to
    Equal,
    /// Less than or equal
    LessOrEqual,
    /// Greater than or equal
    GreaterOrEqual,
}

/// NEVRA identifier for RPM packages
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Hash, Default)]
pub struct Nevra {
    /// Package name
    pub name: String,
    /// Epoch number
    pub epoch: u32,
    /// Version string
    pub version: String,
    /// Release string
    pub release: String,
    /// Architecture
    pub arch: String,
}

impl Nevra {
    /// Create a new Nevra instance
    pub fn new(name: String, epoch: u32, version: String, release: String, arch: String) -> Self {
        Self {
            name,
            epoch,
            version,
            release,
            arch,
        }
    }

    /// Parse from RPM filename
    /// Format: name-version-release.arch.rpm
    /// Example: vim-9.0-1.oe2403.x86_64.rpm
    pub fn from_filename(filename: &str) -> Option<Self> {
        let filename = filename.trim_end_matches(".rpm");

        // Find the last . to get arch
        let last_dot = filename.rfind('.')?;
        let arch = filename[last_dot + 1..].to_string();

        // Find the last - before arch to separate version-release from name
        let before_arch = &filename[..last_dot];
        let last_dash = before_arch.rfind('-')?;

        let release = before_arch[last_dash + 1..].to_string();

        // Now find the - before release to get version
        let version_release = &before_arch[..last_dash];
        let last_dash2 = version_release.rfind('-')?;

        let version = version_release[last_dash2 + 1..].to_string();
        let name = version_release[..last_dash2].to_string();

        Some(Nevra {
            name,
            epoch: 0,
            version,
            release,
            arch,
        })
    }

    /// Parse from full NVRA string
    /// Format: name-epoch:version-release.arch or name-version-release.arch
    pub fn from_string(s: &str) -> Option<Self> {
        let parts: Vec<&str> = s.split('-').collect();
        if parts.len() < 3 {
            return None;
        }

        // Extract architecture (last part)
        let arch_idx = parts.len() - 1;
        let arch = parts[arch_idx].to_string();

        // Extract release (second to last)
        let release_idx = parts.len() - 2;
        let release = parts[release_idx].to_string();

        // Version may contain "-" in name
        let version_idx = parts.len() - 3;
        let version = parts[version_idx].to_string();

        // Name is the preceding parts
        let name = parts[0..version_idx].join("-");

        // Check for epoch
        let (name, epoch, version) = if let Some(colon_pos) = version.find(':') {
            let (epoch_str, ver) = version.split_at(colon_pos);
            let epoch: u32 = epoch_str.parse().ok()?;
            let name_with_epoch = format!("{}-{}", name, epoch_str);
            (name_with_epoch, epoch, ver[1..].to_string())
        } else {
            (name, 0, version)
        };

        Some(Nevra {
            name,
            epoch,
            version,
            release,
            arch,
        })
    }

    /// Compare versions (RPM version comparison: EVR = Epoch:Version-Release)
    /// Uses the RPM version comparison algorithm to correctly handle
    /// numeric segments (e.g., "123" > "3") rather than lexicographic.
    pub fn compare(&self, other: &Nevra) -> Ordering {
        // Compare epoch first
        let cmp = self.epoch.cmp(&other.epoch);
        if cmp != Ordering::Equal {
            return cmp;
        }

        // Compare version using RPM algorithm
        let cmp = rpm_vercmp(&self.version, &other.version);
        if cmp != Ordering::Equal {
            return cmp;
        }

        // Compare release using RPM algorithm
        rpm_vercmp(&self.release, &other.release)
    }

    /// Check if this NEVRA satisfies the version requirement
    pub fn satisfies(&self, other: &Nevra, flag: CompareFlag) -> bool {
        let cmp = self.compare(other);
        match flag {
            CompareFlag::Less => cmp == Ordering::Less,
            CompareFlag::Greater => cmp == Ordering::Greater,
            CompareFlag::Equal => cmp == Ordering::Equal,
            CompareFlag::LessOrEqual => cmp != Ordering::Greater,
            CompareFlag::GreaterOrEqual => cmp != Ordering::Less,
        }
    }

    /// Format for display
    pub fn to_full_string(&self) -> String {
        if self.epoch > 0 {
            format!(
                "{}-{}:{}-{}.{}",
                self.name, self.epoch, self.version, self.release, self.arch
            )
        } else {
            format!(
                "{}-{}-{}.{}",
                self.name, self.version, self.release, self.arch
            )
        }
    }

    /// Get only the name without version info
    pub fn name_only(&self) -> &str {
        self.name.split('-').next().unwrap_or(&self.name)
    }

    /// Get the package file name (without .rpm extension)
    pub fn to_filename(&self) -> String {
        format!(
            "{}-{}-{}.{}.rpm",
            self.name, self.version, self.release, self.arch
        )
    }

    /// 判断本包的 `version[-release]` 是否等于命令行给出的目标版本
    ///
    /// 用于 `dnf downgrade pkg-1.0`（只给 version，release 任意）与
    /// `dnf downgrade pkg-1.0-1.el8`（version-release 都给定）两种写法。
    pub fn matches_evr(&self, target: &str) -> bool {
        let target = target.trim();
        let (version, release) = match target.rsplit_once('-') {
            Some((v, r)) => (v, Some(r)),
            None => (target, None),
        };

        if self.version != version {
            return false;
        }
        match release {
            Some(r) => self.release == r,
            None => true,
        }
    }
}

impl std::fmt::Display for Nevra {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.to_full_string())
    }
}

/// RPM version string comparison (from librpm's rpmvercmp algorithm)
///
/// Handles:
///   - Numeric segments: "123" > "3" (not lexicographic)
///   - Alpha segments: "abc" < "abd" (lexicographic)
///   - Mixed: "1a" < "1a2" (extra segments win)
///   - Tilde: "1.0~rc1" < "1.0" (~ sorts before nothing)
///   - Caret: "1.0^" > "1.0" (^ sorts after nothing)
fn rpm_vercmp(a: &str, b: &str) -> Ordering {
    if a == b {
        return Ordering::Equal;
    }

    // Split into segments: collect only alphanumeric, '~', and '^' chars
    let segs_a = rpm_segments(a);
    let segs_b = rpm_segments(b);

    let max_len = segs_a.len().max(segs_b.len());
    for i in 0..max_len {
        let sa = segs_a.get(i);
        let sb = segs_b.get(i);

        let cmp = match (sa, sb) {
            (None, None) => return Ordering::Equal,
            (None, Some(_)) => return Ordering::Less,
            (Some(_), None) => return Ordering::Greater,
            (Some(sa), Some(sb)) => compare_rpm_seg(sa, sb),
        };
        if cmp != Ordering::Equal {
            return cmp;
        }
    }

    Ordering::Equal
}

/// An RPM version segment: either Digit, Alpha, Tilde, or Caret
#[derive(Debug, Clone, PartialEq, Eq)]
enum RpmSeg {
    Digits(String),
    Alpha(String),
    Tilde,
    Caret,
}

/// Split a version string into RPM-comparable segments
fn rpm_segments(s: &str) -> Vec<RpmSeg> {
    let mut segs: Vec<RpmSeg> = Vec::new();
    let mut current = String::new();
    let mut is_digit = None; // None = not started, Some(true) = digits, Some(false) = alpha

    for ch in s.chars() {
        let ch_kind = match ch {
            '~' => {
                // Flush current segment
                flush_segment(&mut current, &mut is_digit, &mut segs);
                segs.push(RpmSeg::Tilde);
                continue;
            }
            '^' => {
                flush_segment(&mut current, &mut is_digit, &mut segs);
                segs.push(RpmSeg::Caret);
                continue;
            }
            c if c.is_ascii_digit() => true,  // digit
            c if c.is_ascii_alphabetic() => false, // alpha
            // 其余字符（`.` `_` `-` `+` 等）是分隔符：它不属于任何段，
            // 但会结束当前段，与 rpm 的 rpmvercmp 保持一致
            _ => {
                flush_segment(&mut current, &mut is_digit, &mut segs);
                continue;
            }
        };

        match is_digit {
            None => {
                is_digit = Some(ch_kind);
                current.push(ch);
            }
            Some(kind) if kind == ch_kind => {
                current.push(ch);
            }
            Some(_) => {
                // Kind changed, flush and start new
                flush_segment(&mut current, &mut is_digit, &mut segs);
                is_digit = Some(ch_kind);
                current.push(ch);
            }
        }
    }

    flush_segment(&mut current, &mut is_digit, &mut segs);
    segs
}

fn flush_segment(current: &mut String, is_digit: &mut Option<bool>, segs: &mut Vec<RpmSeg>) {
    if current.is_empty() {
        return;
    }
    let seg = if is_digit.unwrap() {
        RpmSeg::Digits(std::mem::take(current))
    } else {
        RpmSeg::Alpha(std::mem::take(current))
    };
    segs.push(seg);
    *is_digit = None;
}

/// Compare two RPM version segments
fn compare_rpm_seg(a: &RpmSeg, b: &RpmSeg) -> Ordering {
    match (a, b) {
        (RpmSeg::Tilde, RpmSeg::Tilde) => Ordering::Equal,
        (RpmSeg::Tilde, _) => Ordering::Less,     // ~ before anything
        (_, RpmSeg::Tilde) => Ordering::Greater,

        (RpmSeg::Caret, RpmSeg::Caret) => Ordering::Equal,
        (RpmSeg::Caret, _) => Ordering::Greater,   // ^ after anything
        (_, RpmSeg::Caret) => Ordering::Less,

        (RpmSeg::Digits(da), RpmSeg::Digits(db)) => {
            // Strip leading zeros
            let da = da.trim_start_matches('0');
            let db = db.trim_start_matches('0');
            // Longer digit string = larger number (unless leading zeros)
            match da.len().cmp(&db.len()) {
                Ordering::Equal => da.cmp(db), // same length: compare lexicographically
                other => other,
            }
        }
        (RpmSeg::Alpha(aa), RpmSeg::Alpha(ab)) => aa.cmp(ab),
        (RpmSeg::Digits(_), RpmSeg::Alpha(_)) => Ordering::Less,   // digits < alpha in RPM
        (RpmSeg::Alpha(_), RpmSeg::Digits(_)) => Ordering::Greater,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_from_filename() {
        let nevra = Nevra::from_filename("vim-9.0-1.oe2403.x86_64.rpm").unwrap();
        assert_eq!(nevra.name, "vim");
        assert_eq!(nevra.version, "9.0");
        assert_eq!(nevra.release, "1.oe2403");
        assert_eq!(nevra.arch, "x86_64");
    }

    #[test]
    fn test_from_filename_no_epoch() {
        let nevra = Nevra::from_filename("bash-5.1-8.el8.x86_64.rpm").unwrap();
        assert_eq!(nevra.name, "bash");
        assert_eq!(nevra.version, "5.1");
        assert_eq!(nevra.release, "8.el8");
        assert_eq!(nevra.arch, "x86_64");
        assert_eq!(nevra.epoch, 0);
    }

    #[test]
    fn test_compare() {
        let v1 = Nevra::new(
            "pkg".to_string(),
            0,
            "2.0".to_string(),
            "1.el8".to_string(),
            "x86_64".to_string(),
        );
        let v2 = Nevra::new(
            "pkg".to_string(),
            0,
            "1.0".to_string(),
            "1.el8".to_string(),
            "x86_64".to_string(),
        );
        let v3 = Nevra::new(
            "pkg".to_string(),
            1,
            "1.0".to_string(),
            "1.el8".to_string(),
            "x86_64".to_string(),
        );

        assert!(v1.compare(&v2) == Ordering::Greater);
        assert!(v2.compare(&v1) == Ordering::Less);
        assert!(v3.compare(&v1) == Ordering::Greater);
    }

    #[test]
    fn test_satisfies() {
        let v1 = Nevra::new(
            "pkg".to_string(),
            0,
            "2.0".to_string(),
            "1.el8".to_string(),
            "x86_64".to_string(),
        );
        let v2 = Nevra::new(
            "pkg".to_string(),
            0,
            "1.0".to_string(),
            "1.el8".to_string(),
            "x86_64".to_string(),
        );

        assert!(v1.satisfies(&v2, CompareFlag::Greater));
        assert!(!v1.satisfies(&v2, CompareFlag::Less));
        assert!(v1.satisfies(&v2, CompareFlag::GreaterOrEqual));
    }

    #[test]
    fn test_to_string() {
        let nevra = Nevra::new(
            "vim".to_string(),
            0,
            "9.0".to_string(),
            "1.oe2403".to_string(),
            "x86_64".to_string(),
        );
        assert_eq!(nevra.to_string(), "vim-9.0-1.oe2403.x86_64");

        let nevra_with_epoch = Nevra::new(
            "vim".to_string(),
            1,
            "9.0".to_string(),
            "1.oe2403".to_string(),
            "x86_64".to_string(),
        );
        assert_eq!(nevra_with_epoch.to_string(), "vim-1:9.0-1.oe2403.x86_64");
    }

    #[test]
    fn test_name_only() {
        let nevra = Nevra::new(
            "bash".to_string(),
            0,
            "5.1".to_string(),
            "8.el8".to_string(),
            "x86_64".to_string(),
        );
        assert_eq!(nevra.name_only(), "bash");

        // Test with name containing hyphen
        let nevra_hyphen = Nevra::new(
            "python3-libs".to_string(),
            0,
            "3.11".to_string(),
            "1.el8".to_string(),
            "x86_64".to_string(),
        );
        assert_eq!(nevra_hyphen.name_only(), "python3");
    }

    #[test]
    fn test_rpm_vercmp_numeric() {
        // Numeric segments: "123" > "3"
        let v1 = Nevra::new("p".into(), 0, "1.0.123".into(), "1".into(), "x86_64".into());
        let v2 = Nevra::new("p".into(), 0, "1.0.3".into(), "1".into(), "x86_64".into());
        assert_eq!(v1.compare(&v2), Ordering::Greater);
        assert_eq!(v2.compare(&v1), Ordering::Less);
    }

    #[test]
    fn test_rpm_vercmp_alpha() {
        // "1.ule4" > "1.oe2403sp1" (u > o)
        let v1 = Nevra::new("p".into(), 0, "2.38".into(), "47.ule4".into(), "x86_64".into());
        let v2 = Nevra::new("p".into(), 0, "2.38".into(), "47.oe2403sp1".into(), "x86_64".into());
        assert_eq!(v1.compare(&v2), Ordering::Greater);
    }

    #[test]
    fn test_rpm_vercmp_separators_end_a_segment() {
        // "9.4" 必须比 "8.24" 大；分隔符不能把 "9.4" 合并成 "94"
        let v1 = Nevra::new("p".into(), 0, "9.4".into(), "1".into(), "x86_64".into());
        let v2 = Nevra::new("p".into(), 0, "8.24".into(), "1".into(), "x86_64".into());
        assert_eq!(v1.compare(&v2), Ordering::Greater);

        // rpm 语义：分隔符被忽略，"1.a" 与 "1a" 相等
        let v3 = Nevra::new("p".into(), 0, "1.a".into(), "1".into(), "x86_64".into());
        let v4 = Nevra::new("p".into(), 0, "1a".into(), "1".into(), "x86_64".into());
        assert_eq!(v3.compare(&v4), Ordering::Equal);
    }

    #[test]
    fn test_rpm_vercmp_release_numeric() {
        // "3.ule4" vs "123.ule4" - numeric comparison of release
        let v1 = Nevra::new("p".into(), 0, "1.0".into(), "123.ule4".into(), "x86_64".into());
        let v2 = Nevra::new("p".into(), 0, "1.0".into(), "3.ule4".into(), "x86_64".into());
        assert_eq!(v1.compare(&v2), Ordering::Greater);
    }

    #[test]
    fn test_rpm_vercmp_equal() {
        let v1 = Nevra::new("p".into(), 0, "1.0".into(), "1".into(), "x86_64".into());
        let v2 = Nevra::new("p".into(), 0, "1.0".into(), "1".into(), "x86_64".into());
        assert_eq!(v1.compare(&v2), Ordering::Equal);
    }
}
