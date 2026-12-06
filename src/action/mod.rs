//! Action module - handles package installation, removal, update actions
//!
//! This module provides the action implementations for package management operations.

mod common;
mod distrosync;
mod download;
mod downgrade;
mod install;
mod reinstall;
mod remove;
mod update;

pub use common::ActionExecutor;
pub use distrosync::{DistroSyncAction, DistroSyncOptions, DistroSyncResult, DistroSyncSpec};
pub use download::{format_size, DownloadAction, DownloadItem, DownloadOptions, DownloadResult};
pub use downgrade::{DowngradeAction, DowngradeOptions, DowngradeResult, DowngradeSpec};
pub use install::{DownloadTask, InstallAction, InstallOptions, InstallSpec};
pub use reinstall::{ReinstallAction, ReinstallOptions, ReinstallResult, ReinstallSpec};
pub use remove::{autoremove_guardrail, CascadeResult, RemoveAction, RemoveOptions, RemoveSpec};
pub use update::{UpdateAction, UpdateDetail, UpdateMode, UpdateOptions, UpdateSpec, UpgradeAction, UpgradeOptions, UpgradeSpec};
