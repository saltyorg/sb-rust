//! The `--json` convention (cli-core spec, `--json`; ADR-034), checked
//! over every command that has the flag, through the built binary: on
//! stdout exactly one JSON object and one newline, `"schema": 1` its first
//! key, no ESC byte when colour is forced (`--color=always`, and
//! `CLICOLOR_FORCE=1`); a partial failure reported inside the document,
//! with the command's own exit code; a fatal error with stdout empty and
//! the exit code the run has without `--json`. Each command's own tests
//! pin its keys. Every world is invented: temporary directories, sb's
//! fakes (the Engine API, the Docker controller, the credential
//! services), sb-config's fixture sets.
//!
//! Every command but `version` needs root (a run as root that logs:
//! `SB_TEST_ROOT=1`, the log under the test's directory).

use crate::common;
use crate::root_gate;
use crate::tag_cache;

use std::path::{Path, PathBuf};
use std::process::Output;

use sb_docker::testing::controller::{Answer as ControllerAnswer, FakeController};
use sb_docker::testing::{FakeEngine, Options, inspects};

/// One `--json` run: its arguments after `sb`, and its environment.
struct Run {
    args: Vec<String>,
    env: Vec<(String, std::ffi::OsString)>,
}

impl Run {
    fn new(args: &[&str]) -> Self {
        Self {
            args: args.iter().map(ToString::to_string).collect(),
            env: Vec::new(),
        }
    }

    fn env(mut self, name: &str, value: impl Into<std::ffi::OsString>) -> Self {
        self.env.push((name.to_owned(), value.into()));
        self
    }

    /// sb with these arguments (and `extra` before them), piped.
    fn output(&self, extra: &[&str], env: &[(&str, &str)]) -> Output {
        let mut cmd = common::sb();
        cmd.args(extra).args(&self.args);
        for (name, value) in &self.env {
            cmd.env(name, value);
        }
        for (name, value) in env {
            cmd.env(name, value);
        }
        cmd.output().expect("run sb")
    }

    fn shown(&self) -> String {
        self.args.join(" ")
    }

