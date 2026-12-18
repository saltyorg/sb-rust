use super::*;

/// Only the part of a chunk that still fits is added, to a body
/// already partly read too.
#[test]
fn a_chunk_is_added_only_up_to_the_limit() {
    let mut body = b"123456".to_vec();
    append_within(&mut body, b"abcdef", 8);
    assert_eq!(body, b"123456ab");
    append_within(&mut body, b"more", 8);
    assert_eq!(body, b"123456ab");
}

/// Only the part of a chunk that fits is kept, and the read stops at
/// the limit: a body that goes on (here one that stalls part way) isn't
/// waited for, and the buffer holds about the limit, not the whole
/// chunk that arrived.
#[tokio::test]
async fn a_read_keeps_only_what_fits_under_the_limit() {
    use std::io::{Read as _, Write as _};
    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind");
    let url = format!("http://{}/big", listener.local_addr().expect("addr"));
    let server = std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().expect("accept");
        // Bounded, so a client that never closes can't hold the test.
        stream
            .set_read_timeout(Some(Duration::from_secs(10)))
            .expect("timeout");
        // `read_exact` and `read_to_end`, not `read`: they go on after an
        // interrupted read, which a timeout allows even without a signal
        // handler (signal(7), "Interruption of system calls and library
        // functions by stop signals",
        // <https://man7.org/linux/man-pages/man7/signal.7.html>).
        stream.read_exact(&mut [0_u8; 1]).expect("request");
        // Promised 64 KiB, sent 8 KiB, then nothing until the client
        // closes the connection.
        let body = "x".repeat(8 << 10);
        let head = format!("HTTP/1.1 200 OK\r\ncontent-length: {}\r\n\r\n", 64 << 10);
        stream
            .write_all(format!("{head}{body}").as_bytes())
            .expect("answer");
        let _ = stream.read_to_end(&mut Vec::new());
    });
    let client = reqwest::Client::builder()
        .no_proxy()
        .build()
        .expect("client");
    let mut response = client.get(&url).send().await.expect("send");
    let body = tokio::time::timeout(Duration::from_secs(5), read(&mut response, 10))
        .await
        .expect("the read stopped at the limit")
        .expect("body");
    drop(response);
    drop(client);
    // Awaited, so the runtime can close the connection meanwhile.
    tokio::task::spawn_blocking(move || server.join())
        .await
        .expect("join")
        .expect("server");
    assert_eq!(body, b"xxxxxxxxxx");
    assert!(body.capacity() <= 20, "capacity {}", body.capacity());
}

#[test]
fn tags_read_as_versions_with_an_optional_v() {
    assert_eq!(tag_version("v1.2.3"), Some(Version::new(1, 2, 3)));
    assert_eq!(tag_version(" 1.2.3\n"), Some(Version::new(1, 2, 3)));
    assert_eq!(tag_version("vv1.2.3"), None);
    assert_eq!(tag_version("nightly"), None);
    assert_eq!(tag_version("1.2"), None);
}

#[test]
fn remote_text_is_made_safe_joined_and_cut() {
    assert_eq!(
        cut("  bad \u{1b}]0;title\u{7}\u{1b}[31mred\n  line "),
        "bad red line"
    );
    let long = "é".repeat(MAX_DETAIL + 5);
    let cut_long = cut(&long);
    assert_eq!(cut_long.chars().count(), MAX_DETAIL + 3);
    assert!(cut_long.ends_with("..."));
    assert_eq!(cut(&"a".repeat(MAX_DETAIL)), "a".repeat(MAX_DETAIL));
}

#[test]
fn failures_read_as_sb_gos() {
    let status = Failure(Kind::Status {
        code: 502,
        body: "bad gateway".into(),
    });
    assert_eq!(status.to_string(), "returned HTTP 502: bad gateway");
    assert_eq!(status.reason(), "returned HTTP 502");
    let bare = Failure(Kind::Status {
        code: 404,
        body: String::new(),
    });
    assert_eq!(bare.to_string(), "returned HTTP 404");
    let invalid = Failure::invalid("returned invalid JSON", "eof");
    assert_eq!(invalid.to_string(), "returned invalid JSON: eof");
    assert_eq!(invalid.reason(), "returned invalid JSON");
    let detail_only = Failure(Kind::Invalid {
        detail: "returned no releases",
        cause: None,
    });
    assert_eq!(detail_only.to_string(), "returned no releases");
    let timeout = Failure(Kind::Transport {
        timed_out: true,
        causes: "operation timed out".into(),
    });
    assert_eq!(timeout.reason(), "timed out");
    assert_eq!(timeout.to_string(), "fetch releases: operation timed out");
    let refused = Failure(Kind::Transport {
        timed_out: false,
        causes: "error sending request: connection refused".into(),
    });
    assert_eq!(
        refused.reason(),
        "request failed (error sending request: connection refused)"
    );
    let gave_up = Failure(Kind::GaveUp {
        failure: Box::new(Failure(Kind::Status {
            code: 403,
            body: "API rate limit exceeded".into(),
        })),
        wait: Duration::from_secs(7200),
    });
    assert_eq!(
        gave_up.to_string(),
        "returned HTTP 403: API rate limit exceeded; retry wait 7200s exceeds the 60s limit"
    );
    assert_eq!(
        gave_up.reason(),
        "returned HTTP 403; retry wait 7200s exceeds the 60s limit"
    );
    assert!(!gave_up.retryable());
    assert!(refused.retryable() && timeout.retryable() && status.retryable());
    assert!(!bare.retryable() && !invalid.retryable());
}
