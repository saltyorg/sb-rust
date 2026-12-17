//! Jellyfin (sb-go's `motd/jellyfin.go`, through jellyfin-go's
//! `SessionAPI.GetSessions`): `GET <url>/Sessions` with `Authorization:
//! MediaBrowser Token="…"`, the sessions with an item counted by their
//! transcoding info. jellyfin-go's errors read `<code> <reason>` for a
//! status other than 2xx (its generated client's `GenericOpenAPIError`),
//! after sb-go's `failed to get sessions: `.

use std::fmt;
use std::sync::Arc;

use serde::de::{IgnoredAny, MapAccess, Visitor};
use serde::{Deserialize, Deserializer};

use super::{Answer, DEFAULT_TIMEOUT, Shared, Summary, streams};
use crate::config::{AppSection, Instance};
use crate::{Out, Paint};

/// Jellyfin's section value.
pub async fn jellyfin(section: Option<&AppSection>, shared: &Arc<Shared>, paint: &Paint) -> Out {
    let paint_each = paint.clone();
    let answers = super::ask_each(
        "jellyfin",
        section,
        "Jellyfin",
        shared,
        super::has_token,
        move |shared, instance| {
            let paint = paint_each.clone();
            async move { ask(&shared, &instance, &paint).await }
        },
    )
    .await;
    super::listing(answers, paint)
}

/// One session, as jellyfin-go reads it: a field is there when the JSON
/// names it, even as `null` (its `Nullable*` types set `isSet` in
/// `UnmarshalJSON`, and `HasNowPlayingItem`/`HasTranscodingInfo` ask
/// `IsSet`). Custom serde `Visitor` skips every other field via
/// `IgnoredAny` without allocating a `serde_json::Value` tree
/// (<https://docs.rs/serde/1.0.230/serde/de/trait.Visitor.html#method.visit_map>).
#[derive(Debug, Default)]
struct Session {
    now_playing: bool,
    transcoding: Option<TranscodingInfo>,
}

#[derive(Debug, Default, Deserialize)]
struct TranscodingInfo {
    #[serde(rename = "IsVideoDirect")]
    video_direct: Option<bool>,
    #[serde(rename = "IsAudioDirect")]
    audio_direct: Option<bool>,
}

#[derive(Deserialize)]
enum SessionField {
    NowPlayingItem,
    TranscodingInfo,
    #[serde(other)]
    Other,
}

impl<'de> Deserialize<'de> for Session {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct SessionVisitor;
        impl<'de> Visitor<'de> for SessionVisitor {
            type Value = Session;
            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("a Jellyfin session object")
            }
            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
                let mut session = Session::default();
                while let Some(key) = map.next_key::<SessionField>()? {
                    match key {
                        SessionField::NowPlayingItem => {
                            let _: IgnoredAny = map.next_value()?;
                            session.now_playing = true;
                        }
                        SessionField::TranscodingInfo => {
                            let info: Option<TranscodingInfo> = map.next_value()?;
                            session.transcoding = Some(info.unwrap_or_default());
                        }
                        SessionField::Other => {
                            let _: IgnoredAny = map.next_value()?;
                        }
                    }
                }
                Ok(session)
            }
        }
        deserializer.deserialize_map(SessionVisitor)
    }
}

async fn ask(shared: &Shared, instance: &Instance, paint: &Paint) -> Answer {
    fetch(shared, instance)
        .await
        .map(|counts| Summary {
            text: counts.summary(paint),
            value: counts.value(),
        })
        .map_err(|err| shared.error_text(&format!("failed to get sessions: {err}")))
}

async fn fetch(shared: &Shared, instance: &Instance) -> Result<Counts, String> {
    let url = format!("{}/Sessions", instance.url.trim_end_matches('/'));
    let url = reqwest::Url::parse(&url).map_err(|err| err.to_string())?;
    let token = instance.token.as_deref().unwrap_or_default();
    let authorization = super::secret_header(&format!("MediaBrowser Token=\"{token}\""))?;
    let client = shared.client().await?;
    let response = client
        .get(url)
        .header("Accept", "application/json")
        .header("Authorization", authorization)
        .timeout(shared.timeout(instance, DEFAULT_TIMEOUT))
        .send()
        .await
        .map_err(|err| sb_config::http::error_chain(&err.without_url()))?;
    let status = response.status();
    if !status.is_success() {
        return Err(status.to_string());
    }
    let body = sb_config::http::body(response).await?;
    let sessions: Vec<Session> = serde_json::from_slice(&body).map_err(|err| err.to_string())?;
    Ok(Counts::of(sessions))
}

#[derive(Debug, Default, PartialEq, Eq)]
struct Counts {
    active: usize,
    direct_play: usize,
    remux: usize,
    direct_stream: usize,
    transcode: usize,
}

impl Counts {
    /// sb-go's counting: a session with an item (even `null`) is active;
    /// without transcoding info it is direct play; with it (even `null`),
    /// video not direct is a transcode, audio not direct a direct stream,
    /// and both direct a remux.
    fn of(sessions: Vec<Session>) -> Self {
        let mut counts = Counts::default();
        for session in sessions {
            if !session.now_playing {
                continue;
            }
            counts.active += 1;
            match session.transcoding {
                None => counts.direct_play += 1,
                Some(info) if !info.video_direct.unwrap_or(false) => counts.transcode += 1,
                Some(info) if !info.audio_direct.unwrap_or(false) => counts.direct_stream += 1,
                Some(_) => counts.remux += 1,
            }
        }
        counts
    }

    fn summary(&self, paint: &Paint) -> String {
        if self.active == 0 {
            return "No active streams".to_string();
        }
        streams(paint, self.active, &self.kinds())
    }

    /// The kinds the line counts, in its order.
    fn kinds(&self) -> [(usize, &'static str); 4] {
        [
            (self.direct_play, "direct play"),
            (self.remux, "remux"),
            (self.direct_stream, "direct stream"),
            (self.transcode, "transcode"),
        ]
    }

    /// The `--json` value (motd spec, `--json`).
    fn value(&self) -> serde_json::Value {
        super::streams_value(self.active, &self.kinds())
    }
}

#[cfg(test)]
mod tests {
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
}
