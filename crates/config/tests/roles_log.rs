//! The role metadata reader's run-log record (the announcement-conditions
//! spec, "Inputs"): a role sb can't read is recorded once with its reason,
//! however often it's asked for. A test binary of its own: tracing caches
//! each callsite's interest process-wide
//! (<https://docs.rs/tracing-core/0.1.36/tracing_core/callsite/index.html>).

use std::io::Write;
use std::sync::{Arc, Mutex};

use sb_config::roles::Roles;

/// A log writer the test can read back (as `run_log.rs`).
#[derive(Clone, Default)]
struct Captured(Arc<Mutex<Vec<u8>>>);

impl Captured {
    fn text(&self) -> String {
        String::from_utf8_lossy(&self.0.lock().expect("lock")).into_owned()
    }
}

impl Write for Captured {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0.lock().expect("lock").extend_from_slice(bytes);
        Ok(bytes.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

#[test]
fn unknown_roles_are_recorded_once_with_their_reason() {
    let dir = tempfile::tempdir().expect("temp dir");
    let file = dir.path().join("roles/invented/meta/saltbox_role.yml");
    std::fs::create_dir_all(file.parent().expect("parent")).expect("mkdir");
    std::fs::write(&file, "schema: 2\n").expect("write");
    let captured = Captured::default();
    let writer = captured.clone();
    let subscriber = tracing_subscriber::fmt()
        .with_writer(move || writer.clone())
        .with_max_level(tracing::Level::TRACE)
        .with_ansi(false)
        .finish();
    tracing::subscriber::with_default(subscriber, || {
        let roles = Roles::saltbox(dir.path());
        for _ in 0..3 {
            assert!(roles.metadata("invented").is_err());
        }
    });
    let log = captured.text();
    assert_eq!(log.matches("role metadata unknown").count(), 1, "{log}");
    assert!(
        log.contains("role=\"invented\"") || log.contains("role=invented"),
        "{log}"
    );
    assert!(log.contains("isn't a version sb supports"), "{log}");
}
