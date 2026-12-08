//! The announcement gate's run-log records (the announcement-conditions
//! spec, "Deciding an entry" and "The file's version"): an entry hidden for
//! an invalid condition names itself and the problem (decision D3), and a
//! file whose contract version sb doesn't support is recorded once, not
//! once per entry (D22). A test binary of its own: tracing caches each
//! callsite's interest process-wide
//! (<https://docs.rs/tracing-core/0.1.36/tracing_core/callsite/index.html>).

use std::io::Write;
use std::sync::{Arc, Mutex};

use sb_ops::Checkout;
use sb_ops::announcements::conditions::{Conditions, Context, Problem};
use sb_ops::announcements::{Announcement, applies, load};

/// A context whose Saltbox root has no inventory.
fn context() -> Context {
    Context::new(std::path::Path::new("/nonexistent-invented-root"))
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
