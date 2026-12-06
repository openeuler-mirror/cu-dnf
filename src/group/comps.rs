//! Comps.xml parser for package groups
//!
//! This module provides parsing functionality for comps.xml files,
//! which define package groups, environment groups, and language groups.

use quick_xml::events::Event;
use quick_xml::Reader;
use std::collections::HashMap;
use std::fmt;
use std::io::Cursor;

use crate::error::{CuDnfError, Result};

/// Comps.xml parser
pub struct CompsParser;

impl CompsParser {
    /// Parse comps.xml content
    pub fn parse(content: &[u8]) -> Result<Comps> {
        let mut parser = CompsParserInner::new();
        parser.parse(content)
    }
}

/// Internal parser with state
struct CompsParserInner {
    /// Package groups
    groups: HashMap<String, PackageGroup>,
    /// Environment groups
    environments: HashMap<String, EnvironmentGroup>,
    /// Language groups
    languages: HashMap<String, LanguageGroup>,
    /// Current parsing context
    current_group: Option<PackageGroupBuilder>,
    current_env: Option<EnvironmentGroupBuilder>,
    current_lang: Option<LanguageGroupBuilder>,
    current_text: String,
    in_package: bool,
    in_group_package: bool,
}

impl CompsParserInner {
    fn new() -> Self {
        Self {
            groups: HashMap::new(),
            environments: HashMap::new(),
            languages: HashMap::new(),
            current_group: None,
            current_env: None,
            current_lang: None,
            current_text: String::new(),
            in_package: false,
            in_group_package: false,
        }
    }

    fn parse(&mut self, content: &[u8]) -> Result<Comps> {
        let mut reader = Reader::from_reader(Cursor::new(content));
        reader.config_mut().trim_text(true);

        let mut buf = Vec::new();
        let mut current_element = String::new();

        loop {
            match reader.read_event_into(&mut buf) {
                Ok(Event::Start(e)) => {
                    current_element = String::from_utf8_lossy(e.name().as_ref()).to_string();

                    match current_element.as_str() {
                        "group" => {
                            self.current_group = Some(PackageGroupBuilder::default());
                        }
                        "environment" => {
                            self.current_env = Some(EnvironmentGroupBuilder::default());
                        }
                        "langpack" => {
                            self.current_lang = Some(LanguageGroupBuilder::default());
                        }
                        "packagereq" => {
                            self.in_group_package = true;
                        }
                        "packagelist" => {
                            // packagelist is a container, nothing to do
                        }
                        "requires" | "optional" | "default" | "conditional" => {
                            // These are group package types
                        }
                        "uservisible" | "uservisible" | "display_order" | "desc" | "name"
                        | "id" | "summary" => {
                            // Text content elements
                        }
                        _ => {}
                    }
                }
                Ok(Event::Text(e)) => {
                    self.current_text = e.unescape().unwrap_or_default().to_string();
                }
                Ok(Event::End(e)) => {
                    let tag_name = String::from_utf8_lossy(e.name().as_ref()).to_string();

                    match tag_name.as_str() {
                        "group" => {
                            if let Some(builder) = self.current_group.take() {
                                if let Some(group) = builder.build() {
                                    self.groups.insert(group.id.clone(), group);
                                }
                            }
                        }
                        "environment" => {
                            if let Some(builder) = self.current_env.take() {
                                if let Some(env) = builder.build() {
                                    self.environments.insert(env.id.clone(), env);
                                }
                            }
                        }
                        "langpack" => {
                            if let Some(builder) = self.current_lang.take() {
                                if let Some(lang) = builder.build() {
                                    self.languages.insert(lang.id.clone(), lang);
                                }
                            }
                        }
                        "packagereq" => {
                            self.in_group_package = false;
                            // Add package to current group if we have one
                            if let Some(ref mut group) = self.current_group {
                                let pkg = GroupPackage::new(self.current_text.clone());
                                // Default to true unless explicitly marked optional
                                group.packages.push(pkg);
                            }
                        }
                        "id" => {
                            if let Some(ref mut group) = self.current_group {
                                group.id = self.current_text.clone();
                            } else if let Some(ref mut env) = self.current_env {
                                env.id = self.current_text.clone();
                            } else if let Some(ref mut lang) = self.current_lang {
                                lang.id = self.current_text.clone();
                            }
                        }
                        "name" => {
                            if let Some(ref mut group) = self.current_group {
                                group.name = self.current_text.clone();
                            } else if let Some(ref mut env) = self.current_env {
                                env.name = self.current_text.clone();
                            } else if let Some(ref mut lang) = self.current_lang {
                                lang.name = self.current_text.clone();
                            }
                        }
                        "summary" => {
                            if let Some(ref mut group) = self.current_group {
                                group.summary = self.current_text.clone();
                            }
                        }
                        "description" | "desc" => {
                            if let Some(ref mut group) = self.current_group {
                                group.description = self.current_text.clone();
                            }
                        }
                        "uservisible" => {
                            if let Some(ref mut group) = self.current_group {
                                group.visible = self.current_text.trim().to_lowercase() == "true";
                            } else if let Some(ref mut env) = self.current_env {
                                env.visible = self.current_text.trim().to_lowercase() == "true";
                            }
                        }
                        "default" => {
                            // Group-level default marker (not inside packagereq)
                            if !self.in_group_package {
                                if let Some(ref mut group) = self.current_group {
                                    group.default = self.current_text.trim().to_lowercase() == "true";
                                }
                            }
                            // Otherwise: package type attribute handled in Empty handler
                        }
                        "requires" | "optional" => {
                            // These mark package types, handled via attributes
                        }
                        _ => {}
                    }

                    self.current_text.clear();
                }
                Ok(Event::Empty(e)) => {
                    let tag_name = String::from_utf8_lossy(e.name().as_ref()).to_string();

                    if tag_name == "packagereq" {
                        // Handle self-closing packagereq tags
                        let mut pkg_name = String::new();
                        let mut is_optional = false;
                        let mut is_default = true;

                        for attr in e.attributes().filter_map(|a| a.ok()) {
                            let key = String::from_utf8_lossy(attr.key.as_ref()).to_string();
                            let value = String::from_utf8_lossy(&attr.value).to_string();

                            match key.as_str() {
                                "name" => pkg_name = value,
                                "type" => {
                                    is_optional = value == "optional";
                                    is_default = value == "default";
                                }
                                _ => {}
                            }
                        }

                        if !pkg_name.is_empty() {
                            if let Some(ref mut group) = self.current_group {
                                let mut pkg = GroupPackage::new(pkg_name);
                                pkg.optional = is_optional;
                                pkg.default = is_default;
                                pkg.mandatory = !is_optional && !is_default;
                                group.packages.push(pkg);
                            }
                        }
                    }
                }
                Ok(Event::Eof) => break,
                Err(e) => return Err(CuDnfError::RepoError(format!("XML parse error: {}", e))),
                _ => {}
            }
            buf.clear();
        }

        Ok(Comps {
            groups: self.groups.values().cloned().collect(),
            environments: self.environments.values().cloned().collect(),
            languages: self.languages.values().cloned().collect(),
        })
    }
}

