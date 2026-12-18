use super::*;
use crate::testing::stand_in;

fn on(machine: fn() -> String) -> Result<(), SetupError> {
    Setup::new().with_machine(machine).check_architecture()
}

#[test]
fn x86_64_passes_and_anything_else_is_refused() {
    assert!(on(|| "x86_64".into()).is_ok());
    let error = on(|| "aarch64".into()).expect_err("refused");
    assert_eq!(
        error.to_string(),
        "UNSUPPORTED CPU Architecture - Install cancelled: aarch64 is not supported. Supported: x86_64"
    );
    assert!(on(|| "x86_64 ".into()).is_err());
    assert!(on(|| "i686".into()).is_err());
}

#[test]
fn the_system_machine_is_read() {
    let machine = machine();
    // uname's machine is the architecture Rust names for the
    // supported targets (x86_64, aarch64), so the test binary's own.
    assert_eq!(machine, std::env::consts::ARCH);
}

async fn lxc(script: &str) -> Result<(), SetupError> {
    let dir = tempfile::tempdir().expect("tempdir");
    let program = stand_in(
        dir.path(),
        "systemd-detect-virt",
        &format!("[ \"$*\" = '-c' ] || exit 9\n{script}"),
    );
    Setup::new()
        .with_detect_virt(program)
        .check_lxc(&CancellationToken::new())
        .await
}

#[tokio::test]
async fn no_container_passes() {
    assert!(lxc("echo none; exit 1").await.is_ok());
}

#[tokio::test]
async fn another_container_passes() {
    assert!(lxc("echo docker").await.is_ok());
}

#[tokio::test]
async fn lxc_is_refused_in_any_case() {
    for answer in ["lxc", "LXC"] {
        let error = lxc(&format!("echo {answer}")).await.expect_err(answer);
        assert_eq!(
            error.to_string(),
            "UNSUPPORTED VIRTUALIZATION - Install cancelled: Running in an LXC container is not supported"
        );
    }
}

#[tokio::test]
async fn none_on_stderr_counts_as_output() {
    assert!(lxc("echo none >&2; exit 1").await.is_ok());
}

#[tokio::test]
async fn lxc_on_stderr_counts_as_output() {
    assert!(matches!(lxc("echo lxc >&2").await, Err(SetupError::Lxc)));
}

#[tokio::test]
async fn a_failure_with_other_output_names_both() {
    let error = lxc("echo 'Failed to check'; exit 2")
        .await
        .expect_err("failed");
    assert_eq!(
        error.to_string(),
        "could not detect virtualization using systemd-detect-virt: exited with code 2, output: Failed to check"
    );
}

#[tokio::test]
async fn exit_0_with_none_passes() {
    assert!(lxc("echo none").await.is_ok());
}

#[tokio::test]
async fn a_hung_check_times_out() {
    let dir = tempfile::tempdir().expect("tempdir");
    let program = stand_in(
        dir.path(),
        "systemd-detect-virt",
        "echo none; exec sleep 60",
    );
    let mut setup = Setup::new().with_detect_virt(program);
    // Long enough that a loaded host still gets the `none` out before
    // it; the check's own timeout is what's tested, not its length.
    setup.timeout = Duration::from_secs(2);
    let error = setup
        .check_lxc(&CancellationToken::new())
        .await
        .expect_err("timed out");
    assert_eq!(
        error.to_string(),
        "could not detect virtualization using systemd-detect-virt: timed out, output: none"
    );
}

#[tokio::test]
async fn a_missing_program_is_the_detect_error() {
    let dir = tempfile::tempdir().expect("tempdir");
    let error = Setup::new()
        .with_detect_virt(dir.path().join("missing"))
        .check_lxc(&CancellationToken::new())
        .await
        .expect_err("failed");
    let text = error.to_string();
    assert!(
        text.starts_with(
            "could not detect virtualization using systemd-detect-virt: could not run "
        ),
        "{text}"
    );
    assert!(text.ends_with(", output: "), "{text}");
}

async fn desktop(script: &str) -> Result<(), SetupError> {
    let dir = tempfile::tempdir().expect("tempdir");
    let program = stand_in(
        dir.path(),
        "dpkg-query",
        &format!("[ \"$3\" = 'ubuntu-desktop' ] || exit 9\n{script}"),
    );
    Setup::new()
        .with_apt(Apt::new().with_dpkg_query(program))
        .check_desktop(&CancellationToken::new())
        .await
}

#[tokio::test]
async fn an_installed_desktop_is_refused() {
    let error = desktop("printf 'ii '").await.expect_err("refused");
    assert_eq!(
        error.to_string(),
        "UNSUPPORTED DESKTOP INSTALL - Install cancelled: Only Ubuntu Server is supported"
    );
}

#[tokio::test]
async fn a_removed_or_unknown_desktop_passes() {
    assert!(desktop("printf 'rc '").await.is_ok());
    assert!(desktop("exit 1").await.is_ok());
}

#[tokio::test]
async fn a_failed_desktop_query_nests() {
    let error = desktop("exit 2").await.expect_err("failed");
    let text = error.to_string();
    assert!(
        text.starts_with(
            "unexpected error checking for desktop environment: query package ubuntu-desktop: "
        ),
        "{text}"
    );
}

#[test]
fn the_checks_keep_sb_gos_five_seconds() {
    assert_eq!(Setup::new().timeout, Duration::from_secs(5));
}

#[tokio::test]
async fn the_desktop_query_takes_the_checks_limit() {
    let dir = tempfile::tempdir().expect("tempdir");
    let program = stand_in(dir.path(), "dpkg-query", "exec sleep 60");
    let mut setup = Setup::new().with_apt(Apt::new().with_dpkg_query(program));
    setup.timeout = Duration::from_millis(200);
    let start = std::time::Instant::now();
    let error = setup
        .check_desktop(&CancellationToken::new())
        .await
        .expect_err("timed out");
    assert!(
        start.elapsed() < Duration::from_secs(5),
        "{:?}",
        start.elapsed()
    );
    assert!(error.to_string().contains("timed out"), "{error}");
}
