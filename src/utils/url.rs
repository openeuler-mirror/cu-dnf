//! URL utilities

/// Check if a string is a valid URL
pub fn is_url(s: &str) -> bool {
    s.starts_with("http://") || s.starts_with("https://") || s.starts_with("ftp://")
}

/// Check if a URL is a local file path
pub fn is_local_path(s: &str) -> bool {
    s.starts_with('/') || s.starts_with("file://")
}
