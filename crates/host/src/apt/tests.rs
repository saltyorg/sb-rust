use std::path::Path;

use super::*;
use crate::testing::{in_step, in_step_on, stand_in};

#[test]
fn only_ii_is_installed() {
    assert!(installed("ii "));
    assert!(installed("ii"));
    for status in ["rc ", "un ", "iU ", "hi ", ""] {
        assert!(!installed(status), "{status:?}");
    }
}

async fn query(script: &str, name: &str) -> Result<bool, PackageQueryError> {
    let dir = tempfile::tempdir().expect("tempdir");
    let program = stand_in(dir.path(), "dpkg-query", script);
    Apt::new()
        .with_dpkg_query(program)
        .installed_within(name, QUERY_TIMEOUT, &CancellationToken::new())
        .await
}

#[tokio::test]
async fn an_installed_package_is_true() {
    let script = r#"[ "$*" = '-W -f=${db:Status-Abbrev} libpq-dev' ] || exit 9; printf 'ii '"#;
    assert!(query(script, "libpq-dev").await.expect("query"));
}

#[tokio::test]
async fn a_removed_package_is_false() {
    assert!(
        !query("printf 'rc '", "ubuntu-desktop")
            .await
            .expect("query")
    );
}

#[tokio::test]
async fn exit_1_is_false() {
    let script = "echo 'dpkg-query: no packages found matching x' >&2; exit 1";
    assert!(!query(script, "x").await.expect("query"));
}

#[tokio::test]
async fn exit_2_is_the_query_error() {
    let error = query("echo 'dpkg-query: error' >&2; exit 2", "x")
        .await
        .expect_err("failed");
    let text = error.to_string();
    assert!(text.starts_with("query package x: "), "{text}");
    assert!(text.contains("exited with code 2"), "{text}");
}

#[tokio::test]
async fn a_hung_query_times_out() {
    let dir = tempfile::tempdir().expect("tempdir");
    let program = stand_in(dir.path(), "dpkg-query", "exec sleep 60");
    let error = Apt::new()
        .with_dpkg_query(program)
        .installed_within("x", Duration::from_millis(200), &CancellationToken::new())
        .await
        .expect_err("timed out");
    assert!(error.to_string().contains("timed out"), "{error}");
}

#[tokio::test]
async fn a_missing_program_is_the_query_error() {
    let dir = tempfile::tempdir().expect("tempdir");
    let error = Apt::new()
        .with_dpkg_query(dir.path().join("missing"))
        .installed_within("x", QUERY_TIMEOUT, &CancellationToken::new())
        .await
        .expect_err("failed");
    assert!(
        error
            .to_string()
            .starts_with("query package x: could not run "),
        "{error}"
    );
}

#[test]
fn the_default_limit_is_ten_seconds() {
    assert_eq!(QUERY_TIMEOUT, Duration::from_secs(10));
    assert_eq!(Apt::new().query_timeout, QUERY_TIMEOUT);
}

async fn list(script: &str) -> Result<Vec<PackageRow>, PackageListError> {
    let dir = tempfile::tempdir().expect("tempdir");
    let program = stand_in(dir.path(), "dpkg-query", script);
    Apt::new()
        .with_dpkg_query(program)
        .package_list(&CancellationToken::new())
        .await
}

fn row(binary: &str, source: &str, status: &str, version: &str) -> PackageRow {
    PackageRow {
        binary: binary.to_string(),
        source: source.to_string(),
        status: status.to_string(),
        version: version.to_string(),
    }
}

