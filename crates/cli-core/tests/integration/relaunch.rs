//! The root relaunch execs `sudo` (spec: startup step 3; success
//! criterion 3).
//!
//! The test re-runs this binary as the child with a fake `sudo` first on
//! `PATH`. The fake records its arguments and exits 7, so the parent sees
//! what sudo was given and that its exit code became the child's own (exec
//! replaces the process; nothing of the child runs afterwards).

use std::path::Path;
use std::process::Command;

use sb_cli_core::root::relaunch_as_root;

const CHILD: &str = "SB_RELAUNCH_CHILD";

#[test]
fn relaunch_execs_sudo_with_the_same_arguments() {
    // Re-exec marker set only by this test's parent invocation.
    if let Some(record) = std::env::var_os(CHILD) {
        // In the child: relaunch with arguments that must reach sudo as is.
        let err = relaunch_as_root(
            Path::new("/usr/local/bin/sb"),
            &["update".into(), "--yes".into()],
        );
        // Only reached if exec failed.
        std::fs::write(record, format!("exec failed: {err}")).expect("write");
        std::process::exit(99);
    }
    let dir = tempfile::tempdir().expect("temp dir");
    let record = dir.path().join("args");
    let sudo = dir.path().join("sudo");
    sb_cli_core::testing::write_program(
        &sudo,
        "#!/bin/sh\nprintf '%s\\n' \"$@\" \"SB_RELAUNCHED=$SB_RELAUNCHED\" > \"$SB_RELAUNCH_CHILD\"\nexit 7\n",
    );
    let path = format!(
        "{}:{}",
        dir.path().display(),
        // Prepends the test's fake sudo directory ahead of the inherited PATH.
        std::env::var("PATH").unwrap_or_default()
    );
    let out = Command::new(std::env::current_exe().expect("test binary"))
        .args([
            "relaunch::relaunch_execs_sudo_with_the_same_arguments",
            "--exact",
            "--quiet",
        ])
        .env(CHILD, &record)
        // Hermetic: the record must show sb sets no relaunch marker.
        .env_remove("SB_RELAUNCHED")
        .env("PATH", path)
        .output()
        .expect("run child");
    // Read first: when exec fails the child writes its error there.
    let recorded =
        std::fs::read_to_string(&record).unwrap_or_else(|e| format!("<nothing recorded: {e}>"));
    assert_eq!(
        out.status.code(),
        Some(7),
        // libtest reports a child's panic on its stdout.
        "exit code is sudo's own; the record: {recorded}\nthe child: {out:?}"
    );
    assert_eq!(
        recorded,
        "-u\nroot\n--preserve-env=VISUAL,EDITOR,SB_COLOR_PROFILE,NO_COLOR\n/usr/local/bin/sb\nupdate\n--yes\nSB_RELAUNCHED=\n"
    );
}
