use std::path::{Path, PathBuf};

use sb_cli_core::theme::Theme;

use super::*;

/// A Saltbox root with Saltbox's `all.yml`, a `localhost.yml` setting
/// `server_appdata_path` to the appdata directory before `inventory`, and
/// roles' metadata at the paths given (relative to the root, or to the
/// Sandbox checkout under appdata when they start with `sandbox/`).
struct Server {
    root: tempfile::TempDir,
    appdata: tempfile::TempDir,
}

impl Server {
    fn new(inventory: &str, metadata: &[(&str, &str)]) -> Self {
        let root = tempfile::tempdir().expect("root");
        let appdata = tempfile::tempdir().expect("appdata");
        put(
            &root.path().join("inventories/group_vars/all.yml"),
            crate::testing::SALTBOX_ALL_YML,
        );
        put(
            &root.path().join("inventories/host_vars/localhost.yml"),
            &format!(
                "server_appdata_path: \"{}\"\n{inventory}",
                appdata.path().display()
            ),
        );
        for (relative, text) in metadata {
            let path = match relative.strip_prefix("sandbox/") {
                Some(rest) => appdata.path().join("sandbox").join(rest),
                None => root.path().join(relative),
            };
            put(&path, text);
        }
        Self { root, appdata }
    }

    fn resolve(&self, repo: Checkout, roles: &[&str]) -> anyhow::Result<Answers> {
        let roles: Vec<String> = roles.iter().map(ToString::to_string).collect();
        resolve(&Resolve {
            checkouts: &Checkouts::new(self.root.path(), None),
            roles: &roles,
            repo,
        })
    }

    fn appdata(&self, rest: &str) -> PathBuf {
        self.appdata.path().join(rest)
    }
}

fn put(path: &Path, text: &str) {
    std::fs::create_dir_all(path.parent().expect("parent")).expect("dirs");
    std::fs::write(path, text).expect("write");
}

const SONARR: (&str, &str) = (
    "roles/sonarr/meta/saltbox_role.yml",
    "schema: 1\ninstances:\n  multi: [\"sonarr\"]\npaths:\n  folder: \"{name}\"\n  \
     location: \"{appdata}/{folder}\"\n",
);

/// The spec's example: a multi role's instances with their locations,
/// and a role without metadata with its reason.
#[test]
fn the_json_is_the_specs_shape() {
    let server = Server::new(
        "sonarr_instances: [sonarr, sonarr-4k]\nsonarr-4k_paths_location: /data/s4k\n",
        &[SONARR],
    );
    let answers = server
        .resolve(Checkout::Saltbox, &["sonarr", "example"])
        .expect("answers");
    let appdata = server.appdata.path().display().to_string();
    let sonarr = server.appdata("sonarr").display().to_string();
    assert_eq!(
        answers.json(),
        format!(
            "{{\"schema\":1,\"appdata\":\"{appdata}\",\"roles\":[{{\"role\":\"sonarr\",\
             \"instances\":[{{\"name\":\"sonarr\",\"location\":\"{sonarr}\"}},\
             {{\"name\":\"sonarr-4k\",\"location\":\"/data/s4k\"}}]}},\
             {{\"role\":\"example\",\"unknown\":\"no roles directory has role \
             example\"}}]}}\n"
        )
    );
}

/// An unknown location is `null` with its reason; the others stay
/// answered.
#[test]
fn an_unknown_location_is_null_with_its_reason() {
    let server = Server::new(
        "sonarr_instances: [sonarr, sonarr-4k]\nsonarr-4k_paths_location: \"{{ x | y }}\"\n",
        &[SONARR],
    );
    let answers = server
        .resolve(Checkout::Saltbox, &["sonarr"])
        .expect("answers");
    let document: serde_json::Value = serde_json::from_str(&answers.json()).expect("JSON");
    let instances = &document["roles"][0]["instances"];
    assert!(instances[0].get("reason").is_none(), "{document}");
    assert_eq!(instances[1]["location"], serde_json::Value::Null);
    assert!(
        instances[1]["reason"]
            .as_str()
            .is_some_and(|reason| reason.contains("more than a variable")),
        "{document}"
    );
}