#[tokio::test]
async fn package_list_reads_four_fields_a_row() {
    // The format reaches dpkg-query with its `\t` and `\n` escapes,
    // which dpkg expands (checked on dpkg 1.21).
    let script = r#"[ "$*" = '-W -f=${binary:Package}\t${source:Package}\t${db:Status-Abbrev}\t${Version}\n' ] || exit 9
printf 'python3.12\tpython3.12\tii \t3.12.1-1+jammy1\n'
printf 'libc6:amd64\tglibc\tii \t2.35-0ubuntu3\n'
printf 'old-tool\told-tool\trc \t1.0\n'
printf 'gone\tgone\tun \t\n'"#;
    assert_eq!(
        list(script).await.expect("list"),
        [
            row("python3.12", "python3.12", "ii", "3.12.1-1+jammy1"),
            row("libc6:amd64", "glibc", "ii", "2.35-0ubuntu3"),
            row("old-tool", "old-tool", "rc", "1.0"),
            row("gone", "gone", "un", ""),
        ]
    );
}

#[tokio::test]
async fn a_row_without_four_fields_is_the_list_error() {
    let error = list(r"printf 'a\ta\tii \t1\nb\tb\tii\n'")
        .await
        .expect_err("bad row");
    assert_eq!(
        error.to_string(),
        r#"list packages: unexpected row "b\tb\tii""#
    );
    let error = list(r"printf 'a\ta\tii \t1\textra\n'")
        .await
        .expect_err("bad row");
    assert_eq!(
        error.to_string(),
        r#"list packages: unexpected row "a\ta\tii \t1\textra""#
    );
}

#[tokio::test]
async fn a_list_cut_at_exec_s_cap_is_the_list_error() {
    let error = list("yes 'a\ta\tii \t1' | head -c 2000000")
        .await
        .expect_err("cut");
    assert_eq!(
        error.to_string(),
        "list packages: dpkg-query's output was cut at exec's limit"
    );
}

#[tokio::test]
async fn a_failed_list_is_the_list_error() {
    let error = list("echo 'dpkg-query: error' >&2; exit 2")
        .await
        .expect_err("failed");
    let text = error.to_string();
    assert!(text.starts_with("list packages: "), "{text}");
    assert!(
        text.contains("exited with code 2") && text.contains("dpkg-query: error"),
        "{text}"
    );
}

#[tokio::test]
async fn a_hung_list_times_out() {
    let dir = tempfile::tempdir().expect("tempdir");
    let mut apt = Apt::new().with_dpkg_query(stand_in(dir.path(), "dpkg-query", "exec sleep 60"));
    apt.query_timeout = Duration::from_millis(200);
    let error = apt
        .package_list(&CancellationToken::new())
        .await
        .expect_err("timed out");
    let text = error.to_string();
    assert!(
        text.starts_with("list packages: ") && text.contains("timed out"),
        "{text}"
    );
}

#[tokio::test]
async fn a_missing_dpkg_query_is_the_list_error() {
    let dir = tempfile::tempdir().expect("tempdir");
    let error = Apt::new()
        .with_dpkg_query(dir.path().join("missing"))
        .package_list(&CancellationToken::new())
        .await
        .expect_err("failed");
    assert!(
        error
            .to_string()
            .starts_with("list packages: could not run "),
        "{error}"
    );
}

async fn policy(script: &str, name: &str) -> Result<String, PackagePolicyError> {
    let dir = tempfile::tempdir().expect("tempdir");
    let program = stand_in(dir.path(), "apt-cache", script);
    Apt::new()
        .with_apt_cache(program)
        .package_policy(name, &CancellationToken::new())
        .await
}

#[tokio::test]
async fn package_policy_runs_in_the_c_locale_and_returns_its_text() {
    let script = r#"[ "$*" = 'policy -- python3.12' ] || exit 9
[ "$LC_ALL" = C ] || exit 8
printf 'python3.12:\n  Installed: 3.12.1-1+jammy1\n *** 3.12.1-1+jammy1 100\n'"#;
    assert_eq!(
        policy(script, "python3.12").await.expect("policy"),
        "python3.12:\n  Installed: 3.12.1-1+jammy1\n *** 3.12.1-1+jammy1 100\n"
    );
}