/// Package group builder
#[derive(Default)]
struct PackageGroupBuilder {
    id: String,
    name: String,
    description: String,
    summary: String,
    packages: Vec<GroupPackage>,
    default: bool,
    visible: bool,
}

impl PackageGroupBuilder {
    fn build(self) -> Option<PackageGroup> {
        if self.id.is_empty() {
            return None;
        }
        Some(PackageGroup {
            id: self.id,
            name: self.name,
            description: self.description,
            summary: self.summary,
            packages: self.packages,
            default: self.default,
            visible: self.visible,
        })
    }
}

/// Environment group builder
#[derive(Default)]
struct EnvironmentGroupBuilder {
    id: String,
    name: String,
    description: String,
    summary: String,
    groups: Vec<String>,
    optional_groups: Vec<String>,
    visible: bool,
}

impl EnvironmentGroupBuilder {
    fn build(self) -> Option<EnvironmentGroup> {
        if self.id.is_empty() {
            return None;
        }
        Some(EnvironmentGroup {
            id: self.id,
            name: self.name,
            description: self.description,
            summary: self.summary,
            groups: self.groups,
            optional_groups: self.optional_groups,
            visible: self.visible,
        })
    }
}

/// Language group builder
#[derive(Default)]
struct LanguageGroupBuilder {
    id: String,
    name: String,
    languages: Vec<String>,
}

impl LanguageGroupBuilder {
    fn build(self) -> Option<LanguageGroup> {
        if self.id.is_empty() {
            return None;
        }
        Some(LanguageGroup {
            id: self.id,
            name: self.name,
            languages: self.languages,
        })
    }
}

/// Comps parsed data structure
#[derive(Debug, Clone)]
pub struct Comps {
    /// Package groups
    pub groups: Vec<PackageGroup>,
    /// Environment groups
    pub environments: Vec<EnvironmentGroup>,
    /// Language groups
    pub languages: Vec<LanguageGroup>,
}

impl Comps {
    /// Create new empty comps
    pub fn new() -> Self {
        Self {
            groups: Vec::new(),
            environments: Vec::new(),
            languages: Vec::new(),
        }
    }

    /// Get group by ID
    pub fn get_group(&self, id: &str) -> Option<&PackageGroup> {
        self.groups.iter().find(|g| g.id == id)
    }

    /// Get environment by ID
    pub fn get_environment(&self, id: &str) -> Option<&EnvironmentGroup> {
        self.environments.iter().find(|e| e.id == id)
    }

    /// Get language by ID
    pub fn get_language(&self, id: &str) -> Option<&LanguageGroup> {
        self.languages.iter().find(|l| l.id == id)
    }

