//! The announcement gate's run-log records (the announcement-conditions
//! spec, "Deciding an entry" and "The file's version"): an entry hidden for
//! an invalid condition names itself and the problem (decision D3), and a
//! file whose contract version sb doesn't support is recorded once, not
//! once per entry (D22). A test binary of its own: tracing caches each
//! callsite's interest process-wide
//! (<https://docs.rs/tracing-core/0.1.36/tracing_core/callsite/index.html>).

use std::io::Write;
use std::sync::{Arc, Mutex};

use sb_ops::announcements::conditions::{Conditions, Context, Problem};
use sb_ops::announcements::{Announcement, applies, load};
use sb_ops::{Checkout, Checkouts};

/// A context whose Saltbox root has no inventory.
fn context() -> Context {
    Context::new(&Checkouts::new(
        std::path::Path::new("/nonexistent-invented-root"),
        None,
    ))
}

/// A log writer the test can read back (as sb-config's `facts_log.rs`).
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

#[test]
fn a_hidden_entry_names_itself_and_its_problem() {
    let entry = Announcement {
        date: "2027-01-10".to_string(),
        title: "Invented title".to_string(),
        conditions: Conditions::Invalid(Problem {
            path: "conditions[0].any[1]".to_string(),
            code: "ANN-C004",
            message: "unknown kind `nope`".to_string(),
        }),
        ..Announcement::default()
    };
    let text = logged(|| assert!(!applies(Checkout::Saltbox, &context(), &entry)));
    assert_eq!(text.lines().count(), 1, "{text}");
    for part in [
        "WARN",
        "announcement hidden: invalid condition",
        "date=2027-01-10",
        "title=Invented title",
        "condition=conditions[0].any[1]",
        "problem=unknown kind `nope`",
    ] {
        assert!(text.contains(part), "{part} in {text}");
    }
}

#[test]
fn an_unsupported_version_is_recorded_once_per_file() {
    let dir = tempfile::tempdir().expect("temp dir");
    let path = dir.path().join("announcements.yml");
    std::fs::write(
        &path,
        "schema: 2\nannouncements:\n  - date: \"2027-01-10\"\n    title: \"A\"\n  \
         - date: \"2027-01-11\"\n    title: \"B\"\n",
    )
    .expect("write");
    let text = logged(|| {
        let entries = load(&path).expect("load").expect("a file");
        assert_eq!(entries.len(), 2);
    });
    assert_eq!(text.lines().count(), 1, "{text}");
    for part in [
        "WARN",
        "announcement conditions unknown: every entry shown",
        &format!("path={}", path.display()),
        "reason=the file's `schema: 2` isn't a version sb supports",
    ] {
        assert!(text.contains(part), "{part} in {text}");
    }
}

#[test]
fn a_supported_file_logs_nothing() {
    let dir = tempfile::tempdir().expect("temp dir");
    let path = dir.path().join("announcements.yml");
    std::fs::write(
        &path,
        "schema: 1\nannouncements:\n  - date: \"2027-01-10\"\n    title: \"A\"\n",
    )
    .expect("write");
    let text = logged(|| {
        load(&path).expect("load").expect("a file");
    });
    assert_eq!(text, "");
}

#[test]
fn a_decided_entry_names_its_result_and_deciding_condition() {
    let dir = tempfile::tempdir().expect("temp dir");
    let missing = dir.path().join("missing");
    let path = dir.path().join("announcements.yml");
    std::fs::write(
        &path,
        format!(
            "announcements:\n  - date: \"2027-01-10\"\n    title: \"Invented title\"\n    \
             conditions:\n      - not:\n          file: \"{}\"\n      - folder: \"{}\"\n",
            dir.path().join("absent").display(),
            missing.display()
        ),
    )
    .expect("write");
    let entries = load(&path).expect("load").expect("a file");
    let text = logged(|| assert!(!applies(Checkout::Sandbox, &context(), &entries[0])));
    assert_eq!(text.lines().count(), 1, "{text}");
    for part in [
        "INFO",
        "announcement conditions",
        "repo=\"Sandbox\"",
        "date=2027-01-10",
        "title=Invented title",
        "result=fails",
        "leaf=fails",
        "kind=\"folder\"",
        &format!("value={}", missing.display()),
        &format!("path={}", missing.display()),
    ] {
        assert!(text.contains(part), "{part} in {text}");
    }
}

#[test]
fn an_entry_without_conditions_adds_no_record() {
    let entry = Announcement {
        date: "2027-01-10".to_string(),
        title: "Invented title".to_string(),
        ..Announcement::default()
    };
    let text = logged(|| assert!(applies(Checkout::Saltbox, &context(), &entry)));
    assert_eq!(text, "");
}

