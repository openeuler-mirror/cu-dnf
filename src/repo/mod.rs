//! Repository module
//!
//! This module provides repository management functionality including
//! metadata parsing, caching, and priority handling.

mod cache;
mod filelists;
mod metadata;
mod repository;

pub use cache::{CacheConfig, CacheManager};

pub use filelists::{index_path, FilelistsIndex};
pub use metadata::{
    DepFlags, Dependency, FilelistMatch, MetadataParser, Nevra, PackageInfo, PackageSize,
    UpdateType,
};
pub use repository::{MetadataLocation, MetadataType, RepoMetadata, Repository};

