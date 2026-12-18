use sb_config::testing::{Answer as Reply, Fake};

use super::*;
use crate::providers::tests::{instance, painted, refused, section, shared};

fn with_login(name: &str, url: &str) -> Instance {
    Instance {
        user: Some("nzb-user".to_string()),
        password: Some("nzb-pass-canary".to_string()),
        ..instance(name, url)
    }
}

#[test]
fn bytes_are_sb_gos_format_bytes() {
    for (count, text) in [
        (0.0, "0 B"),
        (-0.5, "0 B"),
        (1023.9, "1023 B"),
        (1024.0, "1.0 KB"),
        (1536.0, "1.5 KB"),
        (1_048_575.0, "1024.0 KB"),
        (1_048_576.0, "1.0 MB"),
        (3.5 * 1_073_741_824.0, "3.5 GB"),
        (1.25 * 1_099_511_627_776.0, "1.2 TB"),
        (1e30, "8.0 EB"),
    ] {
        assert_eq!(bytes(count), text, "{count}");
    }
}

#[test]
fn the_rpc_url_drops_the_bases_login() {
    assert_eq!(
        rpc_url("http://u:p@nzbget:6789/").unwrap().as_str(),
        "http://nzbget:6789/jsonrpc"
    );
    assert_eq!(
        rpc_url("http://n/x/").unwrap().as_str(),
        "http://n/x/jsonrpc"
    );
    assert!(rpc_url("n").unwrap_err().starts_with("invalid URL: "));
}

#[tokio::test]
async fn nzbget_calls_status_then_listgroups_with_basic_auth() {
    let fake = Fake::start().unwrap();
    // The fake answers by path: `status`'s answer first, then
    // `listgroups`', which repeats.
    fake.script(
        "/jsonrpc",
        Reply::json(
            200,
            r#"{"result":{"ServerPaused":false,"DownloadRate":2097152}}"#,
        ),
    );
    fake.script(
        "/jsonrpc",
        Reply::json(
            200,
            r#"{"result":[{"RemainingSizeMB":512,"FileSizeMB":1024,"Status":"DOWNLOADING"},{"RemainingSizeMB":512,"FileSizeMB":1024,"Status":"QUEUED"}]}"#,
        ),
    );
    let one = section(vec![with_login("NZBGet", fake.url())]);
    let out = nzbget(Some(&one), &shared(&[]), &Paint::plain()).await;
    let text = out.text.clone();
    // `--json` (motd spec): the same answer, typed.
    assert_eq!(
        crate::providers::tests::instances(&out),
        r#"[{"name":"NZBGet","value":{"items":2,"left":"1.0 GB","size":"2.0 GB","speed":"2.0 MB/s","paused":false}}]"#
    );
    assert_eq!(
        text,
        "Downloading at 2.0 MB/s, 2 items in queue (1.0 GB remaining / 2.0 GB total)"
    );
    let seen = fake.seen();
    assert_eq!(seen.len(), 2);
    for (call, method) in seen.iter().zip(["status", "listgroups"]) {
        assert_eq!(call.method, "POST");
        assert_eq!(call.target, "/jsonrpc");
        assert_eq!(call.header("content-type"), Some("application/json"));
        // base64 of `nzb-user:nzb-pass-canary`.
        assert_eq!(
            call.header("authorization"),
            Some("Basic bnpiLXVzZXI6bnpiLXBhc3MtY2FuYXJ5")
        );
        let body: serde_json::Value = serde_json::from_str(&call.body).unwrap();
        assert_eq!(
            body,
            serde_json::json!({"method": method, "params": [], "id": 1})
        );
    }
}

#[test]
fn the_queue_reads_as_sb_gos() {
    let read = |status: &str, groups: &str| {
        Queue::of(
            serde_json::from_str(status).unwrap(),
            serde_json::from_str(groups).unwrap(),
        )
    };
    let plain = Paint::plain();
    let empty = read("{}", "{}");
    assert_eq!(empty.summary(&plain), "Queue is empty");
    // Every item paused: the queue is paused.
    let paused = read(
        r#"{"result":{"DownloadRate":10}}"#,
        r#"{"result":[{"FileSizeMB":1,"RemainingSizeMB":1,"Status":"PAUSED"}]}"#,
    );
    assert!(paused.paused);
    assert_eq!(
        paused.summary(&plain),
        "Paused, 1 item in queue (1.0 MB remaining / 1.0 MB total)"
    );
    let server = read(
        r#"{"result":{"ServerPaused":true}}"#,
        r#"{"result":[{"Status":"QUEUED"},{"Status":"PAUSED"}]}"#,
    );
    assert!(server.paused);
    let one_paused = read(
        "{}",
        r#"{"result":[{"Status":"QUEUED"},{"Status":"PAUSED"}]}"#,
    );
    assert!(!one_paused.paused);
    assert_eq!(
        one_paused.summary(&plain),
        "Downloading at 0 B/s, 2 items in queue (0 B remaining / 0 B total)"
    );
    let paint = painted();
    assert!(one_paused.summary(&paint).contains(&paint.value("0 B/s")));
}

#[tokio::test]
async fn nzbget_errors_are_sb_gos() {
    let fake = Fake::start().unwrap();
    fake.script("/a/jsonrpc", Reply::new(401, ""));
    fake.script("/b/jsonrpc", Reply::json(200, "1"));
    let shared = shared(&["nzb-pass-canary"]);
    let ask = |url: String| {
        let shared = Arc::clone(&shared);
        async move {
            let one = section(vec![with_login("NZBGet", &url)]);
            nzbget(Some(&one), &shared, &Paint::plain()).await.text
        }
    };
    assert_eq!(
        ask(format!("{}/a", fake.url())).await,
        "Error: NZBGet API returned status code 401"
    );
    // The decoder's own words, no prefix (sb-go's).
    let text = ask(format!("{}/b", fake.url())).await;
    assert!(text.starts_with("Error: invalid type"), "{text}");
    let text = ask(refused()).await;
    assert!(
        text.starts_with("Error: failed to connect to NZBGet: "),
        "{text}"
    );
    let no_password = Instance {
        password: None,
        ..with_login("NZBGet", fake.url())
    };
    let no_user = Instance {
        user: Some(String::new()),
        ..with_login("NZBGet", fake.url())
    };
    let unusable = section(vec![no_password, no_user, with_login("NZBGet", "")]);
    assert_eq!(
        nzbget(Some(&unusable), &shared, &Paint::plain()).await.text,
        ""
    );
}