#[tokio::test]
async fn an_unknown_package_s_policy_is_empty() {
    let script = "echo 'N: Unable to locate package nope' >&2";
    assert_eq!(policy(script, "nope").await.expect("policy"), "");
}

#[tokio::test]
async fn a_failed_policy_is_the_policy_error() {
    let error = policy("echo 'E: broken cache' >&2; exit 100", "python3.12")
        .await
        .expect_err("failed");
    let text = error.to_string();
    assert!(
        text.starts_with("query package policy python3.12: "),
        "{text}"
    );
    assert!(
        text.contains("exited with code 100") && text.contains("E: broken cache"),
        "{text}"
    );
}

#[tokio::test]
async fn a_hung_policy_times_out() {
    let dir = tempfile::tempdir().expect("tempdir");
    let mut apt = Apt::new().with_apt_cache(stand_in(dir.path(), "apt-cache", "exec sleep 60"));
    apt.query_timeout = Duration::from_millis(200);
    let error = apt
        .package_policy("x", &CancellationToken::new())
        .await
        .expect_err("timed out");
    let text = error.to_string();
    assert!(
        text.starts_with("query package policy x: ") && text.contains("timed out"),
        "{text}"
    );
}

#[test]
fn the_update_times_are_sb_gos() {
    assert_eq!(UPDATE_TIMING.attempt, Duration::from_secs(120));
    assert_eq!(UPDATE_TIMING.delay, Duration::from_secs(5));
    assert_eq!(UPDATE_TIMING.lock_retry, Duration::from_secs(5));
    assert_eq!(UPDATE_TIMING.lock_budget, Duration::from_secs(240));
}

#[test]
fn durations_read_as_go_prints_them() {
    assert_eq!(go_duration(Duration::from_secs(120)), "2m0s");
    assert_eq!(go_duration(Duration::from_secs(5)), "5s");
    assert_eq!(go_duration(Duration::from_secs(10)), "10s");
    assert_eq!(go_duration(Duration::from_secs(65)), "1m5s");
    assert_eq!(go_duration(Duration::from_millis(200)), "200ms");
}

#[test]
fn each_failure_has_its_next_step() {
    let mirror = |text: &str| next(Ending::Exited(100), text);
    assert_eq!(
        mirror("E: Failed to fetch x  Mirror sync in progress? [y]"),
        Next::MirrorError
    );
    assert_eq!(
        mirror("E: File has unexpected size (1 != 2)"),
        Next::MirrorError
    );
    assert_eq!(mirror("E: Hashes of expected file:"), Next::MirrorError);
    assert_eq!(
        mirror("E: Could not get lock /var/lib/apt/lists/lock. It is held by process 7"),
        Next::ListsLocked
    );
    assert_eq!(mirror("E: The repository x is not signed."), Next::Fail);
    assert_eq!(next(Ending::TimedOut, ""), Next::TimedOut);
    for ending in [Ending::Interrupted, Ending::Signalled(9), Ending::Exited(0)] {
        assert_eq!(
            next(ending, "Mirror sync in progress"),
            Next::Fail,
            "{ending:?}"
        );
    }
}

/// An apt-get in `dir` that logs its arguments to `calls.log` and
/// `DEBIAN_FRONTEND` and `NEEDRESTART_MODE` to `env.log`, then runs
/// `script`.
fn apt_get(dir: &Path, script: &str) -> PathBuf {
    stand_in(
        dir,
        "apt-get",
        &format!(
            "printf '%s\\n' \"$*\" >> '{calls}'\n\
             printf '%s %s\\n' \"$DEBIAN_FRONTEND\" \"$NEEDRESTART_MODE\" >> '{env}'\n\
             {script}",
            calls = dir.join("calls.log").display(),
            env = dir.join("env.log").display(),
        ),
    )
}

fn lines(dir: &Path, name: &str) -> Vec<String> {
    std::fs::read_to_string(dir.join(name))
        .unwrap_or_default()
        .lines()
        .map(str::to_string)
        .collect()
}

