use super::*;
use crate::testing::{Answer, Fake};

/// Set in this test binary's child that runs without CA certificates:
/// the file it writes when its check ran.
const NO_CA_CHILD: &str = "SB_CONFIG_TEST_NO_CA_CHILD";

/// Without the system's CA certificates the client's error is
/// cli-core's sentence with the fix (ops spec, decision 44), which
/// each credential check shows, not reqwest's "builder error". In a
/// child of this test binary with `SSL_CERT_FILE` an empty file, which
/// rustls-native-certs reads instead of the system's store
/// (<https://docs.rs/rustls-native-certs/0.8.5/rustls_native_certs/fn.load_native_certs.html>).
#[test]
fn without_ca_certificates_the_client_says_so() {
    if let Some(ran) = std::env::var_os(NO_CA_CHILD) {
        let http = Http::new(&Proxy::Off, Duration::from_secs(1)).expect("http");
        assert_eq!(
            http.client().err().as_deref(),
            Some(sb_cli_core::tls::MISSING_CA)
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
            "http::tests::without_ca_certificates_the_client_says_so",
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

/// A URL as a log record shows it: no user name or password; text
/// that isn't a URL is withheld whole.
#[test]
fn a_logged_url_has_no_credentials() {
    assert_eq!(
        loggable_url("http://u:hunter2@127.0.0.1:9/client/v4/"),
        "http://127.0.0.1:9/client/v4/"
    );
    assert_eq!(
        loggable_url("https://hunter2@example.com/"),
        "https://example.com/"
    );
    assert_eq!(loggable_url("http://127.0.0.1:9/x"), "http://127.0.0.1:9/x");
    assert_eq!(loggable_url("hunter2 not a url"), "(not a URL)");
}

/// A secret-named query parameter's value is masked; the others and
/// a query with none stay as they were.
#[test]
fn a_logged_url_masks_secret_query_values() {
    assert_eq!(
        loggable_url("https://example.test/x?token=hunter2&page=2"),
        "https://example.test/x?token=%5BREDACTED%5D&page=2"
    );
    assert_eq!(
        loggable_url("https://example.test/x?page=2&q=a%20b"),
        "https://example.test/x?page=2&q=a%20b"
    );
}

fn http() -> Http {
    Http::new(&Proxy::Off, Duration::from_secs(5)).expect("client")
}

#[tokio::test]
async fn bodies_are_read_up_to_a_mebibyte() {
    let fake = Fake::start().expect("fake");
    fake.script("/big", Answer::json(200, "x".repeat(MAX_BODY + 4096)));
    fake.script("/small", Answer::json(200, "hello"));
    let http = http();
    let get = |path: &str| {
        http.client()
            .expect("client")
            .get(format!("{}{path}", fake.url()))
            .send()
    };
    let big = body(get("/big").await.expect("send")).await.expect("body");
    assert_eq!(big.len(), MAX_BODY);
    let small = body(get("/small").await.expect("send"))
        .await
        .expect("body");
    assert_eq!(small, b"hello");
}

/// A body that can be larger is read whole up to its cap, and one past
/// it is an error, not a cut body.
#[tokio::test]
async fn a_larger_body_is_read_whole_or_refused() {
    let fake = Fake::start().expect("fake");
    fake.script("/two", Answer::json(200, "x".repeat(2 * MAX_BODY)));
    let http = http();
    let get = || {
        http.client()
            .expect("client")
            .get(format!("{}/two", fake.url()))
            .send()
    };
    let whole = body_within(get().await.expect("send"), 3 * MAX_BODY)
        .await
        .expect("body");
    assert_eq!(whole.len(), 2 * MAX_BODY);
    let exact = body_within(get().await.expect("send"), 2 * MAX_BODY)
        .await
        .expect("body");
    assert_eq!(exact.len(), 2 * MAX_BODY);
    let err = body_within(get().await.expect("send"), MAX_BODY)
        .await
        .expect_err("too large");
    assert_eq!(err, "the answer is larger than 1 MiB");
}

/// Only the part of a chunk that fits is added: the body's length
/// never exceeds the cap, and here, with room already reserved, its
/// capacity stays put.
#[test]
fn a_chunk_is_added_only_up_to_the_cap() {
    let mut body = Vec::with_capacity(8);
    body.extend_from_slice(b"123456");
    append_within(&mut body, b"abcdef", 8);
    assert_eq!(body, b"123456ab");
    assert_eq!(body.capacity(), 8, "grown past the cap");
    append_within(&mut body, b"more", 8);
    assert_eq!(body, b"123456ab");
    assert_eq!(body.capacity(), 8, "grown past the cap");
}

/// A body cut short by the server is the transport's error, naming its
/// cause as `body` does and without the URL, not the limit's refusal.
#[tokio::test]
async fn a_body_cut_short_is_the_transports_error() {
    use std::io::{Read as _, Write as _};
    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind");
    let url = format!("http://{}/cut", listener.local_addr().expect("addr"));
    let server = std::thread::spawn(move || {
        for _ in 0..2 {
            let (mut stream, _) = listener.accept().expect("accept");
            let mut request = [0_u8; 1024];
            let _ = stream.read(&mut request).expect("request");
            stream
                .write_all(b"HTTP/1.1 200 OK\r\ncontent-length: 100\r\n\r\n0123456789")
                .expect("answer");
        }
    });
    let http = http();
    let client = http.client().expect("client");
    let whole = body(client.get(&url).send().await.expect("send"))
        .await
        .expect_err("cut short");
    let within = body_within(client.get(&url).send().await.expect("send"), MAX_BODY)
        .await
        .expect_err("cut short");
    server.join().expect("server");
    let cause = "end of file before message length reached";
    assert!(whole.ends_with(cause), "{whole}");
    assert!(within.ends_with(cause), "{within}");
    assert_eq!(
        within.matches("request or response body error").count(),
        1,
        "{within}"
    );
    assert!(!within.contains("127.0.0.1"), "{within}");
    assert!(!within.contains("larger than"), "{within}");
}

/// The cap in the refusal: whole MiB as MiB, a smaller one in bytes.
#[tokio::test]
async fn the_refusal_states_a_cap_below_a_mebibyte() {
    let fake = Fake::start().expect("fake");
    fake.script("/two", Answer::json(200, "x".repeat(2048)));
    let response = http()
        .client()
        .expect("client")
        .get(format!("{}/two", fake.url()))
        .send()
        .await
        .expect("send");
    let err = body_within(response, 1000).await.expect_err("too large");
    assert_eq!(err, "the answer is larger than 1000 bytes");
    assert_eq!(size_words(0), "0 bytes");
    assert_eq!(size_words(3 << 20), "3 MiB");
    assert_eq!(size_words((3 << 20) + 1), "3145729 bytes");
}

#[test]
fn remote_text_is_escaped_and_cut() {
    assert_eq!(remote_text("bad \u{1b}[31mred\n"), "bad \\u{1b}[31mred\\n");
    let long = "é".repeat(MAX_TEXT + 10);
    let cut = remote_text(&long);
    assert_eq!(cut.chars().count(), MAX_TEXT + 1);
    assert!(cut.ends_with('…'));
    assert_eq!(remote_text(&"a".repeat(MAX_TEXT)), "a".repeat(MAX_TEXT));
}

/// Each request is limited to the client's timeout.
#[tokio::test]
async fn a_held_answer_times_out() {
    let fake = Fake::start().expect("fake");
    fake.script("/slow", Answer::json(200, "late").held());
    let http = Http::new(&Proxy::Off, Duration::from_millis(200)).expect("client");
    let err = http
        .client()
        .expect("client")
        .get(format!("{}/slow", fake.url()))
        .send()
        .await
        .expect_err("times out");
    let shown = transport_error(&err);
    assert!(shown.contains("timed out"), "{shown}");
    assert!(!shown.contains('\n'), "{shown}");
}

/// Given a proxy, an `https://` request goes through it as a `CONNECT`
/// (the proxy here refuses it, so no TLS is needed).
#[tokio::test]
async fn a_proxy_gets_a_connect() {
    use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
    let proxy = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind");
    let url = format!("http://{}", proxy.local_addr().expect("addr"));
    let seen = tokio::spawn(async move {
        let (mut socket, _) = proxy.accept().await.expect("accept");
        let mut buffer = vec![0; 1024];
        let read = socket.read(&mut buffer).await.expect("read");
        let _ = socket
            .write_all(b"HTTP/1.1 403 Forbidden\r\ncontent-length: 0\r\n\r\n")
            .await;
        String::from_utf8_lossy(&buffer[..read]).into_owned()
    });
    let http = Http::new(&Proxy::Via(url), Duration::from_secs(5)).expect("client");
    let result = http
        .client()
        .expect("client")
        .get("https://dockerhub.invalid/v2/")
        .send()
        .await;
    assert!(result.is_err());
    let request = tokio::time::timeout(Duration::from_secs(5), seen)
        .await
        .expect("the proxy was used")
        .expect("join");
    assert!(
        request.starts_with("CONNECT dockerhub.invalid:443 "),
        "{request}"
    );
}

/// No proxy: a request goes straight to the server.
#[tokio::test]
async fn off_means_direct() {
    let fake = Fake::start().expect("fake");
    fake.script("/d", Answer::json(200, "direct"));
    let response = http()
        .client()
        .expect("client")
        .get(format!("{}/d", fake.url()))
        .send()
        .await
        .expect("send");
    assert_eq!(response.status().as_u16(), 200);
}

/// The client, with the platform's roots it loads, is built at the
/// first request, not with `Http`: a run whose checks make no request
/// builds none. Clones share the one built. It reads the host's CA
/// store on purpose, as sb's client does on a host; without one the
/// build fails, naming it (`without_ca_certificates_the_client_says_so`).
#[test]
fn the_client_is_built_at_first_use_and_shared() {
    let http = http();
    let copy = http.clone();
    assert!(!http.built());
    assert!(copy.client().is_ok());
    assert!(http.built());
    assert!(http.client().is_ok());
}

/// The client without the platform's roots still makes plain http
/// requests, built at its first one as the other.
#[tokio::test]
async fn a_client_without_roots_asks_over_http() {
    let fake = Fake::start().expect("fake");
    fake.script("/x", Answer::json(200, "hello"));
    let http = Http::without_roots(&Proxy::Off, TIMEOUT).expect("http");
    assert!(!http.built());
    let response = http
        .client()
        .expect("client")
        .get(format!("{}/x", fake.url()))
        .send()
        .await
        .expect("send");
    assert_eq!(body(response).await.expect("body"), b"hello");
    assert!(Http::without_roots(&Proxy::Via("not a url".into()), TIMEOUT).is_err());
}

/// The debug form shows no proxy URL, which can carry credentials.
#[test]
fn the_debug_form_shows_no_proxy() {
    let via = Proxy::Via("http://user:hunter2@127.0.0.1:9".into());
    let shown = format!("{:?}", Http::new(&via, TIMEOUT).expect("client"));
    assert!(shown.starts_with("Http"), "{shown}");
    assert!(!shown.contains("hunter2"), "{shown}");
}

/// `Proxy::System` reads the host's proxy variables, and the build the
/// host's CA store, on purpose: sb builds its client so on a host.
#[test]
fn a_client_builds_for_each_proxy_setting() {
    assert!(Http::new(&Proxy::System, TIMEOUT).is_ok());
    // And the client builds, at its first use.
    let system = Http::new(&Proxy::System, TIMEOUT).expect("http");
    assert!(system.client().is_ok());
    assert!(Http::new(&Proxy::Via("not a url".into()), TIMEOUT).is_err());
}
