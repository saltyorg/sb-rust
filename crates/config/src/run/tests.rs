use super::*;
use crate::http::Proxy;
use crate::testing::{Answer, Fake, saltbox_root};
use sb_cli_core::cancel::Shutdown;
use sb_term_ui::{Options, Target};

const ZONES: &str = r#"{"success":true,"result":[{"id":"z1","name":"example.com"}]}"#;
const SSL_FULL: &str = r#"{"success":true,"result":{"id":"ssl","value":"full"}}"#;

/// The fake answering both checks well.
fn healthy() -> Fake {
    let fake = Fake::start().expect("fake");
    fake.script("/client/v4/zones", Answer::json(200, ZONES));
    fake.script(
        "/client/v4/zones/z1/settings/ssl",
        Answer::json(200, SSL_FULL),
    );
    fake.script("/v2/users/login/", Answer::json(200, "{}"));
    fake
}

fn no_wait(_: u32) -> Duration {
    Duration::ZERO
}

/// The run over `root` against `fake`: its result and the screen.
async fn run_on(root: &std::path::Path, fake: &Fake) -> (Result<(), Exit>, String) {
    run_until(root, fake, &Shutdown::new()).await
}

/// `run_on`, with the run's `shutdown`.
async fn run_until(
    root: &std::path::Path,
    fake: &Fake,
    shutdown: &Shutdown,
) -> (Result<(), Exit>, String) {
    let http = Http::new(&Proxy::Off, Duration::from_secs(5)).expect("client");
    run_with(root, fake, shutdown, http).await
}

/// `run_until`, with this client (a clone shares what it builds).
async fn run_with(
    root: &std::path::Path,
    fake: &Fake,
    shutdown: &Shutdown,
    http: Http,
) -> (Result<(), Exit>, String) {
    let term = indicatif::InMemoryTerm::new(80, 140);
    let options = Options {
        target: Target::InMemory {
            term: term.clone(),
            colour: false,
        },
    };
    let mut runner = Runner::start("sb validate-config", shutdown, None, options);
    let settings = Settings {
        root: root.to_path_buf(),
        sandbox_var: None,
        zoneinfo: Vec::new(),
        http,
        cloudflare_url: format!("{}/client/v4/", fake.url()),
        dockerhub_url: format!("{}/v2/users/login/", fake.url()),
        backoff: no_wait,
    };
    let result = run(&mut runner, &settings, &root.join("backups")).await;
    runner.finish();
    (result, term.contents())
}

/// The run over `root` against `fake`, recorded: its result and what
/// it found (`--json`'s results).
async fn record_on(root: &std::path::Path, fake: &Fake) -> (Result<(), Exit>, Results) {
    let term = indicatif::InMemoryTerm::new(80, 140);
    let options = Options {
        target: Target::InMemory {
            term,
            colour: false,
        },
    };
    let shutdown = Shutdown::new();
    let mut runner = Runner::start("sb validate-config", &shutdown, None, options);
    let settings = Settings {
        root: root.to_path_buf(),
        sandbox_var: None,
        zoneinfo: Vec::new(),
        http: Http::new(&Proxy::Off, Duration::from_secs(5)).expect("client"),
        cloudflare_url: format!("{}/client/v4/", fake.url()),
        dockerhub_url: format!("{}/v2/users/login/", fake.url()),
        backoff: no_wait,
    };
    let recorded = run_recording(&mut runner, &settings, &root.join("backups")).await;
    runner.finish();
    recorded
}

/// Every file and both checks recorded with their outcomes, in the run's
/// order; the optional file that isn't there skipped with its notice.
#[tokio::test]
async fn a_run_records_every_file_and_check() {
    let root = saltbox_root("valid").expect("root");
    let (result, results) = record_on(root.path(), &healthy()).await;
    assert!(result.is_ok());
    let files: Vec<(&str, Outcome)> = results.files.iter().map(|f| (f.file, f.outcome)).collect();
    assert_eq!(
        files,
        FILES
            .iter()
            .map(|f| {
                let outcome = if f.path == "inventories/host_vars/localhost.yml" {
                    Outcome::Skipped
                } else {
                    Outcome::Validated
                };
                (f.path, outcome)
            })
            .collect::<Vec<_>>()
    );
    let skipped = results
        .files
        .iter()
        .find(|f| f.outcome == Outcome::Skipped)
        .expect("skipped");
    assert_eq!(
        skipped.detail.as_deref(),
        Some("inventories/host_vars/localhost.yml not found; skipped")
    );
    assert_eq!(
        results.checks,
        [
            CheckResult {
                check: "cloudflare",
                outcome: Outcome::Validated,
                detail: None
            },
            CheckResult {
                check: "dockerhub",
                outcome: Outcome::Validated,
                detail: None
            },
        ]
    );
}

/// The checks keep `--json`'s order, Cloudflare then Docker Hub, when
/// one is skipped and the other runs.
#[tokio::test]
async fn the_checks_keep_their_order_when_one_is_skipped() {
    let root = saltbox_root("valid").expect("root");
    let accounts = std::fs::read_to_string(root.path().join("accounts.yml")).expect("read");
    let without_dockerhub = accounts.split("dockerhub:").next().expect("before");
    write(root.path(), "accounts.yml", without_dockerhub);
    let (result, results) = record_on(root.path(), &healthy()).await;
    assert!(result.is_ok());
    let checks: Vec<(&str, Outcome)> = results
        .checks
        .iter()
        .map(|c| (c.check, c.outcome))
        .collect();
    assert_eq!(
        checks,
        [
            ("cloudflare", Outcome::Validated),
            ("dockerhub", Outcome::Skipped)
        ]
    );
}

