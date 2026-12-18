/// The thread each [`decrypt_and_place`] ran on, by its root (each
/// test's own temporary one).
static WORKED_ON: std::sync::Mutex<Vec<(PathBuf, std::thread::ThreadId)>> =
    std::sync::Mutex::new(Vec::new());

pub(super) fn worked_on(root: &Path) {
    WORKED_ON
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .push((root.to_path_buf(), std::thread::current().id()));
}

/// The decrypting and placing run on the blocking pool, off the
/// runtime's thread: on a current-thread runtime, the work ran on
/// another thread, and the file was placed.
#[test]
fn the_decrypt_and_place_work_leaves_the_runtime_thread() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .expect("runtime");
    let dir = tempfile::tempdir().expect("dir");
    let root = dir.path().join("saltbox");
    let outcome = runtime.block_on(settle(
        fixture("settings.yml.enc"),
        b"synthetic-restore-pass",
        &root,
        FILES[0],
    ));
    assert_eq!(outcome.status(), Status::Done);
    let worked = WORKED_ON
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .iter()
        .find(|(at, _)| *at == root)
        .map(|(_, thread)| *thread);
    assert!(worked.is_some(), "the work didn't run");
    assert_ne!(worked, Some(std::thread::current().id()));
}

use super::*;

/// Set in this test binary's child that runs without CA certificates:
/// the file it writes when its check ran.
const NO_CA_CHILD: &str = "SB_OPS_TEST_RESTORE_NO_CA_CHILD";

/// Without the system's CA certificates the client's error is
/// cli-core's sentence with the fix (ops spec, decision 44), not
/// reqwest's "builder error". In a child of this test binary with
/// `SSL_CERT_FILE` an empty file, which rustls-native-certs reads
/// instead of the system's store
/// (<https://docs.rs/rustls-native-certs/0.8.5/rustls_native_certs/fn.load_native_certs.html>).
#[test]
fn without_ca_certificates_the_client_says_so() {
    if let Some(ran) = std::env::var_os(NO_CA_CHILD) {
        let Err(err) = client("sb/1", false) else {
            panic!("the client was built");
        };
        assert_eq!(
            err.to_string(),
            format!(
                "can't build the HTTP client: {}",
                sb_cli_core::tls::MISSING_CA
            )
        );
        std::fs::write(ran, "ran").expect("mark");
        return;
    }
    let dir = tempfile::tempdir().expect("dir");
    let (empty, ran) = (dir.path().join("empty.pem"), dir.path().join("ran"));
    std::fs::write(&empty, "").expect("empty bundle");
    let child = std::process::Command::new(std::env::current_exe().expect("test binary"))
        .args([
            "--exact",
            "restore::command::tests::without_ca_certificates_the_client_says_so",
        ])
        .env(NO_CA_CHILD, &ran)
        .env("SSL_CERT_FILE", &empty)
        .env_remove("SSL_CERT_DIR")
        .output()
        .expect("child");
    assert!(
        child.status.success(),
        "{}\n{}",
        String::from_utf8_lossy(&child.stdout),
        String::from_utf8_lossy(&child.stderr)
    );
    assert!(ran.exists(), "the child's check didn't run");
}

/// A body cut short mid-way is the transfer's error, not the size
/// cap's: only a body over [`MAX_BODY`] is "over"; one at it is read
/// whole.
#[tokio::test]
async fn only_an_oversized_body_is_over_the_cap() {
    let service = crate::testing::restore::RestoreService::start().expect("fake");
    service.reply(
        "/cut",
        // Enough sent that the answer's head reaches the client before
        // the cut here (with a few bytes it didn't, in-process): the
        // body, not the request, fails.
        crate::testing::restore::Reply::Cut {
            sent: vec![b'x'; 1 << 20],
            len: 2 << 20,
        },
    );
    service.reply(
        "/big",
        crate::testing::restore::Reply::Body(vec![b'x'; MAX_BODY + 1]),
    );
    service.reply(
        "/full",
        crate::testing::restore::Reply::Body(vec![b'x'; MAX_BODY]),
    );
    let client = client("sb-test", true).expect("client");
    let get = async |path: &str| {
        let url = format!("{}{path}", service.url());
        body(client.get(url).send().await.expect("answered")).await
    };
    let cut = get("/cut").await.expect_err("cut");
    assert_ne!(cut, format!("the file is over {MAX_BODY} bytes"));
    assert_eq!(
        get("/big").await.expect_err("big"),
        format!("the file is over {MAX_BODY} bytes")
    );
    assert_eq!(get("/full").await.expect("full").len(), MAX_BODY);
}

