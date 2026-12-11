//! `sb validate-config` through the built binary (config plan Task 11):
//! its help and arguments as a normal run, and the command end to end on
//! fixture sets through `SB_SALTBOX_DIR`, with both credential checks
//! answered by sb-config's fake (root runs: `SB_TEST_ROOT=1`, logging
//! under the test's directory).

mod common;
mod root_gate;

use assert_cmd::prelude::*;
use predicates::prelude::*;
use sb_config::testing::{Answer, Fake, saltbox_root};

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

/// `sb validate-config` on the Saltbox root `root`, the checks sent to
/// `fake`, plain (piped).
fn validate(root: &std::path::Path, fake: &Fake) -> std::process::Output {
    common::sb()
        .arg("validate-config")
        .env("SB_SALTBOX_DIR", root)
        .env("CLOUDFLARE_BASE_URL", format!("{}/client/v4/", fake.url()))
        .env(
            "SB_DOCKERHUB_URL",
            format!("{}/v2/users/login/", fake.url()),
        )
        .output()
        .expect("run sb")
}

/// sb-go's help text; `--verbose` hidden (config decision 1, the
/// maintainer, 2026-11-18).
#[test]
fn help_is_sb_gos_and_verbose_is_hidden() {
    // The whole layout, as sb-go's help (cli-core's renderer).
    let help = common::sb()
        .args(["validate-config", "--help", "--color=never"])
        .assert()
        .success()
        .stdout(predicate::str::contains(
            "Validate Saltbox configuration files",
        ));
    insta::assert_snapshot!(
        "validate_config_help",
        String::from_utf8_lossy(&help.get_output().stdout)
    );
    common::sb().args(["validate-config", "x"]).assert().code(2);
    // sb-go's `-v`, accepted (the maintainer, 2026-11-18): `--help` after
    // it parses only if it does, and runs nothing.
    common::sb()
        .args(["validate-config", "-v", "--help"])
        .assert()
        .success();
}

/// A valid set: every step done, both checks sent, exit 0.
#[test]
fn a_valid_set_passes() {
    if !root_gate::requested() {
        return;
    }
    let root = saltbox_root("valid").expect("root");
    let fake = healthy();
    let out = validate(root.path(), &fake);
    let text = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(0), "{text}");
    for line in [
        "sb validate-config",
        "✓ Validated accounts.yml",
        "✓ Cloudflare API credentials validated",
        "✓ Docker Hub credentials validated",
        "✓ Saltbox configuration validated",
    ] {
        assert!(text.contains(line), "{line}\n{text}");
    }
    assert!(!text.contains('\x1b'), "{text}");
    assert!(out.stdout.is_empty(), "{out:?}");
    let targets: Vec<String> = fake.seen().into_iter().map(|s| s.target).collect();
    for target in [
        "/client/v4/zones?name=example.com",
        "/client/v4/zones/z1/settings/ssl",
        "/v2/users/login/",
    ] {
        assert!(targets.iter().any(|t| t == target), "{target}: {targets:?}");
    }
    assert_eq!(targets.len(), 3);
}

/// An old-format motd.yml is migrated, its original copied into
/// `SB_BACKUPS_DIR`, and the run passes (motd decision 4).
#[test]
fn an_old_motd_yml_is_migrated() {
    if !root_gate::requested() {
        return;
    }
    let root = saltbox_root("valid").expect("root");
    let old = "plex:\n  - name: Plex\n    url: http://plex:32400\n    token: plex-token-zz\n";
    std::fs::write(root.path().join("motd.yml"), old).expect("motd.yml");
    let backups = root.path().join("backups");
    let fake = healthy();
    let out = common::sb()
        .arg("validate-config")
        .env("SB_SALTBOX_DIR", root.path())
        .env("SB_BACKUPS_DIR", &backups)
        .env("CLOUDFLARE_BASE_URL", format!("{}/client/v4/", fake.url()))
        .env(
            "SB_DOCKERHUB_URL",
            format!("{}/v2/users/login/", fake.url()),
        )
        .output()
        .expect("run sb");
    let text = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(0), "{text}");
    let notice = format!(
        "Migrated motd.yml to the current format (backup: {}/motd.yml.",
        backups.display()
    );
    assert!(text.contains(&notice), "{text}");
    let copies: Vec<_> = std::fs::read_dir(&backups).expect("backups").collect();
    assert_eq!(copies.len(), 1);
    let copy = copies[0].as_ref().expect("entry").path();
    assert_eq!(std::fs::read_to_string(copy).expect("copy"), old);
    assert!(
        std::fs::read_to_string(root.path().join("motd.yml"))
            .expect("motd.yml")
            .contains("  instances:\n")
    );
}

