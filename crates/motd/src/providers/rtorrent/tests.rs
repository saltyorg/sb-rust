use sb_config::testing::{Answer as Reply, Fake};

use super::*;
use crate::providers::tests::{instance, painted, refused, section, shared};

fn answer(value: &str) -> Reply {
    Reply::new(
        200,
        format!("<?xml version=\"1.0\"?><methodResponse><params><param><value>{value}</value></param></params></methodResponse>"),
    )
    .header("content-type", "text/xml")
}

fn row(active: i64, complete: i64, message: &str) -> String {
    format!(
        "<value><array><data><value><i8>{active}</i8></value><value><i8>{complete}</i8></value><value><string>{message}</string></value></data></array></value>"
    )
}

/// A `system.multicall` answer: each entry one call's values (an
/// array) or its fault (a struct), as written.
fn multi(entries: &[&str]) -> Reply {
    let entries = entries.join("</value><value>");
    answer(&format!(
        "<array><data><value>{entries}</value></data></array>"
    ))
}

/// One call's values in a multicall answer.
fn ok(value: &str) -> String {
    format!("<array><data><value>{value}</value></data></array>")
}

/// One call's fault in a multicall answer.
fn fault(code: i64, message: &str) -> String {
    format!(
        "<struct><member><name>faultCode</name><value><i4>{code}</i4></value></member><member><name>faultString</name><value><string>{message}</string></value></member></struct>"
    )
}

fn script(fake: &Fake, rows: &str) {
    fake.script("/RPC2", answer("<string>seedbox</string>"));
    fake.script(
        "/RPC2",
        multi(&[
            &ok(&format!("<array><data>{rows}</data></array>")),
            &ok("<i8>2097152</i8>"),
            &ok("<i8>1536</i8>"),
        ]),
    );
}

/// `with_login`'s user and password as HTTP Basic sends them: the
/// base64 of `rt-user:rt-pass-canary`, a test canary.
const CANARY_BASIC: &str = "cnQtdXNlcjpydC1wYXNzLWNhbmFyeQ==";

fn with_login(url: &str) -> Instance {
    Instance {
        user: Some("rt-user".into()),
        password: Some("rt-pass-canary".into()),
        ..instance("rTorrent", url)
    }
}

/// The check, then exactly three calls in one `system.multicall`
/// request: the rows' multicall with the three fields, the two rates;
/// Basic auth; every state counted.
#[tokio::test]
async fn rtorrent_makes_one_multicall_after_the_check() {
    let fake = Fake::start().unwrap();
    let rows = [
        row(1, 0, ""),
        row(1, 1, ""),
        row(1, 1, ""),
        row(0, 1, ""),
        row(0, 0, "Tracker: [Failure]"),
    ]
    .concat();
    script(&fake, &rows);
    let url = format!("{}/RPC2", fake.url());
    let one = section(vec![with_login(&url)]);
    let out = rtorrent(Some(&one), &shared(&[]), &Paint::plain()).await;
    let text = out.text.clone();
    // `--json` (motd spec): the same answer, typed.
    assert_eq!(
        crate::providers::tests::instances(&out),
        r#"[{"name":"rTorrent","value":{"down":"2.0 MB/s","up":"1.5 KB/s","downloading":1,"seeding":2,"stopped":1,"errored":1}}]"#
    );
    assert_eq!(
        text,
        "↓2.0 MB/s ↑1.5 KB/s | 1 Downloading | 2 Seeding | 1 Stopped | 1 Error"
    );
    let seen = fake.seen();
    let methods: Vec<String> = seen
        .iter()
        .map(|call| {
            let body = &call.body;
            let start = body.find("<methodName>").unwrap() + "<methodName>".len();
            body[start..start + body[start..].find('<').unwrap()].to_string()
        })
        .collect();
    assert_eq!(methods, ["system.hostname", "system.multicall"]);
    let calls: Vec<&str> = seen[1]
        .body
        .split("<name>methodName</name><value><string>")
        .skip(1)
        .map(|rest| &rest[..rest.find('<').unwrap()])
        .collect();
    assert_eq!(
        calls,
        [
            "d.multicall2",
            "throttle.global_down.rate",
            "throttle.global_up.rate"
        ]
    );
    assert!(
        seen[1].body.contains(
            "<name>params</name><value><array><data><value><string></string></value><value><string>main</string></value>"
        ),
        "{}",
        seen[1].body
    );
    assert!(seen[1].body.contains("<string>d.is_active=</string>"));
    assert_eq!(
        seen[1]
            .body
            .matches("<name>params</name><value><array><data></data></array></value>")
            .count(),
        2,
        "{}",
        seen[1].body
    );
    for call in &seen {
        assert_eq!(call.method, "POST");
        assert_eq!(call.target, "/RPC2");
        assert_eq!(call.header("content-type"), Some("text/xml"));
        assert_eq!(
            call.header("authorization"),
            Some(format!("Basic {CANARY_BASIC}").as_str())
        );
    }
}

