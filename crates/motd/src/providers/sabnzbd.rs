//! `SABnzbd` (sb-go's `motd/sabnzbd.go`): `GET <url>/api?mode=queue&
//! output=json&apikey=…`, the one API here that takes its key in the
//! query (motd spec, "Secrets"); the queue's status, speed, sizes and
//! item count, its texts `SABnzbd`'s own.

use std::sync::Arc;

use serde::Deserialize;

use super::{Answer, DEFAULT_TIMEOUT, Shared, Summary, Texts, send};
use crate::config::{AppSection, Instance};
use crate::text::first_line;
use crate::{Out, Paint};

const TEXTS: Texts = Texts {
    app: "SABnzbd",
    api: "SABnzbd",
    read: "response body",
};

/// `SABnzbd`'s section value.
pub async fn sabnzbd(section: Option<&AppSection>, shared: &Arc<Shared>, paint: &Paint) -> Out {
    let paint_each = paint.clone();
    let answers = super::ask_each(
        "sabnzbd",
        section,
        "SABnzbd",
        shared,
        super::has_apikey,
        move |shared, instance| {
            let paint = paint_each.clone();
            async move { ask(&shared, &instance, &paint).await }
        },
    )
    .await;
    super::listing(answers, paint)
}

#[derive(Debug, Default, Deserialize)]
struct Answered {
    queue: Option<Queue>,
}

#[derive(Debug, Default, Deserialize)]
struct Queue {
    status: Option<String>,
    speed: Option<String>,
    size: Option<String>,
    sizeleft: Option<String>,
    noofslots_total: Option<i64>,
}

async fn ask(shared: &Shared, instance: &Instance, paint: &Paint) -> Answer {
    fetch(shared, instance)
        .await
        .map(|queue| {
            let fields = Fields::of(&queue, shared);
            Summary {
                text: fields.summary(paint),
                value: fields.value(),
            }
        })
        .map_err(|err| shared.error_text(&err))
}

/// The API's URL: the base without a trailing `/`, `/api` added to its
/// path, the three parameters set over any the base had (Go's
/// `Query().Set`), and every key written in order, as Go's `Encode`
/// sorts them, through the `url` crate's query serializer
/// (<https://docs.rs/url/2.5.8/url/struct.Url.html#method.query_pairs_mut>).
fn api_url(base: &str, apikey: &str) -> Result<reqwest::Url, String> {
    let mut url = reqwest::Url::parse(base.trim_end_matches('/'))
        .map_err(|err| format!("invalid SABnzbd URL: {err}"))?;
    let path = format!("{}/api", url.path().trim_end_matches('/'));
    url.set_path(&path);
    let set = [("apikey", apikey), ("mode", "queue"), ("output", "json")];
    let mut pairs: Vec<(String, String)> = url
        .query_pairs()
        .filter(|(key, _)| !set.iter().any(|(name, _)| name == key))
        .map(|(key, value)| (key.into_owned(), value.into_owned()))
        .chain(
            set.iter()
                .map(|(key, value)| ((*key).to_string(), (*value).to_string())),
        )
        .collect();
    // Stable: a key's values keep their order, as Go's do.
    pairs.sort_by(|a, b| a.0.cmp(&b.0));
    url.query_pairs_mut().clear().extend_pairs(pairs);
    Ok(url)
}

async fn fetch(shared: &Shared, instance: &Instance) -> Result<Queue, String> {
    let url = api_url(
        &instance.url,
        instance.apikey.as_deref().unwrap_or_default(),
    )?;
    let body = send(
        shared,
        |client| client.get(url),
        shared.timeout(instance, DEFAULT_TIMEOUT),
        TEXTS,
    )
    .await?;
    let answered: Answered = serde_json::from_slice(&body)
        .map_err(|err| format!("failed to parse SABnzbd response: {err}"))?;
    Ok(answered.queue.unwrap_or_default())
}

/// The queue's fields as the line and `--json` show them (sb-go's
/// `formatSabnzbdSummary`): `Paused, …` when the status says so, else
/// the speed with `/s` unless it has a `/`. They are `SABnzbd`'s text,
/// shown as they came: one line safe to draw, credentials hidden, cut to
/// sb-config's limit, before they are painted. Read once, for both.
struct Fields {
    items: i64,
    left: String,
    size: String,
    /// `None` when paused.
    speed: Option<String>,
}

impl Fields {
    fn of(queue: &Queue, shared: &Shared) -> Self {
        let text = |value: &Option<String>| {
            shared.remote(&first_line(value.as_deref().unwrap_or_default().as_bytes()))
        };
        let paused = text(&queue.status).to_lowercase() == "paused";
        let mut speed = text(&queue.speed);
        if !speed.contains('/') {
            speed.push_str("/s");
        }
        Self {
            items: queue.noofslots_total.unwrap_or(0),
            left: text(&queue.sizeleft),
            size: text(&queue.size),
            speed: (!paused).then_some(speed),
        }
    }

    fn summary(&self, paint: &Paint) -> String {
        super::queue(
            paint,
            self.items,
            &self.left,
            &self.size,
            self.speed.as_deref(),
        )
    }

    /// The `--json` value (motd spec, `--json`).
    fn value(&self) -> serde_json::Value {
        super::queue_value(self.items, &self.left, &self.size, self.speed.as_deref())
    }
}

#[cfg(test)]
mod tests;
