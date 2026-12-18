use super::*;

const SUPPORTED: &[&str] = &["22.04", "24.04", "26.04"];

#[test]
fn a_supported_ubuntu_passes() {
    assert_eq!(check("ubuntu", Some("24.04"), SUPPORTED), Ok(()));
}

/// sb-go: `not an Ubuntu distribution (detected ID: %s)`.
#[test]
fn another_distribution_is_refused() {
    let err = check("debian", Some("12"), SUPPORTED).expect_err("refused");
    assert_eq!(
        err.to_string(),
        "not an Ubuntu distribution (detected ID: debian)"
    );
}

/// sb-go: `a Ubuntu version ID not found in /etc/os-release`.
#[test]
fn a_missing_version_is_refused() {
    let err = check("ubuntu", None, SUPPORTED).expect_err("refused");
    assert_eq!(
        err.to_string(),
        "a Ubuntu version ID not found in /etc/os-release"
    );
}

/// sb-go: `unsupported Ubuntu version (detected version: %s, supported
/// versions: %s)`, the list joined with ", ".
#[test]
fn an_unsupported_release_is_refused_with_the_list() {
    let err = check("ubuntu", Some("20.04"), SUPPORTED).expect_err("refused");
    assert_eq!(
        err.to_string(),
        "unsupported Ubuntu version (detected version: 20.04, supported versions: 22.04, 24.04, 26.04)"
    );
}

/// sb-go: `UNSUPPORTED OS - Install cancelled: %w. Supported OS
/// versions: %s`, with setup's list.
#[test]
fn setup_refuses_22_04_with_its_list() {
    assert_eq!(setup_check("ubuntu", Some("24.04")), Ok(()));
    assert_eq!(setup_check("ubuntu", Some("26.04")), Ok(()));
    let err = setup_check("ubuntu", Some("22.04")).expect_err("refused");
    assert_eq!(
        err.to_string(),
        "UNSUPPORTED OS - Install cancelled: unsupported Ubuntu version (detected version: \
         22.04, supported versions: 24.04, 26.04). Supported OS versions: 24.04, 26.04"
    );
    let err = setup_check("debian", Some("12")).expect_err("refused");
    assert_eq!(
        err.to_string(),
        "UNSUPPORTED OS - Install cancelled: not an Ubuntu distribution (detected ID: \
         debian). Supported OS versions: 24.04, 26.04"
    );
}

/// The host's own answer is the decision on its os-release values. It
/// restates the code on purpose: it runs the real os-release reads,
/// which the invented cases above stand in for, so a reader that stops
/// feeding the decision fails here on a host whose values change the
/// answer.
#[test]
fn the_setup_check_reads_this_host() {
    assert_eq!(
        check_setup_support(),
        setup_check(
            &System::distribution_id(),
            System::os_version().ok().as_deref()
        )
    );
}

#[test]
fn a_child_failure_carries_its_last_line_escaped() {
    let failed = sb_exec::Failed::new(
        "dpkg-query exited with code 2",
        "exit 2",
        vec!["first".into(), "last \u{1b}[1m".into()],
    );
    assert_eq!(
        child_failure(&failed),
        "dpkg-query exited with code 2: last \\u{1b}[1m"
    );
    let bare = sb_exec::Failed::new("x timed out", "timed out", Vec::new());
    assert_eq!(child_failure(&bare), "x timed out");
}

/// Quotes, apostrophes and backslashes pass as they are (cli-core's
/// rule): Python's `'(' was never closed` reads as Python wrote it,
/// not `\'(\'`, and a text escaped already doesn't change again.
#[test]
fn a_child_failure_keeps_quotes_and_backslashes() {
    let line = r#"SyntaxError: '(' was never closed, "x" \n"#;
    let failed = sb_exec::Failed::new("python exited with code 1", "exit 1", vec![line.into()]);
    let shown = child_failure(&failed);
    assert_eq!(shown, format!("python exited with code 1: {line}"));
    assert_eq!(sb_cli_core::exit::escaped(&shown), shown);
}

/// The runtime list is sb-go's `SupportedUbuntuRuntimeReleases`.
/// A change detector (kept as one, the maintainer, 2026-11-26): it
/// mirrors sb-go's list (`layout/layout.go`), and fails a change to
/// either list alone.
#[test]
fn the_runtime_releases_match_sb_go() {
    assert_eq!(SUPPORTED_RUNTIME_RELEASES, SUPPORTED);
}

/// The journal reads exactly the releases sb runs on (journal spec,
/// assumption 2): a new LTS is a row in both lists, in the same order.
#[test]
fn the_journal_releases_are_the_runtime_releases() {
    let journal: Vec<&str> = journal::RELEASES.iter().map(Release::version_id).collect();
    assert_eq!(journal, SUPPORTED_RUNTIME_RELEASES);
}

/// A supported `VERSION_ID` gives its release, with its rules.
#[test]
fn a_supported_version_id_gives_its_release() {
    for v in SUPPORTED_RUNTIME_RELEASES {
        let release = release_of(Some(v)).expect("supported");
        assert_eq!(release, Release::parse(v).expect("a row"));
        assert_eq!(release.version_id(), *v);
    }
}

/// No `VERSION_ID`: sb-go's text, as `check` gives it.
#[test]
fn a_missing_version_id_is_a_typed_error() {
    let err = release_of(None).expect_err("refused");
    assert_eq!(err, UbuntuReleaseError::NoVersion);
    assert_eq!(err.to_string(), Unsupported::NoVersion.to_string());
}

/// A `VERSION_ID` that names no supported release, empty, padded or
/// another release, is sb-journal's `Unsupported`, the value escaped.
#[test]
fn an_unparsable_version_id_is_a_typed_error() {
    for v in ["", " 24.04", "24.04.1", "20.04", "24.04\n"] {
        let err = release_of(Some(v)).expect_err("refused");
        assert_eq!(
            err,
            UbuntuReleaseError::Unsupported(ReleaseError::Unsupported(v.to_owned()))
        );
        assert_eq!(
            err.to_string(),
            format!("Ubuntu release {v:?} isn't supported")
        );
    }
}

/// `ubuntu_release` reads the `VERSION_ID` `check_support` reads: on a
/// host `check_support` passes, it is that supported release, and on
/// one it refuses, no supported release. The host's os-release, on
/// purpose: the two readers agree on the real file, whichever it is;
/// the release rules have their invented cases.
#[test]
fn ubuntu_release_reads_the_version_id_check_support_reads() {
    let release = ubuntu_release();
    let supported = release
        .as_ref()
        .is_ok_and(|release| SUPPORTED_RUNTIME_RELEASES.contains(&release.version_id()));
    assert_eq!(check_support().is_ok(), supported, "{release:?}");
}