#[test]
fn the_summary_reads_as_sb_gos() {
    let plain = Paint::plain();
    assert_eq!(Counts::default().summary(&plain), "No torrents present");
    let counts = Counts {
        downloading: 1,
        seeding: 0,
        stopped: 0,
        errored: 0,
        down: 0,
        up: 1023,
    };
    assert_eq!(
        counts.summary(&plain),
        "↓0 B/s ↑1023 B/s | 1 Downloading | 0 Seeding"
    );
    let paint = painted();
    let all = Counts {
        stopped: 2,
        errored: 3,
        ..counts
    };
    assert_eq!(
        all.summary(&paint),
        format!(
            "↓{} ↑{} | {} Downloading | {} Seeding | {} | {}",
            paint.value("0 B/s"),
            paint.value("1023 B/s"),
            paint.value("1"),
            paint.value("0"),
            paint.error("2 Stopped"),
            paint.error("3 Error")
        )
    );
}

/// No login without both parts; an empty list; a fault; an answer of
/// another type; a status error; a refused port; no URL.
#[tokio::test]
async fn rtorrent_errors_are_lines() {
    let fake = Fake::start().unwrap();
    fake.script("/a", answer("<string>h</string>"));
    fake.script(
        "/a",
        multi(&[
            &ok("<array><data></data></array>"),
            &ok("<i4>0</i4>"),
            &ok("<i4>0</i4>"),
        ]),
    );
    let shared = shared(&["rt-pass-canary"]);
    let ask = |path: &str| {
        let url = format!("{}{path}", fake.url());
        let shared = Arc::clone(&shared);
        async move {
            let one = section(vec![instance("rTorrent", &url)]);
            rtorrent(Some(&one), &shared, &Paint::plain()).await.text
        }
    };
    assert_eq!(ask("/a").await, "No torrents present");
    assert!(
        fake.seen()
            .iter()
            .all(|call| call.header("authorization").is_none()),
        "authorization headers sent: {:?}",
        fake.seen()
            .iter()
            .filter_map(|call| call.header("authorization"))
            .collect::<Vec<_>>()
    );
    fake.script(
        "/b",
        Reply::new(
            200,
            "<methodResponse><fault><value><struct><member><name>faultCode</name><value><i4>-501</i4></value></member><member><name>faultString</name><value><string>Unsupported target type found.</string></value></member></struct></value></fault></methodResponse>",
        ),
    );
    assert_eq!(
        ask("/b").await,
        "Error: could not connect to rtorrent: system.hostname XMLRPC call failed: fault -501: Unsupported target type found."
    );
    fake.script("/c", answer("<i4>1</i4>"));
    assert_eq!(
        ask("/c").await,
        "Error: could not connect to rtorrent: result isn't string"
    );
    fake.script("/f", Reply::new(401, "<html>no</html>"));
    assert_eq!(
        ask("/f").await,
        "Error: could not connect to rtorrent: system.hostname XMLRPC call failed: rTorrent returned status code 401"
    );
    fake.script("/g", Reply::new(200, "<html>not xml-rpc</html>"));
    assert!(ask("/g").await.starts_with("Error: could not connect to rtorrent: system.hostname XMLRPC call failed: unexpected answer"));
    // The data request's failure is the first call's, the rows'.
    fake.script("/h", answer("<string>h</string>"));
    fake.script("/h", Reply::new(500, "busy"));
    assert_eq!(
        ask("/h").await,
        "Error: could not get torrents: d.multicall2 XMLRPC call failed: rTorrent returned status code 500"
    );
    // An answer that carries no value at all.
    fake.script(
        "/j",
        Reply::new(200, "<methodResponse><params></params></methodResponse>"),
    );
    assert_eq!(
        ask("/j").await,
        "Error: could not connect to rtorrent: system.hostname XMLRPC call failed: an answer without a value"
    );
    let refused = refused();
    let gone = section(vec![instance("rTorrent", &refused)]);
    let text = rtorrent(Some(&gone), &shared, &Paint::plain()).await.text;
    assert!(text.contains("XMLRPC call failed: POST failed: "), "{text}");
    let none = section(vec![instance("rTorrent", "")]);
    assert_eq!(
        rtorrent(Some(&none), &shared, &Paint::plain()).await.text,
        ""
    );
}

