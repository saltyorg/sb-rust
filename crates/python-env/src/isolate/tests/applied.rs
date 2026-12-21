//! The rules as the child gets them: a recording stand-in run through the
//! built `Cmd`, from a seeded environment.

use super::super::*;
use crate::testing::{Tree, record_line, stand_in};

/// The child's record: its argv line, its working directory and its
/// environment, name to value; and the mode and size of the `ansible`
/// check's config while the child ran, if there was one.
struct Record {
    argv: String,
    cwd: String,
    env: BTreeMap<String, String>,
    config: Option<(u32, u64)>,
}

/// Run under the caller's hold of `SPAWNS`, from the seeded `parent`
/// environment, or sb's own (the test process's) with `None`.
async fn run(tree: &Tree, kind: Kind<'_>, parent: Option<&[(&str, &str)]>) -> Record {
    let dir = tree.root.path().join("record");
    let log = dir.join("log");
    let program = stand_in(&dir, "child", &record_line(&log));
    let env = tree.env();
    let isolated = match parent {
        Some(parent) => {
            let parent: Vec<(OsString, OsString)> = parent
                .iter()
                .map(|(name, value)| ((*name).into(), (*value).into()))
                .collect();
            env.isolated_from(kind, &program, parent, || Ok(PathBuf::from("/caller")))
        }
        None => env.isolated(kind, &program),
    };
    let isolated = isolated
        .expect("isolated")
        .map(|cmd| cmd.arg("--version").shown_value("a value"));
    let token = tokio_util::sync::CancellationToken::new();
    let ran = isolated.cmd.capture(&token).await.expect("spawn");
    let _ = ran.check().expect("ran");
    let scratch = isolated.scratch_path().to_path_buf();
    let mode = std::fs::metadata(&scratch)
        .expect("scratch")
        .permissions()
        .mode();
    assert_eq!(mode & 0o7777, 0o700, "the scratch is root's alone");
    let config = std::fs::metadata(scratch.join(ANSIBLE_CONFIG))
        .ok()
        .map(|meta| (meta.permissions().mode() & 0o7777, meta.len()));
    drop(isolated);
    assert!(!scratch.exists(), "the scratch goes after the call");
    let text = std::fs::read_to_string(&log).expect("record");
    let mut lines = text.lines();
    let argv = lines.next().expect("argv").to_string();
    let cwd = lines
        .next()
        .expect("cwd")
        .trim_start_matches("cwd: ")
        .to_string();
    let env = lines
        .take_while(|line| *line != "--")
        .filter_map(|line| line.split_once('='))
        .map(|(name, value)| (name.to_string(), value.to_string()))
        .collect();
    Record {
        argv,
        cwd,
        env,
        config,
    }
}

#[tokio::test]
async fn uv_gets_no_config_first_its_cache_and_a_scratch_tmpdir() {
    let _spawns = crate::tests::SPAWNS.lock().await;
    let tree = Tree::new();
    let got = run(
        &tree,
        Kind::Uv { cache: true },
        Some(&[
            ("UV_INDEX_URL", "https://example.invalid/simple"),
            ("PIP_REQUIRE_VIRTUALENV", "1"),
        ]),
    )
    .await;
    assert!(
        got.argv.ends_with("/child --no-config --version a value"),
        "{}",
        got.argv
    );
    assert_eq!(got.cwd, "/");
    let cache = tree.layout.uv_cache.display().to_string();
    assert_eq!(got.env["UV_CACHE_DIR"], cache);
    let mode = std::fs::metadata(&tree.layout.uv_cache)
        .expect("the cache is made")
        .permissions()
        .mode();
    assert_eq!(mode & 0o7777, 0o755);
    assert_eq!(got.config, None);
    assert_eq!(got.env["PATH"], SYSTEM_PATH);
    let tmp = &got.env["TMPDIR"];
    let scratch = tree.layout.scratch.display().to_string();
    assert!(tmp.starts_with(&format!("{scratch}/sb-python-")), "{tmp}");
    assert_eq!(&got.env["TMP"], tmp);
    assert_eq!(&got.env["TEMP"], tmp);
    // Seeded but not sb's own: neither reaches the child.
    assert!(!got.env.contains_key("UV_INDEX_URL"));
    assert!(!got.env.contains_key("PIP_REQUIRE_VIRTUALENV"));
}

/// A probe leaves the cache alone (sb-go's `isVersionProbe`).
#[tokio::test]
async fn a_probe_makes_no_cache() {
    let _spawns = crate::tests::SPAWNS.lock().await;
    let tree = Tree::new();
    let got = run(&tree, Kind::Uv { cache: false }, Some(&[])).await;
    assert!(!tree.layout.uv_cache.exists());
    assert!(got.env.contains_key("UV_CACHE_DIR"));
}