    /// The same run without `--json`.
    fn without_json(&self) -> Self {
        Self {
            args: self
                .args
                .iter()
                .filter(|a| *a != "--json")
                .cloned()
                .collect(),
            env: self.env.clone(),
        }
    }
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

/// stdout is one JSON object, `"schema": 1` first, and one newline; its
/// value.
fn one_document(run: &Run, out: &Output) -> serde_json::Value {
    let stdout = String::from_utf8(out.stdout.clone()).expect("UTF-8");
    let context = format!(
        "sb {}: {stdout:?}\nstderr: {}",
        run.shown(),
        text(&out.stderr)
    );
    assert!(stdout.ends_with('\n'), "no newline at the end: {context}");
    assert_eq!(stdout.matches('\n').count(), 1, "not one line: {context}");
    assert!(
        stdout.starts_with(r#"{"schema":1,"#),
        "schema isn't first: {context}"
    );
    let values: Vec<serde_json::Value> = serde_json::Deserializer::from_str(&stdout)
        .into_iter()
        .collect::<Result<_, _>>()
        .unwrap_or_else(|err| panic!("not JSON ({err}): {context}"));
    assert_eq!(values.len(), 1, "not one value: {context}");
    assert!(values[0].is_object(), "not an object: {context}");
    values.into_iter().next().unwrap_or_default()
}

/// A run that reports: one document, never coloured with colour forced
/// either way, exit `code`; the document of the `--color=always` run.
fn reports(run: &Run, code: i32) -> serde_json::Value {
    let forced = run.output(&["--color=always"], &[]);
    let by_env = run.output(&[], &[("CLICOLOR_FORCE", "1")]);
    for out in [&forced, &by_env] {
        assert_eq!(
            out.status.code(),
            Some(code),
            "sb {}: {}",
            run.shown(),
            text(&out.stderr)
        );
        assert!(
            !out.stdout.contains(&0x1b),
            "sb {}: an ESC byte on stdout: {:?}",
            run.shown(),
            text(&out.stdout)
        );
        one_document(run, out);
    }
    one_document(run, &forced)
}

/// A fatal error: nothing on stdout, and the exit code the same run has
/// without `--json` (not 0).
fn fails(run: &Run) {
    let json = run.output(&["--color=always"], &[]);
    let plain = run.without_json().output(&["--color=always"], &[]);
    assert_eq!(
        text(&json.stdout),
        "",
        "sb {}: stdout on a fatal error; stderr: {}",
        run.shown(),
        text(&json.stderr)
    );
    assert_ne!(json.status.code(), Some(0), "sb {}", run.shown());
    assert_eq!(
        json.status.code(),
        plain.status.code(),
        "sb {}: another exit code than without --json; stderr: {}",
        run.shown(),
        text(&json.stderr)
    );
}

fn temp() -> tempfile::TempDir {
    tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).expect("temp dir")
}

/// `sb version --json` needs no root and has no failure.
#[test]
fn version_follows_the_convention() {
    let document = reports(&Run::new(&["version", "--json"]), 0);
    assert!(document["uv_version"].is_string(), "{document}");
}

/// Every `--json` refuses an unknown flag as a usage error: exit 2,
/// nothing on stdout. Parse errors need no root.
#[test]
fn a_usage_error_leaves_stdout_empty() {
    for args in [
        &["version", "--json", "--bogus"][..],
        &["docker", "ps", "--json", "--bogus"],
        &["docker", "start", "--json", "--bogus"],
        &["docker", "stop", "--json", "--bogus"],
        &["docker", "restart", "--json", "--bogus"],
        &["validate-config", "--json", "--bogus"],
        &["list", "--json", "--bogus"],
        &["motd", "--json", "--bogus"],
        &["fact", "get", "plex", "token", "--json", "--bogus"],
        &["fact", "list", "--json", "--bogus"],
    ] {
        let out = Run::new(args).output(&[], &[]);
        assert_eq!(out.status.code(), Some(2), "sb {args:?}");
        assert_eq!(text(&out.stdout), "", "sb {args:?}");
    }
}

/// The fixture container named `name`'s ID.
fn fixture_id(name: &str) -> String {
    inspects()
        .into_iter()
        .find(|i| i["Name"] == format!("/{name}").as_str())
        .and_then(|i| i["Id"].as_str().map(str::to_string))
        .expect("fixture")
}

/// `docker ps`: the containers; a failed inspect under `errors` (exit 1);
/// an unreachable daemon is fatal (the harness's `DOCKER_HOST` leads
/// nowhere).
#[test]
fn docker_ps_follows_the_convention() {
    if !root_gate::requested() {
        return;
    }
    let engine = FakeEngine::start(Options::default()).expect("fake");
    let run = Run::new(&["docker", "ps", "--json"]).env("DOCKER_HOST", engine.host());
    let document = reports(&run, 0);
    assert_eq!(document["errors"], serde_json::json!([]), "{document}");
    let sonarr = fixture_id("sonarr");
    let failing = FakeEngine::start(Options {
        failing: [sonarr.clone()].into(),
        ..Options::default()
    })
    .expect("fake");
    let run = Run::new(&["docker", "ps", "--json"]).env("DOCKER_HOST", failing.host());
    let document = reports(&run, 1);
    assert_eq!(document["errors"][0]["id"], &sonarr[..12], "{document}");
    assert!(
        document["containers"]
            .as_array()
            .is_some_and(|c| !c.is_empty())
    );
    fails(&Run::new(&["docker", "ps", "--json"]));
}

/// The controller's world: a stand-in `systemctl` running `script`, the
/// unit file, and the controller's URL.
struct Controller {
    dir: tempfile::TempDir,
}

impl Controller {
    fn new(script: &str) -> Self {
        let dir = temp();
        let bin = dir.path().join("bin");
        std::fs::create_dir(&bin).expect("bin");
        sb_cli_core::testing::write_program(
            &bin.join("systemctl"),
            format!("#!/bin/sh\n{script}\n"),
        );
        std::fs::write(dir.path().join("unit.service"), "").expect("unit");
        Self { dir }
    }