/// Each data call's own failure inside the one request names that
/// call, in sb-go's order: the rows, then each rate; an answer
/// missing entries or of another shape too.
#[tokio::test]
async fn a_multicall_entrys_failure_names_its_call() {
    let fake = Fake::start().unwrap();
    let shared = shared(&[]);
    let none = ok("<array><data></data></array>");
    let zero = ok("<i4>0</i4>");
    let rows = "could not get torrents: d.multicall2 XMLRPC call failed";
    let down = "could not get download rate: throttle.global_down.rate XMLRPC call failed";
    let up = "could not get upload rate: throttle.global_up.rate XMLRPC call failed";
    let not_defined = fault(-506, "Method 'system.multicall' not defined");
    let cases: Vec<(Reply, String)> = vec![
        (
            multi(&[
                &ok("<array><data><value><i8>1</i8></value></data></array>"),
                &zero,
            ]),
            "could not get torrents: unexpected answer from rTorrent".into(),
        ),
        (
            multi(&[&none, &ok("<string>fast</string>"), &zero]),
            "could not get download rate: result isn't int".into(),
        ),
        (
            multi(&[&none, &zero, &ok("<string>x</string>")]),
            "could not get upload rate: result isn't int".into(),
        ),
        (
            multi(&[
                &fault(-506, "Method 'd.multicall2' not defined"),
                &zero,
                &zero,
            ]),
            format!("{rows}: fault -506: Method 'd.multicall2' not defined"),
        ),
        (
            multi(&[&none, &zero, &fault(-501, "no")]),
            format!("{up}: fault -501: no"),
        ),
        (
            multi(&[&none]),
            format!("{down}: an answer without a value"),
        ),
        (
            multi(&["<array><data></data></array>", "<i4>0</i4>"]),
            format!("{rows}: an answer without a value"),
        ),
        (
            multi(&[&none, "<i4>0</i4>"]),
            format!("{down}: unexpected answer: a multicall entry that isn't an array or a fault"),
        ),
        (
            answer("<i4>0</i4>"),
            format!("{rows}: unexpected answer: a multicall answer that isn't an array"),
        ),
        // The whole request's fault (an rTorrent without the method)
        // is the rows' call's.
        (
            Reply::new(
                200,
                format!(
                    "<methodResponse><fault><value>{not_defined}</value></fault></methodResponse>"
                ),
            ),
            format!("{rows}: fault -506: Method 'system.multicall' not defined"),
        ),
    ];
    for (n, (reply, expected)) in cases.into_iter().enumerate() {
        let path = format!("/{n}");
        fake.script(&path, answer("<string>h</string>"));
        fake.script(&path, reply);
        let url = format!("{}{path}", fake.url());
        let one = section(vec![instance("rTorrent", &url)]);
        let text = rtorrent(Some(&one), &shared, &Paint::plain()).await.text;
        assert_eq!(text, format!("Error: {expected}"), "case {n}");
    }
}