/// An override to plain http on a host that isn't loopback is
/// refused before anything is asked or sent, with the rule.
#[tokio::test]
async fn plain_http_to_another_host_is_refused() {
    let dir = tempfile::tempdir().expect("dir");
    let password = dir.path().join("password");
    std::fs::write(&password, "x").expect("password");
    let root = dir.path().join("saltbox");
    let args = RestoreArgs {
        user: Some("someone".into()),
        password_file: Some(password),
    };
    for base in [
        "http://fake.test",
        "http://user:secret@192.0.2.1:8080/",
        "http://127.0.0.1.example.test",
        "http://[2001:db8::1]",
    ] {
        let err = restore(&args, &root, base, "sb/test", false, &Shutdown::new())
            .await
            .expect_err(base);
        let text = err.to_string();
        assert!(
            text.starts_with("SB_RESTORE_URL ")
                && text.ends_with(
                    ": plain http is allowed only to a loopback host \
                     (localhost, 127.0.0.0/8 or ::1); use https for any other"
                ),
            "{text}"
        );
        assert!(!text.contains("secret"), "{text}");
    }
    assert!(!root.exists(), "nothing placed");
}

/// Plain http reaches a loopback fake, IPv4 and IPv6, as sb's
/// end-to-end tests reach theirs.
#[tokio::test]
async fn plain_http_reaches_a_loopback_host() {
    for ip in [
        std::net::Ipv4Addr::LOCALHOST.into(),
        std::net::Ipv6Addr::LOCALHOST.into(),
    ] {
        let service = crate::testing::restore::RestoreService::start_on(ip).expect("fake");
        service.reply(
            "/plain",
            crate::testing::restore::Reply::Body(b"ok".to_vec()),
        );
        let allowed = http_allowed(service.url()).expect("loopback");
        let client = client("sb-test", allowed).expect("client");
        let url = format!("{}/plain", service.url());
        let answered = client.get(&url).send().await.expect(&url);
        assert_eq!(body(answered).await.expect(&url), b"ok");
    }
}

/// Plain http only to a loopback host; https to any host, the
/// service's own included, gets the https-only client; so does a base
/// that isn't a URL.
#[test]
fn only_a_loopback_host_allows_plain_http() {
    for base in [
        "http://localhost:0",
        "http://LocalHost",
        "http://127.0.0.1:8080",
        "http://127.1.2.3/",
        "http://[::1]:9",
        "http://user:pw@127.0.0.1",
    ] {
        assert!(http_allowed(base).expect(base), "{base}");
    }
    for base in [
        SERVICE,
        "https://other.test",
        "https://127.0.0.1",
        "not a url",
    ] {
        assert!(!http_allowed(base).expect(base), "{base}");
    }
    for base in [
        "http://fake.test",
        "http://localhost.example.test",
        "http://[::ffff:192.0.2.1]",
        "http://0.0.0.0",
    ] {
        assert!(http_allowed(base).is_err(), "{base}");
    }
}

/// The service's own client speaks https only: a plain-http URL is
/// refused before any connection is made.
#[tokio::test]
async fn the_services_client_refuses_plain_http() {
    let client = client("sb-test", http_allowed(SERVICE).expect("https")).expect("client");
    let err = client
        .get("http://127.0.0.1:9/load/key/settings.yml")
        .send()
        .await
        .expect_err("refused");
    assert!(err.is_builder(), "{err:?}");
}

/// An openssl-made fixture (tests/fixtures/restore, invented
/// plaintexts; made-with.sh's password).
fn fixture(name: &str) -> Vec<u8> {
    let path = format!(
        "{}/tests/fixtures/restore/{name}",
        env!("CARGO_MANIFEST_DIR")
    );
    std::fs::read(&path).unwrap_or_else(|err| panic!("{path}: {err}"))
}