#[tokio::test]
async fn python_gets_isolated_mode_first() {
    let _spawns = crate::tests::SPAWNS.lock().await;
    let tree = Tree::new();
    let got = run(&tree, Kind::Python, Some(&[("SSL_CERT_FILE", "ca.pem")])).await;
    assert!(
        got.argv.ends_with("/child -I --version a value"),
        "{}",
        got.argv
    );
    assert_eq!(got.cwd, "/");
    assert_eq!(got.env["SSL_CERT_FILE"], "/caller/ca.pem");
    assert!(!got.env.contains_key("UV_CACHE_DIR"));
}

#[tokio::test]
async fn ansible_runs_in_its_venv_with_an_empty_config() {
    let _spawns = crate::tests::SPAWNS.lock().await;
    let tree = Tree::new();
    let venv = tree.root.path().join("venv");
    std::fs::create_dir_all(venv.join("bin")).expect("venv");
    let got = run(
        &tree,
        Kind::Entrypoint {
            venv: &venv,
            ansible: true,
        },
        Some(&[("ANSIBLE_STDOUT_CALLBACK", "json")]),
    )
    .await;
    assert!(
        got.argv.ends_with("/child --version a value"),
        "{}",
        got.argv
    );
    assert_eq!(got.cwd, venv.display().to_string());
    assert_eq!(got.env["PYTHONNOUSERSITE"], "1");
    assert_eq!(got.env["PYTHONSAFEPATH"], "1");
    assert!(got.env["PATH"].starts_with(&format!("{}/bin:", venv.display())));
    let config = &got.env["ANSIBLE_CONFIG"];
    assert_eq!(
        Path::new(config),
        Path::new(&got.env["TMPDIR"]).join("ansible.cfg")
    );
    // There while the child ran, empty and root's alone: a missing
    // file would send Ansible to its other config locations.
    assert_eq!(got.config, Some((0o600, 0)));
}

/// Another entry point gets no config of its own.
#[tokio::test]
async fn certbot_gets_no_ansible_config() {
    let _spawns = crate::tests::SPAWNS.lock().await;
    let tree = Tree::new();
    let venv = tree.root.path().join("venv");
    std::fs::create_dir_all(venv.join("bin")).expect("venv");
    let kind = Kind::Entrypoint {
        venv: &venv,
        ansible: false,
    };
    let got = run(&tree, kind, Some(&[])).await;
    assert!(!got.env.contains_key("ANSIBLE_CONFIG"));
    assert_eq!(got.config, None);
}

/// Variables really inherited, not seeded: this test runs its own
/// binary again (filtered to [`inherited_inner`]) with uv's, pip's,
/// Python's and virtualenv's variables in its environment; the child
/// of `Env::isolated` there must get none of them. The test process
/// can't set them on itself: `std::env::set_var` is `unsafe` in Rust
/// 2024 (<https://doc.rust-lang.org/std/env/fn.set_var.html>), and
/// `unsafe` is forbidden here.
#[test]
fn inherited_steering_variables_never_reach_the_child() {
    let out = std::process::Command::new(std::env::current_exe().expect("test binary"))
        .args([
            "--exact",
            "isolate::tests::applied::inherited_inner",
            "--nocapture",
        ])
        .env(INNER, "1")
        .env("UV_INDEX_URL", "https://example.invalid/simple")
        .env("PIP_INDEX_URL", "https://example.invalid/simple")
        .env("PYTHONPATH", "/somewhere")
        .env("VIRTUAL_ENV", "/somewhere/venv")
        .env("UV_TLS_CA_STORE", "system")
        .output()
        .expect("run the inner test");
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        out.status.success() && stdout.contains("1 passed"),
        "{stdout}\n{}",
        String::from_utf8_lossy(&out.stderr)
    );
}

/// The variable telling [`inherited_inner`] it runs for
/// [`inherited_steering_variables_never_reach_the_child`].
const INNER: &str = "SB_PYTHON_ENV_INHERITED_TEST";

/// The inner half of
/// [`inherited_steering_variables_never_reach_the_child`]; passes at
/// once in any other run.
#[tokio::test]
async fn inherited_inner() {
    if std::env::var_os(INNER).is_none() {
        return;
    }
    let _spawns = crate::tests::SPAWNS.lock().await;
    let tree = Tree::new();
    let got = run(&tree, Kind::Uv { cache: false }, None).await;
    for name in ["UV_INDEX_URL", "PIP_INDEX_URL", "PYTHONPATH", "VIRTUAL_ENV"] {
        assert!(!got.env.contains_key(name), "{name} reached the child");
    }
    assert_eq!(got.env["UV_TLS_CA_STORE"], "system");
    assert_eq!(got.env[INNER], "1");
}

#[tokio::test]
async fn a_missing_scratch_parent_is_named() {
    let _spawns = crate::tests::SPAWNS.lock().await;
    let tree = Tree::new();
    std::fs::remove_dir(&tree.layout.scratch).expect("rm scratch");
    let err = tree
        .env()
        .isolated(Kind::Python, Path::new("/bin/true"))
        .expect_err("no scratch");
    assert!(
        err.to_string().starts_with(&format!(
            "create managed Python scratch directory in {}: ",
            tree.layout.scratch.display()
        )),
        "{err}"
    );
}