/// A broken set: the issue in its file's block, exit 1, no secret shown.
#[test]
fn a_broken_set_fails_with_its_issues() {
    if !root_gate::requested() {
        return;
    }
    let root = saltbox_root("valid").expect("root");
    let accounts = root.path().join("accounts.yml");
    let text = std::fs::read_to_string(&accounts).expect("read");
    let broken = text
        .replace("email: seed@example.com", "email: not-an-email")
        .replace("pass: correct-horse-battery", "pass: !!null s3cret-pass");
    // Each edit applied (the fixture could drift).
    assert!(broken.contains("email: not-an-email"), "{broken}");
    assert!(broken.contains("pass: !!null s3cret-pass"), "{broken}");
    std::fs::write(&accounts, broken).expect("write");
    std::fs::remove_file(root.path().join("settings.yml")).expect("remove");
    let out = validate(root.path(), &healthy());
    let text = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(1), "{text}");
    for line in [
        "✗ Validation of accounts.yml",
        "accounts.yml:6:9: user.pass: cannot decode !!str `[REDACTED]` as a !!null",
        "✗ Validation of settings.yml",
        "required config file not found:",
        "✓ Validated adv_settings.yml",
    ] {
        assert!(text.contains(line), "{line}\n{text}");
    }
    assert!(!text.contains("s3cret-pass"), "{text}");
    // The decode error stops accounts.yml's rules: the email isn't checked.
    assert!(!text.contains("user.email"), "{text}");
    // Each issue once, in its file's block; not repeated by cli-core.
    assert_eq!(
        text.matches("user.pass: cannot decode").count(),
        1,
        "{text}"
    );
    // The log's pointer once, after the tree, then the edit that fixes
    // the file with issues (not the missing one, which sb edit can't
    // open).
    assert_eq!(text.matches("details: ").count(), 1, "{text}");
    let end: Vec<&str> = text.trim_end().lines().rev().take(2).collect();
    assert_eq!(end[0], "Fix with: sb edit accounts", "{text}");
    assert!(end[1].starts_with("details: "), "{text}");
    assert!(end[1].contains("(run "), "{text}");
}

/// Without a fake, both checks go to the harness's refused loopback port
/// (`common::apply_sb_env`): no test reaches Cloudflare or Docker Hub.
#[test]
fn checks_are_refused_by_default() {
    if !root_gate::requested() {
        return;
    }
    let root = saltbox_root("valid").expect("root");
    let out = common::sb()
        .arg("validate-config")
        .env("SB_SALTBOX_DIR", root.path())
        .output()
        .expect("run sb");
    let text = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(1), "{text}");
    assert!(
        text.contains("✗ Cloudflare API credentials validation"),
        "{text}"
    );
    assert!(
        text.contains("✗ Docker Hub credentials validation"),
        "{text}"
    );
    assert!(text.contains("127.0.0.1"), "{text}");
}