    fn run(&self, url: &str, args: &[&str]) -> Run {
        Run::new(args)
            .env("SB_DOCKER_CONTROLLER_URL", url)
            .env(
                "SB_DOCKER_CONTROLLER_UNIT",
                self.dir.path().join("unit.service"),
            )
            .env(
                "PATH",
                format!("{}:/usr/bin:/bin", self.dir.path().join("bin").display()),
            )
    }
}

/// `docker start`, `stop` and `restart`: the jobs; a failed job's
/// containers in the document (exit 1); a controller service that isn't
/// running is fatal (no job asked for).
#[test]
fn docker_start_stop_and_restart_follow_the_convention() {
    if !root_gate::requested() {
        return;
    }
    let world = Controller::new("echo active");
    let fake = FakeController::start().expect("fake");
    // Each run asks again: every answer is the last one, repeated.
    fake.script("/start", ControllerAnswer::ok(r#"{"job_id":"job-t"}"#));
    fake.script("/stop", ControllerAnswer::ok(r#"{"job_id":"job-s"}"#));
    fake.script(
        "/job_status/job-t",
        ControllerAnswer::ok(
            r#"{"status":"completed","outcomes":[{"container":"plex","outcome":"changed"}]}"#,
        ),
    );
    fake.script(
        "/job_status/job-s",
        ControllerAnswer::ok(r#"{"status":"completed"}"#),
    );
    for args in [
        &["docker", "start", "--json"][..],
        &["docker", "stop", "--ignore", "plex", "--json"],
        &["docker", "restart", "--json"],
    ] {
        let document = reports(&world.run(fake.url(), args), 0);
        assert_eq!(document["outcome"], "done", "{document}");
    }
    let failed = FakeController::start().expect("fake");
    failed.script("/start", ControllerAnswer::ok(r#"{"job_id":"job-t"}"#));
    failed.script(
        "/job_status/job-t",
        ControllerAnswer::ok(
            r#"{"status":"failed","failed":["plex"],"outcomes":[{"container":"plex","outcome":"failed","reason":"operation_failed","error":"port is already allocated"}],"error":"one or more containers did not reach the requested state"}"#,
        ),
    );
    let document = reports(&world.run(failed.url(), &["docker", "start", "--json"]), 1);
    assert_eq!(document["outcome"], "failed", "{document}");
    assert_eq!(document["jobs"][0]["outcome"], "failed", "{document}");
    assert_eq!(
        document["jobs"][0]["containers"][0]["reason"], "operation_failed",
        "{document}"
    );
    let stopped = Controller::new("echo inactive; exit 3");
    for args in [
        &["docker", "start", "--json"][..],
        &["docker", "stop", "--json"],
        &["docker", "restart", "--json"],
    ] {
        fails(&stopped.run(fake.url(), args));
    }
}

/// The credential services' fake, answering both checks well.
fn services() -> sb_config::testing::Fake {
    use sb_config::testing::{Answer, Fake};
    let fake = Fake::start().expect("fake");
    fake.script(
        "/client/v4/zones",
        Answer::json(
            200,
            r#"{"success":true,"result":[{"id":"z1","name":"example.com"}]}"#,
        ),
    );
    fake.script(
        "/client/v4/zones/z1/settings/ssl",
        Answer::json(
            200,
            r#"{"success":true,"result":{"id":"ssl","value":"full"}}"#,
        ),
    );
    fake.script("/v2/users/login/", Answer::json(200, "{}"));
    fake
}

/// `validate-config`: the files and checks; a file that fails is in the
/// document (exit 1).
#[test]
fn validate_config_follows_the_convention() {
    if !root_gate::requested() {
        return;
    }
    let fake = services();
    let root = sb_config::testing::saltbox_root("valid").expect("root");
    let run = |root: &Path| {
        Run::new(&["validate-config", "--json"])
            .env("SB_SALTBOX_DIR", root)
            .env("CLOUDFLARE_BASE_URL", format!("{}/client/v4/", fake.url()))
            .env(
                "SB_DOCKERHUB_URL",
                format!("{}/v2/users/login/", fake.url()),
            )
    };
    reports(&run(root.path()), 0);
    std::fs::remove_file(root.path().join("settings.yml")).expect("remove");
    let document = reports(&run(root.path()), 1);
    let failed: Vec<&serde_json::Value> = document["files"]
        .as_array()
        .expect("files")
        .iter()
        .filter(|file| file["outcome"] == "failed")
        .collect();
    assert_eq!(failed.len(), 1, "{document}");
    assert_eq!(failed[0]["file"], "settings.yml", "{document}");
}

/// A Saltbox checkout and a Sandbox one with a valid tag cache, under an
/// inventory naming `appdata` (`tag_cache::seed`: no listing runs).
fn checkouts(dir: &Path) -> (PathBuf, PathBuf) {
    let root = dir.join("saltbox");
    let appdata = dir.join("appdata");
    std::fs::create_dir_all(root.join("inventories/host_vars")).expect("root");
    std::fs::write(
        root.join("inventories/host_vars/localhost.yml"),
        format!("server_appdata_path: {}\n", appdata.display()),
    )
    .expect("inventory");
    tag_cache::seed(&root, &appdata.join("sandbox"));
    (root, appdata)
}

/// sb-ansible's fake `ansible-playbook`, which lists the tags
/// `tag_cache::listing` gives it.
const FAKE: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../ansible/tests/fixtures/fake-ansible-playbook"
);

/// `list`: the repositories, cached or rebuilt (the rebuild's steps on
/// stderr, not stdout); a repository that fails is under `errors` (exit
/// 1).
#[test]
fn list_follows_the_convention() {
    if !root_gate::requested() {
        return;
    }
    let dir = temp();
    let (root, appdata) = checkouts(dir.path());
    let run = Run::new(&["list", "--json"])
        .env("SB_SALTBOX_DIR", &root)
        .env("SB_ANSIBLE_PLAYBOOK", FAKE);
    let document = reports(&run, 0);
    assert_eq!(document["errors"], serde_json::json!([]), "{document}");
    std::fs::remove_file(root.join("cache.json")).expect("no cache");
    tag_cache::listing(&root, &["always", "plex"]);
    tag_cache::listing(&appdata.join("sandbox"), &["b"]);
    let document = reports(&run, 0);
    assert_eq!(
        document["repositories"][0]["cache"], "rebuilt",
        "{document}"
    );
    std::fs::remove_dir_all(appdata.join("sandbox")).expect("no Sandbox");
    let document = reports(&run, 1);
    assert_eq!(
        document["errors"].as_array().map(Vec::len),
        Some(1),
        "{document}"
    );
}

/// `motd`: the sections; a section that fails is `state: error` inside
/// the document (motd exits 0 whatever a section shows); no section
/// chosen is fatal.
#[test]
fn motd_follows_the_convention() {
    if !root_gate::requested() {
        return;
    }
    // The harness's Docker socket leads nowhere: the Docker section's
    // error.
    let run = Run::new(&["motd", "--title", "", "--kernel", "--docker", "--json"]);
    let document = reports(&run, 0);
    let states: Vec<&str> = document["sections"]
        .as_array()
        .expect("sections")
        .iter()
        .filter_map(|section| section["state"].as_str())
        .collect();
    assert_eq!(states, ["shown", "error"], "{document}");
    fails(&Run::new(&["motd", "--title", "", "--json"]));
}

/// `fact get` and `fact list`: the fact, the names; an unknown app is
/// fatal (they report one thing, so nothing is partial).
#[test]
fn fact_get_and_list_follow_the_convention() {
    if !root_gate::requested() {
        return;
    }
    let dir = temp();
    let (root, appdata) = checkouts(dir.path());
    let facts = appdata.join("saltbox");
    std::fs::create_dir_all(&facts).expect("facts");
    std::fs::write(facts.join("plex.ini"), "[plex]\ntoken = invented-token\n").expect("fact");
    let fact = |args: &[&str]| Run::new(args).env("SB_SALTBOX_DIR", &root);
    let document = reports(&fact(&["fact", "get", "plex", "token", "--json"]), 0);
    assert_eq!(document["value"], "invented-token", "{document}");
    let document = reports(&fact(&["fact", "list", "--json"]), 0);
    assert_eq!(document["facts"][0]["key"], "token", "{document}");
    fails(&fact(&["fact", "get", "plexx", "token", "--json"]));
    fails(&fact(&["fact", "list", "plexx", "--json"]));
}

/// `announcements resolve`: the answers, unknown ones included (exit 0);
/// a checkout that isn't there is fatal.
#[test]
fn announcements_resolve_follows_the_convention() {
    if !root_gate::requested() {
        return;
    }
    let dir = temp();
    let root = dir.path().join("saltbox");
    std::fs::create_dir_all(root.join("inventories/host_vars")).expect("root");
    std::fs::write(
        root.join("inventories/host_vars/localhost.yml"),
        format!(
            "server_appdata_path: {}\n",
            dir.path().join("appdata").display()
        ),
    )
    .expect("inventory");
    let run =
        Run::new(&["announcements", "resolve", "example", "--json"]).env("SB_SALTBOX_DIR", &root);
    let document = reports(&run, 0);
    assert!(document["roles"][0]["unknown"].is_string(), "{document}");
    let fatal = Run::new(&[
        "announcements",
        "resolve",
        "example",
        "--repo",
        "sandbox",
        "--json",
    ])
    .env("SB_SALTBOX_DIR", &root);
    fails(&fatal);
    assert_eq!(
        fatal.output(&[], &[]).status.code(),
        Some(1),
        "the spec's 1"
    );
}
