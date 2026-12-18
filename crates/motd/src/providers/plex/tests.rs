use sb_config::testing::{Answer as Reply, Fake};

use super::*;
use crate::providers::tests::{painted, refused, section, shared, with_token};

/// Every way a session plays, sb-go's order of checks, and a paused
/// one counted nowhere (Difference 14).
const SESSIONS: &str = r#"{"MediaContainer":{"size":7,"Metadata":[
        {"TranscodeSession":{"videoDecision":"transcode"},"Media":[{"decision":"directplay"}]},
        {"TranscodeSession":{"audioDecision":"transcode"}},
        {"Media":[{"decision":"directstream","Part":[{"decision":"directplay"}]}]},
        {"Media":[{"decision":"directplay","Part":[{"decision":"directstream"}]}]},
        {"Media":[{"Part":[{"decision":"directstream"}]}]},
        {"Media":[{"decision":"copy"}],"Player":{"state":"playing"}},
        {"Media":[{"decision":"directplay"}],"Player":{"state":"paused"}}
    ]}}"#;

#[tokio::test]
async fn plex_asks_status_sessions_with_its_token_header() {
    let fake = Fake::start().unwrap();
    fake.script("/plex/status/sessions", Reply::json(200, SESSIONS));
    let url = format!("{}/plex", fake.url());
    let one = section(vec![with_token("Plex", &url, "plex-token-canary")]);
    let out = plex(Some(&one), &shared(&["plex-token-canary"]), &Paint::plain()).await;
    assert_eq!(
        out.text,
        "6 active streams (2 direct play, 2 transcode, 1 direct stream, 1 other)"
    );
    // `--json` (motd spec): the counts by kind.
    assert_eq!(
        out.json,
        crate::Json::Instances(vec![(
            "Plex".to_string(),
            Ok(serde_json::json!({
                "active": 6,
                "direct_play": 2,
                "transcode": 2,
                "direct_stream": 1,
                "other": 1,
            }))
        )])
    );
    let seen = fake.seen();
    assert_eq!(seen.len(), 1);
    assert_eq!(seen[0].method, "GET");
    assert_eq!(seen[0].target, "/plex/status/sessions");
    assert_eq!(seen[0].header("x-plex-token"), Some("plex-token-canary"));
    assert_eq!(seen[0].header("accept"), Some("application/json"));
}

#[test]
fn counts_read_as_sb_gos() {
    let counts = |json: &str| Counts::of(serde_json::from_str(json).unwrap());
    assert_eq!(counts("{}"), Counts::default());
    assert_eq!(counts(r#"{"MediaContainer":null}"#), Counts::default());
    let one = counts(r#"{"MediaContainer":{"size":1,"Metadata":[{"Media":[]}]}}"#);
    assert_eq!((one.active, one.other), (1, 1));
    let plain = Paint::plain();
    assert_eq!(Counts::default().summary(&plain), "No active streams");
    assert_eq!(one.summary(&plain), "1 active stream (1 other)");
    let paint = painted();
    assert_eq!(
        one.summary(&paint),
        format!(
            "{} active stream ({} other)",
            paint.value("1"),
            paint.value("1")
        )
    );
    // All paused: nothing active.
    let paused =
        counts(r#"{"MediaContainer":{"size":1,"Metadata":[{"Player":{"state":"paused"}}]}}"#);
    assert_eq!(paused, Counts::default());
}

/// A status other than 200, a body that isn't the answer (its text
/// hidden where serde echoes it), a refused port, a bad URL.
#[tokio::test]
async fn plex_errors_are_sb_gos() {
    let fake = Fake::start().unwrap();
    fake.script(
        "/a/status/sessions",
        Reply::new(401, "token plex-token-canary refused"),
    );
    fake.script(
        "/b/status/sessions",
        Reply::json(200, r#"{"MediaContainer":{"size":"plex-token-canary"}}"#),
    );
    let shared = shared(&["plex-token-canary"]);
    let ask = |url: String| {
        let shared = Arc::clone(&shared);
        async move {
            let one = section(vec![with_token("Plex", &url, "plex-token-canary")]);
            plex(Some(&one), &shared, &Paint::plain()).await.text
        }
    };
    assert_eq!(
        ask(format!("{}/a", fake.url())).await,
        "Error: plex API returned status code 401"
    );
    let text = ask(format!("{}/b", fake.url())).await;
    assert!(
        text.starts_with("Error: failed to parse Plex response: "),
        "{text}"
    );
    assert!(!text.contains("canary"), "{text}");
    assert!(text.contains("[REDACTED]"), "{text}");
    let text = ask(refused()).await;
    assert!(
        text.starts_with("Error: failed to connect to Plex: "),
        "{text}"
    );
    assert!(
        ask("not a url".into())
            .await
            .starts_with("Error: invalid URL: ")
    );
}

/// No section, a disabled one, and instances without a URL or token
/// show nothing and ask nothing.
#[tokio::test]
async fn nothing_to_ask_hides_the_section() {
    let shared = shared(&[]);
    assert_eq!(plex(None, &shared, &Paint::plain()).await.text, "");
    let mut off = section(vec![with_token("Plex", "http://x", "t")]);
    off.enabled = false;
    assert_eq!(plex(Some(&off), &shared, &Paint::plain()).await.text, "");
    let unusable = section(vec![
        with_token("Plex", "", "t"),
        with_token("Plex", "http://x", ""),
        crate::providers::tests::instance("Plex", "http://x"),
    ]);
    assert_eq!(
        plex(Some(&unusable), &shared, &Paint::plain()).await.text,
        ""
    );
}
