//! Cache management module for cu-dnf
//!
//! This module provides functionality for managing DNF cache,
//! including cleaning cache and generating metadata cache.

pub mod cleaner;
pub mod maker;
pub mod stats;

pub use cleaner::{CacheCleaner, CleanCommand, CleanResult};
pub use maker::{CacheMaker, TimerDecision};
pub use stats::{CacheStats, CacheType};

use crate::error::Result;

/// Initialize the cache module
pub fn init() -> Result<()> {
    todo!()
}
