//! Action module - handles package installation, removal, update actions
//!
//! This module provides the action implementations for package management operations.

mod common;
mod download;

pub use common::ActionExecutor;

pub use download::{format_size, DownloadAction, DownloadItem, DownloadOptions, DownloadResult};





