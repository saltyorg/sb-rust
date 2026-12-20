//! Emby (sb-go's `motd/emby.go`): `GET <url>/emby/Sessions` with
//! `X-Emby-Token`, the sessions playing and not paused counted by
//! `PlayState.PlayMethod`.

use std::fmt;
use std::sync::Arc;

use serde::de::{IgnoredAny, MapAccess, Visitor};
use serde::{Deserialize, Deserializer};

use super::{Answer, DEFAULT_TIMEOUT, Shared, Summary, Texts, send, streams};
use crate::config::{AppSection, Instance};
use crate::{Out, Paint};

const TEXTS: Texts = Texts {
    app: "Emby",
    api: "emby",
    read: "response body",
};

/// Emby's section value.
pub async fn emby(section: Option<&AppSection>, shared: &Arc<Shared>, paint: &Paint) -> Out {
    let paint_each = paint.clone();
    let answers = super::ask_each(
        "emby",
        section,
        "Emby",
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

/// One session (only the fields counted).
#[derive(Debug, Default, Deserialize)]
struct Session {
    #[serde(rename = "PlayState")]
    play_state: Option<PlayState>,
    /// Go's `map[string]any`: absent or `null` is no item.
    #[serde(rename = "NowPlayingItem")]
    now_playing: Option<Item>,
}

/// A playing item: a mapping, each entry skipped through serde's
/// `IgnoredAny` without allocating it
/// (<https://docs.rs/serde/1.0.230/serde/de/struct.IgnoredAny.html>). Only
/// whether there is one is read. Why not a derived empty struct: it takes
/// a list for an item.
#[derive(Debug)]
struct Item;

impl<'de> Deserialize<'de> for Item {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct ItemVisitor;
        impl<'de> Visitor<'de> for ItemVisitor {
            type Value = Item;
            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                // As serde_json's own `Map` words it.
                f.write_str("a map")
            }
            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Item, A::Error> {
                while map.next_entry::<IgnoredAny, IgnoredAny>()?.is_some() {}
                Ok(Item)
            }
        }
        deserializer.deserialize_map(ItemVisitor)
    }
}

#[derive(Debug, Default, Deserialize)]
struct PlayState {
    #[serde(rename = "PlayMethod")]
    method: Option<String>,
    #[serde(rename = "IsPaused")]
    paused: Option<bool>,
}

async fn ask(shared: &Shared, instance: &Instance, paint: &Paint) -> Answer {
    fetch(shared, instance)
        .await
        .map(|counts| Summary {
            text: counts.summary(paint),
            value: counts.value(),
        })
        .map_err(|err| shared.error_text(&err))
}

async fn fetch(shared: &Shared, instance: &Instance) -> Result<Counts, String> {
    let url = format!("{}/emby/Sessions", instance.url.trim_end_matches('/'));
    let url =
        reqwest::Url::parse(&url).map_err(|err| format!("failed to create request: {err}"))?;
    let token = super::secret_header(instance.token.as_deref().unwrap_or_default())?;
    let body = send(
        shared,
        |client| {
            client
                .get(url)
                .header("Accept", "application/json")
                .header("X-Emby-Token", token)
        },
        shared.timeout(instance, DEFAULT_TIMEOUT),
        TEXTS,
    )
    .await?;
    let sessions: Vec<Session> = serde_json::from_slice(&body)
        .map_err(|err| format!("failed to parse Emby response: {err}"))?;
    Ok(Counts::of(sessions))
}

#[derive(Debug, Default, PartialEq, Eq)]
struct Counts {
    active: usize,
    direct_play: usize,
    direct_stream: usize,
    transcode: usize,
}

impl Counts {
    /// sb-go's counting: a session with an item and not paused is
    /// active, by its play method, case ignored.
    fn of(sessions: Vec<Session>) -> Self {
        let mut counts = Counts::default();
        for session in sessions {
            let state = session.play_state.unwrap_or_default();
            if session.now_playing.is_none() || state.paused.unwrap_or(false) {
                continue;
            }
            counts.active += 1;
            let method = state.method.as_deref().unwrap_or_default();
            if method.eq_ignore_ascii_case("directplay") {
                counts.direct_play += 1;
            } else if method.eq_ignore_ascii_case("directstream") {
                counts.direct_stream += 1;
            } else if method.eq_ignore_ascii_case("transcode") {
                counts.transcode += 1;
            }
        }
        counts
    }

    /// sb-go's `formatStreamSummary`.
    fn summary(&self, paint: &Paint) -> String {
        if self.active == 0 {
            return "No active streams".to_string();
        }
        streams(paint, self.active, &self.kinds())
    }

    /// The kinds the line counts, in its order.
    fn kinds(&self) -> [(usize, &'static str); 3] {
        [
            (self.direct_play, "direct play"),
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
mod tests;