#[test]
fn a_not_shows_its_leafs_own_answer_and_absent_fields_are_left_out() {
    let dir = tempfile::tempdir().expect("temp dir");
    let present = dir.path().join("present");
    std::fs::create_dir(&present).expect("dir");
    let path = dir.path().join("announcements.yml");
    std::fs::write(
        &path,
        format!(
            "announcements:\n  - date: \"2027-01-10\"\n    title: \"Moved\"\n    \
             conditions:\n      - not:\n          folder: \"{}\"\n  - date: \"2027-01-11\"\n    \
             title: \"Empty\"\n    conditions: []\n",
            present.display()
        ),
    )
    .expect("write");
    let entries = load(&path).expect("load").expect("a file");
    let text = logged(|| assert!(!applies(Checkout::Saltbox, &context(), &entries[0])));
    for part in [
        "result=fails",
        "leaf=holds",
        &format!("path={}", present.display()),
    ] {
        assert!(text.contains(part), "{part} in {text}");
    }
    let text = logged(|| assert!(applies(Checkout::Saltbox, &context(), &entries[1])));
    assert!(text.contains("result=holds"), "{text}");
    for absent in ["kind=", "value=", "leaf=", "path="] {
        assert!(!text.contains(absent), "{absent} in {text}");
    }
}

/// A role's location built from Saltbox's config files: a secret there
/// stays out of every record the announcement path writes, whether the
/// location is unknown (a relative path, a missing key) or not (the
/// spec's Never list: reasons name keys and instances, never values).
#[test]
fn config_file_values_stay_out_of_role_records() {
    const SECRET: &str = "INVENTED-SECRET-VALUE";
    let dir = tempfile::tempdir().expect("temp dir");
    let put = |relative: &str, text: &str| {
        let path = dir.path().join(relative);
        std::fs::create_dir_all(path.parent().expect("parent")).expect("dirs");
        std::fs::write(path, text).expect("write");
    };
    put(
        "inventories/group_vars/all.yml",
        sb_ops::testing::SALTBOX_ALL_YML,
    );
    put(
        "accounts.yml",
        &format!("user:\n  pass: \"{SECRET}\"\n  name: \"{SECRET}-name\"\n"),
    );
    put(
        "inventories/host_vars/localhost.yml",
        &format!(
            "server_appdata_path: \"{}\"\nsonarr_instances: [sonarr, sonarr-4k]\n\
             sonarr_paths_location: \"{{{{ user.pass }}}}\"\n\
             sonarr-4k_paths_location: \"/srv/{{{{ user['missing'] }}}}\"\n",
            dir.path().join("appdata").display()
        ),
    );
    put(
        "roles/sonarr/meta/saltbox_role.yml",
        "schema: 1\ninstances:\n  multi: [\"sonarr\"]\npaths:\n  folder: \"{name}\"\n  \
         location: \"{appdata}/{folder}\"\n",
    );
    put(
        "announcements.yml",
        "announcements:\n  - date: \"2027-01-10\"\n    title: \"Invented title\"\n    \
         conditions:\n      - any:\n          - role: sonarr\n          \
         - file: \"{role:sonarr}/config.xml\"\n",
    );
    let entries = load(&dir.path().join("announcements.yml"))
        .expect("load")
        .expect("a file");
    let context = Context::new(&Checkouts::new(dir.path(), None));
    let text = logged(|| assert!(applies(Checkout::Saltbox, &context, &entries[0])));
    assert!(text.contains("role unknown"), "{text}");
    assert!(text.contains("result=unknown"), "{text}");
    assert!(text.contains("instance=\"sonarr-4k\""), "{text}");
    assert!(!text.contains(SECRET), "{text}");
}

/// A `variable` sb can't decide logs its reason once per name and run,
/// and a variable's value never reaches the log (the spec's D37).
#[test]
fn a_variables_unknown_reason_is_logged_once_and_values_never() {
    const SECRET: &str = "INVENTED-SECRET-VALUE";
    let dir = tempfile::tempdir().expect("temp dir");
    let inventory = dir.path().join("inventories/host_vars/localhost.yml");
    std::fs::create_dir_all(inventory.parent().expect("parent")).expect("dirs");
    std::fs::write(
        &inventory,
        format!("set_key: \"{SECRET}\"\n<<: {{merged: \"{SECRET}\"}}\n"),
    )
    .expect("inventory");
    let path = dir.path().join("announcements.yml");
    let entry = |title: &str, name: &str| {
        format!(
            "  - date: \"2027-01-10\"\n    title: \"{title}\"\n    \
             conditions:\n      - variable: {name}\n"
        )
    };
    std::fs::write(
        &path,
        format!(
            "announcements:\n{}{}{}",
            entry("One", "maybe_key"),
            entry("Two", "maybe_key"),
            entry("Three", "set_key")
        ),
    )
    .expect("write");
    let entries = load(&path).expect("load").expect("a file");
    let context = Context::new(&Checkouts::new(dir.path(), None));
    let text = logged(|| {
        for entry in &entries {
            assert!(
                applies(Checkout::Saltbox, &context, entry),
                "{}",
                entry.title
            );
        }
    });
    assert_eq!(
        text.matches("announcement conditions: variable unknown")
            .count(),
        1,
        "{text}"
    );
    assert!(text.contains("variable=\"maybe_key\""), "{text}");
    assert!(text.contains("kind=\"variable\""), "{text}");
    assert!(text.contains("value=set_key"), "{text}");
    assert!(!text.contains(SECRET), "{text}");
}
