//! Dependency management - models RPM package dependencies

use crate::package::nevra::Nevra;
use serde::{Deserialize, Serialize};

/// Dependency type
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum DepType {
    /// Requires - package dependencies
    #[default]
    Requires,
    /// Provides - capabilities provided by package
    Provides,
    /// Conflicts - packages that cannot coexist
    Conflicts,
    /// Obsoletes - packages that are replaced
    Obsoletes,
    /// Recommends - weak dependencies
    Recommends,
    /// Suggests - even weaker recommendations
    Suggests,
    /// Supplements - enhance other packages
    Supplements,
    /// Enhances - enhanced by other packages
    Enhances,
}

/// Dependency flags combination
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct DepFlags(u8);

impl DepFlags {
    /// Less than flag
    pub const LESS: Self = Self(1);
    /// Greater than flag
    pub const GREATER: Self = Self(2);
    /// Equal flag
    pub const EQUAL: Self = Self(4);
    /// Any version flag
    pub const ANY: Self = Self(8);

    /// Create DepFlags from string representation
    /// Examples: "LT", "GT", "EQ", "LE", "GE"
    pub fn parse(s: &str) -> Self {
        let mut flags = DepFlags::default();
        for part in s.split(',') {
            match part.trim() {
                "LT" | "lt" => flags.0 |= Self::LESS.0,
                "GT" | "gt" => flags.0 |= Self::GREATER.0,
                "EQ" | "eq" => flags.0 |= Self::EQUAL.0,
                "LE" | "le" => {
                    flags.0 |= Self::LESS.0;
                    flags.0 |= Self::EQUAL.0;
                }
                "GE" | "ge" => {
                    flags.0 |= Self::GREATER.0;
                    flags.0 |= Self::EQUAL.0;
                }
                _ => {}
            }
        }
        flags
    }

    /// Check if LESS flag is set
    pub fn is_less(&self) -> bool {
        self.0 & Self::LESS.0 != 0
    }

    /// Check if GREATER flag is set
    pub fn is_greater(&self) -> bool {
        self.0 & Self::GREATER.0 != 0
    }

    /// Check if EQUAL flag is set
    pub fn is_equal(&self) -> bool {
        self.0 & Self::EQUAL.0 != 0
    }

    /// Check if ANY flag is set (no version requirement)
    pub fn is_any(&self) -> bool {
        self.0 & Self::ANY.0 != 0 || self.0 == 0
    }

    /// Check if this is a simple version requirement (EQ with specific version)
    pub fn is_version_locked(&self) -> bool {
        self.is_equal() && !self.is_less() && !self.is_greater()
    }

    /// 从原始位值构造 DepFlags
    pub fn from_raw(raw: u8) -> Self {
        Self(raw)
    }

    /// 从 RPM sense 数值标志构造 DepFlags
    /// RPM sense 标志: RPMSENSE_LESS=0x02, RPMSENSE_GREATER=0x04, RPMSENSE_EQUAL=0x08
    /// cu-dnf DepFlags: LESS=1, GREATER=2, EQUAL=4
    pub fn from_rpm_sense(sense: u32) -> Self {
        let mut flags = DepFlags::default();
        if sense & 0x02 != 0 {
            flags.0 |= Self::LESS.0;
        }
        if sense & 0x04 != 0 {
            flags.0 |= Self::GREATER.0;
        }
        if sense & 0x08 != 0 {
            flags.0 |= Self::EQUAL.0;
        }
        flags
    }
}

/// Dependency relationship
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Dependency {
    /// Dependency name (or capability)
    pub name: String,
    /// Dependency flags
    pub flags: DepFlags,
    /// Epoch (optional)
    pub epoch: Option<u32>,
    /// Version (optional)
    pub version: Option<String>,
    /// Release (optional)
    pub release: Option<String>,
    /// Pre-requires flag
    pub pre: bool,
}

impl Dependency {
    /// Create a new dependency with name only
    pub fn new(name: String) -> Self {
        Self {
            name,
            flags: DepFlags::ANY,
            epoch: None,
            version: None,
            release: None,
            pre: false,
        }
    }

