use super::*;
use std::os::unix::process::{CommandExt, ExitStatusExt};

/// The forced exit's hook SIGKILLs a live group with members; only the
/// group this test made, its id the child's pid. It kills every group
/// in the process-wide sets, as does the attached test below: each
/// test's children are only ever these two `sleep`s, which both
/// expect SIGKILL; any other child belongs in tests/ (its own process).
#[test]
fn the_forced_exit_kills_live_groups() {
    let mut child = std::process::Command::new("sleep")
        .arg("30")
        .process_group(0)
        .spawn()
        .expect("sleep");
    let group = Group::of(child.id()).expect("group");
    assert_eq!(
        rustix::process::getpgid(Some(group.id)).expect("getpgid"),
        group.id
    );
    kill_live_groups();
    let status = child.wait().expect("wait");
    // Reaped: a failing check below mustn't signal its id again.
    let mut group = group;
    group.reaped();
    assert_eq!(status.signal(), Some(9), "{status:?}");
    drop(group);
    assert!(!live().contains(&i32::try_from(child.id()).expect("pid")));
}

/// The forced exit SIGKILLs a registered attached child's pid, and the
/// registration ends with its guard.
#[test]
fn the_forced_exit_kills_attached_children() {
    let mut child = std::process::Command::new("sleep")
        .arg("30")
        .spawn()
        .expect("sleep");
    let registered = AttachedPid::new(Some(child.id()));
    let pid = i32::try_from(child.id()).expect("pid");
    assert!(attached().contains_key(&pid), "registered");
    kill_live_groups();
    // Deregistered before the reap here (`attached` does it after,
    // which its pidfd makes safe).
    drop(registered);
    let status = child.wait().expect("wait");
    assert_eq!(status.signal(), Some(9), "{status:?}");
    assert!(!attached().contains_key(&pid));
}

/// A log writer that blocks until its gate opens (or 10 s pass): a
/// stuck disk under the run log.
struct Stuck(std::sync::Arc<(Mutex<bool>, std::sync::Condvar)>);

impl std::io::Write for Stuck {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        let (open, opened) = &*self.0;
        let guard = open.lock().unwrap_or_else(PoisonError::into_inner);
        let _ = opened
            .wait_timeout_while(guard, Duration::from_secs(10), |open| !*open)
            .unwrap_or_else(PoisonError::into_inner);
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// `child`'s status once it has ended, or `None` after 5 s.
fn ended(child: &mut std::process::Child) -> Option<std::process::ExitStatus> {
    let until = std::time::Instant::now() + Duration::from_secs(5);
    while std::time::Instant::now() < until {
        if let Some(status) = child.try_wait().expect("try_wait") {
            return Some(status);
        }
        std::thread::sleep(POLL);
    }
    None
}

/// With the hook's first log line stuck in its writer, the attached
/// child and the live group have both had their SIGKILL. Both
/// children expect SIGKILL, as the tests above say.
#[test]
fn the_forced_exit_kills_everything_before_it_logs() {
    let mut attached_child = std::process::Command::new("sleep")
        .arg("30")
        .spawn()
        .expect("sleep");
    let registered = AttachedPid::new(Some(attached_child.id()));
    let mut grouped = std::process::Command::new("sleep")
        .arg("30")
        .process_group(0)
        .spawn()
        .expect("sleep");
    let mut group = Group::of(grouped.id()).expect("group");
    let gate = std::sync::Arc::new((Mutex::new(false), std::sync::Condvar::new()));
    let writer_gate = std::sync::Arc::clone(&gate);
    let subscriber = tracing_subscriber::fmt()
        .with_max_level(tracing::Level::DEBUG)
        .with_writer(move || Stuck(std::sync::Arc::clone(&writer_gate)))
        .finish();
    let hook = std::thread::spawn(move || {
        tracing::subscriber::with_default(subscriber, kill_live_groups);
    });
    let attached_status = ended(&mut attached_child);
    let grouped_status = ended(&mut grouped);
    // Open the gate, so a hook still stuck finishes its kills.
    *gate.0.lock().unwrap_or_else(PoisonError::into_inner) = true;
    gate.1.notify_all();
    hook.join().expect("hook");
    let attached_end = attached_status.ok_or("not killed while the log was stuck");
    let attached_status = attached_status.unwrap_or_else(|| attached_child.wait().expect("wait"));
    drop(registered);
    let grouped_end = grouped_status.ok_or("not killed while the log was stuck");
    let grouped_status = grouped.wait().expect("wait");
    group.reaped();
    drop(group);
    assert_eq!(attached_status.signal(), Some(9), "{attached_status:?}");
    assert_eq!(grouped_status.signal(), Some(9), "{grouped_status:?}");
    assert!(attached_end.is_ok(), "attached: {attached_end:?}");
    assert!(grouped_end.is_ok(), "the group: {grouped_end:?}");
}