/// A test or debugging URL in place of a service's is in the run log (a
/// leftover export would otherwise send real credentials elsewhere
/// unseen).
#[test]
fn a_service_url_override_is_logged() {
    if !root_gate::requested() {
        return;
    }
    let root = saltbox_root("valid").expect("root");
    let logs = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).expect("log dir");
    let fake = healthy();
    // A password in the URL never reaches the log (the fake ignores it).
    let with_password = fake.url().replace("http://", "http://u:hunter2-url@");
    assert_ne!(with_password, fake.url(), "the fake's URL changed form");
    let out = common::sb()
        .arg("validate-config")
        .env("SB_LOG_DIR", logs.path())
        .env("SB_SALTBOX_DIR", root.path())
        .env("CLOUDFLARE_BASE_URL", format!("{}/client/v4/", fake.url()))
        .env(
            "SB_DOCKERHUB_URL",
            format!("{with_password}/v2/users/login/"),
        )
        .output()
        .expect("run sb");
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    let log: String = std::fs::read_dir(logs.path())
        .expect("logs")
        .map(|e| std::fs::read_to_string(e.expect("entry").path()).expect("read"))
        .collect();
    for name in ["CLOUDFLARE_BASE_URL", "SB_DOCKERHUB_URL"] {
        assert!(
            log.contains(&format!("variable=\"{name}\"")),
            "{name}\n{log}"
        );
    }
    // Both URLs, the second without its credentials.
    for url in [
        format!("{}/client/v4/", fake.url()),
        format!("{}/v2/users/login/", fake.url()),
    ] {
        assert!(log.contains(&format!("url=\"{url}\"")), "{url}\n{log}");
    }
    assert!(!log.contains("hunter2-url"), "{log}");
}

