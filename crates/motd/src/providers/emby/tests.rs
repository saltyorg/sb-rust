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

/// The item is skipped whatever it holds; one that isn't an object fails
/// the answer, in serde's words for a mapping.
#[test]
fn an_item_is_an_object_or_null() {
    let read = |item: &str| {
        serde_json::from_str::<Vec<Session>>(&format!(r#"[{{"NowPlayingItem":{item}}}]"#))
            .map(|sessions| sessions[0].now_playing.is_some())
            .map_err(|err| err.to_string())
    };
    assert_eq!(read("null"), Ok(false));
    for item in [
        "{}",
        r#"{"Id":"1","MediaStreams":[{"Codec":"h264"},[1,null]],"Nested":{"a":{"b":2.5}}}"#,
    ] {
        assert_eq!(read(item), Ok(true), "{item}");
    }
    for (item, error) in [
        (r#""x""#, r#"invalid type: string "x", expected a map"#),
        ("[]", "invalid type: sequence, expected a map"),
        ("7", "invalid type: integer `7`, expected a map"),
        ("2.5", "invalid type: floating point `2.5`, expected a map"),
        ("true", "invalid type: boolean `true`, expected a map"),
    ] {
        let found = read(item).expect_err(item);
        assert!(found.starts_with(error), "{item}: {found}");
    }
    let cut = read(r#"{"a":[}"#).expect_err("broken JSON");
    assert!(cut.starts_with("expected value"), "{cut}");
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
