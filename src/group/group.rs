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
        todo!()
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
        todo!()
    }
}