/// The checks run concurrently (both requests open at once) and both
/// finish when one fails (config decision 3): once both are released,
/// Docker Hub's refusal shows its block and Cloudflare goes on to pass.
#[test]
fn both_checks_finish_when_one_fails() {
    if !root_gate::requested() {
        return;
    }
    let root = saltbox_root("valid").expect("root");
    let fake = Fake::start().expect("fake");
    fake.script("/client/v4/zones", Answer::json(200, ZONES).held());
    fake.script(
        "/client/v4/zones/z1/settings/ssl",
        Answer::json(200, SSL_FULL),
    );
    fake.script(
        "/v2/users/login/",
        Answer::json(401, r#"{"message":"Incorrect authentication credentials"}"#).held(),
    );
    let child = common::sb()
        .arg("validate-config")
        .env("SB_SALTBOX_DIR", root.path())
        .env("CLOUDFLARE_BASE_URL", format!("{}/client/v4/", fake.url()))
        .env(
            "SB_DOCKERHUB_URL",
            format!("{}/v2/users/login/", fake.url()),
        )
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .expect("run sb");
    // Both requests open at once, both held: concurrent, whichever check
    // starts first.
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    let both = || {
        let seen: Vec<String> = fake.seen().into_iter().map(|s| s.target).collect();
        seen.iter().any(|t| t.starts_with("/client/v4/zones?"))
            && seen.iter().any(|t| t == "/v2/users/login/")
    };
    while !both() && std::time::Instant::now() < deadline {
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    let concurrent = both();
    fake.release();
    let out = child.wait_with_output().expect("wait for sb");
    let text = String::from_utf8_lossy(&out.stderr);
    assert!(concurrent, "{text}");
    assert_eq!(out.status.code(), Some(1), "{text}");
    for line in [
        "✗ Docker Hub credentials validation",
        "Docker Hub authentication failed (HTTP 401): Incorrect authentication credentials",
        "✓ Cloudflare API credentials validated",
        "✗ Validating accounts.yml   sub-step failed",
    ] {
        assert!(text.contains(line), "{line}\n{text}");
    }
    // The pointer once, at the end; a failed check alone is no file's
    // issue, so no `Fix with:` line.
    assert_eq!(text.matches("details: ").count(), 1, "{text}");
    assert!(
        text.trim_end()
            .lines()
            .last()
            .unwrap_or_default()
            .starts_with("details: "),
        "{text}"
    );
    assert!(!text.contains("Fix with:"), "{text}");
    // The failure is shown once: in its block, not again by cli-core.
    assert_eq!(
        text.matches("Incorrect authentication credentials").count(),
        1,
        "{text}"
    );
}

/// Warnings and skipped checks are notices under their file's step:
/// sb-go's short-password text and the "no credentials" skip.
#[test]
fn warnings_and_skipped_checks_are_notices() {
    if !root_gate::requested() {
        return;
    }
    let root = saltbox_root("valid").expect("root");
    let accounts = root.path().join("accounts.yml");
    let text = std::fs::read_to_string(&accounts).expect("read");
    let edited = text
        .replace("pass: correct-horse-battery", "pass: short1")
        .split("dockerhub:")
        .next()
        .expect("before dockerhub")
        .to_string();
    assert!(edited.contains("pass: short1"), "{edited}");
    std::fs::write(&accounts, edited).expect("write");
    let fake = healthy();
    let out = validate(root.path(), &fake);
    let text = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(0), "{text}");
    for line in [
        "! Password is shorter than 12 characters (6).",
        "› no Docker Hub credentials set; skipped",
        "› inventories/host_vars/localhost.yml not found; skipped",
    ] {
        assert!(text.contains(line), "{line}\n{text}");
    }
    assert_eq!(fake.seen().len(), 2, "only Cloudflare's requests");
}

/// No known secret reaches any output or the run log, even when both
/// services echo back the credential each was sent (success criterion 6,
/// through the binary). A service only receives its own credential, so
/// that is all it can echo; a password never leaves the host and is
/// covered where it can show, an issue on it
/// (`a_broken_set_fails_with_its_issues`; sb-config's run log test).
#[test]
fn no_known_secret_reaches_any_output_or_the_log() {
    const TOKEN: &str = "token-not-a-real-secret-2";
    const HUB_TOKEN: &str = "hub-not-a-real-secret-3";
    if !root_gate::requested() {
        return;
    }
    let root = saltbox_root("valid").expect("root");
    let accounts = format!(
        "user:\n  name: seed\n  email: seed@example.com\n  domain: example.com\n  \
         pass: correct-horse-battery\ncloudflare:\n  scoped_token: {TOKEN}\n\
         dockerhub:\n  user: seed\n  token: {HUB_TOKEN}\n"
    );
    std::fs::write(root.path().join("accounts.yml"), accounts).expect("write");
    let fake = Fake::start().expect("fake");
    fake.script(
        "/client/v4/zones",
        Answer::json(
            403,
            format!(
                r#"{{"success":false,"errors":[{{"code":9109,"message":"bad token {TOKEN}"}}]}}"#
            ),
        ),
    );
    fake.script(
        "/v2/users/login/",
        Answer::json(
            401,
            format!(r#"{{"message":"wrong password {HUB_TOKEN}"}}"#),
        ),
    );
    let logs = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).expect("logs");
    let out = common::sb()
        .arg("validate-config")
        .env("SB_LOG_DIR", logs.path())
        .env("SB_SALTBOX_DIR", root.path())
        .env("CLOUDFLARE_BASE_URL", format!("{}/client/v4/", fake.url()))
        .env(
            "SB_DOCKERHUB_URL",
            format!("{}/v2/users/login/", fake.url()),
        )
        .output()
        .expect("run sb");
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(1), "{stderr}");
    // The refusals are shown, the echoed credentials taken out.
    assert!(stderr.contains("bad token [REDACTED]"), "{stderr}");
    assert!(stderr.contains("wrong password [REDACTED]"), "{stderr}");
    let log: String = std::fs::read_dir(logs.path())
        .expect("logs")
        .map(|e| std::fs::read_to_string(e.expect("entry").path()).expect("read"))
        .collect();
    assert!(log.contains("[REDACTED]"), "{log}");
    let stdout = String::from_utf8_lossy(&out.stdout);
    for secret in [TOKEN, HUB_TOKEN] {
        for (name, text) in [("stderr", &*stderr), ("stdout", &*stdout), ("log", &*log)] {
            assert!(!text.contains(secret), "{secret} in {name}:\n{text}");
        }
    }
}

