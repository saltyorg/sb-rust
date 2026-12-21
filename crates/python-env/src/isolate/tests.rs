use super::*;

mod applied;

fn vars(pairs: &[(&str, &str)]) -> Vec<(OsString, OsString)> {
    pairs
        .iter()
        .map(|(name, value)| (OsString::from(name), OsString::from(value)))
        .collect()
}

fn no_dir() -> io::Result<PathBuf> {
    Err(io::Error::other("no caller dir in this test"))
}

const SCRATCH: &str = "/tmp/sb-python-x";
const CACHE: &str = "/var/cache/sb-go/uv";

fn uv(parent: &[(&str, &str)]) -> Changes {
    changes(
        Kind::Uv { cache: true },
        vars(parent),
        || Ok(PathBuf::from("/work/caller")),
        Path::new(SCRATCH),
        Path::new(CACHE),
    )
    .expect("changes")
}

/// Every prefix sb-go drops, and the two uv TLS choices sb keeps.
#[test]
fn steering_variables_are_removed_but_uvs_tls_choices() {
    let parent = [
        ("UV", "1"),
        ("UV_INDEX_URL", "x"),
        ("UV_PYTHON", "x"),
        ("PIP_INDEX_URL", "x"),
        ("PYTHONPATH", "x"),
        ("PYTHONHOME", "x"),
        ("VIRTUAL_ENV", "x"),
        ("VIRTUAL_ENV_PROMPT", "x"),
        ("CONDA_PREFIX", "x"),
        ("_CONDA_ROOT", "x"),
        ("__PYVENV_LAUNCHER__", "x"),
        ("UV_SYSTEM_CERTS", "1"),
        ("UV_TLS_CA_STORE", "system"),
        ("UVICORN_HOST", "x"),
        ("HOME", "/root"),
        ("ANSIBLE_CONFIG", "x"),
    ];
    let got = uv(&parent);
    assert_eq!(
        got.removed,
        [
            "UV",
            "UV_INDEX_URL",
            "UV_PYTHON",
            "PIP_INDEX_URL",
            "PYTHONPATH",
            "PYTHONHOME",
            "VIRTUAL_ENV",
            "VIRTUAL_ENV_PROMPT",
            "CONDA_PREFIX",
            "_CONDA_ROOT",
            "__PYVENV_LAUNCHER__",
        ]
    );
    // Names only: their values are this test's own, above.
    for kept in ["UV_SYSTEM_CERTS", "UV_TLS_CA_STORE", "HOME", "UVICORN_HOST"] {
        assert!(!got.set.contains_key(kept), "{kept}");
    }
}

#[test]
fn a_uv_child_gets_the_system_path_scratch_and_cache() {
    let got = uv(&[("PATH", "/work/caller/bin:/usr/bin")]);
    let want: BTreeMap<String, String> = [
        (
            "PATH",
            "/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin",
        ),
        ("PWD", "/"),
        ("TEMP", SCRATCH),
        ("TMP", SCRATCH),
        ("TMPDIR", SCRATCH),
        ("UV_CACHE_DIR", CACHE),
    ]
    .into_iter()
    .map(|(name, value)| (name.to_string(), value.to_string()))
    .collect();
    assert_eq!(got.set, want);
    assert_eq!(got.removed, Vec::<String>::new());
}

#[test]
fn a_python_child_gets_no_uv_cache() {
    let got = changes(
        Kind::Python,
        vars(&[("UV_CACHE_DIR", "/elsewhere")]),
        no_dir,
        Path::new(SCRATCH),
        Path::new(CACHE),
    )
    .expect("changes");
    assert_eq!(got.removed, ["UV_CACHE_DIR"]);
    assert!(!got.set.contains_key("UV_CACHE_DIR"));
    assert_eq!(got.set["PWD"], "/");
}

