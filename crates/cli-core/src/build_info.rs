//! Build information and the `version` command (spec: "Build info").
//!
//! Release builds set `SB_VERSION`, `SB_GIT_COMMIT` and `SB_CHANNEL` in
//! the build environment, as sb-go's release sets its values with
//! `-ldflags -X`. `option_env!` reads them at compile time, and rustc
//! records them in its dep-info, so Cargo rebuilds when they change
//! (<https://doc.rust-lang.org/std/macro.option_env.html>). Any of them
//! exported in a developer's shell is baked in the same way. cross runs
//! the build in its container, which sees them only through Cross.toml's
//! `[build.env] passthrough` (a test in `tests.rs` holds the two together).
//! Why not vergen or built: they work the commit out in build.rs, while here
//! the release injects the values, as sb-go's ldflags do.

use serde::Serialize;

/// The uv version sb installs, pinned in source as in sb-go's `buildinfo`,
/// so raw builds, tests and releases agree.
pub const UV_VERSION: &str = "0.13.15";

/// The release channel a build follows (release spec, "Release
/// channels"): baked in at build time through `SB_CHANNEL`, as sb-go's
/// `disableSelfUpdate` is. Also `self-update --channel`'s values, through
/// clap's `ValueEnum` with `None` skipped, so `--channel none` is refused
/// (<https://docs.rs/clap/4.6.7/clap/_derive/index.html#possible-value-attributes>).
#[derive(Clone, Copy, Debug, PartialEq, Eq, clap::ValueEnum)]
pub enum Channel {
    /// The newest stable release and its plain asset.
    Release,
    /// The newest release, prereleases included, and its `_beta` asset.
    Beta,
    /// Self-update off: local and raw builds, and package-manager ones.
    #[value(skip)]
    None,
}

impl Channel {
    /// `SB_CHANNEL`'s value as a channel: unset is [`Channel::None`];
    /// anything but `release`, `beta` and `none` is no channel, which the
    /// build refuses ([`BUILT`]). A `const fn`, so that refusal is a
    /// compile error rather than a binary that quietly never updates.
    /// Matched as bytes: a `str` pattern can't be matched in a `const fn`
    /// (E0658), a byte-string one can.
    #[must_use]
    pub const fn parse(value: Option<&str>) -> Option<Self> {
        let Some(value) = value else {
            return Some(Self::None);
        };
        match value.as_bytes() {
            b"release" => Some(Self::Release),
            b"beta" => Some(Self::Beta),
            b"none" => Some(Self::None),
            _ => None,
        }
    }

    /// The channel's name, as `SB_CHANNEL` and `--channel` spell it.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Release => "release",
            Self::Beta => "beta",
            Self::None => "none",
        }
    }
}

/// The channel's name, as [`Channel::name`] gives it.
impl std::fmt::Display for Channel {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.name())
    }
}

/// This build's channel; an `SB_CHANNEL` that names none fails the build.
const BUILT: Channel = match Channel::parse(option_env!("SB_CHANNEL")) {
    Some(channel) => channel,
    None => panic!("SB_CHANNEL must be release, beta or none"),
};

/// What `sb version` reports, fixed when the binary was built.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BuildInfo {
    pub version: String,
    pub git_commit: String,
    pub uv_version: String,
    /// The release channel self-update follows.
    pub channel: Channel,
    /// `SB_VERSION` was set at build time: a release build. Self-update
    /// treats any other build as disabled, so a developer build never
    /// replaces itself with a release (release spec, decision 11); `sb
    /// version` reads the same either way.
    pub released: bool,
}

/// `version --json`: `schema` (cli-core spec, `--json`), sb-go's shape,
/// then the channel; field order is the output order.
#[derive(Serialize)]
struct VersionJson<'a> {
    schema: u32,
    version: &'a str,
    git_commit: &'a str,
    uv_version: &'a str,
    channel: &'a str,
}

impl BuildInfo {
    /// The binary's build information. `package_version` is the binary's
    /// own `env!("CARGO_PKG_VERSION")`: expanded here it would be this
    /// library's version.
    #[must_use]
    pub fn current(package_version: &str) -> Self {
        Self::from_env(
            package_version,
            option_env!("SB_VERSION"),
            option_env!("SB_GIT_COMMIT"),
            BUILT,
        )
    }

    /// Build information from the release variables, falling back to the
    /// binary's package version and an empty commit, as sb-go's raw builds.
    #[must_use]
    pub fn from_env(
        package_version: &str,
        version: Option<&str>,
        git_commit: Option<&str>,
        channel: Channel,
    ) -> Self {
        Self {
            version: version.unwrap_or(package_version).to_string(),
            git_commit: git_commit.unwrap_or_default().to_string(),
            uv_version: UV_VERSION.to_string(),
            channel,
            released: version.is_some(),
        }
    }

    /// Whether self-update is off: the `none` channel, or a raw build
    /// (release spec, decision 11). `--force-update` exists only then.
    #[must_use]
    pub fn self_update_off(&self) -> bool {
        self.channel == Channel::None || !self.released
    }

    /// `sb version`: sb-go's `Saltbox CLI version: %s (commit: %s)\n`,
    /// then the channel's line.
    #[must_use]
    pub fn version_line(&self) -> String {
        let off = if self.channel == Channel::None {
            " (self-update disabled)"
        } else {
            ""
        };
        format!(
            "Saltbox CLI version: {} (commit: {})\nRelease channel: {}{off}\n",
            self.version,
            self.git_commit,
            self.channel.name()
        )
    }

    /// `sb version --json`: compact, ending in a newline, as Go's
    /// `json.Encoder`; `"schema": 1`, sb-go's three fields, then
    /// `channel` (cli-core's `json::line`).
    #[must_use]
    pub fn version_json(&self) -> String {
        crate::json::line(&VersionJson {
            schema: 1,
            version: &self.version,
            git_commit: &self.git_commit,
            uv_version: &self.uv_version,
            channel: self.channel.name(),
        })
    }
}

#[cfg(test)]
mod tests;