/// sb on a terminal (util-linux `script`, as colour.rs), its checks
/// answered by `fake`.
fn validate_on_a_terminal(
    root: &std::path::Path,
    fake: &Fake,
    args: &str,
    env: &[(&str, &str)],
) -> String {
    let program = common::sb().get_program().to_string_lossy().into_owned();
    let mut cmd = std::process::Command::new("timeout");
    common::apply_sb_env(&mut cmd);
    cmd.args([
        "30",
        "script",
        "-qec",
        &format!("stty cols 100 rows 30; exec '{program}' validate-config {args}"),
        "/dev/null",
    ])
    .env("TERM", "xterm-256color")
    .env("SB_SALTBOX_DIR", root)
    .env("CLOUDFLARE_BASE_URL", format!("{}/client/v4/", fake.url()))
    .env(
        "SB_DOCKERHUB_URL",
        format!("{}/v2/users/login/", fake.url()),
    );
    for (k, v) in env {
        cmd.env(k, v);
    }
    let out = cmd.output().expect("run script");
    let text = String::from_utf8_lossy(&out.stdout).into_owned();
    // script -e passes sb's exit code through.
    assert_eq!(out.status.code(), Some(0), "{args} {env:?}: {text:?}");
    text
}

/// Whether `text` has a colour code (SGR), as opposed to the live area's
/// cursor and erase codes.
fn has_colour(text: &str) -> bool {
    let mut rest = text;
    while let Some(at) = rest.find("\x1b[") {
        let after = &rest[at + 2..];
        let end = after
            .find(|c: char| !(c.is_ascii_digit() || c == ';'))
            .unwrap_or(after.len());
        if after[end..].starts_with('m') && end > 0 && &after[..end] != "0" {
            return true;
        }
        rest = &after[end..];
    }
    false
}

/// On a terminal the run is live and coloured; `--color=never` and
/// `NO_COLOR` take the colour away, as for every sb output (success
/// criterion 9). Piped output is plain (`a_valid_set_passes`).
#[test]
fn colour_follows_the_flag_and_no_color_on_a_terminal() {
    if !root_gate::requested() {
        return;
    }
    let root = saltbox_root("valid").expect("root");
    let coloured = validate_on_a_terminal(root.path(), &healthy(), "", &[]);
    assert!(has_colour(&coloured), "{coloured:?}");
    assert!(
        coloured.contains("Saltbox configuration validated"),
        "{coloured:?}"
    );
    for (args, env) in [("--color=never", &[][..]), ("", &[("NO_COLOR", "1")][..])] {
        let plain = validate_on_a_terminal(root.path(), &healthy(), args, env);
        assert!(!has_colour(&plain), "{args} {env:?}: {plain:?}");
        assert!(
            plain.contains("Saltbox configuration validated"),
            "{plain:?}"
        );
    }
}

/// `validate-config --json` (config spec, `--json`; decision 9): the steps
/// on stderr, the document alone on stdout, every file and both checks
/// validated, exit 0.
#[test]
fn json_prints_the_document() {
    if !root_gate::requested() {
        return;
    }
    let root = saltbox_root("valid").expect("root");
    let fake = healthy();
    let out = common::sb()
        .args(["validate-config", "--json"])
        .env("SB_SALTBOX_DIR", root.path())
        .env("CLOUDFLARE_BASE_URL", format!("{}/client/v4/", fake.url()))
        .env(
            "SB_DOCKERHUB_URL",
            format!("{}/v2/users/login/", fake.url()),
        )
        .output()
        .expect("run sb");
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(0), "{stderr}");
    assert!(
        stderr.contains("✓ Saltbox configuration validated"),
        "{stderr}"
    );
    let stdout = String::from_utf8(out.stdout).expect("UTF-8");
    assert_eq!(stdout.lines().count(), 1, "{stdout}");
    assert!(
        stdout.starts_with(
            r#"{"schema":1,"files":[{"file":"accounts.yml","outcome":"validated","issues":[]},"#
        ),
        "{stdout}"
    );
    assert!(
        stdout.contains(r#"{"file":"inventories/host_vars/localhost.yml","outcome":"skipped","reason":"inventories/host_vars/localhost.yml not found; skipped","issues":[]}"#),
        "{stdout}"
    );
    assert!(
        stdout.ends_with(concat!(
            r#""checks":[{"check":"cloudflare","outcome":"validated"},{"check":"dockerhub","outcome":"validated"}]}"#,
            "\n"
        )),
        "{stdout}"
    );
}

