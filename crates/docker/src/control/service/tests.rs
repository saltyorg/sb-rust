use std::path::Path;
use std::time::{Duration, Instant};

use super::*;
use crate::control::systemctl;

/// A controller whose unit file exists, with `script` as `systemctl`.
fn controller(dir: &Path, script: &str) -> Controller {
    let unit = dir.join("unit.service");
    std::fs::write(&unit, "").expect("unit");
    Controller::saltbox()
        .expect("client")
        .with_unit_file(unit)
        .with_systemctl(systemctl(dir, script))
        .with_check_timeout(Duration::from_secs(5))
}

async fn check(c: &Controller) -> Result<(), ControlError> {
    c.check_service(&CancellationToken::new()).await
}

/// Ready only for exit 0 and `active`, whitespace trimmed.
#[tokio::test]
async fn active_is_ready() {
    for script in ["echo active", "printf '  active \\n\\n'"] {
        let dir = tempfile::tempdir().expect("dir");
        assert_eq!(
            check(&controller(dir.path(), script)).await,
            Ok(()),
            "{script}"
        );
    }
}

/// Any other answer, exit, a failure to run it or a timeout is sb-go's
/// "not running", one plain variant (exec's outcome is logged, not
/// chained, so the failure block shows sb-go's text alone).
#[tokio::test]
async fn anything_else_is_not_running() {
    for script in [
        "echo inactive; exit 3",
        "echo active; exit 1",
        "echo inactive",
        "echo activating",
        "kill -KILL $$",
    ] {
        let dir = tempfile::tempdir().expect("dir");
        let err = check(&controller(dir.path(), script))
            .await
            .expect_err(script);
        assert_eq!(err, ControlError::NotRunning, "{script}");
        assert!(dir.path().join("ran").exists(), "{script}: it ran");
    }
    assert_eq!(
        ControlError::NotRunning.to_string(),
        "the Docker controller service is not running"
    );
    // No program there.
    let dir = tempfile::tempdir().expect("dir");
    let c =
        controller(dir.path(), "echo active").with_systemctl(dir.path().join("no-such-systemctl"));
    assert_eq!(check(&c).await, Err(ControlError::NotRunning));
    // Past the limit: stopped, and "not running" soon after.
    let dir = tempfile::tempdir().expect("dir");
    let c = controller(dir.path(), "exec sleep 30").with_check_timeout(Duration::from_millis(200));
    let started = Instant::now();
    assert_eq!(check(&c).await, Err(ControlError::NotRunning));
    assert!(started.elapsed() < Duration::from_secs(3));
}

/// No unit file, or a link to none (followed, as Go's `os.Stat`):
/// sb-go's "does not exist", and `systemctl` isn't run.
#[tokio::test]
async fn a_missing_unit_file_is_no_service() {
    let dir = tempfile::tempdir().expect("dir");
    let c = controller(dir.path(), "echo active").with_unit_file(dir.path().join("none"));
    assert_eq!(check(&c).await, Err(ControlError::NoService));
    let link = dir.path().join("dangling.service");
    std::os::unix::fs::symlink(dir.path().join("none"), &link).expect("link");
    let c = c.with_unit_file(link);
    assert_eq!(check(&c).await, Err(ControlError::NoService));
    assert!(!dir.path().join("ran").exists());
    assert_eq!(
        ControlError::NoService.to_string(),
        "the Docker controller service does not exist"
    );
}

/// Another stat error (a path through a regular file): sb-go's text,
/// naming the path; `systemctl` isn't run.
#[tokio::test]
async fn another_stat_error_names_the_path() {
    let dir = tempfile::tempdir().expect("dir");
    let file = dir.path().join("file");
    std::fs::write(&file, "").expect("file");
    let unit = file.join("unit.service");
    let c = controller(dir.path(), "echo active").with_unit_file(&unit);
    let err = check(&c).await.expect_err("stat");
    assert!(matches!(err, ControlError::Stat(_)), "{err:?}");
    let shown = err.to_string();
    let expected = format!("error checking service status: stat {}: ", unit.display());
    assert!(shown.starts_with(&expected), "{shown}");
    assert!(shown.len() > expected.len(), "{shown}");
    assert!(!dir.path().join("ran").exists());
}

/// Cancelled while `systemctl` runs: exec stops it, and the check
/// passes the interruption on rather than calling it "not running".
#[tokio::test]
async fn a_cancelled_check_is_interrupted() {
    let dir = tempfile::tempdir().expect("dir");
    let c = controller(dir.path(), "exec sleep 30");
    let token = CancellationToken::new();
    let cancel = token.clone();
    let ran = dir.path().join("ran");
    tokio::spawn(async move {
        while !ran.exists() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        cancel.cancel();
    });
    let started = Instant::now();
    assert_eq!(
        c.check_service(&token).await,
        Err(ControlError::Interrupted)
    );
    assert!(started.elapsed() < Duration::from_secs(3));
}
