//! Package module - handles RPM package processing, NEVRA parsing, and dependency management

mod checksum;
mod dependency;
mod gpg;
mod gpgcheck;
mod local_rpm;
mod nevra;
mod rpm;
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

pub use rpm::RpmPackage;

pub use signature::{SignatureInfo, VerifyResult, VerifyStatus};
pub use verifier::{GpgContext, PackageVerifier};