/// A server echoing the request's `Authorization` header shows the
/// login hidden: the Basic token is a credential's form too.
#[tokio::test]
async fn an_echoed_basic_login_is_hidden() {
    let fake = Fake::start().unwrap();
    fake.script(
        "/RPC2",
        Reply::new(
            200,
            format!("<methodResponse><fault><value><struct><member><name>faultCode</name><value><i4>-1</i4></value></member><member><name>faultString</name><value><string>Authorization: Basic {CANARY_BASIC}</string></value></member></struct></value></fault></methodResponse>"),
        ),
    );
    let one = section(vec![with_login(&format!("{}/RPC2", fake.url()))]);
    let text = rtorrent(Some(&one), &shared(&[]), &Paint::plain())
        .await
        .text;
    assert!(
        text.ends_with("fault -1: Authorization: Basic [REDACTED]"),
        "{text}"
    );
    let none = instance("rTorrent", "http://x");
    assert_eq!(shared(&[]).hide_login(&none, CANARY_BASIC), CANARY_BASIC);
}

/// A check that takes the connection and never answers ends at the
/// fixed 1 s, whatever the instance's `timeout`.
#[tokio::test]
async fn a_hung_check_ends_at_one_second() {
    let fake = Fake::start().unwrap();
    fake.script("/RPC2", answer("<string>h</string>").held());
    let mut slow = instance("rTorrent", &format!("{}/RPC2", fake.url()));
    slow.timeout = Some(Duration::from_secs(5));
    let start = tokio::time::Instant::now();
    let text = rtorrent(Some(&section(vec![slow])), &shared(&[]), &Paint::plain())
        .await
        .text;
    let took = start.elapsed();
    assert!(
        text.starts_with("Error: could not connect to rtorrent: "),
        "{text}"
    );
    assert!(
        took >= Duration::from_millis(900) && took < Duration::from_secs(3),
        "{took:?}"
    );
}

#[test]
fn rows_of_another_shape_are_unexpected() {
    for rows in [
        Value::Int(1),
        Value::Array(vec![Value::Int(1)]),
        Value::Array(vec![Value::Array(vec![Value::Int(1), Value::Int(1)])]),
        Value::Array(vec![Value::Array(vec![
            Value::Str("1".into()),
            Value::Int(1),
            Value::Str(String::new()),
        ])]),
    ] {
        assert!(count(&rows).is_err(), "{rows:?}");
    }
    assert_eq!(first(&Value::Array(Vec::new())), &Value::Array(Vec::new()));
    assert_eq!(first(&Value::Array(vec![Value::Int(4)])), &Value::Int(4));
}

/// A tracker's message that isn't UTF-8 is read with a replacement
/// character, and the torrents are counted.
#[tokio::test]
async fn a_message_that_isnt_utf8_is_still_read() {
    let fake = Fake::start().unwrap();
    fake.script("/RPC2", answer("<string>seedbox</string>"));
    let body = format!(
        "<methodResponse><params><param><value><array><data><value>{}</value><value>{}</value><value>{}</value></data></array></value></param></params></methodResponse>",
        ok(&format!(
            "<array><data>{}</data></array>",
            row(1, 0, "caf?")
        )),
        ok("<i8>0</i8>"),
        ok("<i8>0</i8>"),
    );
    let body: Vec<u8> = body
        .bytes()
        .map(|b| if b == b'?' { 0xe9 } else { b })
        .collect();
    fake.script("/RPC2", Reply::new(200, body));
    let url = format!("{}/RPC2", fake.url());
    let one = section(vec![instance("rTorrent", &url)]);
    let text = rtorrent(Some(&one), &shared(&[]), &Paint::plain())
        .await
        .text;
    assert_eq!(text, "↓0 B/s ↑0 B/s | 0 Downloading | 0 Seeding | 1 Error");
}
