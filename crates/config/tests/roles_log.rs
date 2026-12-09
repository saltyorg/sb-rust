//! The role resolver's run-log records (the announcement-conditions spec,
//! "Inputs" and "Guards"): a role sb can't read, a tripped guard and an
//! inventory sb can't read are each recorded once with the reason,
//! however often an answer needs them. A test binary of its own: tracing caches
//! each callsite's interest process-wide
//! (<https://docs.rs/tracing-core/0.1.36/tracing_core/callsite/index.html>).

use std::fmt::Write as _;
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

/// A Saltbox checkout with `all.yml` and role `sonarr` (multi, with
/// paths).
fn sonarr_checkout() -> tempfile::TempDir {
    let dir = tempfile::tempdir().expect("temp dir");
    put(
        dir.path(),
        "roles/sonarr/meta/saltbox_role.yml",
        "schema: 1\ninstances:\n  multi: [\"sonarr\"]\npaths:\n  folder: \"{name}\"\n  location: \"{appdata}/{folder}\"\n",
    );
    put(
        dir.path(),
        "inventories/group_vars/all.yml",
        "server_root_path: \"/\"\nserver_appdata_path: \"{{ server_root_path | regex_replace('\\\\/$', '') + '/opt' }}\"\n",
    );
    dir
}

#[test]
fn values_from_saltboxs_config_files_stay_out_of_reasons_and_the_log() {
    let dir = sonarr_checkout();
    put(
        dir.path(),
        "inventories/host_vars/localhost.yml",
        "sonarr_role_paths_location: \"/x/{{ pin }}\"\n",
    );
    put(
        dir.path(),
        "accounts.yml",
        "pin: 07531\ntoken: secret-token-value\n",
    );
    let roles = Roles::saltbox(dir.path());
    let mut reasons = Vec::new();
    let log = logged(|| {
        let resolver = Resolver::new(dir.path());
        reasons.push(
            resolver
                .location(&roles, "sonarr", "sonarr")
                .expect_err("not a string")
                .to_string(),
        );
    });
    put(
        dir.path(),
        "accounts.yml",
        "token: secret-token-value\ntoken: secret-token-value@\n",
    );
    let log = log
        + &logged(|| {
            let resolver = Resolver::new(dir.path());
            reasons.push(
                resolver
                    .location(&roles, "sonarr", "sonarr")
                    .expect_err("unreadable")
                    .to_string(),
            );
        });
    for (config, reason) in [
        ("token: \"x{{ 'secret-token-value' }}\"\n", "a template"),
        ("token: secret-token-value\n", "not absolute"),
    ] {
        put(dir.path(), "accounts.yml", config);
        put(
            dir.path(),
            "inventories/host_vars/localhost.yml",
            "sonarr_role_paths_location: \"{{ token }}\"\n",
        );
        let resolver = Resolver::new(dir.path());
        reasons.push(
            resolver
                .location(&roles, "sonarr", "sonarr")
                .expect_err(reason)
                .to_string(),
        );
    }
    for text in reasons.iter().chain([&log]) {
        assert!(!text.contains("07531"), "{text}");
        assert!(!text.contains("secret-token-value"), "{text}");
    }
    assert_eq!(
        reasons[0],
        "`pin`: its value in Saltbox's config files isn't a string sb reads"
    );
    assert_eq!(
        log.matches("config files unknown to the role resolver")
            .count(),
        1,
        "{log}"
    );
}

#[test]
fn nested_config_values_stay_out_of_reasons_debug_and_the_log() {
    let dir = sonarr_checkout();
    let roles = Roles::saltbox(dir.path());
    let mut reasons = Vec::new();
    let mut debug = String::new();
    for (config, reason) in [
        (
            "user:\n  pass: \"p{{ x | y }}nested-secret\"\n",
            "a template",
        ),
        (
            "user:\n  pass: \"{{ nested_secret }}\"\n",
            "a missing reference",
        ),
        ("user:\n  pass: 07531\n", "not a string"),
        ("user:\n  pass: nested-secret\n", "not absolute"),
    ] {
        put(dir.path(), "accounts.yml", config);
        put(
            dir.path(),
            "inventories/host_vars/localhost.yml",
            "sonarr_role_paths_location: \"{{ user.pass }}\"\n",
        );
        let resolver = Resolver::new(dir.path());
        reasons.push(
            resolver
                .location(&roles, "sonarr", "sonarr")
                .expect_err(reason)
                .to_string(),
        );
        write!(debug, "{resolver:?}").expect("a String takes any text");
    }
    put(
        dir.path(),
        "accounts.yml",
        "user:\n  pass: nested-secret\n  pass: nested-secret\n",
    );
    let log = logged(|| {
        let resolver = Resolver::new(dir.path());
        reasons.push(
            resolver
                .location(&roles, "sonarr", "sonarr")
                .expect_err("unreadable")
                .to_string(),
        );
    });
    assert!(debug.starts_with("Resolver { saltbox: "), "{debug}");
    put(
        dir.path(),
        "accounts.yml",
        "sonarr_instances: [sonarr, 07531]\n",
    );
    let reason = Resolver::new(dir.path())
        .instances(&roles, "sonarr")
        .expect_err("not a string")
        .to_string();
    assert_eq!(
        reason,
        "`sonarr_instances[1]`: its value in Saltbox's config files isn't a string sb reads"
    );
    for text in reasons.iter().chain([&log, &debug]) {
        assert!(!text.contains("07531"), "{text}");
        assert!(!text.contains("nested-secret"), "{text}");
        assert!(!text.contains("nested_secret"), "{text}");
    }
    assert_eq!(
        log.matches("config files unknown to the role resolver")
            .count(),
        1,
        "{log}"
    );
}