/// apt with `program` as apt-get and short update times: `attempt`,
/// 10 ms and 20 ms delays, a 10 ms lists-lock retry within 30 ms.
fn timed(program: PathBuf, attempt: Duration) -> Apt {
    Apt::new().with_apt_get(program).with_update_timing(
        attempt,
        Duration::from_millis(10),
        Duration::from_millis(10),
        Duration::from_millis(30),
    )
}

/// [`timed`] with 20 s attempts, so a slow stand-in on a loaded host
/// never times out.
fn quick(program: PathBuf) -> Apt {
    timed(program, Duration::from_secs(20))
}

#[tokio::test]
async fn add_repositories_names_what_it_moved() {
    let dir = tempfile::tempdir().expect("tempdir");
    let (etc_apt, var_backups) = (dir.path().join("etc/apt"), dir.path().join("var/backups"));
    std::fs::create_dir_all(etc_apt.join("sources.list.d")).expect("mkdir");
    std::fs::create_dir_all(&var_backups).expect("mkdir");
    for path in [etc_apt.join("sources.list.d"), var_backups.clone()] {
        std::fs::set_permissions(path, std::os::unix::fs::PermissionsExt::from_mode(0o755))
            .expect("chmod");
    }
    std::fs::write(etc_apt.join("sources.list.d/docker.list"), "docker\n").expect("write");
    let lsb = stand_in(
        dir.path(),
        "lsb_release",
        "echo 'No LSB modules are available.' >&2; echo jammy",
    );
    let apt = Apt::new().with_lsb_release(lsb).with_sources_roots(
        &etc_apt,
        &var_backups,
        rustix::process::geteuid().as_raw(),
    );
    let ran = in_step(async |step, _| Ok(apt.add_repositories(step, "0a1b").await?)).await;
    assert_eq!(ran.error, None, "{}", ran.screen);
    let line = format!(
        "Moved 1 entries from {} to {}",
        etc_apt.join("sources.list.d").display(),
        var_backups.join("sb/apt-sources/0a1b").display()
    );
    assert!(ran.screen.contains(&line), "{}", ran.screen);
    assert!(
        std::fs::read_to_string(etc_apt.join("sources.list"))
            .expect("read")
            .contains(" jammy main")
    );
}

#[test]
fn remove_sources_mentioning_returns_where_the_files_went() {
    let dir = tempfile::tempdir().expect("tempdir");
    let (etc_apt, var_backups) = (dir.path().join("etc/apt"), dir.path().join("var/backups"));
    std::fs::create_dir_all(etc_apt.join("sources.list.d")).expect("mkdir");
    std::fs::create_dir_all(&var_backups).expect("mkdir");
    for path in [etc_apt.join("sources.list.d"), var_backups.clone()] {
        std::fs::set_permissions(path, std::os::unix::fs::PermissionsExt::from_mode(0o755))
            .expect("chmod");
    }
    let sources_d = etc_apt.join("sources.list.d");
    std::fs::write(sources_d.join("ppa.list"), "deadsnakes/ppa\n").expect("write");
    std::fs::write(sources_d.join("docker.list"), "docker\n").expect("write");
    let apt =
        Apt::new().with_sources_roots(&etc_apt, &var_backups, rustix::process::geteuid().as_raw());
    let none = apt
        .remove_sources_mentioning("nowhere", "deadsnakes", "0a1a")
        .expect("remove nothing");
    assert_eq!(none, Vec::<PathBuf>::new());
    let moved = apt
        .remove_sources_mentioning("deadsnakes", "deadsnakes", "0a1b")
        .expect("remove");
    assert_eq!(moved, [var_backups.join("sb/deadsnakes/0a1b/ppa.list")]);
    assert!(sources_d.join("docker.list").exists());
}