/// What the decrypting and placing part decides reaches the report,
/// for each file: a file placed is done; a wrong password's and a
/// failed placement's lines are the file's failure.
#[tokio::test]
async fn the_decrypt_and_place_outcomes_reach_the_report() {
    let service = crate::testing::restore::RestoreService::start().expect("fake");
    let key = user_key("someone");
    let at = |file: &str| format!("/load/{}/{file}", key.as_str());
    let good = fixture("settings.yml.enc");
    service.reply(
        &at(FILES[0]),
        crate::testing::restore::Reply::Body(good.clone()),
    );
    service.reply(
        &at(FILES[1]),
        crate::testing::restore::Reply::Body(fixture("long.conf.enc")),
    );
    let password = b"synthetic-restore-pass";
    let dir = tempfile::tempdir().expect("dir");
    let root = dir.path().join("saltbox");
    let client = client("sb-test", true).expect("client");
    let token = CancellationToken::new();
    let run = async |root: &Path, password: &[u8]| {
        let mut finished = Vec::new();
        let restored = fetch_all(
            &client,
            service.url(),
            &key,
            password,
            root,
            &token,
            |report| {
                if let Report::Finished(index, outcome) = report {
                    finished.push((FILES[index], outcome.status()));
                }
            },
        )
        .await;
        (restored, finished)
    };
    let (restored, finished) = run(&root, password).await;
    assert_eq!(restored, Some(2), "{finished:?}");
    assert_eq!(finished[0], (FILES[0], Status::Done));
    assert_eq!(
        std::fs::read(root.join(FILES[0])).expect("placed"),
        fixture("settings.yml")
    );
    let (restored, finished) = run(&root, b"wrong").await;
    assert_eq!(restored, Some(0), "{finished:?}");
    assert_eq!(
        finished[0],
        (FILES[0], Status::Failed(WRONG_PASSWORD.to_owned()))
    );
    // A root that is a file: the placement fails.
    let file_root = dir.path().join("a-file");
    std::fs::write(&file_root, "x").expect("file");
    let (restored, finished) = run(&file_root, password).await;
    assert_eq!(restored, Some(0), "{finished:?}");
    let Status::Failed(reason) = &finished[0].1 else {
        panic!("{finished:?}");
    };
    assert!(
        reason.starts_with("(Technical error: failed to move file: "),
        "{reason}"
    );
}

/// The run log's URL: the key and the base's credentials and secret
/// query values out.
#[test]
fn the_logged_url_hides_the_key_and_the_base_credentials() {
    assert_eq!(
        logged("https://u:pw@example.test/", "settings.yml"),
        "https://example.test/load/[REDACTED]/settings.yml"
    );
    assert_eq!(
        logged("https://crs.saltbox.dev", "motd.yml"),
        "https://crs.saltbox.dev/load/[REDACTED]/motd.yml"
    );
}

/// The flags' `Debug` never shows the user name.
#[test]
fn debug_hides_the_user() {
    let args = RestoreArgs {
        user: Some("someone".into()),
        password_file: Some("-".into()),
    };
    let shown = format!("{args:?}");
    assert_eq!(
        shown,
        "RestoreArgs { user: Some(\"[REDACTED]\"), password_file: Some(\"-\") }"
    );
}

/// A first signal before a file is fetched stops the loop there: no
/// request, nothing placed, and the run ends as cli-core's
/// interrupted ending says (`Ok` here; the signal decides).
#[tokio::test]
async fn a_first_signal_stops_the_loop_before_a_file() {
    let dir = tempfile::tempdir().expect("dir");
    let password = dir.path().join("password");
    std::fs::write(&password, "x").expect("password");
    let root = dir.path().join("saltbox");
    let args = RestoreArgs {
        user: Some("someone".into()),
        password_file: Some(password),
    };
    let shutdown = Shutdown::new();
    shutdown.token().cancel();
    // A base nothing can listen on: the loop must stop before any
    // request.
    let restored = restore(
        &args,
        &root,
        "http://localhost:0",
        "sb/test",
        false,
        &shutdown,
    )
    .await;
    assert!(restored.is_ok(), "{restored:?}");
    assert!(!root.exists(), "nothing placed");
}
