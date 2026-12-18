//! `sb-host`: the host sb runs on (host spec). So far:
//! - the supported-release check that every command passes first
//!   (cli-core spec, startup step 1), and the host's release;
//! - the service logs ([`journal`]): sb-journal's reader, re-exported, with
//!   the host's glue;
//! - file ownership ([`owner`]);
//! - the systemd service list ([`systemd`]);
//! - disk space ([`disk`]);
//! - the setup checks ([`setup`]), setup's release check and apt's
//!   installed-state query ([`apt`]);
//! - how many CPU-bound children run at once ([`cores`]).

// Output goes through `Write`; `print!`/`eprint!` panic on a closed pipe.
#![deny(clippy::print_stdout, clippy::print_stderr)]

pub mod apt;
pub mod bus;
pub mod cores;
pub mod disk;
pub mod journal;
pub mod logind;
pub mod owner;
pub mod sessions;
pub mod setup;
pub mod systemd;
#[cfg(test)]
mod testing;

pub use disk::{DiskError, check_disk_space, disk_space_error, free_space};
pub use owner::{OwnerError, ensure_owner, ensure_owner_recursive};
pub use systemd::{services, with_additional};

use sysinfo::System;

use journal::{Release, ReleaseError};

/// Ubuntu releases sb runs on: sb-go's `SupportedUbuntuRuntimeReleases`.
pub const SUPPORTED_RUNTIME_RELEASES: &[&str] = &["22.04", "24.04", "26.04"];

/// Ubuntu releases `sb setup` installs on: sb-go's
/// `SupportedUbuntuSetupReleases` (host spec, assumption 5).
pub const SUPPORTED_SETUP_RELEASES: &[&str] = &["24.04", "26.04"];

/// Why setup refuses this host's release, in sb-go's words: [`check`]'s
/// cause and setup's list.
#[derive(Debug, PartialEq, Eq, thiserror::Error)]
#[error("UNSUPPORTED OS - Install cancelled: {cause}. Supported OS versions: {supported}")]
pub struct SetupUnsupported {
    cause: Unsupported,
    supported: String,
}

/// Why this host isn't supported, in sb-go's words.
#[derive(Debug, PartialEq, Eq, thiserror::Error)]
pub enum Unsupported {
    #[error("not an Ubuntu distribution (detected ID: {0})")]
    NotUbuntu(String),
    #[error("a Ubuntu version ID not found in /etc/os-release")]
    NoVersion,
    #[error(
        "unsupported Ubuntu version (detected version: {found}, supported versions: {supported})"
    )]
    Release { found: String, supported: String },
}

/// Refuse to run anywhere but a supported Ubuntu release (cli-core spec,
/// startup step 1).
///
/// `ID` and `VERSION_ID` come from `/etc/os-release` through sysinfo
/// (<https://docs.rs/sysinfo/0.40.0/sysinfo/struct.System.html#method.distribution_id>),
/// which reads the file directly. Why not `os_info`: it runs `lsb_release -a`
/// first, a Python process on Ubuntu, on every sb start. sb-go also checks
/// the kernel is Linux; sb-rust ships only Linux binaries (glibc, ADR-020),
/// so that can't fail here.
///
/// Differences from sb-go's own parser, none reachable on a real Ubuntu
/// host (both files are always there and agree): a missing os-release or
/// `ID` reads as the OS name (`linux`), and a missing `VERSION_ID` falls
/// back to `/etc/lsb-release`'s `DISTRIB_RELEASE`.
///
/// # Errors
///
/// [`Unsupported`] when the host isn't Ubuntu, names no version, or runs a
/// release sb doesn't support.
pub fn check_support() -> Result<(), Unsupported> {
    check(
        &System::distribution_id(),
        System::os_version().ok().as_deref(),
        SUPPORTED_RUNTIME_RELEASES,
    )
}

