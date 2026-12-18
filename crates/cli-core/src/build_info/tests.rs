use super::*;

fn info() -> BuildInfo {
    BuildInfo {
        version: "1.2.3".into(),
        git_commit: "81558b9".into(),
        uv_version: "0.13.4".into(),
        channel: Channel::Release,
        released: true,
    }
}

/// sb-go's `Saltbox CLI version: %s (commit: %s)\n`, then the channel.
#[test]
fn version_line_is_sb_gos_then_the_channel() {
    assert_eq!(
        info().version_line(),
        "Saltbox CLI version: 1.2.3 (commit: 81558b9)\nRelease channel: release\n"
    );
    let beta = BuildInfo {
        channel: Channel::Beta,
        ..info()
    };
    assert!(beta.version_line().ends_with("\nRelease channel: beta\n"));
    let none = BuildInfo {
        channel: Channel::None,
        ..info()
    };
    assert!(
        none.version_line()
            .ends_with("\nRelease channel: none (self-update disabled)\n")
    );
}

/// `schema` first (cli-core spec, `--json`), then sb-go's `{version,
/// git_commit, uv_version}` as Go's JSON encoder writes it: compact, in
/// that order, ending in a newline; `channel` comes after them.
#[test]
fn version_json_is_sb_gos_then_the_channel() {
    assert_eq!(
        info().version_json(),
        "{\"schema\":1,\"version\":\"1.2.3\",\"git_commit\":\"81558b9\",\"uv_version\":\"0.13.4\",\"channel\":\"release\"}\n"
    );
}

/// A raw build (no release variables) still has a version, from the
/// package, and the uv version pinned in source; the commit is empty, as
/// in sb-go's raw builds.
#[test]
fn current_falls_back_to_package_values() {
    let current = BuildInfo::from_env(env!("CARGO_PKG_VERSION"), None, None, Channel::None);
    assert_eq!(current.version, env!("CARGO_PKG_VERSION"));
    assert_eq!(current.git_commit, "");
    assert_eq!(current.uv_version, UV_VERSION);
    assert!(!current.released);
}

/// The fallback is the version the caller passes: the binary's own
/// package version, not this library's.
#[test]
fn the_fallback_is_the_binary_package_version() {
    let current = BuildInfo::from_env("9.8.7", None, None, Channel::None);
    assert_eq!(current.version, "9.8.7");
}

#[test]
fn release_variables_override_the_defaults() {
    let current = BuildInfo::from_env("0.1.0", Some("3.0.0"), Some("abc1234"), Channel::Beta);
    assert_eq!(current.version, "3.0.0");
    assert_eq!(current.git_commit, "abc1234");
    assert_eq!(current.channel, Channel::Beta);
    assert!(current.released);
}

/// Self-update is on only for a released build on `release` or `beta`.
#[test]
fn self_update_is_off_on_none_and_in_raw_builds() {
    let on =
        |channel, version| !BuildInfo::from_env("0.1.0", version, None, channel).self_update_off();
    assert!(on(Channel::Release, Some("1.0.0")));
    assert!(on(Channel::Beta, Some("1.0.0-rc.1")));
    assert!(!on(Channel::None, Some("1.0.0")));
    assert!(!on(Channel::Release, None));
    assert!(!on(Channel::Beta, None));
    // Released or not, `sb version` reads the same.
    let raw = BuildInfo::from_env("0.1.0", None, None, Channel::Release);
    let released = BuildInfo::from_env("0.1.0", Some("0.1.0"), None, Channel::Release);
    assert_eq!(raw.version_line(), released.version_line());
    assert_eq!(raw.version_json(), released.version_json());
}

/// `SB_CHANNEL`: unset is `none`; only the three names are channels,
/// exactly as spelt, so a typo fails the build.
#[test]
fn sb_channel_names_three_channels() {
    assert_eq!(Channel::parse(None), Some(Channel::None));
    assert_eq!(Channel::parse(Some("release")), Some(Channel::Release));
    assert_eq!(Channel::parse(Some("beta")), Some(Channel::Beta));
    assert_eq!(Channel::parse(Some("none")), Some(Channel::None));
    for value in ["", "stable", "Release", "BETA", "release ", "true"] {
        assert_eq!(Channel::parse(Some(value)), None, "{value:?}");
    }
    for channel in [Channel::Release, Channel::Beta, Channel::None] {
        assert_eq!(Channel::parse(Some(channel.name())), Some(channel));
    }
}

/// sb-M4: cross runs the release build in its container, which sees a
/// build variable only when Cross.toml passes it through. Every
/// variable `build_info.rs` reads must be in that list.
#[test]
fn cross_passes_every_build_variable_through() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let cross: toml::Table = std::fs::read_to_string(root.join("Cross.toml"))
        .expect("Cross.toml")
        .parse()
        .expect("Cross.toml is TOML");
    let passed: Vec<&str> = cross["build"]["env"]["passthrough"]
        .as_array()
        .expect("[build.env] passthrough")
        .iter()
        .filter_map(toml::Value::as_str)
        .collect();
    let source = include_str!("../build_info.rs");
    let read: Vec<&str> = source
        .split("option_env!(\"")
        .skip(1)
        .filter_map(|rest| rest.split('"').next())
        .collect();
    assert_eq!(read, ["SB_CHANNEL", "SB_VERSION", "SB_GIT_COMMIT"]);
    for name in read {
        assert!(passed.contains(&name), "{name} not in {passed:?}");
    }
}