#[test]
fn sources_mentioning_names_what_is_still_there() {
    let dir = tempfile::tempdir().expect("tempdir");
    let etc_apt = dir.path().join("etc/apt");
    let sources_d = etc_apt.join("sources.list.d");
    std::fs::create_dir_all(&sources_d).expect("mkdir");
    std::fs::set_permissions(
        &sources_d,
        std::os::unix::fs::PermissionsExt::from_mode(0o755),
    )
    .expect("chmod");
    std::fs::write(sources_d.join("ppa.list"), "deadsnakes/ppa\n").expect("write");
    std::fs::write(sources_d.join("docker.list"), "docker\n").expect("write");
    let apt = Apt::new().with_sources_roots(
        &etc_apt,
        dir.path().join("var/backups"),
        rustix::process::geteuid().as_raw(),
    );
    assert_eq!(
        apt.sources_mentioning("deadsnakes").expect("query"),
        [sources_d.join("ppa.list")]
    );
    assert!(sources_d.join("ppa.list").exists());
}

#[tokio::test]
async fn a_failed_codename_is_sb_gos_error() {
    let dir = tempfile::tempdir().expect("tempdir");
    let lsb = stand_in(dir.path(), "lsb_release", "echo 'broken' >&2; exit 3");
    let apt = Apt::new()
        .with_lsb_release(lsb)
        .with_sources_roots(dir.path(), dir.path(), 0);
    let ran = in_step(async |step, _| Ok(apt.add_repositories(step, "0a1b").await?)).await;
    let error = ran.error.expect("failed");
    assert!(
        error.starts_with("error getting Ubuntu release codename: "),
        "{error}"
    );
    assert!(error.contains("exited with code 3"), "{error}");
    assert_eq!(
        std::fs::read_dir(dir.path()).expect("list").count(),
        1,
        "only the stand-in"
    );
}

#[tokio::test]
async fn the_roots_owner_is_the_one_checked() {
    let dir = tempfile::tempdir().expect("tempdir");
    let sources_d = dir.path().join("sources.list.d");
    std::fs::create_dir(&sources_d).expect("mkdir");
    std::fs::set_permissions(
        &sources_d,
        std::os::unix::fs::PermissionsExt::from_mode(0o755),
    )
    .expect("chmod");
    let lsb = stand_in(dir.path(), "lsb_release", "echo jammy");
    let other = rustix::process::geteuid().as_raw() + 1;
    let apt = Apt::new()
        .with_lsb_release(lsb)
        .with_sources_roots(dir.path(), dir.path(), other);
    let ran = in_step(async |step, _| Ok(apt.add_repositories(step, "0a1b").await?)).await;
    assert_eq!(
        ran.error.expect("refused"),
        format!(
            "refusing to clean {}: not owned by root",
            sources_d.display()
        )
    );
}

#[tokio::test]
async fn a_hung_codename_times_out() {
    let dir = tempfile::tempdir().expect("tempdir");
    let lsb = stand_in(dir.path(), "lsb_release", "exec sleep 60");
    let mut apt = Apt::new()
        .with_lsb_release(lsb)
        .with_sources_roots(dir.path(), dir.path(), 0);
    apt.codename_timeout = Duration::from_millis(200);
    let ran = in_step(async |step, _| Ok(apt.add_repositories(step, "0a1b").await?)).await;
    let error = ran.error.expect("timed out");
    assert!(
        error.starts_with("error getting Ubuntu release codename: ") && error.contains("timed out"),
        "{error}"
    );
}

