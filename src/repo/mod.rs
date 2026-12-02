//! Repository module
//!
//! This module provides repository management functionality including
//! metadata parsing, caching, and priority handling.

mod cache;
mod metadata;
mod repository;

pub use cache::{CacheConfig, CacheManager};


pub use metadata::{
    DepFlags, Dependency, FilelistMatch, MetadataParser, Nevra, PackageInfo, PackageSize,
    UpdateType,
};
pub use repository::{MetadataLocation, MetadataType, RepoMetadata, Repository};

