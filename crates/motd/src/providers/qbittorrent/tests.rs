use sb_config::testing::{Answer as Reply, Fake};

use super::*;
use crate::providers::tests::{instance, painted, refused, section, shared};

fn with_login(url: &str) -> Instance {
    Instance {
        user: Some("qb user".into()),
        password: Some("qb-pass&canary".into()),
        ..instance("qBittorrent", url)
    }
}

/// Every state qBittorrent has, sb-go's groups and Difference 12's.
const STATES: [(&str, usize); 21] = [
    ("downloading", 0),
    ("forcedDL", 0),
    ("metaDL", 0),
    ("checkingDL", 0),
    ("queuedDL", 0),
    ("stalledDL", 0),
    ("moving", 0),
    ("allocating", 0),
    ("uploading", 1),
    ("forcedUP", 1),
    ("checkingUP", 1),
    ("queuedUP", 1),
    ("stalledUP", 1),
    ("pausedDL", 2),
    ("pausedUP", 2),
    ("stoppedUP", 2),
    ("stoppedDL", 2),
    ("checkingResumeData", 2),
    ("error", 3),
    ("missingFiles", 3),
    ("unknown", 3),
];

fn maindata() -> String {
    let torrents: Vec<String> = STATES
        .iter()
        .enumerate()
        .map(|(n, (state, _))| format!(r#""h{n}":{{"state":"{state}","name":"t{n}"}}"#))
        .collect();
    format!(
        r#"{{"rid":1,"full_update":true,"server_state":{{"dl_info_speed":3145728,"up_info_speed":512}},"torrents":{{{}}}}}"#,
        torrents.join(",")
    )
}

/// The login's form and cookie, then main data with the cookie, every
/// state counted.
#[tokio::test]
async fn qbittorrent_logs_in_then_reads_main_data() {
    let fake = Fake::start().unwrap();
    fake.script(
        "/qb/api/v2/auth/login",
        Reply::new(200, "Ok.").header("set-cookie", "SID=qb-session-canary; HttpOnly; path=/"),
    );
    fake.script("/qb/api/v2/sync/maindata", Reply::json(200, maindata()));
    let url = format!("{}/qb/", fake.url());
    let one = section(vec![with_login(&url)]);
    let out = qbittorrent(Some(&one), &shared(&[]), &Paint::plain()).await;
    let text = out.text.clone();
    // `--json` (motd spec): the same answer, typed.
    assert_eq!(
        crate::providers::tests::instances(&out),
        r#"[{"name":"qBittorrent","value":{"down":"3.0 MB/s","up":"512 B/s","downloading":8,"seeding":5,"stopped":5,"errored":3}}]"#
    );
    assert_eq!(
        text,
        "↓3.0 MB/s ↑512 B/s | 8 Downloading | 5 Seeding | 5 Stopped | 3 Error"
    );
    let seen = fake.seen();
    assert_eq!(seen.len(), 2);
    assert_eq!(seen[0].method, "POST");
    assert_eq!(seen[0].target, "/qb/api/v2/auth/login");
    assert_eq!(
        seen[0].header("content-type"),
        Some("application/x-www-form-urlencoded")
    );
    assert_eq!(seen[0].body, "username=qb+user&password=qb-pass%26canary");
    assert_eq!(seen[1].method, "GET");
    assert_eq!(seen[1].target, "/qb/api/v2/sync/maindata?rid=0");
    assert_eq!(seen[1].header("cookie"), Some("SID=qb-session-canary"));
}

/// qBittorrent 5.2 names its cookie `QBT_SID_<port>`: every cookie
/// the login sets goes back.
#[tokio::test]
async fn every_cookie_the_login_sets_goes_back() {
    let fake = Fake::start().unwrap();
    fake.script(
        "/api/v2/auth/login",
        Reply::new(200, "Ok.").header("set-cookie", "QBT_SID_8080=qb52-session; HttpOnly"),
    );
    fake.script("/api/v2/sync/maindata", Reply::json(200, "{}"));
    let one = section(vec![with_login(fake.url())]);
    assert_eq!(
        qbittorrent(Some(&one), &shared(&[]), &Paint::plain())
            .await
            .text,
        "No torrents present"
    );
    let seen = fake.seen();
    assert_eq!(seen[1].header("cookie"), Some("QBT_SID_8080=qb52-session"));
}

/// A login that takes the connection and never answers ends at the
/// fixed 1 s, whatever the instance's `timeout`; main data at the
/// deadline when the `timeout` is longer.
#[tokio::test]
async fn a_hung_login_ends_at_one_second() {
    let fake = Fake::start().unwrap();
    fake.script("/api/v2/auth/login", Reply::new(200, "Ok.").held());
    let mut slow = with_login(fake.url());
    slow.timeout = Some(Duration::from_secs(5));
    let start = tokio::time::Instant::now();
    let text = qbittorrent(
        Some(&section(vec![slow.clone()])),
        &shared(&[]),
        &Paint::plain(),
    )
    .await
    .text;
    let took = start.elapsed();
    assert!(
        text.starts_with("Error: failed to login to qbittorrent: login error: "),
        "{text}"
    );
    assert!(
        took >= Duration::from_millis(900) && took < Duration::from_secs(3),
        "{took:?}"
    );
    let data = Fake::start().unwrap();
    data.script("/api/v2/auth/login", Reply::new(200, "Ok."));
    data.script("/api/v2/sync/maindata", Reply::json(200, "{}").held());
    slow.url = data.url().to_string();
    // The fake is plain http: a client without the roots asks it.
    let near = Shared::without_roots(
        sb_config::http::Proxy::Off,
        tokio::time::Instant::now() + Duration::from_millis(400),
        crate::redact::Secrets::default(),
    );
    let start = tokio::time::Instant::now();
    let text = qbittorrent(Some(&section(vec![slow])), &near, &Paint::plain())
        .await
        .text;
    assert!(
        text.starts_with("Error: could not sync main data: "),
        "{text}"
    );
    assert!(
        start.elapsed() < Duration::from_millis(1500),
        "{:?}",
        start.elapsed()
    );
}

#[test]
fn every_state_is_counted_in_its_group() {
    for (state, group) in STATES {
        let data: MainData =
            serde_json::from_str(&format!(r#"{{"torrents":{{"h":{{"state":"{state}"}}}}}}"#))
                .unwrap();
        let counts = Counts::of(data);
        let groups = [
            counts.downloading,
            counts.seeding,
            counts.stopped,
            counts.errored,
        ];
        let mut want = [0; 4];
        want[group] = 1;
        assert_eq!(groups, want, "{state}");
    }
    // A state qBittorrent adds later, or none, is an error.
    let data: MainData =
        serde_json::from_str(r#"{"torrents":{"a":{"state":"newState"},"b":{}}}"#).unwrap();
    assert_eq!(Counts::of(data).errored, 2);
    assert_eq!(Counts::of(MainData::default()), Counts::default());
    let paint = painted();
    let counts = Counts {
        seeding: 1,
        ..Counts::default()
    };
    assert_eq!(
        counts.summary(&paint),
        format!(
            "↓{} ↑{} | {} Downloading | {} Seeding",
            paint.value("0 B/s"),
            paint.value("0 B/s"),
            paint.value("0"),
            paint.value("1")
        )
    );
    assert_eq!(
        Counts::default().summary(&Paint::plain()),
        "No torrents present"
    );
}

#[test]
fn the_cookie_and_the_urls() {
    assert_eq!(cookie("SID=abc; HttpOnly"), Some("SID=abc"));
    assert_eq!(cookie(" QBT_SID_8080=abc "), Some("QBT_SID_8080=abc"));
    assert_eq!(cookie("other=1; SID=x"), Some("other=1"));
    assert_eq!(cookie("SID"), None);
    assert_eq!(cookie("=x"), None);
    assert_eq!(
        api_url("http://qb:8080", "auth/login").unwrap().as_str(),
        "http://qb:8080/api/v2/auth/login"
    );
    assert_eq!(
        api_url("http://qb/x/", "sync/maindata").unwrap().as_str(),
        "http://qb/x/api/v2/sync/maindata"
    );
    assert!(api_url("qb", "x").unwrap_err().starts_with("invalid URL: "));
}

/// go-qbittorrent's refusals and errors, in sb-go's words, the
/// password never shown.
#[tokio::test]
async fn qbittorrent_errors_are_go_qbittorrents() {
    let fake = Fake::start().unwrap();
    let shared = shared(&["qb-pass&canary"]);
    let ask = |path: &str| {
        let url = format!("{}{path}", fake.url());
        let shared = Arc::clone(&shared);
        async move {
            let one = section(vec![with_login(&url)]);
            qbittorrent(Some(&one), &shared, &Paint::plain()).await.text
        }
    };
    fake.script("/a/api/v2/auth/login", Reply::new(403, "banned"));
    assert_eq!(
        ask("/a").await,
        "Error: failed to login to qbittorrent: User's IP is banned for too many failed login attempts"
    );
    fake.script("/b/api/v2/auth/login", Reply::new(200, "Fails."));
    assert_eq!(
        ask("/b").await,
        "Error: failed to login to qbittorrent: bad credentials"
    );
    fake.script("/c/api/v2/auth/login", Reply::new(200, "odd"));
    assert_eq!(
        ask("/c").await,
        "Error: failed to login to qbittorrent: bad credentials"
    );
    fake.script("/d/api/v2/auth/login", Reply::new(500, ""));
    assert_eq!(
        ask("/d").await,
        "Error: failed to login to qbittorrent: login error; status code: 500: unexpected status code"
    );
    // "Ok." without a cookie (no auth needed): main data asked without.
    fake.script("/e/api/v2/auth/login", Reply::new(200, "Ok."));
    fake.script("/e/api/v2/sync/maindata", Reply::new(409, ""));
    assert_eq!(
        ask("/e").await,
        "Error: could not sync main data: could not get main data; status code: 409: unexpected status code"
    );
    let e = fake
        .seen()
        .into_iter()
        .rfind(|s| s.target.starts_with("/e/api/v2/sync"))
        .unwrap();
    assert_eq!(e.header("cookie"), None);
    fake.script("/f/api/v2/auth/login", Reply::new(200, "Ok."));
    fake.script(
        "/f/api/v2/sync/maindata",
        Reply::json(200, r#"{"torrents":["qb-pass&canary"]}"#),
    );
    let text = ask("/f").await;
    assert!(
        text.starts_with("Error: could not sync main data: could not unmarshal body: "),
        "{text}"
    );
    assert!(!text.contains("canary"), "{text}");
    let gone = section(vec![with_login(&refused())]);
    let text = qbittorrent(Some(&gone), &shared, &Paint::plain())
        .await
        .text;
    assert!(
        text.starts_with("Error: failed to login to qbittorrent: login error: "),
        "{text}"
    );
    let partial = section(vec![Instance {
        password: None,
        ..with_login("http://qb")
    }]);
    assert_eq!(
        qbittorrent(Some(&partial), &shared, &Paint::plain())
            .await
            .text,
        ""
    );
    let bad = section(vec![with_login("qb")]);
    assert!(
        qbittorrent(Some(&bad), &shared, &Paint::plain())
            .await
            .text
            .starts_with("Error: failed to login to qbittorrent: invalid URL: ")
    );
}
