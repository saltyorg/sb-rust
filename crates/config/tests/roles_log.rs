//! The role resolver's run-log records (the announcement-conditions spec,
//! "Inputs" and "Guards"): a role sb can't read, a tripped guard and an
//! inventory sb can't read are each recorded once with the reason,
//! however often an answer needs them. A test binary of its own: tracing caches
//! each callsite's interest process-wide
//! (<https://docs.rs/tracing-core/0.1.36/tracing_core/callsite/index.html>).

use std::io::Write;
use std::sync::{Arc, Mutex};

use sb_config::roles::{Resolver, Roles};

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

/// What `run` logged, as text.
fn logged(run: impl FnOnce()) -> String {
    let captured = Captured::default();
    let writer = captured.clone();
    let subscriber = tracing_subscriber::fmt()
        .with_writer(move || writer.clone())
        .with_max_level(tracing::Level::TRACE)
        .with_ansi(false)
        .finish();
    tracing::subscriber::with_default(subscriber, run);
    captured.text()
}

/// `text` at `root/relative`, its folders made.
fn put(root: &std::path::Path, relative: &str, text: &str) {
    let path = root.join(relative);
    std::fs::create_dir_all(path.parent().expect("parent")).expect("mkdir");
    std::fs::write(path, text).expect("write");
}

#[test]
fn resolver_guards_and_inventory_are_recorded_once() {
    let dir = tempfile::tempdir().expect("temp dir");
    put(
        dir.path(),
        "roles/invented/meta/saltbox_role.yml",
        "schema: 1\ninstances:\n  single: \"invented\"\n",
    );
    let roles = Roles::saltbox(dir.path());
    let log = logged(|| {
        let resolver = Resolver::new(dir.path());
        for _ in 0..3 {
            assert!(resolver.instances(&roles, "invented").is_err());
        }
    });
    assert_eq!(
        log.matches("role resolver guard tripped").count(),
        1,
        "{log}"
    );
    assert!(log.contains("all.yml isn't there"), "{log}");
    put(
        dir.path(),
        "inventories/group_vars/all.yml",
        "server_root_path: \"/\"\nserver_appdata_path: \"{{ server_root_path | regex_replace('\\\\/$', '') + '/opt' }}\"\n",
    );
    put(
        dir.path(),
        "inventories/host_vars/localhost.yml",
        "a: 1\na: 2\n",
    );
    let log = logged(|| {
        let resolver = Resolver::new(dir.path());
        for _ in 0..3 {
            assert!(resolver.instances(&roles, "invented").is_err());
        }
    });
    assert_eq!(
        log.matches("inventory unknown to the role resolver")
            .count(),
        1,
        "{log}"
    );
    assert!(!log.contains("guard tripped"), "{log}");
}

#[test]
fn unknown_roles_are_recorded_once_with_their_reason() {
    let dir = tempfile::tempdir().expect("temp dir");
    let file = dir.path().join("roles/invented/meta/saltbox_role.yml");
    std::fs::create_dir_all(file.parent().expect("parent")).expect("mkdir");
    std::fs::write(&file, "schema: 2\n").expect("write");
    let log = logged(|| {
        let roles = Roles::saltbox(dir.path());
        for _ in 0..3 {
            assert!(roles.metadata("invented").is_err());
        }
    });
    assert_eq!(log.matches("role metadata unknown").count(), 1, "{log}");
    assert!(
        log.contains("role=\"invented\"") || log.contains("role=invented"),
        "{log}"
    );
    assert!(log.contains("isn't a version sb supports"), "{log}");
}
