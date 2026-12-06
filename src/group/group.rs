//! Group management implementation
//!
//! This module provides the group manager for handling package groups,
//! including listing, installing, and removing groups.

use std::path::Path;

use crate::error::{CuDnfError, Result};
use crate::group::comps::{Comps, CompsParser, GroupPackage, PackageGroup};

/// Group manager for handling package groups
pub struct GroupManager {
    /// Loaded comps data
    comps: Comps,
    /// Installed group IDs
    installed_groups: Vec<String>,
}

impl GroupManager {
    /// Create a new group manager
    pub fn new() -> Self {
        Self {
            comps: Comps::new(),
            installed_groups: Vec::new(),
        }
    }

    /// Load comps from repository URL
    pub fn load_from_url(&mut self, base_url: &str) -> Result<()> {
        // Try to load comps.xml from the repository
        let comps_path = "repodata/comps.xml";
        let comps_url = format!("{}/{}", base_url, comps_path);

        tracing::debug!("Loading comps from: {}", comps_url);

        // For now, just create empty comps - actual loading would be done
        // through repo module when repository is properly integrated
        self.comps = Comps::new();

        Ok(())
    }

    /// Load comps from file
    pub fn load_from_file<P: AsRef<Path>>(&mut self, path: P) -> Result<()> {
        let content = std::fs::read(path)?;
        self.comps = CompsParser::parse(&content)?;
        Ok(())
    }

    /// Load comps from raw content
    pub fn load_from_content(&mut self, content: &[u8]) -> Result<()> {
        self.comps = CompsParser::parse(content)?;
        Ok(())
    }

    /// Set comps data directly
    pub fn set_comps(&mut self, comps: Comps) {
        self.comps = comps;
    }

    /// List all available groups
    pub fn list_groups(&self, include_hidden: bool) -> Vec<&PackageGroup> {
        if include_hidden {
            self.comps.groups.iter().collect()
        } else {
            self.comps.visible_groups()
        }
    }

    /// Get group by ID
    pub fn get_group(&self, id: &str) -> Option<&PackageGroup> {
        self.comps.get_group(id)
    }

    /// Get group by name
    pub fn get_group_by_name(&self, name: &str) -> Option<&PackageGroup> {
        self.comps
            .groups
            .iter()
            .find(|g| g.name == name || g.id == name)
    }

    /// Check if group is installed
    pub fn is_group_installed(&self, id: &str) -> bool {
        self.installed_groups.iter().any(|g| g == id)
    }

    /// Get installed groups
    pub fn installed_groups(&self) -> Vec<&PackageGroup> {
        self.installed_groups
            .iter()
            .filter_map(|id| self.comps.get_group(id))
            .collect()
    }

    /// List available environments
    pub fn list_environments(
        &self,
        include_hidden: bool,
    ) -> Vec<&crate::group::comps::EnvironmentGroup> {
        if include_hidden {
            self.comps.environments.iter().collect()
        } else {
            self.comps.visible_environments()
        }
    }

    /// Get environment by ID
    pub fn get_environment(&self, id: &str) -> Option<&crate::group::comps::EnvironmentGroup> {
        self.comps.get_environment(id)
    }

    /// Get packages to install for a group
    pub fn get_group_packages(
        &self,
        group_id: &str,
        include_optional: bool,
    ) -> Result<Vec<String>> {
        let group = self
            .comps
            .get_group(group_id)
            .ok_or_else(|| CuDnfError::GroupError(format!("Group not found: {}", group_id)))?;

        let packages: Vec<String> = group
            .packages
            .iter()
            .filter(|p| include_optional || (!p.optional))
            .map(|p| p.name.clone())
            .collect();

        Ok(packages)
    }

    /// Get default packages for a group (excludes optional)
    pub fn get_default_packages(&self, group_id: &str) -> Result<Vec<String>> {
        let group = self
            .comps
            .get_group(group_id)
            .ok_or_else(|| CuDnfError::GroupError(format!("Group not found: {}", group_id)))?;

        let packages: Vec<String> = group
            .default_packages()
            .iter()
            .map(|p| p.name.clone())
            .collect();

        Ok(packages)
    }

    /// Get all packages for a group (including optional)
    pub fn get_all_packages(&self, group_id: &str) -> Result<Vec<String>> {
        let group = self
            .comps
            .get_group(group_id)
            .ok_or_else(|| CuDnfError::GroupError(format!("Group not found: {}", group_id)))?;

        let packages: Vec<String> = group
            .all_packages()
            .iter()
            .map(|p| p.name.clone())
            .collect();

        Ok(packages)
    }

    /// Mark group as installed
    pub fn mark_installed(&mut self, group_id: &str) {
        if !self.installed_groups.contains(&group_id.to_string()) {
            self.installed_groups.push(group_id.to_string());
        }
    }

    /// Mark group as removed
    pub fn mark_removed(&mut self, group_id: &str) {
        self.installed_groups.retain(|g| g != group_id);
    }

    /// Get group info for display
    pub fn get_group_info(&self, group_id: &str) -> Result<GroupInfo> {
        let group = self
            .comps
            .get_group(group_id)
            .ok_or_else(|| CuDnfError::GroupError(format!("Group not found: {}", group_id)))?;

        let is_installed = self.is_group_installed(group_id);

        let default_count = group.default_packages().len();
        let optional_count = group.optional_packages().len();
        let total_count = group.packages.len();

        Ok(GroupInfo {
            id: group.id.clone(),
            name: group.name.clone(),
            description: group.description.clone(),
            summary: group.summary.clone(),
            default_packages: default_count,
            optional_packages: optional_count,
            total_packages: total_count,
            installed: is_installed,
        })
    }
}

impl Default for GroupManager {
    fn default() -> Self {
        Self::new()
    }
}

/// Group information for display
#[derive(Debug, Clone)]
pub struct GroupInfo {
    /// Group ID
    pub id: String,
    /// Group name
    pub name: String,
    /// Group description
    pub description: String,
    /// Group summary
    pub summary: String,
    /// Number of default packages
    pub default_packages: usize,
    /// Number of optional packages
    pub optional_packages: usize,
    /// Total number of packages
    pub total_packages: usize,
    /// Whether the group is installed
    pub installed: bool,
}

impl std::fmt::Display for GroupInfo {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        writeln!(f, "Group: {}", self.name)?;
        writeln!(f, "Group-Id: {}", self.id)?;
        writeln!(f, "Description: {}", self.description)?;
        writeln!(f, "Default Packages: {}", self.default_packages)?;
        writeln!(f, "Optional Packages: {}", self.optional_packages)?;
        writeln!(f, "Total Packages: {}", self.total_packages)?;
        writeln!(
            f,
            "Installed: {}",
            if self.installed { "Yes" } else { "No" }
        )?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_group_manager_new() {
        let manager = GroupManager::new();
        assert!(manager.list_groups(false).is_empty());
    }

    #[test]
    fn test_get_group_not_found() {
        let manager = GroupManager::new();
        assert!(manager.get_group("nonexistent").is_none());
    }

    #[test]
    fn test_mark_installed() {
        let mut manager = GroupManager::new();
        manager.mark_installed("test-group");
        assert!(manager.is_group_installed("test-group"));
    }

    #[test]
    fn test_mark_removed() {
        let mut manager = GroupManager::new();
        manager.mark_installed("test-group");
        manager.mark_removed("test-group");
        assert!(!manager.is_group_installed("test-group"));
    }
}