/// A broken set: exit 1 as without `--json`, each issue with its position
/// in its file, a missing file failed with its error, no secret shown.
#[test]
fn json_reports_issues_with_their_positions() {
    if !root_gate::requested() {
        return;
    }
    let root = saltbox_root("valid").expect("root");
    let accounts = root.path().join("accounts.yml");
    let text = std::fs::read_to_string(&accounts).expect("read");
    let broken = text.replace("pass: correct-horse-battery", "pass: !!null s3cret-pass");
    assert!(broken.contains("pass: !!null s3cret-pass"), "{broken}");
    std::fs::write(&accounts, broken).expect("write");
    std::fs::remove_file(root.path().join("settings.yml")).expect("remove");
    let fake = healthy();
    let out = common::sb()
        .args(["validate-config", "--json"])
        .env("SB_SALTBOX_DIR", root.path())
        .env("CLOUDFLARE_BASE_URL", format!("{}/client/v4/", fake.url()))
        .env(
            "SB_DOCKERHUB_URL",
            format!("{}/v2/users/login/", fake.url()),
        )
        .output()
        .expect("run sb");
    assert_eq!(
        out.status.code(),
        Some(1),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let stdout = String::from_utf8(out.stdout).expect("UTF-8");
    assert!(
        stdout.contains(r#"{"file":"accounts.yml","line":6,"column":9,"path":"user.pass","severity":"error","message":"cannot decode !!str `[REDACTED]` as a !!null"}"#),
        "{stdout}"
    );
    assert!(
        stdout.contains(
            r#"{"file":"settings.yml","outcome":"failed","error":"required config file not found: "#
        ),
        "{stdout}"
    );
    assert!(!stdout.contains("s3cret-pass"), "{stdout}");
    // stdout is the document alone, one line of JSON; the closing lines
    // stay on stderr with the steps.
    let document: serde_json::Value = serde_json::from_str(&stdout).expect("JSON alone");
    assert_eq!(document["schema"], 1, "{stdout}");
    assert_eq!(stdout.lines().count(), 1, "{stdout}");
    assert!(
        !stdout.contains("Fix with:") && !stdout.contains("details:"),
        "{stdout}"
    );
    let stderr = String::from_utf8_lossy(&out.stderr);
    let end: Vec<&str> = stderr.trim_end().lines().rev().take(2).collect();
    assert_eq!(end[0], "Fix with: sb edit accounts", "{stderr}");
    assert!(end[1].starts_with("details: "), "{stderr}");
}

/// A missing providers.yml gets Saltbox's default (config spec, decision
/// 10): the notice on stderr and in `--json`'s `notices`, the copy 0600,
/// then the copy checked; a credential in it never shows on stdout,
/// stderr or in the log, an issue on it naming the key.
#[test]
fn json_notes_a_copied_default_and_hides_its_credentials() {
    const DNS_TOKEN: &str = "dns-not-a-real-secret-5";
    if !root_gate::requested() {
        return;
    }
    let root = saltbox_root("valid").expect("root");
    std::fs::remove_file(root.path().join("providers.yml")).expect("remove");
    std::fs::create_dir(root.path().join("defaults")).expect("defaults");
    std::fs::write(
        root.path().join("defaults/providers.yml.default"),
        format!("duckdns:\n  token: !!null {DNS_TOKEN}\n"),
    )
    .expect("default");
    let fake = healthy();
    let logs = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).expect("logs");
    let out = common::sb()
        .args(["validate-config", "--json"])
        .env("SB_LOG_DIR", logs.path())
        .env("SB_SALTBOX_DIR", root.path())
        .env("CLOUDFLARE_BASE_URL", format!("{}/client/v4/", fake.url()))
        .env(
            "SB_DOCKERHUB_URL",
            format!("{}/v2/users/login/", fake.url()),
        )
        .output()
        .expect("run sb");
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(1), "{stderr}");
    let notice = "providers.yml was missing; copied Saltbox's default";
    assert!(stderr.contains(&format!("› {notice}")), "{stderr}");
    let stdout = String::from_utf8(out.stdout).expect("UTF-8");
    assert!(
        stdout.contains(&format!(
            r#"{{"file":"providers.yml","line":2,"column":10,"path":"duckdns.token","severity":"error","message":"cannot decode !!str `[REDACTED]` as a !!null"}}],"notices":["{notice}"]}}"#
        )),
        "{stdout}"
    );
    let mode = std::fs::metadata(root.path().join("providers.yml"))
        .expect("copied")
        .permissions();
    assert_eq!(
        std::os::unix::fs::PermissionsExt::mode(&mode) & 0o7777,
        0o600
    );
    let log: String = std::fs::read_dir(logs.path())
        .expect("logs")
        .map(|e| std::fs::read_to_string(e.expect("entry").path()).expect("read"))
        .collect();
    assert!(
        log.contains("missing config file copied from Saltbox's default"),
        "{log}"
    );
    for (name, text) in [("stderr", &*stderr), ("stdout", &*stdout), ("log", &*log)] {
        assert!(!text.contains(DNS_TOKEN), "{name}:\n{text}");
    }
}

