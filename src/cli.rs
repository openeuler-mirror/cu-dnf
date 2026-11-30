//! CLI command definitions using clap
//!
//! This module defines all command-line interface options and subcommands
//! for cu-dnf, following DNF4 compatibility.

use clap::{Parser, Subcommand};

/// DNF package manager rewritten in Rust
///
/// cu-dnf is a drop-in replacement for DNF, providing the same
/// command-line interface and behavior while being faster and safer.
#[derive(Parser, Debug)]
#[command(name = "cu-dnf")]
#[command(author, version, about, long_about = None)]
pub struct Cli {
    /// Enable verbose output (-v, -vv, -vvv)
    #[arg(short, long, action = clap::ArgAction::Count)]
    pub verbose: u8,

    /// Suppress output
    #[arg(short, long)]
    pub quiet: bool,

    /// Answer yes for all questions
    #[arg(short = 'y', long)]
    pub assumeyes: bool,

    /// Assume no for all questions
    #[arg(long)]
    pub assumeno: bool,

    /// Configuration file path
    #[arg(short = 'c', long, value_name = "FILE")]
    pub config: Option<String>,

    /// Installroot path
    #[arg(long, value_name = "PATH")]
    pub installroot: Option<String>,

    /// Release version (overrides $releasever)
    #[arg(long, value_name = "VER")]
    pub releasever: Option<String>,

    /// Override a config option (`main.<key>=<v>` or `<repoid>.<key>=<v>`)
    #[arg(long, value_name = "[REPO.]KEY=VALUE")]
    pub setopt: Vec<String>,

    /// Override a config variable (e.g. `$releasever`)
    #[arg(long, value_name = "NAME=VALUE")]
    pub setvar: Vec<String>,

    /// Force refresh of metadata before operation
    #[arg(long)]
    pub refresh: bool,

    /// Enable specific repositories by ID or glob
    #[arg(long, value_name = "REPO_ID")]
    pub enablerepo: Vec<String>,

    /// Disable specific repositories by ID or glob
    #[arg(long, value_name = "REPO_ID")]
    pub disablerepo: Vec<String>,

    /// Enable just this repository
    #[arg(long, visible_alias = "repoid", value_name = "REPO_ID")]
    pub repo: Vec<String>,

    /// Try the best package version available
    #[arg(long, overrides_with = "nobest")]
    pub best: bool,

    /// Do not limit the transaction to the best candidates
    #[arg(long, overrides_with = "best")]
    pub nobest: bool,

    /// Dump detailed solver results to console
    #[arg(long)]
    pub debugsolver: bool,

    /// Output in JSON format
    #[arg(long)]
    pub json: bool,

    /// Download only, do not install
    #[arg(long)]
    pub downloadonly: bool,

    /// Download directory
    #[arg(long, value_name = "PATH")]
    pub destdir: Option<String>,

    /// Disable GPG signature checking
    #[arg(long)]
    pub nogpgcheck: bool,

    /// Disable plugins
    #[arg(long)]
    pub noplugins: bool,

    /// Disable excludes defined in config files
    #[arg(long)]
    pub disableexcludes: Vec<String>,

    /// Skip unavailable packages
    #[arg(long)]
    pub skip_broken: bool,

    #[command(subcommand)]
    pub command: Commands,
}

/// Available subcommands
#[derive(Subcommand, Debug)]
pub enum Commands {
    /// Install one or more packages
    Install {
        /// Package specifications (name, name-version, provides, file path)
        #[arg(required = true)]
        packages: Vec<String>,

        /// Skip broken packages
        #[arg(long)]
        skip_broken: bool,

        /// Allow erasing packages to resolve dependencies
        #[arg(long)]
        allowerasing: bool,

        /// Allow skipping packages with dependency problems
        #[arg(long)]
        skip_unavailable: bool,

        /// Install from local file
        #[arg(long)]
        local: bool,
    },

    /// Remove one or more packages
    Remove {
        /// Package specifications
        #[arg(required = true)]
        packages: Vec<String>,

        /// Also remove dependencies
        #[arg(long)]
        autoremove: bool,

        /// Allow erasing packages
        #[arg(long)]
        allowerasing: bool,
    },

    /// Update one or more packages
    Update {
        /// Package specifications (optional, update all if not specified)
        packages: Vec<String>,

        /// Skip broken packages
        #[arg(long)]
        skip_broken: bool,

        /// Minimal update (only security fixes)
        #[arg(long)]
        minimal: bool,
    },

    /// Upgrade packages (same as update --allowerasing)
    Upgrade {
        /// Package specifications
        packages: Vec<String>,

        /// Minimal upgrade
        #[arg(long)]
        minimal: bool,

        /// Refresh metadata before upgrade
        #[arg(long)]
        refresh: bool,
    },

    /// Downgrade a package
    Downgrade {
        /// Package specifications
        packages: Vec<String>,
    },

