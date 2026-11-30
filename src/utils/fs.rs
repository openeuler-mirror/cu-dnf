//! File system utilities

use std::path::Path;

/// Ensure a directory exists, creating it if necessary
pub fn ensure_dir(path: &Path) -> std::io::Result<()> {
    if !path.exists() {
        std::fs::create_dir_all(path)?;
    }
    Ok(())
}

/// Check if a file exists and is readable
pub fn is_readable_file(path: &Path) -> bool {
    path.exists() && path.is_file()
}