#[tokio::test]
async fn what_moved_is_reported_when_a_later_move_fails() {
    let dir = tempfile::tempdir().expect("tempdir");
    let (etc_apt, var_backups) = (dir.path().join("etc/apt"), dir.path().join("var/backups"));
    std::fs::create_dir_all(etc_apt.join("sources.list.d")).expect("mkdir");
    std::fs::create_dir_all(&var_backups).expect("mkdir");
    for path in [etc_apt.join("sources.list.d"), var_backups.clone()] {
        std::fs::set_permissions(path, std::os::unix::fs::PermissionsExt::from_mode(0o755))
            .expect("chmod");
    }
    for name in ["a.list", "b.list"] {
        std::fs::write(etc_apt.join("sources.list.d").join(name), "x\n").expect("write");
    }
    let lsb = stand_in(dir.path(), "lsb_release", "echo jammy");
    let mut apt = Apt::new().with_lsb_release(lsb).with_sources_roots(
        &etc_apt,
        &var_backups,
        rustix::process::geteuid().as_raw(),
    );
    apt.sources.rename = |from, name, to, new| {
        if name == c"b.list" {
            Err(rustix::io::Errno::PERM)
        } else {
            rustix::fs::renameat(from, name, to, new)
        }
    };
    let ran = in_step(async |step, _| Ok(apt.add_repositories(step, "0a1b").await?)).await;
    assert!(ran.error.expect("failed").starts_with("error moving "));
    let line = format!(
        "Moved 1 entries from {} to {}",
        etc_apt.join("sources.list.d").display(),
        var_backups.join("sb/apt-sources/0a1b").display()
    );
    assert!(ran.screen.contains(&line), "{}", ran.screen);
}

#[test]
fn the_codename_limit_is_five_seconds() {
    assert_eq!(CODENAME_TIMEOUT, Duration::from_secs(5));
}

const POLICY: &str = "-o Dpkg::Options::=--force-confdef -o Dpkg::Options::=--force-confold";

#[tokio::test]
async fn install_runs_sb_gos_policy_with_apt_s_lock_wait() {
    let dir = tempfile::tempdir().expect("tempdir");
    let apt = quick(apt_get(dir.path(), "exit 0"));
    let ran = in_step(async |step, _| apt.install(step, &["libpq-dev", "git"]).await).await;
    assert_eq!(ran.error, None, "{}", ran.screen);
    assert_eq!(
        lines(dir.path(), "calls.log"),
        [format!(
            "{POLICY} -o DPkg::Lock::Timeout=240 install -y libpq-dev git"
        )]
    );
    assert_eq!(lines(dir.path(), "env.log"), ["noninteractive l"]);
}

#[tokio::test]
async fn remove_and_autoremove_wait_for_the_lock_too() {
    let dir = tempfile::tempdir().expect("tempdir");
    let apt = quick(apt_get(dir.path(), "exit 0"));
    let ran = in_step(async |step, _| {
        apt.remove(step, &["python3.12"]).await?;
        apt.autoremove(step).await
    })
    .await;
    assert_eq!(ran.error, None, "{}", ran.screen);
    assert_eq!(
        lines(dir.path(), "calls.log"),
        [
            format!("{POLICY} -o DPkg::Lock::Timeout=240 remove -y python3.12"),
            format!("{POLICY} -o DPkg::Lock::Timeout=240 autoremove -y"),
        ]
    );
    assert_eq!(lines(dir.path(), "env.log"), ["noninteractive l"; 2]);
}

#[tokio::test]
async fn a_failed_install_is_sb_gos_error_over_exec_s() {
    let dir = tempfile::tempdir().expect("tempdir");
    let apt = quick(apt_get(
        dir.path(),
        "echo 'E: Unable to locate package nope' >&2; exit 23",
    ));
    let ran = in_step(async |step, _| apt.install(step, &["git", "nope"]).await).await;
    let error = ran.error.expect("failed");
    assert!(
        error.starts_with("failed to install packages 'git, nope': "),
        "{error}"
    );
    assert!(error.contains("exited with code 23"), "{error}");
    assert!(
        ran.screen.contains("E: Unable to locate package nope"),
        "{}",
        ran.screen
    );
}