/// Relative CA paths are made absolute against the caller's directory;
/// absolute and empty ones are left alone; `SSL_CERT_DIR` entry by
/// entry.
#[test]
fn relative_certificate_paths_are_made_absolute() {
    let got = uv(&[
        ("SSL_CERT_FILE", "certs/ca.pem"),
        ("SSL_CLIENT_CERT", "client.pem"),
        ("REQUESTS_CA_BUNDLE", "/etc/ssl/ca.pem"),
        ("CURL_CA_BUNDLE", ""),
        ("SSL_CERT_DIR", "/etc/ssl/certs:local::more"),
    ]);
    assert_eq!(got.set["SSL_CERT_FILE"], "/work/caller/certs/ca.pem");
    assert_eq!(got.set["SSL_CLIENT_CERT"], "/work/caller/client.pem");
    assert!(!got.set.contains_key("REQUESTS_CA_BUNDLE"));
    assert!(!got.set.contains_key("CURL_CA_BUNDLE"));
    assert_eq!(
        got.set["SSL_CERT_DIR"],
        "/etc/ssl/certs:/work/caller/local::/work/caller/more"
    );
}

/// The caller's directory is read only when a relative path needs it,
/// and its failure is sb-go's text.
#[test]
fn the_caller_dir_is_read_only_when_needed() {
    let absolute = changes(
        Kind::Python,
        vars(&[("SSL_CERT_FILE", "/etc/ca.pem")]),
        no_dir,
        Path::new(SCRATCH),
        Path::new(CACHE),
    );
    assert!(absolute.is_ok());
    let err = changes(
        Kind::Python,
        vars(&[("SSL_CERT_DIR", "relative")]),
        no_dir,
        Path::new(SCRATCH),
        Path::new(CACHE),
    )
    .expect_err("no caller dir");
    assert_eq!(
        err.to_string(),
        "resolve SSL_CERT_DIR relative to current working directory: read current working directory for relative managed Python path: no caller dir in this test"
    );
}

#[test]
fn an_entry_point_runs_in_its_venv_with_its_bin_first() {
    let venv = Path::new("/srv/ansible/releases/g/venv");
    let got = changes(
        Kind::Entrypoint {
            venv,
            ansible: false,
        },
        vars(&[("PYTHONNOUSERSITE", "0"), ("ANSIBLE_CONFIG", "/etc/x.cfg")]),
        no_dir,
        Path::new(SCRATCH),
        Path::new(CACHE),
    )
    .expect("changes");
    assert_eq!(got.set["PWD"], "/srv/ansible/releases/g/venv");
    assert_eq!(
        got.set["PATH"],
        "/srv/ansible/releases/g/venv/bin:/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin"
    );
    assert_eq!(got.set["PYTHONNOUSERSITE"], "1");
    assert_eq!(got.set["PYTHONSAFEPATH"], "1");
    // Set, so not also removed; ANSIBLE_* stays for the others.
    assert_eq!(got.removed, Vec::<String>::new());
    assert!(!got.set.contains_key("ANSIBLE_CONFIG"));
    assert!(!got.set.contains_key("UV_CACHE_DIR"));
}

/// The `ansible` check: every `ANSIBLE_*` gone, the config an empty
/// file in the scratch directory.
#[test]
fn the_ansible_check_drops_ansible_variables() {
    let got = changes(
        Kind::Entrypoint {
            venv: Path::new("/v"),
            ansible: true,
        },
        vars(&[
            ("ANSIBLE_CONFIG", "/etc/x.cfg"),
            ("ANSIBLE_STDOUT_CALLBACK", "json"),
        ]),
        no_dir,
        Path::new(SCRATCH),
        Path::new(CACHE),
    )
    .expect("changes");
    assert_eq!(got.removed, ["ANSIBLE_STDOUT_CALLBACK"]);
    assert_eq!(got.set["ANSIBLE_CONFIG"], "/tmp/sb-python-x/ansible.cfg");
}

#[test]
fn errors_name_what_failed() {
    let cause = || io::Error::other("denied");
    let texts = [
        (
            IsolateError::Scratch {
                dir: "/tmp".into(),
                cause: cause(),
            },
            "create managed Python scratch directory in /tmp: denied",
        ),
        (
            IsolateError::Cache {
                dir: "/c".into(),
                cause: cause(),
            },
            "create managed uv cache /c: denied",
        ),
        (
            IsolateError::AnsibleConfig {
                path: "/a.cfg".into(),
                cause: cause(),
            },
            "create isolated Ansible config /a.cfg: denied",
        ),
    ];
    for (err, want) in texts {
        assert_eq!(err.to_string(), want);
    }
}