    /// Reinstall a package
    Reinstall {
        /// Package specifications
        packages: Vec<String>,

        /// Reinstall all installed packages
        #[arg(long)]
        all: bool,
    },

    /// Distrosync - synchronize installed packages to latest versions
    DistroSync {
        /// Package specifications (optional, sync all if not specified)
        packages: Vec<String>,
    },

    /// Search for packages matching keywords
    Search {
        /// Search pattern
        #[arg(required = true)]
        patterns: Vec<String>,

        /// Search also package description and URL
        #[arg(long)]
        all: bool,
    },

    /// List packages
    List {
        /// List installed packages
        #[arg(long)]
        installed: bool,

        /// List available packages
        #[arg(long)]
        available: bool,

        /// List recent packages
        #[arg(long)]
        recent: bool,

        /// List updates
        #[arg(long)]
        updates: bool,

        /// List extras (installed but not in any repo)
        #[arg(long)]
        extras: bool,

        /// List obsoletes
        #[arg(long)]
        obsoletes: bool,

        /// List autoremove candidates
        #[arg(long)]
        autoremovable: bool,

        /// Filter pattern
        #[arg(value_name = "GLOB")]
        glob: Option<String>,
    },

    /// Show detailed information about packages
    Info {
        /// Package names
        #[arg(required = true)]
        packages: Vec<String>,

        /// Show installed packages
        #[arg(long)]
        installed: bool,

        /// Show available packages
        #[arg(long)]
        available: bool,
    },

    /// Find what provides a given file or capability
    Provides {
        /// File path or capability
        #[arg(required = true)]
        spec: String,

        /// Search in installed packages
        #[arg(long)]
        installed: bool,
    },

    /// Query packages from repositories
    Repoquery {
        /// Query specification
        #[arg(value_name = "SPEC")]
        spec: Vec<String>,

        /// Show installed packages
        #[arg(long)]
        installed: bool,

        /// Show available packages
        #[arg(long)]
        available: bool,

        /// Format string for output
        #[arg(long, value_name = "FORMAT")]
        queryformat: Option<String>,

        /// Filter by provides
        #[arg(long, value_name = "PROVIDES")]
        whatprovides: Option<String>,

        /// Filter by requires
        #[arg(long, value_name = "REQUIRES")]
        whatrequires: Option<String>,

        /// Filter by obsoletes
        #[arg(long, value_name = "OBSOLETES")]
        whatobsoletes: Option<String>,

        /// Filter by conflicts
        #[arg(long, value_name = "CONFLICTS")]
        whatconflicts: Option<String>,

        /// Show dependencies
        #[arg(long)]
        requires: bool,

        /// Show what depends on
        #[arg(long)]
        whatdepends: bool,
    },

    /// List or manage repositories
    Repolist {
        /// Show all repos (including disabled)
        #[arg(long)]
        all: bool,

        /// Show enabled repos only
        #[arg(long)]
        enabled: bool,

        /// Show disabled repos only
        #[arg(long)]
        disabled: bool,

        /// Enable a repo
        #[arg(long, value_name = "REPO_ID")]
        enable: Option<String>,

        /// Disable a repo
        #[arg(long, value_name = "REPO_ID")]
        disable: Option<String>,
    },

    /// Clean cache
    Clean {
        /// Clean all cache
        #[arg(long)]
        all: bool,

        /// Clean metadata cache
        #[arg(long)]
        metadata: bool,

        /// Clean packages cache
        #[arg(long)]
        packages: bool,

        /// Clean dbcache
        #[arg(long)]
        dbcache: bool,

        /// Clean expire-cache
        #[arg(long)]
        expire_cache: bool,
    },

    /// Generate metadata cache
    Makecache {
        /// Force refresh
        #[arg(long)]
        force: bool,

        /// Refresh only if the cache was not refreshed within metadata_timer_sync
        #[arg(long)]
        timer: bool,
    },

    /// Mark package for installation or removal
    Mark {
        /// Mark for installation
        #[arg(long)]
        install: Option<String>,

        /// Mark for removal
        #[arg(long)]
        remove: Option<String>,

        /// Unmark package
        #[arg(long)]
        unmark: Option<String>,
    },

    /// View or manage transaction history
    History {
        /// History subcommand
        #[command(subcommand)]
        command: Option<HistoryCommands>,
    },

    /// Manage package groups
    Group {
        /// Group subcommand
        #[command(subcommand)]
        command: GroupCommands,
    },

    /// Show count of installed packages
    Count {
        /// Count installed packages
        #[arg(long)]
        installed: bool,

        /// Count available packages
        #[arg(long)]
        available: bool,

        /// Count updates
        #[arg(long)]
        updates: bool,
    },

    /// Show installed packages
    RepoPkgs {
        /// Repository ID
        #[arg(value_name = "REPO")]
        repo: String,

        /// Show installed
        #[arg(long)]
        installed: bool,

        /// Show available
        #[arg(long)]
        available: bool,
    },

    /// Display configuration
    Config {
        /// Show all config
        #[arg(long)]
        all: bool,

        /// Filter by name
        name: Option<String>,
    },

