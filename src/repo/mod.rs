//! Repository module
//!
//! This module provides repository management functionality including
//! metadata parsing, caching, and priority handling.

mod cache;
mod changelog;
mod filelists;
mod metadata;
mod repository;
mod rpm_repo;

pub use cache::{CacheConfig, CacheManager};
pub use changelog::{
    newer_than, parse_changelogs, ChangelogEntry, ChangelogGroup, ChangelogKey, ChangelogPackage,
    group_changelogs,
};
pub use filelists::{index_path, FilelistsIndex};
pub use metadata::{
    DepFlags, Dependency, FilelistMatch, MetadataParser, Nevra, PackageInfo, PackageSize,
    UpdateType,
};
pub use repository::{MetadataLocation, MetadataType, RepoMetadata, Repository};
pub use rpm_repo::{decompress_metadata, RepoManager, RpmRepository};