    /// Get all visible groups
    pub fn visible_groups(&self) -> Vec<&PackageGroup> {
        self.groups.iter().filter(|g| g.visible).collect()
    }

    /// Get all visible environments
    pub fn visible_environments(&self) -> Vec<&EnvironmentGroup> {
        self.environments.iter().filter(|e| e.visible).collect()
    }
}

impl Default for Comps {
    fn default() -> Self {
        Self::new()
    }
}

impl fmt::Display for Comps {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        writeln!(f, "Groups: {}", self.groups.len())?;
        writeln!(f, "Environments: {}", self.environments.len())?;
        writeln!(f, "Languages: {}", self.languages.len())?;
        Ok(())
    }
}

/// Package group structure
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PackageGroup {
    /// Group ID
    pub id: String,
    /// Group name
    pub name: String,
    /// Group description
    pub description: String,
    /// Group summary
    pub summary: String,
    /// Packages in this group
    pub packages: Vec<GroupPackage>,
    /// Default group
    pub default: bool,
    /// Visible group
    pub visible: bool,
}

impl PackageGroup {
    /// Get default packages
    pub fn default_packages(&self) -> Vec<&GroupPackage> {
        self.packages
            .iter()
            .filter(|p| p.default || p.mandatory)
            .collect()
    }

    /// Get optional packages
    pub fn optional_packages(&self) -> Vec<&GroupPackage> {
        self.packages.iter().filter(|p| p.optional).collect()
    }

    /// Get all packages (including optional)
    pub fn all_packages(&self) -> Vec<&GroupPackage> {
        self.packages.iter().collect()
    }
}

impl fmt::Display for PackageGroup {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{} ({}) - {} packages",
            self.name,
            self.id,
            self.packages.len()
        )
    }
}

/// Environment group structure
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EnvironmentGroup {
    /// Environment ID
    pub id: String,
    /// Environment name
    pub name: String,
    /// Environment description
    pub description: String,
    /// Environment summary
    pub summary: String,
    /// Required groups
    pub groups: Vec<String>,
    /// Optional groups
    pub optional_groups: Vec<String>,
    /// Visible environment
    pub visible: bool,
}

impl EnvironmentGroup {
    /// Get all groups (required + optional)
    pub fn all_groups(&self) -> Vec<&str> {
        let mut all = self.groups.iter().map(|s| s.as_str()).collect::<Vec<_>>();
        all.extend(self.optional_groups.iter().map(|s| s.as_str()));
        all
    }
}

impl fmt::Display for EnvironmentGroup {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{} ({}) - {} required groups, {} optional groups",
            self.name,
            self.id,
            self.groups.len(),
            self.optional_groups.len()
        )
    }
}

/// Language group structure
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LanguageGroup {
    /// Language ID
    pub id: String,
    /// Language name
    pub name: String,
    /// Supported languages
    pub languages: Vec<String>,
}

impl fmt::Display for LanguageGroup {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{} ({}) - {} languages",
            self.name,
            self.id,
            self.languages.len()
        )
    }
}

/// Group package structure (a package within a group)
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GroupPackage {
    /// Package name
    pub name: String,
    /// Default installation status
    pub default: bool,
    /// Mandatory installation status
    pub mandatory: bool,
    /// Optional installation status
    pub optional: bool,
}

impl GroupPackage {
    /// Create a new group package
    pub fn new(name: String) -> Self {
        Self {
            name,
            default: true,
            mandatory: false,
            optional: false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_empty_comps() {
        let comps = Comps::new();
        assert!(comps.groups.is_empty());
        assert!(comps.environments.is_empty());
        assert!(comps.languages.is_empty());
    }

    #[test]
    fn test_package_group() {
        let group = PackageGroup {
            id: "test-group".to_string(),
            name: "Test Group".to_string(),
            description: "Test group description".to_string(),
            summary: "Test summary".to_string(),
            packages: vec![
                GroupPackage::new("pkg1".to_string()),
                GroupPackage::new("pkg2".to_string()),
            ],
            default: true,
            visible: true,
        };

        assert_eq!(group.packages.len(), 2);
        assert_eq!(group.default_packages().len(), 2);
    }

    #[test]
    fn test_group_package() {
        let pkg = GroupPackage::new("test-pkg".to_string());
        assert_eq!(pkg.name, "test-pkg");
        assert!(pkg.default);
        assert!(!pkg.optional);
    }

    #[test]
    fn test_environment_group() {
        let env = EnvironmentGroup {
            id: "test-env".to_string(),
            name: "Test Environment".to_string(),
            description: "Test environment".to_string(),
            summary: "Test summary".to_string(),
            groups: vec!["group1".to_string(), "group2".to_string()],
            optional_groups: vec!["opt1".to_string()],
            visible: true,
        };

        assert_eq!(env.groups.len(), 2);
        assert_eq!(env.optional_groups.len(), 1);
    }
}
