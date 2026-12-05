//! Action module - handles package installation, removal, update actions
//!
//! This module provides the action implementations for package management operations.

mod common;
mod download;
mod install;
mod remove;

pub use common::ActionExecutor;

pub use download::{format_size, DownloadAction, DownloadItem, DownloadOptions, DownloadResult};

pub use install::{DownloadTask, InstallAction, InstallOptions, InstallSpec};

pub use remove::{autoremove_guardrail, CascadeResult, RemoveAction, RemoveOptions, RemoveSpec};

