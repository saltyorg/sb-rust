use super::*;

/// The asset follows the architecture, and the beta channel adds
/// `_beta`; `none` (a forced update) asks for the plain one.
#[test]
fn the_asset_follows_the_architecture_and_the_channel() {
    assert_eq!(asset_for(Arch::Amd64, Channel::Release), "sb_linux_amd64");
    assert_eq!(asset_for(Arch::Arm64, Channel::Release), "sb_linux_arm64");
    assert_eq!(asset_for(Arch::Amd64, Channel::Beta), "sb_linux_amd64_beta");
    assert_eq!(asset_for(Arch::Arm64, Channel::Beta), "sb_linux_arm64_beta");
    assert_eq!(asset_for(Arch::Amd64, Channel::None), "sb_linux_amd64");
    assert_eq!(track(Channel::Release), Track::Stable);
    assert_eq!(track(Channel::Beta), Track::Prereleases);
}

#[cfg(target_arch = "x86_64")]
#[test]
fn an_x86_64_build_asks_for_the_amd64_asset() {
    assert_eq!(
        asset_name(Channel::Release).expect("this build's"),
        "sb_linux_amd64"
    );
    assert_eq!(
        asset_name(Channel::Beta).expect("this build's"),
        "sb_linux_amd64_beta"
    );
}

#[cfg(target_arch = "aarch64")]
#[test]
fn an_aarch64_build_asks_for_the_arm64_asset() {
    assert_eq!(
        asset_name(Channel::Release).expect("this build's"),
        "sb_linux_arm64"
    );
    assert_eq!(
        asset_name(Channel::Beta).expect("this build's"),
        "sb_linux_arm64_beta"
    );
}

/// `--channel none` is no switch: the build's channel is followed,
/// `release` for a forced `none` build.
#[test]
fn asking_for_none_is_no_switch() {
    let shutdown = Shutdown::new();
    let update = |build: &BuildInfo, switch_to| {
        let update = SelfUpdate {
            repo: GithubRepo {
                owner: "o",
                name: "r",
            },
            build,
            target: Path::new("/x"),
            yes: true,
            force: false,
            switch_to,
            shutdown: &shutdown,
        };
        (asked(&update), followed(&update))
    };
    let beta = BuildInfo::from_env("0.1.0", Some("1.0.0"), None, Channel::Beta);
    assert_eq!(update(&beta, Some(Channel::None)), (None, Channel::Beta));
    assert_eq!(
        update(&beta, Some(Channel::Release)),
        (Some(Channel::Release), Channel::Release)
    );
    assert_eq!(update(&beta, None), (None, Channel::Beta));
    let none = BuildInfo::from_env("0.1.0", Some("1.0.0"), None, Channel::None);
    assert_eq!(update(&none, Some(Channel::None)), (None, Channel::Release));
}

/// The new binary must report the tag's version and the channel asked
/// for: a mislabelled asset can't switch a host's channel.
#[test]
fn the_new_binary_must_report_the_channel() {
    let beta = r#"{"version":"2.0.0","channel":"beta"}"#;
    assert_eq!(reports(beta, "2.0.0", Channel::Beta), Ok(()));
    assert_eq!(
        reports(beta, "2.0.0", Channel::Release),
        Err("the new binary reports channel beta, not release".to_owned())
    );
    assert_eq!(
        reports(r#"{"version":"2.0.0"}"#, "2.0.0", Channel::Release),
        Err("the new binary reports channel none given, not release".to_owned())
    );
    let err = reports(
        r#"{"version":"2.0.0","channel":"\u001b[2Jx"}"#,
        "2.0.0",
        Channel::Beta,
    )
    .expect_err("other");
    assert!(!err.contains('\u{1b}'), "{err:?}");
}

/// The `version --json` this sb prints, `schema` and every key, is
/// accepted (its other keys are ignored): the document a staged
/// binary of this sb prints (cli-core spec, `--json`).
#[test]
fn this_sbs_own_version_json_is_accepted() {
    let built = BuildInfo::from_env("0.1.0", Some("2.0.0"), Some("abc1234"), Channel::Beta);
    let printed = built.version_json();
    assert!(printed.starts_with(r#"{"schema":1,"#), "{printed}");
    assert_eq!(reports(&printed, "v2.0.0", Channel::Beta), Ok(()));
    assert_eq!(
        reports(&printed, "v2.0.0", Channel::Release),
        Err("the new binary reports channel beta, not release".to_owned())
    );
}

#[test]
fn the_new_binary_must_report_the_tag() {
    let json = r#"{"version":"2.0.0","commit":"abc1234","uv_version":"0.9.0","channel":"release"}"#;
    let reports = |stdout: &str, tag: &str| reports(stdout, tag, Channel::Release);
    assert_eq!(reports(json, "v2.0.0"), Ok(()));
    assert_eq!(reports(&format!("{json}\n"), "2.0.0"), Ok(()));
    assert_eq!(
        reports(r#"{"version":"1.9.0"}"#, "v2.0.0"),
        Err("the new binary reports version 1.9.0, not 2.0.0".to_owned())
    );
    // The tag's `v` is dropped; the binary's own isn't.
    assert_eq!(
        reports(r#"{"version":"v2.0.0"}"#, "v2.0.0"),
        Err("the new binary reports version v2.0.0, not 2.0.0".to_owned())
    );
    assert_eq!(
        reports("Saltbox CLI version: 2.0.0\n", "v2.0.0"),
        Err(
            "the new binary's version --json printed no version: Saltbox CLI version: 2.0.0"
                .to_owned()
        )
    );
    assert_eq!(
        reports(r#"{"commit":"abc1234"}"#, "v2.0.0"),
        Err(
            r#"the new binary's version --json printed no version: {"commit":"abc1234"}"#
                .to_owned()
        )
    );
    assert_eq!(
        reports(" \n", "v2.0.0"),
        Err("the new binary's version --json printed nothing".to_owned())
    );
}

/// What it printed reaches the error made safe: no escape sequence.
#[test]
fn what_it_printed_is_made_safe() {
    let reports = |stdout: &str, tag: &str| reports(stdout, tag, Channel::Release);
    let err = reports("\u{1b}[31mred\u{1b}[0m", "v2.0.0").expect_err("not JSON");
    assert!(!err.contains('\u{1b}'), "{err:?}");
    let err = reports(r#"{"version":"\u001b[2Jx"}"#, "v2.0.0").expect_err("other");
    assert!(!err.contains('\u{1b}'), "{err:?}");
}

#[test]
fn a_wrong_binary_reads_as_sb_go_s() {
    assert_eq!(
        elf_text(ElfError::WrongMachine(Arch::Amd64)),
        "executable is not a 64-bit x86 ELF binary"
    );
    assert_eq!(
        elf_text(ElfError::WrongMachine(Arch::Arm64)),
        "executable is not a 64-bit arm64 ELF binary"
    );
    assert_eq!(
        elf_text(ElfError::NotElf("Unknown file magic".to_owned())),
        "open ELF executable: Unknown file magic"
    );
}