/// `SB_SANDBOX_DIR` moves the Sandbox checkout whose roles' renamed keys
/// validate-config reports: found there, and not at
/// `<server_appdata_path>/sandbox`.
#[test]
fn sb_sandbox_dir_moves_the_sandbox_roles() {
    if !root_gate::requested() {
        return;
    }
    let root = saltbox_root("valid").expect("root");
    let put = |relative: &str, text: &str| {
        let path = root.path().join(relative);
        std::fs::create_dir_all(path.parent().expect("parent")).expect("dirs");
        std::fs::write(path, text).expect("write");
    };
    put(
        "inventories/group_vars/all.yml",
        sb_ops::testing::SALTBOX_ALL_YML,
    );
    put(
        "checkouts/sandbox/roles/lumen/meta/saltbox_role.yml",
        "schema: 1\ninstances:\n  single: \"lumen\"\npaths:\n  folder: \"{name}\"\n  \
         location: \"{appdata}/{folder}\"\nrenamed_from:\n  \
         lumen_role_paths_folder:\n    - {name: \"lumen_folder\"}\n",
    );
    // A decoy at the default place, read only while the variable is
    // unset: its ignored key is a warning, so that run still passes.
    put(
        "appdata/sandbox/roles/decoy/meta/saltbox_role.yml",
        "schema: 1\ninstances:\n  multi: [\"decoy\"]\npaths:\n  folder: \"{name}\"\n  \
         location: \"{appdata}/{folder}\"\n",
    );
    put(
        "inventories/host_vars/localhost.yml",
        &format!(
            "server_appdata_path: \"{}\"\nlumen_folder: invented\n\
             decoy_instances: [decoy, decoy-x]\ndecoy-x_paths_folder: invented\n",
            root.path().join("appdata").display()
        ),
    );
    let renamed = "inventories/host_vars/localhost.yml:2:1: lumen_folder: renamed to \
                   lumen_role_paths_folder (role lumen)";
    let ignored = "! inventories/host_vars/localhost.yml:4:1: decoy-x_paths_folder: Ansible \
                   ignores this key; use decoy-x_paths_location to move the instance \
                   'decoy-x' (role decoy)";
    let fake = healthy();
    let run = |sandbox: Option<&std::path::Path>| {
        let logs = tempfile::tempdir().expect("logs");
        let mut cmd = common::sb();
        cmd.arg("validate-config")
            .env("SB_SALTBOX_DIR", root.path())
            .env("SB_LOG_DIR", logs.path())
            .env("CLOUDFLARE_BASE_URL", format!("{}/client/v4/", fake.url()))
            .env(
                "SB_DOCKERHUB_URL",
                format!("{}/v2/users/login/", fake.url()),
            );
        if let Some(sandbox) = sandbox {
            cmd.env("SB_SANDBOX_DIR", sandbox);
        }
        cmd.output().expect("run sb")
    };
    let out = run(Some(&root.path().join("checkouts/sandbox")));
    let text = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(1), "{text}");
    assert!(text.contains(renamed), "{text}");
    assert!(!text.contains("decoy-x_paths_folder"), "{text}");
    let out = run(None);
    let text = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(0), "{text}");
    assert!(!text.contains("lumen_folder"), "{text}");
    assert!(text.contains(ignored), "{text}");
}