#[tokio::test]
async fn update_has_no_lock_timeout_and_succeeds_at_once() {
    let dir = tempfile::tempdir().expect("tempdir");
    let apt = quick(apt_get(dir.path(), "exit 0"));
    let ran = in_step(async |step, _| apt.update_lists(step).await).await;
    assert_eq!(ran.error, None, "{}", ran.screen);
    assert_eq!(lines(dir.path(), "calls.log"), [format!("{POLICY} update")]);
    assert_eq!(lines(dir.path(), "env.log"), ["noninteractive l"]);
}

/// A script that fails its first `failures` runs with `stderr` (exit
/// 100), counting runs in `count`, and exits 0 after.
fn failing(dir: &Path, failures: u32, stderr: &str) -> String {
    format!(
        "n=$(cat '{count}' 2>/dev/null || echo 0); n=$((n+1)); echo $n > '{count}'\n\
         if [ $n -le {failures} ]; then echo '{stderr}' >&2; exit 100; fi\n\
         exit 0",
        count = dir.join("count").display(),
    )
}

const MIRROR: &str =
    "E: Failed to fetch x  File has unexpected size (1 != 2). Mirror sync in progress? [y]";
const LOCKED: &str =
    "E: Could not get lock /var/lib/apt/lists/lock. It is held by process 7 (apt-get)";

#[tokio::test]
async fn a_mirror_error_twice_is_retried_with_sb_gos_lines() {
    let dir = tempfile::tempdir().expect("tempdir");
    let apt = quick(apt_get(dir.path(), &failing(dir.path(), 2, MIRROR)));
    let ran = in_step(async |step, _| apt.update_lists(step).await).await;
    assert_eq!(ran.error, None, "{}", ran.screen);
    assert_eq!(lines(dir.path(), "calls.log").len(), 3);
    for line in [
        "apt-get update failed (attempt 1/3), retrying in 10ms due to transient mirror sync error...",
        "apt-get update failed (attempt 2/3), retrying in 20ms due to transient mirror sync error...",
    ] {
        assert!(ran.screen.contains(line), "{line}: {}", ran.screen);
    }
}

#[tokio::test]
async fn a_mirror_error_three_times_fails() {
    let dir = tempfile::tempdir().expect("tempdir");
    let apt = quick(apt_get(dir.path(), &failing(dir.path(), 9, MIRROR)));
    let ran = in_step(async |step, _| apt.update_lists(step).await).await;
    let error = ran.error.expect("failed");
    assert!(
        error.starts_with("failed to update package lists: "),
        "{error}"
    );
    assert!(error.contains("exited with code 100"), "{error}");
    assert_eq!(lines(dir.path(), "calls.log").len(), 3);
}

#[tokio::test]
async fn another_error_is_not_retried() {
    let dir = tempfile::tempdir().expect("tempdir");
    let script = failing(dir.path(), 9, "E: The repository x is not signed.");
    let apt = quick(apt_get(dir.path(), &script));
    let ran = in_step(async |step, _| apt.update_lists(step).await).await;
    assert!(ran.error.is_some());
    assert_eq!(lines(dir.path(), "calls.log").len(), 1);
}

#[tokio::test]
async fn a_hung_update_times_out_three_times() {
    let dir = tempfile::tempdir().expect("tempdir");
    let apt = timed(
        apt_get(dir.path(), "exec sleep 30"),
        Duration::from_millis(200),
    );
    let ran = in_step(async |step, _| apt.update_lists(step).await).await;
    let error = ran.error.expect("failed");
    assert!(
        error.starts_with("failed to update package lists: "),
        "{error}"
    );
    assert!(error.contains("timed out"), "{error}");
    assert_eq!(lines(dir.path(), "calls.log").len(), 3);
    assert!(
        ran.screen
            .contains("apt-get update timed out after 200ms (attempt 1/3), retrying in 10ms..."),
        "{}",
        ran.screen
    );
}

