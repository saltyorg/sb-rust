use sb_config::testing::{Answer as Reply, Fake};

use super::*;
use crate::providers::tests::{refused, section, shared, with_token};

#[tokio::test]
async fn jellyfin_asks_its_sessions_with_mediabrowser_auth() {
    let fake = Fake::start().unwrap();
    fake.script(
        "/Sessions",
        Reply::json(
            200,
            r#"[{"Id":"s1","Client":"Web","Capabilities":{"PlayableMediaTypes":["Video"]},"NowPlayingItem":{"Name":"Movie"}},
                    {"NowPlayingItem":{},"TranscodingInfo":{"IsVideoDirect":false,"IsAudioDirect":true,"VideoCodec":"h264"}},
                    {"NowPlayingItem":{},"TranscodingInfo":{"IsVideoDirect":true,"IsAudioDirect":false}},
                    {"NowPlayingItem":{},"TranscodingInfo":{"IsVideoDirect":true,"IsAudioDirect":true}},
                    {"NowPlayingItem":{},"TranscodingInfo":{}},
                    {"NowPlayingItem":null},
                    {"NowPlayingItem":{},"TranscodingInfo":null},
                    {"Id":"idle"}]"#,
        ),
    );
    let one = section(vec![with_token("Jellyfin", fake.url(), "jf-token-canary")]);
    let out = jellyfin(Some(&one), &shared(&[]), &Paint::plain()).await;
    let text = out.text.clone();
    // `--json` (motd spec): the same answer, typed.
    assert_eq!(
        crate::providers::tests::instances(&out),
        r#"[{"name":"Jellyfin","value":{"active":7,"direct_play":2,"remux":1,"direct_stream":1,"transcode":3}}]"#
    );
    assert_eq!(
        text,
        "7 active streams (2 direct play, 1 remux, 1 direct stream, 3 transcode)"
    );
    let seen = fake.seen();
    assert_eq!(seen[0].target, "/Sessions");
    assert_eq!(
        seen[0].header("authorization"),
        Some(r#"MediaBrowser Token="jf-token-canary""#)
    );
}

#[tokio::test]
async fn jellyfin_errors_are_jellyfin_gos() {
    let fake = Fake::start().unwrap();
    fake.script("/a/Sessions", Reply::new(401, ""));
    fake.script("/b/Sessions", Reply::json(200, "[]"));
    fake.script("/c/Sessions", Reply::json(200, "[1]"));
    let shared = shared(&[]);
    let ask = |url: String| {
        let shared = Arc::clone(&shared);
        async move {
            let one = section(vec![with_token("Jellyfin", &url, "t")]);
            jellyfin(Some(&one), &shared, &Paint::plain()).await.text
        }
    };
    assert_eq!(
        ask(format!("{}/a/", fake.url())).await,
        "Error: failed to get sessions: 401 Unauthorized"
    );
    assert_eq!(ask(format!("{}/b", fake.url())).await, "No active streams");
    assert!(
        ask(format!("{}/c", fake.url()))
            .await
            .starts_with("Error: failed to get sessions: invalid type")
    );
    assert!(
        ask(refused())
            .await
            .starts_with("Error: failed to get sessions: ")
    );
    assert!(
        ask("x".into())
            .await
            .starts_with("Error: failed to get sessions: ")
    );
}