/// Refuse to set up anywhere but a release setup supports (sb-go's
/// `CheckUbuntuSupport`), read as [`check_support`] reads it.
///
/// # Errors
///
/// [`SetupUnsupported`] around [`check`]'s cause.
pub fn check_setup_support() -> Result<(), SetupUnsupported> {
    setup_check(
        &System::distribution_id(),
        System::os_version().ok().as_deref(),
    )
}

/// Setup's decision, from the os-release values.
///
/// # Errors
///
/// [`SetupUnsupported`] when [`check`] refuses them against
/// [`SUPPORTED_SETUP_RELEASES`].
pub fn setup_check(id: &str, version: Option<&str>) -> Result<(), SetupUnsupported> {
    check(id, version, SUPPORTED_SETUP_RELEASES).map_err(|cause| SetupUnsupported {
        cause,
        supported: SUPPORTED_SETUP_RELEASES.join(", "),
    })
}

/// A failed child's text for an error (sb-host's captures, and sb-repo's
/// and sb-python-env's): exec's message (the command and how it ended)
/// and stderr's last line, on one line with controls escaped by
/// cli-core's rule ([`sb_cli_core::exit::escaped`]): quotes, apostrophes
/// and backslashes pass as they are, so a Python `SyntaxError: '(' was
/// never closed` reads as written, and the error block's or the step
/// tree's own escaping changes nothing more. Why not std's
/// `str::escape_debug`: it escapes those three too (`\'(\'`).
#[must_use]
pub fn child_failure(failed: &sb_exec::Failed) -> String {
    match failed.last_lines().last() {
        Some(line) => format!("{failed}: {}", sb_cli_core::exit::escaped(line)),
        None => failed.to_string(),
    }
}

/// The decision, from the os-release values (sb-go's
/// `validateUbuntuSupport`).
///
/// # Errors
///
/// [`Unsupported`] when `id` isn't `ubuntu`, `version` is missing, or isn't
/// in `supported`.
pub fn check(id: &str, version: Option<&str>, supported: &[&str]) -> Result<(), Unsupported> {
    if id != "ubuntu" {
        return Err(Unsupported::NotUbuntu(id.to_string()));
    }
    let version = version.ok_or(Unsupported::NoVersion)?;
    if supported.contains(&version) {
        Ok(())
    } else {
        Err(Unsupported::Release {
            found: version.to_string(),
            supported: supported.join(", "),
        })
    }
}

/// Why the host's release isn't one sb reads the journal of.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum UbuntuReleaseError {
    /// os-release names no `VERSION_ID`, in sb-go's words.
    #[error("a Ubuntu version ID not found in /etc/os-release")]
    NoVersion,
    /// The `VERSION_ID` is none of [`journal::RELEASES`].
    #[error(transparent)]
    Unsupported(#[from] ReleaseError),
}

/// The host's Ubuntu release: os-release's `VERSION_ID`, read through
/// sysinfo as [`check_support`] reads it
/// (<https://docs.rs/sysinfo/0.40.0/sysinfo/struct.System.html#method.os_version>),
/// as the [`Release`] the journal is opened and queried with (journal spec,
/// assumption 2). python-env's deadsnakes rule (22.04 only) reads its
/// [`Release::version_id`]. It doesn't check `ID`: every command passes
/// [`check_support`] first, which does.
///
/// # Errors
///
/// [`UbuntuReleaseError::NoVersion`] when no `VERSION_ID` is found, and
/// [`UbuntuReleaseError::Unsupported`] when it isn't a supported release.
pub fn ubuntu_release() -> Result<Release, UbuntuReleaseError> {
    release_of(System::os_version().ok().as_deref())
}

/// The release a `VERSION_ID` names, if any.
fn release_of(version_id: Option<&str>) -> Result<Release, UbuntuReleaseError> {
    let version_id = version_id.ok_or(UbuntuReleaseError::NoVersion)?;
    Ok(Release::parse(version_id)?)
}

#[cfg(test)]
mod tests;