/// A failed check is recorded with its step's error, and fails
/// accounts.yml; an issue is recorded with its position; a file that
/// can't be read is failed with the error.
#[tokio::test]
async fn failures_are_recorded_with_their_text() {
    let root = saltbox_root("valid").expect("root");
    let fake = Fake::start().expect("fake");
    fake.script("/client/v4/zones", Answer::json(200, ZONES));
    fake.script(
        "/client/v4/zones/z1/settings/ssl",
        Answer::json(200, SSL_FULL),
    );
    fake.script(
        "/v2/users/login/",
        Answer::json(401, r#"{"message":"Incorrect authentication credentials"}"#),
    );
    write(root.path(), "adv_settings.yml", "not: [valid\n");
    std::fs::remove_file(root.path().join("hetzner_vlan.yml")).expect("remove");
    let (result, results) = record_on(root.path(), &fake).await;
    assert!(matches!(result, Err(Exit(1))));
    let file = |name: &str| {
        results
            .files
            .iter()
            .find(|f| f.file == name)
            .expect(name)
            .clone()
    };
    assert_eq!(file("accounts.yml").outcome, Outcome::Failed);
    assert_eq!(file("accounts.yml").issues, Vec::new());
    let dockerhub = results
        .checks
        .iter()
        .find(|c| c.check == "dockerhub")
        .expect("dockerhub");
    assert_eq!(dockerhub.outcome, Outcome::Failed);
    assert!(
        dockerhub
            .detail
            .as_deref()
            .is_some_and(|d| d.contains("Incorrect authentication credentials")),
        "{dockerhub:?}"
    );
    let adv = file("adv_settings.yml");
    assert_eq!(adv.outcome, Outcome::Failed);
    assert!(!adv.issues.is_empty(), "{adv:?}");
    assert!(
        adv.issues
            .iter()
            .all(|issue| issue.line >= 1 && issue.file == "adv_settings.yml"),
        "{adv:?}"
    );
    let vlan = file("hetzner_vlan.yml");
    assert_eq!(vlan.outcome, Outcome::Failed);
    assert!(
        vlan.detail
            .as_deref()
            .is_some_and(|d| d.starts_with("required config file not found: ")),
        "{vlan:?}"
    );
}

fn issue(file: &str, line: usize, path: &str, message: &str) -> Issue {
    Issue {
        file: file.into(),
        line,
        column: 3,
        path: path.into(),
        message: message.into(),
        kind: crate::issue::Kind::Rule,
    }
}

/// The document (spec, `--json`): a skipped file's `reason`, a failed
/// one's issues and `error`, a warning as an issue without a position,
/// each check's outcome with its `reason` or `message`; controls
/// escaped.
#[test]
fn the_document_is_the_specs() {
    let results = Results {
        files: vec![
            FileResult {
                file: "settings.yml",
                outcome: Outcome::Failed,
                detail: None,
                issues: vec![issue(
                    "settings.yml",
                    12,
                    "downloads.path",
                    "must be an absolute path",
                )],
                warnings: vec!["password is short\u{1b}".into()],
                notices: Vec::new(),
            },
            FileResult {
                file: "motd.yml",
                outcome: Outcome::Skipped,
                detail: Some("motd.yml not found; skipped".into()),
                issues: Vec::new(),
                warnings: Vec::new(),
                notices: Vec::new(),
            },
            FileResult {
                file: "hetzner_vlan.yml",
                outcome: Outcome::Failed,
                detail: Some("required config file not found: /x/hetzner_vlan.yml".into()),
                issues: Vec::new(),
                warnings: Vec::new(),
                notices: Vec::new(),
            },
            FileResult {
                file: "providers.yml",
                outcome: Outcome::Validated,
                detail: None,
                issues: Vec::new(),
                warnings: Vec::new(),
                notices: vec!["providers.yml was missing; copied Saltbox's default".into()],
            },
        ],
        checks: vec![
            CheckResult {
                check: "cloudflare",
                outcome: Outcome::Validated,
                detail: None,
            },
            CheckResult {
                check: "dockerhub",
                outcome: Outcome::Skipped,
                detail: Some("no Docker Hub credentials set; skipped".into()),
            },
            CheckResult {
                check: "dockerhub",
                outcome: Outcome::Failed,
                detail: Some("HTTP 401".into()),
            },
        ],
    };
    assert_eq!(
        render_json(&results),
        concat!(
            r#"{"schema":1,"files":["#,
            r#"{"file":"settings.yml","outcome":"failed","issues":["#,
            r#"{"file":"settings.yml","line":12,"column":3,"path":"downloads.path","severity":"error","message":"must be an absolute path"},"#,
            r#"{"file":"settings.yml","line":null,"column":null,"path":"","severity":"warning","message":"password is short\u001b"}]},"#,
            r#"{"file":"motd.yml","outcome":"skipped","reason":"motd.yml not found; skipped","issues":[]},"#,
            r#"{"file":"hetzner_vlan.yml","outcome":"failed","error":"required config file not found: /x/hetzner_vlan.yml","issues":[]},"#,
            r#"{"file":"providers.yml","outcome":"validated","issues":[],"notices":["providers.yml was missing; copied Saltbox's default"]}],"#,
            r#""checks":[{"check":"cloudflare","outcome":"validated"},"#,
            r#"{"check":"dockerhub","outcome":"skipped","reason":"no Docker Hub credentials set; skipped"},"#,
            r#"{"check":"dockerhub","outcome":"failed","message":"HTTP 401"}]}"#,
            "\n"
        )
    );
}

/// Schema 1's keys, frozen: a field may be added (append it here), never
/// renamed or removed, as scripts read them (spec, `--json`).
/// `serde_json`'s map keeps the document's order (`preserve_order`,
/// ADR-034): the keys and their order.
#[test]
fn the_document_keeps_schema_1s_keys() {
    let results = Results {
        files: vec![FileResult {
            file: "settings.yml",
            outcome: Outcome::Failed,
            detail: None,
            issues: vec![issue("settings.yml", 1, "", "x")],
            warnings: Vec::new(),
            notices: vec!["n".into()],
        }],
        checks: vec![CheckResult {
            check: "cloudflare",
            outcome: Outcome::Validated,
            detail: None,
        }],
    };
    let value: serde_json::Value = serde_json::from_str(&render_json(&results)).expect("JSON");
    let keys = |value: &serde_json::Value| -> Vec<String> {
        value.as_object().expect("object").keys().cloned().collect()
    };
    assert_eq!(keys(&value), ["schema", "files", "checks"]);
    assert_eq!(value["schema"], 1);
    assert_eq!(
        keys(&value["files"][0]),
        ["file", "outcome", "issues", "notices"]
    );
    assert_eq!(
        keys(&value["files"][0]["issues"][0]),
        ["file", "line", "column", "path", "severity", "message"]
    );
    assert_eq!(keys(&value["checks"][0]), ["check", "outcome"]);
}

/// `Settings`' `Debug` shows the service URLs as the log does, with
/// any credentials in them taken out (`http::loggable_url`).
#[test]
fn settings_debug_keeps_url_credentials_out() {
    let settings = Settings {
        root: "/srv/git/saltbox".into(),
        sandbox_var: None,
        zoneinfo: Vec::new(),
        http: Http::new(&Proxy::Off, Duration::from_secs(5)).expect("client"),
        cloudflare_url: "https://u:cf-pass-zz@cf.example.com/client/v4/".to_string(),
        dockerhub_url: "https://u:hub-pass-zz@hub.example.com/v2/users/login/".to_string(),
        backoff: no_wait,
    };
    let shown = format!("{settings:?}");
    for hidden in ["cf-pass-zz", "hub-pass-zz"] {
        assert!(!shown.contains(hidden), "{hidden}: {shown}");
    }
    assert!(shown.contains("cf.example.com"), "{shown}");
}

fn write(root: &std::path::Path, file: &str, text: &str) {
    let path = root.join(file);
    std::fs::create_dir_all(path.parent().expect("parent")).expect("dirs");
    std::fs::write(path, text).expect("write");
}

#[tokio::test]
async fn the_valid_set_passes_with_both_checks() {
    let root = saltbox_root("valid").expect("root");
    let fake = healthy();
    let (result, screen) = run_on(root.path(), &fake).await;
    assert!(result.is_ok(), "{screen}");
    for line in [
        "✓ Saltbox configuration validated",
        "✓ Validated accounts.yml",
        "✓ Validated settings.yml",
        "✓ Validated motd.yml",
        "✓ Cloudflare API credentials validated",
        "✓ Docker Hub credentials validated",
        "inventories/host_vars/localhost.yml not found; skipped",
    ] {
        assert!(screen.contains(line), "{line}\n{screen}");
    }
    // The fixture's values, each in its field.
    // Cloudflare's and Docker Hub's checks run at the same time, so
    // each request is found by its path, not by its place in the list.
    let seen = fake.seen();
    let zones = seen
        .iter()
        .find(|s| s.target == "/client/v4/zones?name=example.com")
        .expect("cloudflare's zones request");
    assert_eq!(
        zones.header("authorization"),
        Some("Bearer not-a-real-token")
    );
    let login = seen
        .iter()
        .find(|s| s.target == "/v2/users/login/")
        .expect("login");
    let body: serde_json::Value = serde_json::from_str(&login.body).expect("json");
    assert_eq!(
        body,
        serde_json::json!({"username": "seed", "password": "not-a-real-token"})
    );
    assert_eq!(seen.len(), 3);
}

/// An old-format motd.yml is migrated before it is checked: one
/// notice under its step naming the backup, then it validates (motd
/// decision 4).
#[tokio::test]
async fn an_old_motd_yml_is_migrated_then_validated() {
    let root = saltbox_root("valid").expect("root");
    let old =
        "# my motd\nplex:\n  - name: Plex\n    url: http://plex:32400\n    token: plex-token-zz\n";
    write(root.path(), "motd.yml", old);
    let fake = healthy();
    let (result, screen) = run_on(root.path(), &fake).await;
    assert!(result.is_ok(), "{screen}");
    // The notice's start only: the screen wraps the backup's path at
    // its width, which a long temporary folder reaches. The backup it
    // names is the one file in the backups folder.
    assert!(
        screen.contains("› Migrated motd.yml to the current format (backup: "),
        "{screen}"
    );
    let backups: Vec<String> = std::fs::read_dir(root.path().join("backups"))
        .expect("backups")
        .map(|entry| {
            entry
                .expect("entry")
                .file_name()
                .to_string_lossy()
                .into_owned()
        })
        .collect();
    assert!(
        matches!(backups.as_slice(), [name] if name.starts_with("motd.yml.")),
        "{backups:?}"
    );
    assert!(screen.contains("✓ Validated motd.yml"), "{screen}");
    let new = std::fs::read_to_string(root.path().join("motd.yml")).expect("read");
    assert_eq!(
        new,
        "# my motd\nplex:\n  instances:\n    - name: Plex\n      url: http://plex:32400\n      token: plex-token-zz\n"
    );
    // A file that can't be migrated is checked as it is: its issues as
    // today, nothing written, no backup.
    let root = saltbox_root("valid").expect("root");
    let urlless = "plex:\n  - name: Plex\n    token: plex-token-zz\n";
    write(root.path(), "motd.yml", urlless);
    let (result, screen) = run_on(root.path(), &fake).await;
    assert!(result.is_err(), "{screen}");
    assert!(
        screen.contains("plex: must be an object, got a list"),
        "{screen}"
    );
    assert!(!screen.contains("Migrated"), "{screen}");
    assert!(!screen.contains("plex-token-zz"), "{screen}");
    assert_eq!(
        std::fs::read_to_string(root.path().join("motd.yml")).expect("read"),
        urlless
    );
    assert!(!root.path().join("backups").exists());
}

/// An old-format motd.yml whose rewrite would be over the reader's
/// 1 MiB isn't migrated: the step's warning says why, the file and
/// its size stay, no backup is made, and the record has the warning.
#[tokio::test]
async fn a_motd_yml_too_big_to_migrate_is_left_with_a_warning() {
    let root = saltbox_root("valid").expect("root");
    let head = "plex:\n  - name: Plex\n    url: http://plex:32400\n    token: plex-token-zz\n#";
    let max = sb_cli_core::config::MAX_FILE_BYTES;
    let old = format!("{head}{}", "x".repeat(max - head.len() - 1));
    write(root.path(), "motd.yml", &old);
    let fake = healthy();
    let (result, screen) = run_on(root.path(), &fake).await;
    assert!(result.is_err(), "checked as it is: {screen}");
    let warning = format!(
        "motd.yml not migrated: {}/motd.yml: the migrated file would be bigger than 1048576 bytes, the most sb reads",
        root.path().display()
    );
    // The screen wraps the warning at its width; the record has it
    // whole (below).
    assert!(screen.contains("! motd.yml not migrated: "), "{screen}");
    assert!(!screen.contains("Migrated motd.yml"), "{screen}");
    assert_eq!(
        std::fs::read_to_string(root.path().join("motd.yml")).expect("read"),
        old
    );
    assert!(!root.path().join("backups").exists());
    let motd = motd_json(root.path()).await;
    let warnings: Vec<&str> = motd["issues"]
        .as_array()
        .expect("issues")
        .iter()
        .filter(|issue| issue["severity"] == "warning")
        .map(|issue| issue["message"].as_str().expect("message"))
        .collect();
    assert_eq!(warnings, [warning.as_str()], "{motd}");
}

/// motd.yml's entry in the `--json` document of a recorded run over
/// `root`, parsed back from the serialized line.
async fn motd_json(root: &std::path::Path) -> serde_json::Value {
    let (_, results) = record_on(root, &healthy()).await;
    let document: serde_json::Value = serde_json::from_str(&render_json(&results)).expect("JSON");
    document["files"]
        .as_array()
        .expect("files")
        .iter()
        .find(|file| file["file"] == "motd.yml")
        .expect("motd.yml's entry")
        .clone()
}

/// A migration reaches the `--json` record: one notice naming the
/// backup, as its step shows it (config spec, `--json`'s `notices`).
/// The next run finds the file current: no notice.
#[tokio::test]
async fn an_old_motd_yml_s_migration_is_in_the_json_record() {
    let root = saltbox_root("valid").expect("root");
    let old = "plex:\n  - name: Plex\n    url: http://plex:32400\n    token: plex-token-zz\n";
    write(root.path(), "motd.yml", old);
    let motd = motd_json(root.path()).await;
    assert_eq!(motd["outcome"], "validated", "{motd}");
    let backups: Vec<_> = std::fs::read_dir(root.path().join("backups"))
        .expect("backups")
        .map(|entry| entry.expect("entry").path())
        .collect();
    let [backup] = backups.as_slice() else {
        panic!("one backup: {backups:?}");
    };
    assert_eq!(std::fs::read_to_string(backup).expect("backup"), old);
    assert_eq!(
        motd["notices"],
        serde_json::json!([format!(
            "Migrated motd.yml to the current format (backup: {})",
            backup.display()
        )]),
        "{motd}"
    );
    assert_eq!(motd["issues"], serde_json::json!([]), "{motd}");
    assert_eq!(
        std::fs::read_to_string(root.path().join("motd.yml")).expect("read"),
        "plex:\n  instances:\n    - name: Plex\n      url: http://plex:32400\n      token: plex-token-zz\n"
    );
    let again = motd_json(root.path()).await;
    assert_eq!(again["outcome"], "validated", "{again}");
    assert!(again.get("notices").is_none(), "{again}");
}

/// A migration that fails is a warning in the `--json` record too,
/// once, beside the old file's issues.
#[tokio::test]
async fn a_failed_migration_is_a_warning_in_the_json_record() {
    let root = saltbox_root("valid").expect("root");
    let old = "plex:\n  - name: Plex\n    url: http://plex:32400\n    token: plex-token-zz\n";
    write(root.path(), "motd.yml", old);
    write(root.path(), "backups", "");
    let motd = motd_json(root.path()).await;
    assert_eq!(motd["outcome"], "failed", "{motd}");
    let warnings: Vec<&str> = motd["issues"]
        .as_array()
        .expect("issues")
        .iter()
        .filter(|issue| issue["severity"] == "warning")
        .map(|issue| issue["message"].as_str().expect("message"))
        .collect();
    assert_eq!(warnings.len(), 1, "{motd}");
    assert!(warnings[0].starts_with("motd.yml not migrated: "), "{motd}");
    assert!(motd.get("notices").is_none(), "{motd}");
    assert_eq!(
        std::fs::read_to_string(root.path().join("motd.yml")).expect("read"),
        old
    );
}

/// A migration whose folder sync failed after the rename is shown and
/// recorded as done, with a warning about the sync, never as "not
/// migrated"; a failed one is only the warning; none, nothing.
#[test]
fn a_migration_s_notes_tell_an_unsynced_folder_from_a_failure() {
    let unsynced = Notes::of_migration(Ok(Some(crate::migrate::Migrated {
        backup: "/x/backups/motd.yml.s".into(),
        unsynced: Some("/x: Input/output error (os error 5)".into()),
    })));
    assert_eq!(
        unsynced.notices,
        ["Migrated motd.yml to the current format (backup: /x/backups/motd.yml.s)"]
    );
    assert_eq!(
        unsynced.warnings,
        ["motd.yml migrated, but its folder wasn't synced: /x: Input/output error (os error 5)"]
    );
    let failed = Notes::of_migration(Err("/x/motd.yml: refused".into()));
    assert_eq!(failed.notices, Vec::<String>::new());
    assert_eq!(
        failed.warnings,
        ["motd.yml not migrated: /x/motd.yml: refused"]
    );
    let none = Notes::of_migration(Ok(None));
    assert_eq!(
        (none.notices, none.warnings),
        (Vec::<String>::new(), Vec::<String>::new())
    );
}

/// A migration that can't write its backup is a warning; the file is
/// then checked as it is.
#[tokio::test]
async fn a_failed_migration_is_a_warning() {
    let root = saltbox_root("valid").expect("root");
    let old = "plex:\n  - name: Plex\n    url: http://plex:32400\n    token: plex-token-zz\n";
    write(root.path(), "motd.yml", old);
    // A file where the backups folder belongs.
    write(root.path(), "backups", "");
    let fake = healthy();
    let (result, screen) = run_on(root.path(), &fake).await;
    assert!(result.is_err(), "{screen}");
    assert!(screen.contains("motd.yml not migrated: "), "{screen}");
    assert_eq!(
        std::fs::read_to_string(root.path().join("motd.yml")).expect("read"),
        old
    );
}

/// A global key: `/user` first, with the key and email in their
/// headers.
#[tokio::test]
async fn a_global_key_is_sent_as_its_headers() {
    let root = saltbox_root("valid").expect("root");
    let accounts = std::fs::read_to_string(root.path().join("accounts.yml")).expect("read");
    write(
        root.path(),
        "accounts.yml",
        &accounts.replace(
            "  scoped_token: not-a-real-token\n",
            "  api: not-a-real-key\n  email: owner@example.com\n",
        ),
    );
    let fake = healthy();
    fake.script(
        "/client/v4/user",
        Answer::json(200, r#"{"success":true,"result":{}}"#),
    );
    let (result, screen) = run_on(root.path(), &fake).await;
    assert!(result.is_ok(), "{screen}");
    let seen = fake.seen();
    let user = seen
        .iter()
        .find(|s| s.target == "/client/v4/user")
        .expect("user");
    assert_eq!(user.header("x-auth-key"), Some("not-a-real-key"));
    assert_eq!(user.header("x-auth-email"), Some("owner@example.com"));
    assert!(
        seen.iter()
            .any(|s| s.target == "/client/v4/zones?name=example.com")
    );
}

#[tokio::test]
async fn a_missing_required_file_is_its_issue() {
    let root = saltbox_root("valid").expect("root");
    std::fs::remove_file(root.path().join("hetzner_vlan.yml")).expect("remove");
    let (result, screen) = run_on(root.path(), &healthy()).await;
    assert!(matches!(result, Err(Exit(1))), "{screen}");
    assert!(
        screen.contains("✗ Validation of hetzner_vlan.yml"),
        "{screen}"
    );
    assert!(
        screen.contains("required config file not found:"),
        "{screen}"
    );
    assert!(screen.contains("sub-step failed"), "{screen}");
    // The other files are still validated (decision 2).
    assert!(screen.contains("✓ Validated settings.yml"), "{screen}");
}

#[tokio::test]
async fn a_missing_optional_file_is_skipped() {
    let root = saltbox_root("valid").expect("root");
    std::fs::remove_file(root.path().join("motd.yml")).expect("remove");
    let (result, screen) = run_on(root.path(), &healthy()).await;
    assert!(result.is_ok(), "{screen}");
    assert!(screen.contains("motd.yml not found; skipped"), "{screen}");
}

#[tokio::test]
async fn a_missing_schema_is_the_files_issue() {
    let root = saltbox_root("valid").expect("root");
    std::fs::remove_file(root.path().join("schema/settings.schema.yml")).expect("remove");
    let (result, screen) = run_on(root.path(), &healthy()).await;
    assert!(matches!(result, Err(Exit(1))), "{screen}");
    assert!(screen.contains("✗ Validation of settings.yml"), "{screen}");
    assert!(screen.contains("schema file not found:"), "{screen}");
}

#[tokio::test]
async fn a_file_over_a_mebibyte_is_its_issue() {
    let root = saltbox_root("valid").expect("root");
    write(
        root.path(),
        "hetzner_vlan.yml",
        &format!("# {}\n", "x".repeat(1 << 20)),
    );
    let (result, screen) = run_on(root.path(), &healthy()).await;
    assert!(matches!(result, Err(Exit(1))), "{screen}");
    assert!(
        screen.contains("✗ Validation of hetzner_vlan.yml"),
        "{screen}"
    );
    assert!(screen.contains("is bigger than"), "{screen}");
}

/// The inventory has no length cap (decision 41): localhost.yml well
/// over a mebibyte is read and checked whole, its duplicates found at
/// its end.
#[tokio::test]
async fn localhost_has_no_length_cap() {
    use std::fmt::Write as _;
    let root = saltbox_root("valid").expect("root");
    let mut long = String::new();
    for i in 0..200_000 {
        writeln!(long, "key_{i}: value").expect("a String");
    }
    assert!(long.len() > 3 << 20, "{}", long.len());
    write(root.path(), "inventories/host_vars/localhost.yml", &long);
    let (result, screen) = run_on(root.path(), &healthy()).await;
    assert!(result.is_ok(), "{screen}");
    assert!(screen.contains("✓ Validated localhost.yml"), "{screen}");
    // The step also checks renamed variables: no "(no duplicates)".
    assert!(!screen.contains("localhost.yml ("), "{screen}");
    write(
        root.path(),
        "inventories/host_vars/localhost.yml",
        &format!("{long}key_0: again\n"),
    );
    let (result, screen) = run_on(root.path(), &healthy()).await;
    assert!(matches!(result, Err(Exit(1))), "{screen}");
    assert!(
        screen.contains("inventories/host_vars/localhost.yml:200001:1: key_0: duplicate key (also at line 1, column 1)"),
        "{screen}"
    );
}

/// localhost.yml: duplicate keys only, labelled so, whole (sb-go's
/// name, which fits the label column).
#[tokio::test]
async fn localhost_is_checked_for_duplicates_only() {
    let root = saltbox_root("valid").expect("root");
    write(
        root.path(),
        "inventories/host_vars/localhost.yml",
        "anything: 1\nunknown: [x]\n",
    );
    let (result, screen) = run_on(root.path(), &healthy()).await;
    assert!(result.is_ok(), "{screen}");
    assert!(screen.contains("✓ Validated localhost.yml"), "{screen}");
    // The step also checks renamed variables: no "(no duplicates)".
    assert!(!screen.contains("localhost.yml ("), "{screen}");
    write(
        root.path(),
        "inventories/host_vars/localhost.yml",
        "a: 1\na: 2\n",
    );
    let (result, screen) = run_on(root.path(), &healthy()).await;
    assert!(matches!(result, Err(Exit(1))), "{screen}");
    assert!(screen.contains("✗ Validation of localhost.yml"), "{screen}");
    assert!(
        screen.contains(
            "inventories/host_vars/localhost.yml:2:1: a: duplicate key (also at line 1, column 1)"
        ),
        "{screen}"
    );
}

/// Depth is limited, never length (decision 38): a file nested as deep
/// as the limit is parsed, built and checked on the deep stack, with
/// no overflow on this test's small one, and one level more is the
/// file's issue where it goes too deep.
#[tokio::test]
async fn a_deep_file_is_checked_or_refused_without_overflow() {
    let root = saltbox_root("valid").expect("root");
    let deep = |n: usize| format!("x:\n  {}v\n", "- ".repeat(n));
    write(
        root.path(),
        "inventories/host_vars/localhost.yml",
        &deep(yaml::MAX_DEPTH - 1),
    );
    let accounts = std::fs::read_to_string(root.path().join("accounts.yml")).expect("read");
    write(
        root.path(),
        "accounts.yml",
        &format!("{accounts}deep:\n  {}v\n", "- ".repeat(yaml::MAX_DEPTH - 1)),
    );
    let (result, screen) = run_on(root.path(), &healthy()).await;
    assert!(matches!(result, Err(Exit(1))), "{screen}");
    assert!(screen.contains("✓ Validated localhost.yml"), "{screen}");
    assert!(screen.contains("deep: unknown field"), "{screen}");
    write(
        root.path(),
        "inventories/host_vars/localhost.yml",
        &deep(yaml::MAX_DEPTH),
    );
    let (_, screen) = run_on(root.path(), &healthy()).await;
    assert!(
        screen.contains(&format!(
            "inventories/host_vars/localhost.yml:2:{}: syntax error: nested deeper than {} levels",
            3 + 2 * (yaml::MAX_DEPTH - 1),
            yaml::MAX_DEPTH
        )),
        "{screen}"
    );
}

/// An issue elsewhere in accounts.yml doesn't skip the checks; both
/// blocks are shown.
#[tokio::test]
async fn an_issue_elsewhere_still_runs_the_checks() {
    let root = saltbox_root("valid").expect("root");
    let accounts = std::fs::read_to_string(root.path().join("accounts.yml")).expect("read");
    write(
        root.path(),
        "accounts.yml",
        &accounts.replace("name: seed", "name: ''"),
    );
    let fake = healthy();
    let (result, screen) = run_on(root.path(), &fake).await;
    assert!(matches!(result, Err(Exit(1))), "{screen}");
    assert!(
        screen.contains("accounts.yml:3:9: user.name: must be at least 1 characters long, got 0"),
        "{screen}"
    );
    assert!(
        screen.contains("✓ Cloudflare API credentials validated"),
        "{screen}"
    );
    assert_eq!(fake.seen().len(), 3);
}

/// An issue inside a credential section skips that check only.
#[tokio::test]
async fn an_issue_in_a_section_skips_its_check() {
    let root = saltbox_root("valid").expect("root");
    let accounts = std::fs::read_to_string(root.path().join("accounts.yml")).expect("read");
    write(
        root.path(),
        "accounts.yml",
        &accounts.replace(
            "  scoped_token: not-a-real-token\n",
            "  scoped_token: not-a-real-token\n  extra: 1\n",
        ),
    );
    let fake = healthy();
    let (result, screen) = run_on(root.path(), &fake).await;
    assert!(matches!(result, Err(Exit(1))), "{screen}");
    assert!(
        screen.contains("cloudflare.extra: unknown field"),
        "{screen}"
    );
    assert!(!screen.contains("Cloudflare API credentials"), "{screen}");
    assert!(
        screen.contains("✓ Docker Hub credentials validated"),
        "{screen}"
    );
    assert_eq!(fake.seen().len(), 1);
}

#[tokio::test]
async fn no_credentials_are_skipped_with_a_notice() {
    let root = saltbox_root("valid").expect("root");
    let accounts = std::fs::read_to_string(root.path().join("accounts.yml")).expect("read");
    let user_only = accounts.split("cloudflare:").next().expect("user");
    write(root.path(), "accounts.yml", user_only);
    let fake = healthy();
    let (result, screen) = run_on(root.path(), &fake).await;
    assert!(result.is_ok(), "{screen}");
    assert!(
        screen.contains("no Cloudflare credentials set; skipped"),
        "{screen}"
    );
    assert!(
        screen.contains("no Docker Hub credentials set; skipped"),
        "{screen}"
    );
    assert_eq!(fake.seen(), [] as [crate::testing::Seen; 0]);
}

/// The client, and the platform's roots it loads, is built only when a
/// credential check makes a request: a run with none set builds none.
#[tokio::test]
async fn a_run_without_credentials_builds_no_client() {
    let root = saltbox_root("valid").expect("root");
    let accounts = std::fs::read_to_string(root.path().join("accounts.yml")).expect("read");
    let user_only = accounts.split("cloudflare:").next().expect("user");
    write(root.path(), "accounts.yml", user_only);
    let fake = healthy();
    let http = Http::new(&Proxy::Off, Duration::from_secs(5)).expect("client");
    let (result, screen) = run_with(root.path(), &fake, &Shutdown::new(), http.clone()).await;
    assert!(result.is_ok(), "{screen}");
    assert!(!http.built(), "{screen}");

    let root = saltbox_root("valid").expect("root");
    let (result, screen) = run_with(root.path(), &fake, &Shutdown::new(), http.clone()).await;
    assert!(result.is_ok(), "{screen}");
    assert!(http.built(), "{screen}");
}

/// A failed check shows its own block, and accounts.yml fails with it.
#[tokio::test]
async fn a_failed_check_shows_its_block() {
    let root = saltbox_root("valid").expect("root");
    let fake = Fake::start().expect("fake");
    fake.script("/client/v4/zones", Answer::json(200, ZONES));
    fake.script(
        "/client/v4/zones/z1/settings/ssl",
        Answer::json(200, SSL_FULL),
    );
    fake.script(
        "/v2/users/login/",
        Answer::json(401, r#"{"message":"Incorrect authentication credentials"}"#),
    );
    let (result, screen) = run_on(root.path(), &fake).await;
    assert!(matches!(result, Err(Exit(1))), "{screen}");
    assert!(
        screen.contains("✗ Docker Hub credentials validation"),
        "{screen}"
    );
    assert!(
        screen.contains(
            "Docker Hub authentication failed (HTTP 401): Incorrect authentication credentials"
        ),
        "{screen}"
    );
    assert!(
        screen.contains("✓ Cloudflare API credentials validated"),
        "{screen}"
    );
    assert!(screen.contains("✗ Validating accounts.yml"), "{screen}");
}

#[tokio::test]
async fn a_short_password_warns() {
    let root = saltbox_root("valid").expect("root");
    let accounts = std::fs::read_to_string(root.path().join("accounts.yml")).expect("read");
    write(
        root.path(),
        "accounts.yml",
        &accounts.replace("pass: correct-horse-battery", "pass: short1"),
    );
    let (result, screen) = run_on(root.path(), &healthy()).await;
    assert!(result.is_ok(), "{screen}");
    assert!(
        screen.contains("! Password is shorter than 12 characters (6).")
            && !screen.contains("WARNING:"),
        "{screen}"
    );
}

/// A tag error on a secret doesn't show its value (`secret_paths`), and
/// stops the file before its rules and checks: yaml.v3's decode error
/// (`!!null` takes any text in Ansible's loader) redacted, and the
/// loader's refusal of a value Ansible's loader can't read (`!!int`)
/// without the value.
#[tokio::test]
async fn a_secret_tag_error_is_redacted() {
    let root = saltbox_root("valid").expect("root");
    let accounts = std::fs::read_to_string(root.path().join("accounts.yml")).expect("read");
    for (tag, shown) in [
        ("!!null", "`[REDACTED]`"),
        ("!!int", "a value that doesn't fit its tag `!!int`"),
    ] {
        write(
            root.path(),
            "accounts.yml",
            &accounts.replace(
                "pass: correct-horse-battery",
                &format!("pass: {tag} s3cret-pass"),
            ),
        );
        let fake = healthy();
        let (result, screen) = run_on(root.path(), &fake).await;
        assert!(matches!(result, Err(Exit(1))), "{screen}");
        assert!(!screen.contains("s3cret-pass"), "{screen}");
        assert!(screen.contains(shown), "{screen}");
        // A decode error stops the file: its checks don't run.
        assert!(fake.seen().is_empty(), "{screen}");
    }
}

fn settings_on(root: &std::path::Path, fake: &Fake) -> Settings {
    Settings {
        root: root.to_path_buf(),
        sandbox_var: None,
        zoneinfo: Vec::new(),
        http: Http::new(&Proxy::Off, Duration::from_secs(5)).expect("client"),
        cloudflare_url: format!("{}/client/v4/", fake.url()),
        dockerhub_url: format!("{}/v2/users/login/", fake.url()),
        backoff: no_wait,
    }
}

fn file(path: &str) -> File {
    *FILES
        .iter()
        .find(|file| file.path == path)
        .expect("a listed file")
}

/// The valid set with an issue of every kind: a rule, a warning, a
/// parse error, a duplicate key, a missing required file and a
/// missing schema.
fn broken_set() -> tempfile::TempDir {
    let root = saltbox_root("valid").expect("root");
    let accounts = std::fs::read_to_string(root.path().join("accounts.yml")).expect("read");
    write(
        root.path(),
        "accounts.yml",
        &accounts
            .replace("name: seed", "name: ''")
            .replace("pass: correct-horse-battery", "pass: short1"),
    );
    write(root.path(), "motd.yml", "a: [unclosed\n");
    write(
        root.path(),
        "inventories/host_vars/localhost.yml",
        "a: 1\nb: 2\na: 3\n",
    );
    std::fs::remove_file(root.path().join("hetzner_vlan.yml")).expect("remove");
    std::fs::remove_file(root.path().join("schema/settings.schema.yml")).expect("remove");
    root
}

/// `check_file` gives each file the issues `run` shows for it (config
/// criterion 12), over the valid set and a broken one: every issue
/// on screen, and nothing on screen that isn't one of them.
#[tokio::test]
async fn check_file_gives_the_issues_run_shows() {
    for root in [saltbox_root("valid").expect("root"), broken_set()] {
        let fake = healthy();
        let (_, screen) = run_on(root.path(), &fake).await;
        let settings = settings_on(root.path(), &fake);
        let mut expected = Vec::new();
        for file in FILES {
            match check_file(&settings, file) {
                Ok(checked) => {
                    assert_eq!(checked.issue_count(), checked.report.issues.len());
                    expected.extend(checked.report.issues.iter().map(ToString::to_string));
                }
                Err(FileError::Skipped(_)) => {}
                Err(err) => expected.push(err.to_string()),
            }
        }
        for line in &expected {
            assert!(screen.contains(line.as_str()), "{line}\n{screen}");
        }
        let shown = screen
            .lines()
            .map(|line| line.trim_start_matches([' ', '│']))
            .filter(|line| {
                FILES
                    .iter()
                    .any(|file| line.starts_with(&format!("{}:", file.path)))
                    || line.contains("not found:")
            })
            .count();
        assert_eq!(shown, expected.len(), "{expected:?}\n{screen}");
    }
}

/// The broken set's file errors, each worded as validate-config words
/// it; a file over the cap is a read error.
#[test]
fn check_file_names_what_it_could_not_check() {
    let root = broken_set();
    let fake = Fake::start().expect("fake");
    let settings = settings_on(root.path(), &fake);
    let missing = check_file(&settings, file("hetzner_vlan.yml")).expect_err("missing");
    assert!(
        matches!(&missing, FileError::Missing(path) if path.ends_with("/hetzner_vlan.yml")),
        "{missing:?}"
    );
    assert!(
        missing
            .to_string()
            .starts_with("required config file not found: ")
    );
    let schema = check_file(&settings, file("settings.yml")).expect_err("schema");
    assert!(
        matches!(&schema, FileError::Schema(text) if text.starts_with("schema file not found: ") && text.ends_with("/settings.schema.yml")),
        "{schema:?}"
    );
    write(root.path(), "schema/motd.schema.yml", "[not, a, mapping]\n");
    let invalid = check_file(&settings, file("motd.yml")).expect_err("invalid schema");
    assert!(
        matches!(&invalid, FileError::Schema(text) if text.contains("motd.schema.yml")),
        "{invalid:?}"
    );
    std::fs::remove_file(root.path().join("motd.yml")).expect("remove");
    assert_eq!(
        check_file(&settings, file("motd.yml")).expect_err("skipped"),
        FileError::Skipped("motd.yml")
    );
    assert_eq!(
        FileError::Skipped("motd.yml").to_string(),
        "motd.yml not found; skipped"
    );
    write(
        root.path(),
        "backup_config.yml",
        &format!("# {}\n", "x".repeat(1 << 20)),
    );
    let big = check_file(&settings, file("backup_config.yml")).expect_err("too big");
    assert!(
        matches!(&big, FileError::Read(text) if text.contains("is bigger than")),
        "{big:?}"
    );
    assert!(big.to_string().contains("/backup_config.yml: "), "{big}");
    assert_eq!(fake.seen(), [] as [crate::testing::Seen; 0]);
}

/// A schema-backed file hands back its tree and its requests; the
/// inventory, with no schema, neither; a file that doesn't parse, its
/// issues alone. The debug output shows counts, never a value.
#[test]
fn check_file_hands_back_the_tree() {
    let root = saltbox_root("valid").expect("root");
    let fake = Fake::start().expect("fake");
    let settings = settings_on(root.path(), &fake);
    let checked = check_file(&settings, file("accounts.yml")).expect("checked");
    let tree = checked.tree.as_ref().expect("a tree");
    let name = tree.get("user").and_then(|user| user.get("name"));
    assert_eq!(
        name.map(|node| &node.data),
        Some(&crate::tree::Data::Scalar(crate::scalar::Value::Str(
            "seed".into()
        )))
    );
    assert_eq!(checked.issue_count(), 0);
    assert_eq!(checked.report.requests.len(), 2);
    let shown = format!("{checked:?}");
    assert_eq!(
        shown,
        "Checked { issues: 0, warnings: 0, checks: 2, tree: true, notices: 0, .. }"
    );
    assert!(!shown.contains("not-a-real-token"), "{shown}");

    write(root.path(), "inventories/host_vars/localhost.yml", "a: 1\n");
    let inventory =
        check_file(&settings, file("inventories/host_vars/localhost.yml")).expect("checked");
    assert!(inventory.tree.is_none());
    assert_eq!(inventory.report, Report::default());

    write(root.path(), "settings.yml", "a: [unclosed\n");
    let broken = check_file(&settings, file("settings.yml")).expect("checked");
    assert!(broken.tree.is_none());
    assert_eq!(broken.issue_count(), 1, "{:?}", broken.report.issues);
    assert!(broken.report.warnings.is_empty() && broken.report.requests.is_empty());
    assert_eq!(fake.seen(), [] as [crate::testing::Seen; 0]);
}

/// motd's login read: the file parsed, its schema neither loaded nor
/// applied; what keeps it from parsing are its issues, which name no
/// credential's value; a file that isn't there or can't be read is
/// the same error as the check's.
#[test]
fn read_file_parses_without_the_schema() {
    let root = saltbox_root("valid").expect("root");
    let fake = Fake::start().expect("fake");
    let settings = settings_on(root.path(), &fake);
    let motd = file("motd.yml");
    // What the schema refuses, and a schema that won't load.
    write(
        root.path(),
        "motd.yml",
        "colors:\n  text:\n    label: nope\nnope: 1\n",
    );
    write(root.path(), "schema/motd.schema.yml", "[not, a, mapping]\n");
    let read = read_file(&settings, motd).expect("read");
    assert_eq!(read.issue_count(), 0, "{:?}", read.report.issues);
    let tree = read.tree.as_ref().expect("a tree");
    assert!(tree.get("nope").is_some());
    assert_eq!(read.notices.len(), 0);
    for (text, issue) in [
        ("a: [unclosed\n", "motd.yml:2:1: syntax error: "),
        ("a: 1\na: 2\n", "motd.yml:2:1: a: duplicate key"),
        ("\u{2028}a: 1\n", "motd.yml:1:1: syntax error: U+2028"),
    ] {
        write(root.path(), "motd.yml", text);
        let read = read_file(&settings, motd).expect("read");
        assert!(read.tree.is_none(), "{text:?}");
        assert_eq!(read.issue_count(), 1, "{:?}", read.report.issues);
        let shown = read.report.issues[0].to_string();
        assert!(shown.starts_with(issue), "{shown}");
    }
    write(
        root.path(),
        "motd.yml",
        "plex:\n  instances:\n    - token: !!int not-a-real-token\n",
    );
    let read = read_file(&settings, motd).expect("read");
    assert_eq!(read.issue_count(), 1, "{:?}", read.report.issues);
    let shown = read.report.issues[0].to_string();
    assert!(!shown.contains("not-a-real-token"), "{shown}");
    std::fs::remove_file(root.path().join("motd.yml")).expect("remove");
    assert_eq!(
        read_file(&settings, motd).expect_err("skipped"),
        FileError::Skipped("motd.yml")
    );
    write(
        root.path(),
        "motd.yml",
        &format!("# {}\n", "x".repeat(1 << 20)),
    );
    let big = read_file(&settings, motd).expect_err("too big");
    assert!(
        matches!(&big, FileError::Read(text) if text.contains("is bigger than")),
        "{big:?}"
    );
    assert_eq!(fake.seen(), [] as [crate::testing::Seen; 0]);
}

/// motd.yml's check uses the migration's parse of the same text, and
/// parses the file itself when the text differs: either way the
/// check is the file's.
#[test]
fn check_file_uses_a_parse_of_the_same_text_only() {
    let root = saltbox_root("valid").expect("root");
    let fake = Fake::start().expect("fake");
    let settings = settings_on(root.path(), &fake);
    let motd = file("motd.yml");
    let parsed_of = |text: &str| {
        let prepared = parse::prepare(motd.path, text);
        let loaded = prepared
            .as_ref()
            .ok()
            .map(|prepared| parse::load(motd.path, prepared));
        Parsed {
            text: text.to_string(),
            parse: Parse { prepared, loaded },
        }
    };
    let issues = |checked: &Checked| format!("{:?}", checked.report.issues);
    write(
        root.path(),
        "motd.yml",
        "colors:\n  text:\n    label: nope\n",
    );
    let own = check_file(&settings, motd).expect("checked");
    assert_eq!(own.issue_count(), 1, "{}", issues(&own));
    let text = std::fs::read_to_string(root.path().join("motd.yml")).expect("read");
    let same = check_file_parsed(&settings, motd, Some(parsed_of(&text))).expect("checked");
    assert_eq!(issues(&same), issues(&own));
    assert!(same.tree.is_some());
    // A parse of another text is set aside, a broken one included.
    let other = check_file_parsed(&settings, motd, Some(parsed_of("a: [\n"))).expect("checked");
    assert_eq!(issues(&other), issues(&own));
    let other = check_file_parsed(&settings, motd, Some(parsed_of("{}\n"))).expect("checked");
    assert_eq!(issues(&other), issues(&own));
    // A parse without its load (a deep tree's) is loaded here.
    let mut unloaded = parsed_of(&text);
    unloaded.parse.loaded = None;
    let unloaded = check_file_parsed(&settings, motd, Some(unloaded)).expect("checked");
    assert_eq!(issues(&unloaded), issues(&own));
}

/// `file` through `validate_file` with `checks`, under its own
/// top-level step as `sb edit` draws it: the screen, and the issue
/// count when the step failed with them.
async fn validate_one(
    root: &std::path::Path,
    fake: &Fake,
    path: &str,
    checks: Checks,
) -> (Result<(), Exit>, Option<usize>, String) {
    let term = indicatif::InMemoryTerm::new(40, 140);
    let options = Options {
        target: Target::InMemory {
            term: term.clone(),
            colour: false,
        },
    };
    let mut runner = Runner::start("sb edit", &Shutdown::new(), None, options);
    let settings = settings_on(root, fake);
    let mut count = None;
    let file = file(path);
    let result = runner
        .step(file_labels(file), async |step| {
            let result = validate_file(step, &settings, file, checks).await;
            count = result
                .as_ref()
                .err()
                .and_then(|err| err.downcast_ref::<Issues>())
                .map(Issues::count);
            result
        })
        .await;
    runner.finish();
    (result, count, term.contents())
}

/// `Checks::Skip` makes no request, says so under a file with
/// credentials set, and still reports the file's issues.
#[tokio::test]
async fn skipped_checks_make_no_request() {
    let root = saltbox_root("valid").expect("root");
    let fake = healthy();
    let (result, count, screen) =
        validate_one(root.path(), &fake, "accounts.yml", Checks::Skip).await;
    assert!(result.is_ok(), "{screen}");
    assert_eq!(count, None);
    assert!(screen.contains("✓ Validated accounts.yml"), "{screen}");
    assert!(screen.contains(CHECKS_SKIPPED), "{screen}");
    assert!(!screen.contains("credentials validated"), "{screen}");
    assert_eq!(fake.seen(), [] as [crate::testing::Seen; 0]);

    // The same file with `Checks::Run`: both checks, no such notice.
    let (result, _, screen) = validate_one(root.path(), &fake, "accounts.yml", Checks::Run).await;
    assert!(result.is_ok(), "{screen}");
    assert!(!screen.contains(CHECKS_SKIPPED), "{screen}");
    assert_eq!(fake.seen().len(), 3, "{screen}");

    // Credentials and an issue elsewhere (an `sb edit` typo): the
    // notice, the issues, and still no request.
    let accounts = std::fs::read_to_string(root.path().join("accounts.yml")).expect("read");
    write(
        root.path(),
        "accounts.yml",
        &format!("{}extra: 1\n", accounts.replace("name: seed", "name: ''")),
    );
    let fake = healthy();
    let (result, count, screen) =
        validate_one(root.path(), &fake, "accounts.yml", Checks::Skip).await;
    assert!(matches!(result, Err(Exit(1))), "{screen}");
    assert_eq!(count, Some(2), "{screen}");
    assert!(screen.contains(CHECKS_SKIPPED), "{screen}");
    assert!(screen.contains("user.name: must be at least"), "{screen}");
    assert_eq!(fake.seen(), [] as [crate::testing::Seen; 0]);

    // No credentials: nothing skipped to mention but the services.
    let fake = healthy();
    let accounts = std::fs::read_to_string(root.path().join("accounts.yml")).expect("read");
    let user_only = accounts.split("cloudflare:").next().expect("user");
    write(
        root.path(),
        "accounts.yml",
        &user_only.replace("name: seed", "name: ''"),
    );
    let (result, count, screen) =
        validate_one(root.path(), &fake, "accounts.yml", Checks::Skip).await;
    assert!(matches!(result, Err(Exit(1))), "{screen}");
    assert_eq!(count, Some(1), "{screen}");
    assert!(!screen.contains(CHECKS_SKIPPED), "{screen}");
    assert!(
        screen.contains("no Cloudflare credentials set; skipped"),
        "{screen}"
    );
    assert!(screen.contains("✗ Validation of accounts.yml"), "{screen}");
    assert!(screen.contains("user.name: must be at least"), "{screen}");
    assert_eq!(fake.seen(), [] as [crate::testing::Seen; 0]);
}

/// A missing optional file through `validate_file`: its notice, and
/// the step passes; a missing required one fails it.
#[tokio::test]
async fn validate_file_skips_or_fails_a_missing_file() {
    let root = saltbox_root("valid").expect("root");
    let fake = healthy();
    let (result, count, screen) = validate_one(
        root.path(),
        &fake,
        "inventories/host_vars/localhost.yml",
        Checks::Skip,
    )
    .await;
    assert!(result.is_ok(), "{screen}");
    assert_eq!(count, None);
    assert!(
        screen.contains("inventories/host_vars/localhost.yml not found; skipped"),
        "{screen}"
    );
    std::fs::remove_file(root.path().join("settings.yml")).expect("remove");
    let (result, count, screen) =
        validate_one(root.path(), &fake, "settings.yml", Checks::Skip).await;
    assert!(matches!(result, Err(Exit(1))), "{screen}");
    assert_eq!(count, None);
    assert!(
        screen.contains("required config file not found:"),
        "{screen}"
    );
}

/// The files in sb-go's order, on screen too.
#[tokio::test]
async fn the_files_run_in_sb_gos_order() {
    assert_eq!(
        FILES.map(|file| file.path),
        [
            "accounts.yml",
            "adv_settings.yml",
            "backup_config.yml",
            "hetzner_vlan.yml",
            "providers.yml",
            "settings.yml",
            "motd.yml",
            "inventories/host_vars/localhost.yml",
        ]
    );
    let root = saltbox_root("valid").expect("root");
    let (_, screen) = run_on(root.path(), &healthy()).await;
    let at = |text: &str| {
        screen
            .find(text)
            .unwrap_or_else(|| panic!("{text}\n{screen}"))
    };
    let order = FILES.map(|file| at(&format!("Validated {}", shown(file))));
    assert!(order.is_sorted(), "{screen}");
}

/// An issue inside `dockerhub:` skips only the Docker Hub check.
#[tokio::test]
async fn an_issue_in_dockerhub_skips_its_check() {
    let root = saltbox_root("valid").expect("root");
    let accounts = std::fs::read_to_string(root.path().join("accounts.yml")).expect("read");
    write(
        root.path(),
        "accounts.yml",
        &format!("{accounts}  extra: 1\n"),
    );
    let fake = healthy();
    let (result, screen) = run_on(root.path(), &fake).await;
    assert!(matches!(result, Err(Exit(1))), "{screen}");
    assert!(
        screen.contains("dockerhub.extra: unknown field"),
        "{screen}"
    );
    assert!(!screen.contains("Docker Hub credentials"), "{screen}");
    assert!(
        screen.contains("✓ Cloudflare API credentials validated"),
        "{screen}"
    );
    assert_eq!(fake.seen().len(), 2);
}

/// A structure error is an accounts.yml issue; that check is skipped.
#[tokio::test]
async fn a_mixed_cloudflare_login_is_an_issue() {
    let root = saltbox_root("valid").expect("root");
    let accounts = std::fs::read_to_string(root.path().join("accounts.yml")).expect("read");
    write(
        root.path(),
        "accounts.yml",
        &accounts.replace(
            "  scoped_token: not-a-real-token\n",
            "  scoped_token: not-a-real-token\n  api: not-a-real-key\n",
        ),
    );
    let fake = healthy();
    let (result, screen) = run_on(root.path(), &fake).await;
    assert!(matches!(result, Err(Exit(1))), "{screen}");
    assert!(
        screen.contains("'scoped_token' cannot be combined with 'api' or 'email'"),
        "{screen}"
    );
    assert!(!screen.contains("Cloudflare API credentials"), "{screen}");
    assert!(!screen.contains("not-a-real-key"), "{screen}");
    assert_eq!(fake.seen().len(), 1);
}

/// The files with issues, in validate-config's order, for the
/// caller's `Fix with:` line: not a missing one (`sb edit` can't open
/// it), nor one whose only failure is a credential check.
#[tokio::test]
async fn the_files_with_issues_are_named() {
    let root = saltbox_root("valid").expect("root");
    let accounts = std::fs::read_to_string(root.path().join("accounts.yml")).expect("read");
    write(
        root.path(),
        "accounts.yml",
        &accounts.replace("email: seed@example.com", "email: nope"),
    );
    let motd = std::fs::read_to_string(root.path().join("motd.yml")).expect("read");
    write(root.path(), "motd.yml", &format!("{motd}bogus_key: 1\n"));
    std::fs::remove_file(root.path().join("backup_config.yml")).expect("remove");
    let fake = healthy();
    let term = indicatif::InMemoryTerm::new(80, 140);
    let options = Options {
        target: Target::InMemory {
            term: term.clone(),
            colour: false,
        },
    };
    let mut runner = Runner::start("sb validate-config", &Shutdown::new(), None, options);
    let settings = Settings {
        root: root.path().to_path_buf(),
        sandbox_var: None,
        zoneinfo: Vec::new(),
        http: Http::new(&Proxy::Off, Duration::from_secs(5)).expect("client"),
        cloudflare_url: format!("{}/client/v4/", fake.url()),
        dockerhub_url: format!("{}/v2/users/login/", fake.url()),
        backoff: no_wait,
    };
    let (result, results) =
        run_recording(&mut runner, &settings, &root.path().join("backups")).await;
    runner.finish();
    let screen = term.contents();
    assert!(matches!(result, Err(Exit(1))), "{screen}");
    let paths: Vec<&str> = results.with_issues().collect();
    assert_eq!(paths, ["accounts.yml", "motd.yml"], "{screen}");
}

/// A `user.domain` with an issue skips the Cloudflare check, whose zone
/// it names, with a notice; Docker Hub's still runs (config spec,
/// "When the checks run").
#[tokio::test]
async fn a_bad_domain_skips_the_cloudflare_check() {
    let root = saltbox_root("valid").expect("root");
    let accounts = std::fs::read_to_string(root.path().join("accounts.yml")).expect("read");
    write(
        root.path(),
        "accounts.yml",
        &accounts.replace("domain: example.com", "domain: https://example.com/"),
    );
    let fake = healthy();
    let (result, screen) = run_on(root.path(), &fake).await;
    assert!(matches!(result, Err(Exit(1))), "{screen}");
    assert!(screen.contains("user.domain: "), "{screen}");
    assert!(
        screen.contains("Cloudflare check skipped: fix user.domain first"),
        "{screen}"
    );
    assert!(!screen.contains("Cloudflare API credentials"), "{screen}");
    assert_eq!(fake.seen().len(), 1, "{screen}");

    // `--json` lists it as skipped, with the notice as its reason.
    let fake = healthy();
    let (_, results) = record_on(root.path(), &fake).await;
    assert_eq!(
        results.checks,
        [
            CheckResult {
                check: "cloudflare",
                outcome: Outcome::Skipped,
                detail: Some("Cloudflare check skipped: fix user.domain first".into()),
            },
            CheckResult {
                check: "dockerhub",
                outcome: Outcome::Validated,
                detail: None,
            },
        ]
    );

    // `sb edit`'s check runs no credential check: its own notice, not
    // this one.
    let fake = healthy();
    let (result, _, screen) = validate_one(root.path(), &fake, "accounts.yml", Checks::Skip).await;
    assert!(matches!(result, Err(Exit(1))), "{screen}");
    assert!(screen.contains(CHECKS_SKIPPED), "{screen}");
    assert!(!screen.contains("check skipped: fix"), "{screen}");
    assert!(fake.seen().is_empty(), "{screen}");
}

/// Duplicate keys stop a schema-backed file: no rules, no checks.
#[tokio::test]
async fn duplicates_stop_a_schema_backed_file() {
    let root = saltbox_root("valid").expect("root");
    let accounts = std::fs::read_to_string(root.path().join("accounts.yml")).expect("read");
    write(
        root.path(),
        "accounts.yml",
        &format!("{accounts}user: {{}}\n"),
    );
    let fake = healthy();
    let (result, screen) = run_on(root.path(), &fake).await;
    assert!(matches!(result, Err(Exit(1))), "{screen}");
    assert!(
        screen.contains("accounts.yml:12:1: user: duplicate key"),
        "{screen}"
    );
    assert!(fake.seen().is_empty(), "{screen}");
}

/// A schema that can't be used fails its file, once, without the
/// cause repeated.
#[tokio::test]
async fn an_invalid_schema_fails_its_file() {
    let root = saltbox_root("valid").expect("root");
    write(root.path(), "schema/motd.schema.yml", "[not, a, mapping]\n");
    let (result, screen) = run_on(root.path(), &healthy()).await;
    assert!(matches!(result, Err(Exit(1))), "{screen}");
    assert!(screen.contains("✗ Validation of motd.yml"), "{screen}");
    assert_eq!(screen.matches("motd.schema.yml").count(), 1, "{screen}");
    let big = format!("# {}\n", "x".repeat(1 << 20));
    write(root.path(), "schema/motd.schema.yml", &big);
    let (result, screen) = run_on(root.path(), &healthy()).await;
    assert!(matches!(result, Err(Exit(1))), "{screen}");
    assert_eq!(screen.matches("is bigger than").count(), 1, "{screen}");
}

/// Ctrl-C during the checks: each check reads interrupted with its
/// whole label (term-ui decision 11), the times in one column.
#[tokio::test]
async fn an_interrupt_keeps_the_checks_labels_whole() {
    let root = saltbox_root("valid").expect("root");
    let fake = Fake::start().expect("fake");
    fake.script("/client/v4/zones", Answer::json(200, ZONES).held());
    fake.script("/v2/users/login/", Answer::json(200, "{}").held());
    let shutdown = Shutdown::new();
    let signal = async {
        while fake.seen().len() < 2 {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        shutdown.signalled(2);
    };
    let ((result, screen), ()) = tokio::time::timeout(Duration::from_secs(3), async {
        tokio::join!(run_until(root.path(), &fake, &shutdown), signal)
    })
    .await
    .expect("the run ends");
    fake.release();
    // term-ui's interrupted ending; cli-core's finish_run turns it
    // into ending by SIGINT from the shutdown.
    assert!(matches!(result, Err(Exit(1))), "{screen}");
    for label in [
        "✗ Validating Cloudflare API credentials",
        "✗ Validating Docker Hub credentials",
    ] {
        let line = screen.lines().find(|l| l.contains(label));
        assert!(
            line.is_some_and(|l| l.contains("interrupted")),
            "{label}\n{screen}"
        );
    }
    let steps = screen
        .lines()
        .filter(|l| l.contains('✗') || l.contains('✓'));
    assert!(steps.clone().all(|l| !l.contains('…')), "{screen}");
    assert!(steps.count() > 2, "{screen}");
}

/// Ctrl-C or the command's own request stops checks still waiting on
/// the services.
#[tokio::test]
async fn a_stop_ends_waiting_checks() {
    let root = saltbox_root("valid").expect("root");
    let fake = Fake::start().expect("fake");
    fake.script("/client/v4/zones", Answer::json(200, ZONES).held());
    fake.script("/v2/users/login/", Answer::json(200, "{}").held());
    let shutdown = Shutdown::new();
    let stop = async {
        while fake.seen().len() < 2 {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        let _ = shutdown.request(1);
    };
    let ((result, screen), ()) = tokio::time::timeout(Duration::from_secs(3), async {
        tokio::join!(run_until(root.path(), &fake, &shutdown), stop)
    })
    .await
    .expect("the run ends");
    fake.release();
    assert!(matches!(result, Err(Exit(1))), "{screen}");
    let line = |label: &str| {
        screen
            .lines()
            .find(|l| l.contains(label))
            .unwrap_or_default()
            .to_string()
    };
    assert!(
        line("✗ Validating Cloudflare API credentials").contains("stopped"),
        "{screen}"
    );
    assert!(
        line("✗ Validating Docker Hub credentials").contains("stopped"),
        "{screen}"
    );
}

/// Overlapping pre-checks leave `motd.yml` migration and missing-default
/// copies to their own steps, and `check_or_prechecked` discards any
/// stale pre-check if a default was copied in.
#[tokio::test]
async fn precheck_respects_motd_migration_and_default_copies() {
    let root = saltbox_root("valid").expect("root");
    // Move `hetzner_vlan.yml` to defaults so its step copies it in after
    // `accounts.yml` checks trigger `Precheck`.
    let defaults = root.path().join("defaults");
    std::fs::create_dir(&defaults).expect("defaults");
    std::fs::rename(
        root.path().join("hetzner_vlan.yml"),
        defaults.join("hetzner_vlan.yml.default"),
    )
    .expect("move default");
    // Write a legacy-format `motd.yml` so migration runs during the same
    // overlapping run.
    std::fs::write(
        root.path().join("motd.yml"),
        "plex:\n  - name: Plex\n    url: http://plex:32400\n    token: plex-token-zz\n",
    )
    .expect("legacy motd");
    let (result, results) = record_on(root.path(), &healthy()).await;
    assert!(result.is_ok(), "{results:?}");
    let vlan = results
        .files
        .iter()
        .find(|f| f.file == "hetzner_vlan.yml")
        .expect("vlan");
    assert_eq!(vlan.outcome, Outcome::Validated);
    assert!(
        vlan.notices
            .iter()
            .any(|n| n.contains("copied Saltbox's default")),
        "{vlan:?}"
    );
    let motd = results
        .files
        .iter()
        .find(|f| f.file == "motd.yml")
        .expect("motd");
    assert_eq!(motd.outcome, Outcome::Validated);
    assert!(
        motd.notices
            .iter()
            .any(|n| n.contains("Migrated motd.yml to the current format")),
        "{motd:?}"
    );
}

/// `check_or_prechecked` discards a pre-checked outcome when a default
/// was copied in the step, and returns it directly when the file already
/// existed.
#[tokio::test]
async fn check_or_prechecked_respects_default_copy_and_reuses_existing() {
    let root = saltbox_root("valid").expect("root");
    let defaults = root.path().join("defaults");
    std::fs::create_dir(&defaults).expect("defaults");
    std::fs::rename(
        root.path().join("hetzner_vlan.yml"),
        defaults.join("hetzner_vlan.yml.default"),
    )
    .expect("move default");
    let term = indicatif::InMemoryTerm::new(40, 120);
    let shutdown = Shutdown::new();
    let mut runner = Runner::start(
        "test",
        &shutdown,
        None,
        Options {
            target: Target::InMemory {
                term,
                colour: false,
            },
        },
    );
    let settings = Settings {
        root: root.path().to_path_buf(),
        sandbox_var: None,
        zoneinfo: Vec::new(),
        http: Http::new(&Proxy::Off, Duration::from_secs(5)).expect("client"),
        cloudflare_url: "http://127.0.0.1:1/".to_string(),
        dockerhub_url: "http://127.0.0.1:1/".to_string(),
        backoff: no_wait,
    };
    let root_fd = Root::new(&settings.root);
    let vlan_file = FILES
        .iter()
        .copied()
        .find(|f| f.path == "hetzner_vlan.yml")
        .expect("vlan file");
    let checked = runner
        .step(Labels::new("test", "test"), async |step| {
            let mut notes = Notes::default();
            let outcome = check_or_prechecked(
                step,
                &settings,
                &root_fd,
                vlan_file,
                &mut notes,
                None,
                Some(Err(FileError::Missing("stale".to_string()))),
            );
            assert!(outcome.is_ok(), "{outcome:?}");
            assert!(
                notes
                    .notices
                    .iter()
                    .any(|n| n.contains("copied Saltbox's default"))
            );
            // When the file already exists (`copied == false`), the
            // pre-checked result is returned directly.
            let settings_file = FILES
                .iter()
                .copied()
                .find(|f| f.path == "settings.yml")
                .expect("settings file");
            let mut notes = Notes::default();
            let reused = check_or_prechecked(
                step,
                &settings,
                &root_fd,
                settings_file,
                &mut notes,
                None,
                Some(Err(FileError::Missing("from-precheck".to_string()))),
            );
            assert_eq!(
                reused.expect_err("reused"),
                FileError::Missing("from-precheck".to_string())
            );
            Ok(())
        })
        .await;
    runner.finish();
    assert!(checked.is_ok());
}

/// `Precheck` caches static schema-backed files, skips `motd.yml`,
/// `INVENTORY`, and missing files with defaults, and cancels its child
/// token on drop.
#[tokio::test]
async fn precheck_slots_and_drop_cancellation() {
    let root = saltbox_root("valid").expect("root");
    // Remove `hetzner_vlan.yml` (has a Saltbox default) and create
    // `localhost.yml` so both skip branches are exercised.
    std::fs::remove_file(root.path().join("hetzner_vlan.yml")).expect("rm vlan");
    let inv = root.path().join(INVENTORY);
    std::fs::create_dir_all(inv.parent().expect("parent")).expect("mkdir");
    std::fs::write(&inv, "other: 1\n").expect("inv");
    // Corrupt `backup_config.schema.yml` so `Precheck` caches `Err(Schema)`.
    std::fs::write(
        root.path().join("schema/backup_config.schema.yml"),
        "bad: [\n",
    )
    .expect("bad schema");

    let term = indicatif::InMemoryTerm::new(40, 120);
    let shutdown = Shutdown::new();
    let mut runner = Runner::start(
        "test",
        &shutdown,
        None,
        Options {
            target: Target::InMemory {
                term,
                colour: false,
            },
        },
    );
    let settings = Settings {
        root: root.path().to_path_buf(),
        sandbox_var: None,
        zoneinfo: Vec::new(),
        http: Http::new(&Proxy::Off, Duration::from_secs(5)).expect("client"),
        cloudflare_url: "http://127.0.0.1:1/".to_string(),
        dockerhub_url: "http://127.0.0.1:1/".to_string(),
        backoff: no_wait,
    };
    let done = runner
        .step(Labels::new("test", "test"), async |step| {
            let pre = Precheck::start(step, &settings);
            let results = pre.finish(false).await;
            assert_eq!(results.len(), FILES.len() - 1);
            let slot = |path: &str| {
                let idx = FILES[1..]
                    .iter()
                    .position(|f| f.path == path)
                    .expect("file in FILES[1..]");
                &results[idx]
            };
            assert!(matches!(slot("adv_settings.yml"), Some(Ok(_))));
            assert!(matches!(
                slot("backup_config.yml"),
                Some(Err(FileError::Schema(_)))
            ));
            assert!(slot("hetzner_vlan.yml").is_none());
            assert!(matches!(slot("settings.yml"), Some(Ok(_))));
            assert!(slot("motd.yml").is_none());
            assert!(slot(INVENTORY).is_none());

            // Dropping `Precheck` cancels its child token.
            let dropped = Precheck::start(step, &settings);
            let child = dropped.cancel.clone();
            drop(dropped);
            assert!(child.is_cancelled());
            Ok(())
        })
        .await;
    runner.finish();
    assert!(done.is_ok());
}