#[tokio::test]
async fn a_locked_lists_waits_outside_the_attempts() {
    let dir = tempfile::tempdir().expect("tempdir");
    // Locked twice, then mirror errors from the third run on: two
    // lock waits, then the three attempts.
    let script = format!(
        "n=$(cat '{count}' 2>/dev/null || echo 0); n=$((n+1)); echo $n > '{count}'\n\
         if [ $n -le 2 ]; then echo '{LOCKED}' >&2; exit 100; fi\n\
         echo '{MIRROR}' >&2; exit 100",
        count = dir.path().join("count").display(),
    );
    let apt = quick(apt_get(dir.path(), &script));
    let ran = in_step(async |step, _| apt.update_lists(step).await).await;
    assert!(ran.error.is_some());
    assert_eq!(lines(dir.path(), "calls.log").len(), 5);
}

#[tokio::test]
async fn a_lock_held_past_the_budget_fails() {
    let dir = tempfile::tempdir().expect("tempdir");
    let apt = quick(apt_get(dir.path(), &failing(dir.path(), 99, LOCKED)));
    let ran = in_step(async |step, _| apt.update_lists(step).await).await;
    let error = ran.error.expect("failed");
    assert!(
        error.starts_with("failed to update package lists: "),
        "{error}"
    );
    // 30 ms of 10 ms waits: three more tries after the first.
    assert_eq!(lines(dir.path(), "calls.log").len(), 4);
}

/// SIGINT's number, as the runner's signal handler passes it.
const SIGINT: i32 = 2;

#[tokio::test]
async fn an_interrupted_attempt_is_never_retried() {
    let dir = tempfile::tempdir().expect("tempdir");
    let apt = Apt::new()
        .with_apt_get(apt_get(dir.path(), "exec sleep 30"))
        .with_update_timing(
            Duration::from_secs(20),
            Duration::from_millis(10),
            Duration::from_millis(10),
            Duration::from_millis(30),
        );
    let calls = dir.path().join("calls.log");
    let calls_dir = dir.path().to_path_buf();
    let ran = in_step(async |step, shutdown| {
        let (result, ()) = tokio::join!(apt.update_lists(step), async {
            // Once the attempt runs: the stand-in has logged its call
            // (its line, not only the file).
            tokio::time::timeout(Duration::from_secs(20), async {
                while lines(&calls_dir, "calls.log").is_empty() {
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
            })
            .await
            .unwrap_or_else(|_| panic!("{} never had the call", calls.display()));
            shutdown.signalled(SIGINT);
        });
        result
    })
    .await;
    let error = ran.error.expect("failed");
    assert!(error.contains("was interrupted"), "{error}");
    assert_eq!(lines(dir.path(), "calls.log").len(), 1);
}

#[tokio::test]
async fn ctrl_c_during_the_delay_is_sb_gos_cancelled_error() {
    let dir = tempfile::tempdir().expect("tempdir");
    let apt = Apt::new()
        .with_apt_get(apt_get(dir.path(), &failing(dir.path(), 9, MIRROR)))
        .with_update_timing(
            Duration::from_secs(20),
            Duration::from_secs(20),
            Duration::from_millis(10),
            Duration::from_millis(30),
        );
    let term = indicatif::InMemoryTerm::new(60, 400);
    let screen = term.clone();
    let ran = in_step_on(term, async |step, shutdown| {
        let (result, ()) = tokio::join!(apt.update_lists(step), async {
            // In the 20 s delay: the first attempt has failed and its
            // retry line is on the screen.
            tokio::time::timeout(Duration::from_secs(20), async {
                while !screen.contents().contains("retrying in 20s") {
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
            })
            .await
            .unwrap_or_else(|_| panic!("no retry line within 20 s\n{}", screen.contents()));
            shutdown.signalled(SIGINT);
        });
        result
    })
    .await;
    assert_eq!(
        ran.error.as_deref(),
        Some("failed to update package lists: context cancelled during retry: interrupted")
    );
    assert_eq!(lines(dir.path(), "calls.log").len(), 1);
}
