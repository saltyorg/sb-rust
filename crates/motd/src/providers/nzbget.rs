//! `NZBGet` (sb-go's `motd/nzbget.go`): JSON-RPC `status`, then
//! `listgroups`, each a `POST <url>/jsonrpc` with Basic auth (reqwest's
//! `basic_auth`,
//! <https://docs.rs/reqwest/0.13.5/reqwest/struct.RequestBuilder.html#method.basic_auth>),
//! the base's own user name and password dropped as sb-go drops them.

use std::sync::Arc;

use serde::Deserialize;
use serde::de::DeserializeOwned;

use super::{Answer, DEFAULT_TIMEOUT, Shared, Summary, Texts, bytes, send};
use crate::config::{AppSection, Instance};
use crate::{Out, Paint};

const TEXTS: Texts = Texts {
    app: "NZBGet",
    api: "NZBGet",
    read: "response body",
};

/// `NZBGet`'s section value.
pub async fn nzbget(section: Option<&AppSection>, shared: &Arc<Shared>, paint: &Paint) -> Out {
    let paint_each = paint.clone();
    let answers = super::ask_each(
        "nzbget",
        section,
        "NZBGet",
        shared,
        |instance| {
            !instance.url.is_empty()
                && super::is_set(instance.user.as_ref())
                && super::is_set(instance.password.as_ref())
        },
        move |shared, instance| {
            let paint = paint_each.clone();
            async move { ask(&shared, &instance, &paint).await }
        },
    )
    .await;
    super::listing(answers, paint)
}

#[derive(Debug, Default, Deserialize)]
struct Status {
    result: Option<StatusResult>,
}

#[derive(Debug, Default, Deserialize)]
struct StatusResult {
    #[serde(rename = "ServerPaused")]
    paused: Option<bool>,
    #[serde(rename = "DownloadRate")]
    rate: Option<f64>,
}

#[derive(Debug, Default, Deserialize)]
struct Groups {
    result: Option<Vec<Group>>,
}

/// One queued group. Its sizes are read as numbers of any kind (Go's
/// `int64`, which no fraction of `NZBGet`'s has), so that sizes and the
/// rate are formatted by one `f64` path with no lossy cast.
#[derive(Debug, Default, Deserialize)]
struct Group {
    #[serde(rename = "RemainingSizeMB")]
    remaining_mb: Option<f64>,
    #[serde(rename = "FileSizeMB")]
    size_mb: Option<f64>,
    #[serde(rename = "Status")]
    status: Option<String>,
}

async fn ask(shared: &Shared, instance: &Instance, paint: &Paint) -> Answer {
    fetch(shared, instance)
        .await
        .map(|queue| Summary {
            text: queue.summary(paint),
            value: queue.value(),
        })
        .map_err(|err| shared.error_text(&shared.hide_login(instance, &err)))
}

/// `<base>/jsonrpc` without the base's user name and password.
fn rpc_url(base: &str) -> Result<reqwest::Url, String> {
    let mut url = reqwest::Url::parse(base.trim_end_matches('/'))
        .map_err(|err| format!("invalid URL: {err}"))?;
    // Both fail only for URLs that can't carry them.
    let _ = url.set_username("");
    let _ = url.set_password(None);
    let path = format!("{}/jsonrpc", url.path().trim_end_matches('/'));
    url.set_path(&path);
    Ok(url)
}

/// One JSON-RPC call's answer.
async fn call<T: DeserializeOwned>(
    shared: &Shared,
    instance: &Instance,
    url: &reqwest::Url,
    method: &str,
) -> Result<T, String> {
    let request = serde_json::json!({"method": method, "params": [], "id": 1});
    let user = instance.user.clone().unwrap_or_default();
    let password = instance.password.clone();
    let body = send(
        shared,
        |client| {
            // reqwest's `json` sets `Content-Type: application/json`
            // (<https://docs.rs/reqwest/0.13.5/reqwest/struct.RequestBuilder.html#method.json>).
            client
                .post(url.clone())
                .json(&request)
                .basic_auth(user, password)
        },
        shared.timeout(instance, DEFAULT_TIMEOUT),
        TEXTS,
    )
    .await?;
    // sb-go returns the decoder's own error here, with no prefix.
    serde_json::from_slice(&body).map_err(|err| err.to_string())
}

async fn fetch(shared: &Shared, instance: &Instance) -> Result<Queue, String> {
    let url = rpc_url(&instance.url)?;
    let status: Status = call(shared, instance, &url, "status").await?;
    let groups: Groups = call(shared, instance, &url, "listgroups").await?;
    Ok(Queue::of(status, groups))
}

#[derive(Debug, Default, PartialEq)]
struct Queue {
    paused: bool,
    rate: f64,
    items: usize,
    remaining: f64,
    size: f64,
}

/// One megabyte in bytes, as sb-go converts `NZBGet`'s sizes.
const MEGABYTE: f64 = 1_048_576.0;

impl Queue {
    /// sb-go's counting: the sizes summed in MB, as bytes; paused when
    /// the server is, or when every item is.
    fn of(status: Status, groups: Groups) -> Self {
        let status = status.result.unwrap_or_default();
        let groups = groups.result.unwrap_or_default();
        let paused_items = groups
            .iter()
            .filter(|group| group.status.as_deref() == Some("PAUSED"))
            .count();
        let total = |field: fn(&Group) -> Option<f64>| {
            groups
                .iter()
                .map(|group| field(group).unwrap_or(0.0))
                .sum::<f64>()
                * MEGABYTE
        };
        Queue {
            paused: status.paused.unwrap_or(false)
                || (!groups.is_empty() && paused_items == groups.len()),
            rate: status.rate.unwrap_or(0.0),
            items: groups.len(),
            remaining: total(|group| group.remaining_mb),
            size: total(|group| group.size_mb),
        }
    }

    /// sb-go's `formatNzbgetSummary`.
    fn summary(&self, paint: &Paint) -> String {
        let speed = format!("{}/s", bytes(self.rate));
        super::queue(
            paint,
            i64::try_from(self.items).unwrap_or(i64::MAX),
            &bytes(self.remaining),
            &bytes(self.size),
            (!self.paused).then_some(speed.as_str()),
        )
    }

    /// The `--json` value (motd spec, `--json`).
    fn value(&self) -> serde_json::Value {
        let speed = format!("{}/s", bytes(self.rate));
        super::queue_value(
            i64::try_from(self.items).unwrap_or(i64::MAX),
            &bytes(self.remaining),
            &bytes(self.size),
            (!self.paused).then_some(speed.as_str()),
        )
    }
}

#[cfg(test)]
mod tests;
