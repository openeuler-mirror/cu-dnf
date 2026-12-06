//! Environment group management
//!
//! This module provides functionality for managing environment groups,
//! which are collections of package groups that together form a system environment.

use crate::group::comps::EnvironmentGroup;

/// Environment group manager
pub struct EnvGroupManager;

impl EnvGroupManager {
    /// Create a new environment group manager
    pub fn new() -> Self {
        Self
    }

    /// Get all required groups for an environment
    pub fn get_required_groups(env: &EnvironmentGroup) -> Vec<String> {
        env.groups.iter().cloned().collect()
    }

    /// Get all optional groups for an environment
    pub fn get_optional_groups(env: &EnvironmentGroup) -> Vec<String> {
        env.optional_groups.iter().cloned().collect()
    }

    /// Get all groups (required + optional) for an environment
    pub fn get_all_groups(env: &EnvironmentGroup) -> Vec<String> {
        let mut all = env.groups.clone();
        all.extend(env.optional_groups.clone());
        all
    }

    /// Check if environment can be installed (all required groups available)
    pub fn can_install(
        env: &EnvironmentGroup,
        available_groups: &[String],
    ) -> crate::error::Result<(Vec<String>, Vec<String>)> {
        let available_set: std::collections::HashSet<_> = available_groups.iter().collect();

        let mut available_required = Vec::new();
        let mut missing_required = Vec::new();

        for group in &env.groups {
            if available_set.contains(group) {
                available_required.push(group.clone());
            } else {
                missing_required.push(group.clone());
            }
        }

        if !missing_required.is_empty() {
            return Err(crate::error::CuDnfError::GroupError(format!(
                "Missing required groups: {:?}",
                missing_required
            )));
        }

        let available_optional: Vec<String> = env
            .optional_groups
            .iter()
            .filter(|g| available_set.contains(g))
            .cloned()
            .collect();

        Ok((available_required, available_optional))
    }
}

impl Default for EnvGroupManager {
    fn default() -> Self {
        Self::new()
    }
}

/// Environment installation result
#[derive(Debug, Clone)]
pub struct EnvInstallResult {
    /// Environment ID
    pub env_id: String,
    /// Successfully installed groups
    pub installed_groups: Vec<String>,
    /// Groups that failed to install
    pub failed_groups: Vec<String>,
    /// Optional groups included
    pub optional_included: bool,
}

impl EnvInstallResult {
    /// Create a new result
    pub fn new(env_id: String) -> Self {
        Self {
            env_id,
            installed_groups: Vec::new(),
            failed_groups: Vec::new(),
            optional_included: false,
        }
    }

    /// Check if installation was successful
    pub fn is_success(&self) -> bool {
        self.failed_groups.is_empty()
    }

    /// Get total groups installed
    pub fn total_installed(&self) -> usize {
        self.installed_groups.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_env_group_manager_new() {
        let manager = EnvGroupManager::new();
        // Basic test that manager can be created
        let _ = std::mem::size_of::<EnvGroupManager>();
    }

    #[test]
    fn test_env_install_result() {
        let result = EnvInstallResult::new("test-env".to_string());
        assert!(result.is_success());
        assert_eq!(result.total_installed(), 0);
    }
}