/// Renamed and ignored variables in `localhost.yml` (the
/// announcement-conditions spec, "Renamed and ignored variables"): an
/// old name a role's metadata lists is an issue naming the new key, with
/// its position, and fails the run; a configured instance's ignored
/// `_paths_folder` is a warning; a role whose metadata sb can't read adds
/// nothing.
#[test]
fn renamed_and_ignored_variables_in_the_inventory() {
    if !root_gate::requested() {
        return;
    }
    let root = saltbox_root("valid").expect("root");
    let put = |relative: &str, text: &str| {
        let path = root.path().join(relative);
        std::fs::create_dir_all(path.parent().expect("parent")).expect("dirs");
        std::fs::write(path, text).expect("write");
    };
    put(
        "inventories/group_vars/all.yml",
        sb_ops::testing::SALTBOX_ALL_YML,
    );
    put(
        "roles/whisparr/meta/saltbox_role.yml",
        "schema: 1\ninstances:\n  multi: [\"whisparr\"]\npaths:\n  folder: \"{name}\"\n  \
         location: \"{appdata}/{folder}\"\nrenamed_from:\n  \
         whisparr_role_paths_folder:\n    - {name: \"whisparr_paths_folder\"}\n",
    );
    put(
        "roles/radarr/meta/saltbox_role.yml",
        "schema: 1\ninstances:\n  multi: [\"radarr\"]\npaths:\n  folder: \"{name}\"\n  \
         location: \"{appdata}/{folder}\"\n",
    );
    put("roles/broken/meta/saltbox_role.yml", "schema: 2\n");
    put(
        "inventories/host_vars/localhost.yml",
        &format!(
            "server_appdata_path: \"{}\"\nwhisparr_instances: [whisparr, whisparr-x]\n\
             whisparr_paths_folder: invented\nwhisparr_paths_location: /srv/invented\n\
             whisparr-x_paths_folder: invented\nbroken_old: 1\n\
             radarr_instances: invented\nradarr-x_paths_folder: invented\n",
            root.path().join("appdata").display()
        ),
    );
    let logs = tempfile::tempdir().expect("logs");
    let fake = healthy();
    let out = common::sb()
        .arg("validate-config")
        .env("SB_SALTBOX_DIR", root.path())
        .env("SB_LOG_DIR", logs.path())
        .env("CLOUDFLARE_BASE_URL", format!("{}/client/v4/", fake.url()))
        .env(
            "SB_DOCKERHUB_URL",
            format!("{}/v2/users/login/", fake.url()),
        )
        .output()
        .expect("run sb");
    let text = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(1), "{text}");
    // radarr's instances sb can't tell: no warning, and the log says why.
    assert!(!text.contains("radarr-x_paths_folder"), "{text}");
    let log = std::fs::read_to_string(logs.path().join("sb.log")).expect("log");
    assert!(
        log.lines()
            .any(|line| line.contains("role instances unknown")
                && line.contains("radarr")
                && line.contains("radarr_instances")),
        "{log}"
    );
    for line in [
        "inventories/host_vars/localhost.yml:3:1: whisparr_paths_folder: renamed to \
         whisparr_role_paths_folder (role whisparr)",
        "! inventories/host_vars/localhost.yml:5:1: whisparr-x_paths_folder: Ansible ignores \
         this key; use whisparr-x_paths_location to move the instance 'whisparr-x' (role \
         whisparr)",
        "Fix with: sb edit inventory",
    ] {
        assert!(text.contains(line), "{line}\n{text}");
    }
    assert!(!text.contains("broken_old"), "{text}");
    // The instance whisparr's own location key is a valid override.
    assert!(!text.contains("whisparr_paths_location"), "{text}");
}
