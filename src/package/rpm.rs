//! RPM package handling - represents and processes RPM packages

use crate::package::dependency::Dependency;
use crate::package::nevra::Nevra;
use serde::{Deserialize, Serialize};

/// Package size information
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct PackageSize {
    /// Compressed package size (download size)
    pub package: u64,
    /// Uncompressed archive size (installed size)
    pub archive: u64,
    /// Installed size (after installation)
    pub installed: u64,
}

impl PackageSize {
    /// Create new PackageSize
    pub fn new(package: u64, archive: u64, installed: u64) -> Self {
        Self {
            package,
            archive,
            installed,
        }
    }

    /// Format size for display (human readable)
    pub fn format_size(size: u64) -> String {
        const KB: u64 = 1024;
        const MB: u64 = KB * 1024;
        const GB: u64 = MB * 1024;

        if size >= GB {
            format!("{:.2} GB", size as f64 / GB as f64)
        } else if size >= MB {
            format!("{:.2} MB", size as f64 / MB as f64)
        } else if size >= KB {
            format!("{:.2} KB", size as f64 / KB as f64)
        } else {
            format!("{} B", size)
        }
    }

    /// Get formatted package size
    pub fn formatted_package(&self) -> String {
        Self::format_size(self.package)
    }

    /// Get formatted installed size
    pub fn formatted_installed(&self) -> String {
        Self::format_size(self.installed)
    }
}

/// RPM package representation
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RpmPackage {
    /// NEVRA identifier
    pub nevra: Nevra,
    /// Package summary
    pub summary: String,
    /// Package description
    pub description: String,
    /// Package URL
    pub url: String,
    /// License information
    pub license: String,
    /// Vendor name
    pub vendor: String,
    /// Package group
    pub group: String,
    /// Package size information
    pub size: PackageSize,
    /// Source RPM name
    pub source_rpm: Option<String>,
    /// Build host
    pub build_host: Option<String>,
    /// Package location path (relative to repository)
    pub location: String,
    /// Checksum
    pub checksum: String,
    /// Whether the package is installed
    pub is_installed: bool,
    /// Repository ID where this package belongs
    pub repo_id: String,
    /// Files provided by this package
    pub provides: Vec<Dependency>,
    /// Files required by this package
    pub requires: Vec<Dependency>,
    /// Packages that conflict with this package
    pub conflicts: Vec<Dependency>,
    /// Packages that are obsoleted by this package
    pub obsoletes: Vec<Dependency>,
    /// Files contained in the package
    pub files: Vec<String>,
}

impl RpmPackage {
    /// Create a new RPM package
    pub fn new(name: String, version: String, release: String, arch: String) -> Self {
        Self {
            nevra: Nevra::new(name, 0, version, release, arch),
            summary: String::new(),
            description: String::new(),
            url: String::new(),
            license: String::new(),
            vendor: String::new(),
            group: String::new(),
            size: PackageSize::default(),
            source_rpm: None,
            build_host: None,
            location: String::new(),
            checksum: String::new(),
            is_installed: false,
            repo_id: String::new(),
            provides: Vec::new(),
            requires: Vec::new(),
            conflicts: Vec::new(),
            obsoletes: Vec::new(),
            files: Vec::new(),
        }
    }

    /// Get the package name
    pub fn name(&self) -> &str {
        &self.nevra.name
    }

    /// Get the package version string
    pub fn version_string(&self) -> String {
        format!("{}-{}", self.nevra.version, self.nevra.release)
    }

    /// Get the full package NEVRA string
    pub fn full_name(&self) -> String {
        self.nevra.to_string()
    }

    /// Get the package file name
    pub fn filename(&self) -> String {
        self.nevra.to_filename()
    }

    /// Check if package provides a capability
    pub fn provides_capability(&self, capability: &str) -> bool {
        self.provides.iter().any(|p| p.name == capability)
    }

    /// Check if package requires a capability
    pub fn requires_capability(&self, capability: &str) -> bool {
        self.requires.iter().any(|r| r.name == capability)
    }

    /// Check if package conflicts with another
    pub fn conflicts_with(&self, other: &str) -> bool {
        self.conflicts.iter().any(|c| c.name == other)
    }

    /// Check if package obsoletes another
    pub fn obsoletes(&self, other: &str) -> bool {
        self.obsoletes.iter().any(|o| o.name == other)
    }

    /// Get formatted size info for display
    pub fn size_info(&self) -> String {
        format!(
            "{}:{}",
            self.size.formatted_package(),
            self.size.formatted_installed()
        )
    }
}

impl Default for RpmPackage {
    fn default() -> Self {
        Self::new(String::new(), String::new(), String::new(), String::new())
    }
}

impl std::fmt::Display for RpmPackage {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "{} ({})",
            self.full_name(),
            self.size.formatted_package()
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_package_creation() {
        let pkg = RpmPackage::new(
            "vim".to_string(),
            "9.0".to_string(),
            "1.oe2403".to_string(),
            "x86_64".to_string(),
        );

        assert_eq!(pkg.name(), "vim");
        assert_eq!(pkg.version_string(), "9.0-1.oe2403");
        assert_eq!(pkg.full_name(), "vim-9.0-1.oe2403.x86_64");
    }

    #[test]
    fn test_package_size_format() {
        let size = PackageSize::new(1024, 2048, 4096);
        assert_eq!(size.formatted_package(), "1.00 KB");
        assert_eq!(size.formatted_installed(), "4.00 KB");

        let size_mb = PackageSize::new(1024 * 1024, 2 * 1024 * 1024, 4 * 1024 * 1024);
        assert_eq!(size_mb.formatted_package(), "1.00 MB");
    }

    #[test]
    fn test_provides_capability() {
        let mut pkg = RpmPackage::new(
            "vim".to_string(),
            "9.0".to_string(),
            "1.oe2403".to_string(),
            "x86_64".to_string(),
        );
        pkg.provides.push(Dependency::new("vim".to_string()));
        pkg.provides.push(Dependency::new("vim-core".to_string()));

        assert!(pkg.provides_capability("vim"));
        assert!(pkg.provides_capability("vim-core"));
        assert!(!pkg.provides_capability("emacs"));
    }

    #[test]
    fn test_requires_capability() {
        let mut pkg = RpmPackage::new(
            "bash".to_string(),
            "5.1".to_string(),
            "8.el8".to_string(),
            "x86_64".to_string(),
        );
        pkg.requires.push(Dependency::new("libc.so.6".to_string()));
        pkg.requires
            .push(Dependency::new("rtld(GNU_HASH)".to_string()));

        assert!(pkg.requires_capability("libc.so.6"));
        assert!(!pkg.requires_capability("nonexistent"));
    }
}