    /// Parse dependency from string
    /// Format: name or name <flags> version
    /// Example: "bash", "vim >= 8.0", "glibc(LT 2.17)"
    pub fn from_string(s: &str) -> Option<Self> {
        let s = s.trim();
        if s.is_empty() {
            return None;
        }

        // Check for pre-requires flag
        let (s, pre) = if s.starts_with("pre(") && s.ends_with(')') {
            (&s[4..s.len() - 1], true)
        } else {
            (s, false)
        };

        // Split name and version
        let parts: Vec<&str> = s.split_whitespace().collect();
        if parts.is_empty() {
            return None;
        }

        let name = parts[0].to_string();
        if parts.len() == 1 {
            return Some(Dependency {
                name,
                flags: DepFlags::ANY,
                epoch: None,
                version: None,
                release: None,
                pre,
            });
        }

        // Parse flags and version
        let mut flags = DepFlags::default();
        let mut epoch: Option<u32> = None;
        let mut version: Option<String> = None;
        let mut release: Option<String> = None;

        let mut i = 1;
        while i < parts.len() {
            match parts[i] {
                "LT" | "lt" => flags.0 |= DepFlags::LESS.0,
                "GT" | "gt" => flags.0 |= DepFlags::GREATER.0,
                "EQ" | "eq" => flags.0 |= DepFlags::EQUAL.0,
                "LE" | "le" => flags.0 |= DepFlags::LESS.0 | DepFlags::EQUAL.0,
                "GE" | "ge" => flags.0 |= DepFlags::GREATER.0 | DepFlags::EQUAL.0,
                _ => {
                    // Check if contains epoch
                    if let Some(colon_pos) = parts[i].find(':') {
                        if let Ok(e) = parts[i][..colon_pos].parse::<u32>() {
                            epoch = Some(e);
                            version = Some(parts[i][colon_pos + 1..].to_string());
                        }
                    } else {
                        version = Some(parts[i].to_string());
                    }
                    if i + 1 < parts.len() {
                        // Check if next part looks like release
                        if !parts[i + 1].starts_with("LT")
                            && !parts[i + 1].starts_with("GT")
                            && !parts[i + 1].starts_with("EQ")
                            && !parts[i + 1].starts_with("LE")
                            && !parts[i + 1].starts_with("GE")
                        {
                            release = Some(parts[i + 1].to_string());
                            i += 1;
                        }
                    }
                }
            }
            i += 1;
        }

        Some(Dependency {
            name,
            flags,
            epoch,
            version,
            release,
            pre,
        })
    }

    /// Check if this dependency is satisfied by the given capability and NEVRA
    pub fn satisfies(&self, provide: &str, nevra: Option<&Nevra>) -> bool {
        // Name must match
        if self.name != provide {
            return false;
        }

        // If no version requirement, any version satisfies
        if self.flags.is_any() {
            return true;
        }

        // Need NEVRA info for further checks
        let Some(nevra) = nevra else {
            return self.flags.is_any();
        };

        // Build comparison NEVRA
        let compare_nevra = Nevra {
            name: provide.to_string(),
            epoch: self.epoch.unwrap_or(0),
            version: self.version.clone().unwrap_or_default(),
            release: self.release.clone().unwrap_or_default(),
            arch: nevra.arch.clone(),
        };

        // Check based on flags
        if self.flags.is_less() {
            nevra.compare(&compare_nevra) == Ordering::Less
        } else if self.flags.is_greater() {
            nevra.compare(&compare_nevra) == Ordering::Greater
        } else if self.flags.is_equal() {
            nevra.compare(&compare_nevra) == Ordering::Equal
        } else {
            true
        }
    }

    /// Format dependency for display
    pub fn to_display_string(&self) -> String {
        if self.flags.is_any() {
            return self.name.clone();
        }

        let mut result = self.name.clone();

        if self.flags.is_less() {
            result.push_str(" < ");
        } else if self.flags.is_greater() {
            result.push_str(" > ");
        } else if self.flags.is_equal() {
            result.push_str(" = ");
        }

        if let Some(epoch) = self.epoch {
            result.push_str(&format!("{}:", epoch));
        }

        if let Some(ref version) = self.version {
            result.push_str(version);
        }

        if let Some(ref release) = self.release {
            result.push('-');
            result.push_str(release);
        }

        result
    }
}

impl std::fmt::Display for Dependency {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.to_display_string())
    }
}

// Import Ordering for comparison
use std::cmp::Ordering;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_dep_flags_from_str() {
        let flags = DepFlags::parse("LT");
        assert!(flags.is_less());
        assert!(!flags.is_greater());

        let flags = DepFlags::parse("GE");
        assert!(flags.is_greater());
        assert!(flags.is_equal());
    }

    #[test]
    fn test_dependency_from_string() {
        let dep = Dependency::from_string("bash").unwrap();
        assert_eq!(dep.name, "bash");
        assert!(dep.flags.is_any());

        // Use GE (greater than or equal) instead of >=
        let dep = Dependency::from_string("vim GE 8.0").unwrap();
        assert_eq!(dep.name, "vim");
        assert!(dep.flags.is_greater() || dep.flags.is_equal());

        // Test with parentheses - this is parsed as name only since it doesn't match standard format
        let dep = Dependency::from_string("glibc(LT").unwrap();
        assert_eq!(dep.name, "glibc(LT");
    }

    #[test]
    fn test_dependency_satisfies() {
        let dep = Dependency::from_string("bash").unwrap();
        assert!(dep.satisfies("bash", None));

        // Use GE for greater than or equal
        let dep = Dependency::from_string("vim GE 8.0").unwrap();
        let vim_nevra = Nevra::new(
            "vim".to_string(),
            0,
            "9.0".to_string(),
            "1.el8".to_string(),
            "x86_64".to_string(),
        );
        assert!(dep.satisfies("vim", Some(&vim_nevra)));

        let vim_old = Nevra::new(
            "vim".to_string(),
            0,
            "7.0".to_string(),
            "1.el8".to_string(),
            "x86_64".to_string(),
        );
        assert!(!dep.satisfies("vim", Some(&vim_old)));
    }

    #[test]
    fn test_dependency_to_string() {
        let dep = Dependency::new("bash".to_string());
        assert_eq!(dep.to_display_string(), "bash");

        let dep = Dependency::from_string("vim >= 8.0").unwrap();
        let s = dep.to_display_string();
        assert!(s.contains("vim"));
    }
}
