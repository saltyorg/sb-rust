use sb_config::testing::{Answer as Reply, Fake};

use super::*;
use crate::providers::tests::{refused, section, shared, with_token};

#[tokio::test]
async fn emby_asks_its_sessions_with_its_token_header() {
    let fake = Fake::start().unwrap();
    fake.script(
        "/emby/Sessions",
        Reply::json(
            200,
            r#"[{"NowPlayingItem":{},"PlayState":{"PlayMethod":"DirectPlay"}},
                    {"NowPlayingItem":{"Name":"x"},"PlayState":{"PlayMethod":"directstream"}},
                    {"NowPlayingItem":{},"PlayState":{"PlayMethod":"Transcode"}},
                    {"NowPlayingItem":{},"PlayState":{"PlayMethod":"Other"}},
                    {"NowPlayingItem":{},"PlayState":{"PlayMethod":"DirectPlay","IsPaused":true}},
                    {"NowPlayingItem":null,"PlayState":{"PlayMethod":"DirectPlay"}},
                    {"PlayState":null}]"#,
        ),
    );
    let url = format!("{}/", fake.url());
    let one = section(vec![with_token("Emby", &url, "emby-token-canary")]);
    let out = emby(Some(&one), &shared(&[]), &Paint::plain()).await;
    let text = out.text.clone();
    // `--json` (motd spec): the same answer, typed.
    assert_eq!(
        crate::providers::tests::instances(&out),
        r#"[{"name":"Emby","value":{"active":4,"direct_play":1,"direct_stream":1,"transcode":1}}]"#
    );
    assert_eq!(
        text,
        "4 active streams (1 direct play, 1 direct stream, 1 transcode)"
    );
    let seen = fake.seen();
    assert_eq!(seen[0].target, "/emby/Sessions");
    assert_eq!(seen[0].header("x-emby-token"), Some("emby-token-canary"));
    assert_eq!(seen[0].header("accept"), Some("application/json"));
}

#[tokio::test]
async fn emby_errors_and_idle_are_sb_gos() {
    let fake = Fake::start().unwrap();
    fake.script("/a/emby/Sessions", Reply::json(200, "[]"));
    fake.script("/b/emby/Sessions", Reply::new(500, "down"));
    fake.script("/c/emby/Sessions", Reply::json(200, "{}"));
    let shared = shared(&[]);
    let ask = |url: String| {
        let shared = Arc::clone(&shared);
        async move {
            let one = section(vec![with_token("Emby", &url, "t")]);
            emby(Some(&one), &shared, &Paint::plain()).await.text
        }
    };
    assert_eq!(ask(format!("{}/a", fake.url())).await, "No active streams");
    assert_eq!(
        ask(format!("{}/b", fake.url())).await,
        "Error: emby API returned status code 500"
    );
    let text = ask(format!("{}/c", fake.url())).await;
    assert!(
        text.starts_with("Error: failed to parse Emby response: "),
        "{text}"
    );
    assert!(
        ask(refused())
            .await
            .starts_with("Error: failed to connect to Emby: ")
    );
    assert!(
        ask("::".into())
            .await
            .starts_with("Error: failed to create request: ")
    );
}
