//! Language group handling
//!
//! This module provides functionality for handling language groups,
//! which are used to install language-specific packages.

use crate::error::Result;
use crate::group::comps::LanguageGroup;

/// Language group manager
pub struct LangGroupManager;

impl LangGroupManager {
    /// Create a new language group manager
    pub fn new() -> Self {
        Self
    }

    /// Get language codes for a language group
    pub fn get_language_codes(lang: &LanguageGroup) -> Vec<&str> {
        lang.languages.iter().map(|s| s.as_str()).collect()
    }

    /// Filter groups by language
    pub fn filter_by_language<'a>(
        groups: &'a [LanguageGroup],
        lang_code: &str,
    ) -> Vec<&'a LanguageGroup> {
        groups
            .iter()
            .filter(|g| g.languages.iter().any(|l| l.starts_with(lang_code)))
            .collect()
    }

    /// Get language group for specific locale
    pub fn get_for_locale<'a>(
        groups: &'a [LanguageGroup],
        locale: &str,
    ) -> Option<&'a LanguageGroup> {
        // Try exact match first
        if let Some(group) = groups.iter().find(|g| g.id == locale || g.name == locale) {
            return Some(group);
        }

        // Try language code prefix (e.g., "zh_CN" -> "zh")
        let lang_prefix = locale.split('_').next().unwrap_or(locale);
        groups
            .iter()
            .find(|g| g.languages.iter().any(|l| l.starts_with(lang_prefix)))
    }
}

impl Default for LangGroupManager {
    fn default() -> Self {
        Self::new()
    }
}

/// Language package specification
#[derive(Debug, Clone)]
pub struct LangSpec {
    /// Language code (e.g., "zh_CN", "en_US")
    pub code: String,
    /// Territory (e.g., "CN", "US")
    pub territory: Option<String>,
    /// Encoding (e.g., "utf8")
    pub encoding: Option<String>,
}

impl LangSpec {
    /// Parse language specification
    pub fn parse(spec: &str) -> Self {
        let parts: Vec<&str> = spec.split(|c| c == '_' || c == '.' || c == '@').collect();

        let code = parts.first().map(|s| s.to_string()).unwrap_or_default();
        let territory = parts.get(1).map(|s| s.to_string());
        let encoding = parts.get(2).map(|s| s.to_string());

        Self {
            code,
            territory,
            encoding,
        }
    }

    /// Get the language part only
    pub fn language(&self) -> &str {
        &self.code
    }
}

impl std::fmt::Display for LangSpec {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.code)?;
        if let Some(ref territory) = self.territory {
            write!(f, "_{}", territory)?;
        }
        if let Some(ref encoding) = self.encoding {
            write!(f, ".{}", encoding)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_lang_group_manager_new() {
        let manager = LangGroupManager::new();
        let _ = std::mem::size_of::<LangGroupManager>();
    }

    #[test]
    fn test_lang_spec_parse() {
        let spec = LangSpec::parse("zh_CN.utf8");
        assert_eq!(spec.code, "zh");
        assert_eq!(spec.territory, Some("CN".to_string()));
        assert_eq!(spec.encoding, Some("utf8".to_string()));
    }

    #[test]
    fn test_lang_spec_language() {
        let spec = LangSpec::parse("en_US");
        assert_eq!(spec.language(), "en");
    }
}
