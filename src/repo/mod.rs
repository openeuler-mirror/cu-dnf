//! Repository module
//!
//! This module provides repository management functionality including
//! metadata parsing, caching, and priority handling.

mod cache;
mod repository;

pub use cache::{CacheConfig, CacheManager};



pub use repository::{MetadataLocation, MetadataType, RepoMetadata, Repository};

