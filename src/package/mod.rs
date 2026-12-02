//! Package module - handles RPM package processing, NEVRA parsing, and dependency management

mod checksum;
mod dependency;
mod gpg;
mod gpgcheck;
mod local_rpm;
mod nevra;
mod query;
mod rpm;
mod rpmdb;
mod signature;
mod verifier;

pub use checksum::{file_checksum, verify_file_checksum, ChecksumType};
pub use dependency::{DepFlags, DepType, Dependency};
pub use gpg::{GpgConfig, GpgKey, GpgMode};
pub use gpgcheck::{
    check_package_signature, verify_package_signature_or_error, GpgCheckOutcome, GpgPolicy,
};
pub use local_rpm::{LocalRpm, CMDLINE_REPO_ID};
pub use nevra::{CompareFlag, Nevra};
pub use query::{
    installed_to_package_info, resolve_scope, search_packages, select_installed_from_repo,
    PackageQuery, QueryFilter, QueryResult, SearchField, SearchMatch, DefaultScope,
};
pub use rpm::RpmPackage;
pub use rpmdb::{
    fill_details, latest_changelog_time, load_installed, parse_details, select_autoremovable,
    select_by_file, select_extras, select_obsoletes, DepKind, InstalledPackage, ObsoletedPackage,
    INSTALLED_REPO_ID,
};
pub use signature::{SignatureInfo, VerifyResult, VerifyStatus};
pub use verifier::{GpgContext, PackageVerifier};