/// A tripped guard (no `all.yml`) leaves `appdata` and every role
/// unknown, each with the reason: answers still, not a fatal error.
#[test]
fn an_unknown_appdata_is_null_with_its_reason() {
    let server = Server::new("", &[SONARR]);
    std::fs::remove_file(server.root.path().join("inventories/group_vars/all.yml"))
        .expect("remove");
    let answers = server
        .resolve(Checkout::Saltbox, &["sonarr"])
        .expect("answers");
    let document: serde_json::Value = serde_json::from_str(&answers.json()).expect("JSON");
    assert_eq!(document["appdata"], serde_json::Value::Null);
    assert!(document["appdata_reason"].is_string(), "{document}");
    assert!(document["roles"][0]["unknown"].is_string(), "{document}");
    assert!(
        document["roles"][0].get("instances").is_none(),
        "{document}"
    );
    let line = answers.appdata_line();
    assert!(
        line.starts_with("appdata: unknown (") && line.len() > "appdata: unknown ()".len(),
        "{line}"
    );
}

/// `--repo` says whose roles they are: Sandbox's entries see Sandbox's
/// roles, Saltbox's don't.
#[test]
fn the_repository_says_whose_roles_they_are() {
    let server = Server::new(
        "",
        &[(
            "sandbox/roles/example/meta/saltbox_role.yml",
            "schema: 1\ninstances:\n  single: \"example\"\npaths:\n  folder: \"{name}\"\n  \
             location: \"{appdata}/{folder}\"\n",
        )],
    );
    let sandbox = server
        .resolve(Checkout::Sandbox, &["example"])
        .expect("answers");
    let document: serde_json::Value = serde_json::from_str(&sandbox.json()).expect("JSON");
    assert_eq!(
        document["roles"][0]["instances"][0]["location"],
        server.appdata("example").display().to_string()
    );
    let saltbox = server
        .resolve(Checkout::Saltbox, &["example"])
        .expect("answers");
    let document: serde_json::Value = serde_json::from_str(&saltbox.json()).expect("JSON");
    assert!(document["roles"][0]["unknown"].is_string(), "{document}");
}

/// A checkout that isn't there is fatal: nothing is answered.
#[test]
fn a_missing_checkout_is_fatal() {
    let server = Server::new("", &[SONARR]);
    let err = server
        .resolve(Checkout::Sandbox, &["sonarr"])
        .expect_err("no Sandbox");
    assert!(
        err.to_string()
            .starts_with("the Sandbox checkout isn't a directory: "),
        "{err}"
    );
    let gone = tempfile::tempdir().expect("dir");
    let roles = ["sonarr".to_string()];
    let err = resolve(&Resolve {
        checkouts: &Checkouts::new(&gone.path().join("saltbox"), None),
        roles: &roles,
        repo: Checkout::Saltbox,
    })
    .expect_err("no Saltbox");
    assert!(
        err.to_string()
            .starts_with("the Saltbox checkout isn't a directory: "),
        "{err}"
    );
}

/// The table: a row per instance, one per unknown role, an empty
/// instance list said; the caller's role names escaped for a terminal.
#[test]
fn the_table_has_a_row_per_instance_and_escapes_the_callers_text() {
    let server = Server::new(
        "sonarr_instances: [sonarr, sonarr-4k]\nsonarr-4k_paths_location: \"{{ x | y }}\"\n\
         radarr_instances: []\n",
        &[
            SONARR,
            (
                "roles/radarr/meta/saltbox_role.yml",
                "schema: 1\ninstances:\n  multi: [\"radarr\"]\npaths:\n  folder: \"{name}\"\n  \
                 location: \"{appdata}/{folder}\"\n",
            ),
        ],
    );
    let answers = server
        .resolve(Checkout::Saltbox, &["sonarr", "radarr", "bad\u{1b}[31m"])
        .expect("answers");
    let table = answers.table().render(&Theme::plain(), false, None);
    let rows: Vec<&str> = table.lines().filter(|line| line.starts_with('│')).collect();
    let sonarr = server.appdata("sonarr").display().to_string();
    assert!(
        rows[1].contains("sonarr") && rows[1].contains(&sonarr),
        "{table}"
    );
    assert!(
        rows[2].contains("sonarr-4k") && rows[2].contains("unknown: "),
        "{table}"
    );
    assert!(
        rows[3].contains("radarr") && rows[3].contains("none"),
        "{table}"
    );
    assert!(rows[4].contains("bad\\u{1b}[31m"), "{table}");
    assert!(!table.contains('\u{1b}'), "{table}");
    assert_eq!(
        answers.appdata_line(),
        format!("appdata: {}", server.appdata.path().display())
    );
}