    /// Show autoremovable packages
    Autoremove {
        /// Actually remove
        #[arg(long)]
        remove: bool,
    },

    /// Show DNF version
    Version,

    /// Builddep - install build dependencies
    Builddep {
        /// Package specs
        #[arg(required = true)]
        packages: Vec<String>,

        /// SRPM file
        #[arg(long)]
        srpm: bool,
    },

    /// Download packages without installing
    Download {
        /// Package specs
        #[arg(required = true)]
        packages: Vec<String>,

        /// Destination directory
        #[arg(long, value_name = "PATH")]
        destdir: Option<String>,

        /// Resolve dependencies
        #[arg(long)]
        resolve: bool,

        /// Download source RPM
        #[arg(long)]
        source: bool,
    },

    /// Check for updates
    CheckUpdate {
        /// Package specs
        packages: Vec<String>,

        /// Output changelog
        #[arg(long)]
        changelog: bool,
    },

    /// Repoinfo - show detailed repository info
    ///
    /// dnf4 的命令名是 `repoinfo`，kebab-case 的 `repo-info` 同样可用
    #[command(visible_alias = "repoinfo")]
    RepoInfo {
        /// Repository IDs
        #[arg(value_name = "REPO_ID")]
        repos: Vec<String>,

        /// Show all repos
        #[arg(long)]
        all: bool,
    },

    /// Import GPG keys into RPM database
    GpgImport {
        /// GPG key file paths or URLs
        #[arg(value_name = "KEY_FILE")]
        key_files: Vec<String>,

        /// List currently imported GPG keys
        #[arg(long)]
        list: bool,
    },

    /// Verify GPG signatures on RPM package files
    Checksig {
        /// RPM package files to verify
        #[arg(required = true, value_name = "RPM_FILE")]
        packages: Vec<String>,

        /// Quiet mode - only show summary
        #[arg(short, long)]
        quiet: bool,
    },

    /// Offline command support
    Offline {
        /// Offline subcommand
        #[command(subcommand)]
        command: OfflineCommands,
    },
}

/// History subcommands
#[derive(Subcommand, Debug)]
pub enum HistoryCommands {
    /// List transactions
    List {
        /// Show all transactions
        #[arg(long)]
        all: bool,

        /// Reverse order
        #[arg(long)]
        reverse: bool,

        /// Offset
        #[arg(value_name = "OFFSET")]
        offset: Option<usize>,

        /// Limit
        #[arg(value_name = "LIMIT")]
        limit: Option<usize>,
    },

    /// Show transaction info
    Info {
        /// Transaction ID
        #[arg(value_name = "ID")]
        id: Option<usize>,
    },

    /// Undo a transaction
    Undo {
        /// Transaction ID
        #[arg(value_name = "ID")]
        id: usize,
    },

    /// Redo a transaction
    Redo {
        /// Transaction ID
        #[arg(value_name = "ID")]
        id: usize,
    },

    /// Rollback to a transaction
    Rollback {
        /// Transaction ID
        #[arg(value_name = "ID")]
        id: usize,
    },

    /// Store transaction
    Store {
        /// Transaction ID
        #[arg(value_name = "ID")]
        id: usize,
    },

    /// Undo stored transaction
    UndoStored {
        /// Transaction ID
        #[arg(value_name = "ID")]
        id: usize,
    },

    /// Userinstalled packages
    Userinstalled,

    /// Repackaged packages
    Repackaged,
}

/// Group subcommands
#[derive(Subcommand, Debug)]
pub enum GroupCommands {
    /// List available groups
    List {
        /// Show all groups
        #[arg(long)]
        all: bool,

        /// Show installed groups
        #[arg(long)]
        installed: bool,

        /// Show hidden groups
        #[arg(long)]
        hidden: bool,

        /// Group IDs
        #[arg(value_name = "GROUP")]
        groups: Vec<String>,
    },

    /// Show group info
    Info {
        /// Group ID
        #[arg(value_name = "GROUP")]
        group: String,
    },

    /// Install a group
    Install {
        /// Group IDs
        #[arg(required = true)]
        groups: Vec<String>,

        /// With optional packages
        #[arg(long)]
        with_optional: bool,
    },

    /// Remove a group
    Remove {
        /// Group IDs
        #[arg(required = true)]
        groups: Vec<String>,
    },

    /// Upgrade a group
    Upgrade {
        /// Group IDs
        groups: Vec<String>,
    },

    /// Mark group
    Mark {
        /// Mark installed
        #[arg(long)]
        installed: Option<String>,

        /// Mark removed
        #[arg(long)]
        removed: Option<String>,
    },
}

/// Offline subcommands
#[derive(Subcommand, Debug)]
pub enum OfflineCommands {
    /// Rebuild offline database
    Rebuild,

    /// Clean offline database
    Clean,

    /// Execute offline transaction
    Execute,

    /// Cancel offline transaction
    Cancel,
}
