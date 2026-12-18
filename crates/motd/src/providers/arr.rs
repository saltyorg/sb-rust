//! Download Queues (sb-go's `motd/queue.go`, through golift.io/starr's
//! `GetQueue(0, 100)`): Sonarr and Radarr `GET <url>/api/v3/queue`,
//! Lidarr and Readarr `/api/v1/queue`, with `X-Api-Key`, 100 records a
//! page until every record is in, each instance a line with its name
//! (always, unlike the other sections) and its records counted by status.
//!
//! The pages are 1, 2, 3 … of 100 until the total is reached or a page
//! comes back empty. starr shrinks the last page's size to what is left
//! (`AdjustPerPage`), which with page numbers fixed by the first size asks
//! for records it already has; sb keeps the size, so each record counts
//! once. The parameters are starr's: `page`, `pageSize`,
//! `sortDirection=ascending`, `sortKey=timeleft` and the app's
//! `includeUnknown…Items=true`, written in Go's sorted order.

use std::sync::Arc;

use serde::Deserialize;

use super::{Answer, DEFAULT_TIMEOUT, Shared, Summary, secret_header};
use crate::config::{App, AppSection, Instance};
use crate::text::first_line;
use crate::{Out, Paint};

/// One page's size, sb-go's.
const PAGE: usize = 100;

/// At most this many pages are asked for (100,000 records): a server that
/// keeps answering full pages can't hold the section.
const MAX_PAGES: usize = 1000;

/// At most this many of a queue's later pages are asked at once (a
/// window: the next is asked as the oldest is answered): a queue of
/// 1,000 records has nine later pages, four at a time, and an app sees no
/// more than this many requests of one motd at a time.
const IN_FLIGHT: usize = 4;

/// An Arr app as its queue is asked for.
#[derive(Clone, Copy, Debug)]
struct Arr {
    app: App,
    key: &'static str,
    name: &'static str,
    version: &'static str,
    unknown: &'static str,
}

/// The four apps, in sb-go's order.
const ARRS: [Arr; 4] = [
    Arr {
        app: App::Sonarr,
        key: "sonarr",
        name: "Sonarr",
        version: "v3",
        unknown: "includeUnknownSeriesItems",
    },
    Arr {
        app: App::Radarr,
        key: "radarr",
        name: "Radarr",
        version: "v3",
        unknown: "includeUnknownMovieItems",
    },
    Arr {
        app: App::Lidarr,
        key: "lidarr",
        name: "Lidarr",
        version: "v1",
        unknown: "includeUnknownArtistItems",
    },
    Arr {
        app: App::Readarr,
        key: "readarr",
        name: "Readarr",
        version: "v1",
        unknown: "includeUnknownAuthorItems",
    },
];

/// Download Queues' value: every app's instances, asked at once, listed
/// together by name.
pub async fn queues(
    apps: &std::collections::BTreeMap<App, AppSection>,
    shared: &Arc<Shared>,
    paint: &Paint,
) -> Out {
    let asks = ARRS.map(|arr| {
        let paint = paint.clone();
        async move {
            super::ask_each(
                arr.key,
                apps.get(&arr.app),
                arr.name,
                shared,
                super::has_apikey,
                move |shared, instance| {
                    let paint = paint.clone();
                    async move { ask(&shared, &instance, arr, &paint).await }
                },
            )
            .await
        }
    });
    let [a, b, c, d] = asks;
    let (a, b, c, d) = tokio::join!(a, b, c, d);
    // sb-go names every queue line by `providerInstanceName`: trimmed, or
    // the app's name.
    let answers: Vec<(String, Answer)> = ARRS
        .into_iter()
        .zip([a, b, c, d])
        .flat_map(|(arr, answers)| {
            answers.into_iter().map(move |(name, answer)| {
                let trimmed = name.trim();
                let name = if trimmed.is_empty() {
                    arr.name
                } else {
                    trimmed
                };
                (name.to_string(), answer)
            })
        })
        .collect();
    super::named_listing(answers, paint)
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Page {
    total_records: Option<i64>,
    records: Option<Vec<Record>>,
}

#[derive(Debug, Default, Deserialize)]
struct Record {
    status: Option<String>,
}

async fn ask(shared: &Shared, instance: &Instance, arr: Arr, paint: &Paint) -> Answer {
    fetch(shared, instance, arr)
        .await
        .map(|queue| Summary {
            text: summary(&queue, shared, paint),
            value: value(&queue, arr, shared),
        })
        .map_err(|err| shared.error_text(&err))
}

/// A queue, counted as its pages came: how many records, and how many
/// of each status (by the app's own text).
#[derive(Debug, Default, PartialEq, Eq)]
struct Queue {
    records: usize,
    statuses: std::collections::BTreeMap<String, usize>,
}

/// `<url>/api/<version>/queue` with page `page`'s parameters.
fn page_url(base: &str, arr: Arr, page: usize) -> Result<reqwest::Url, String> {
    let url = format!("{}/api/{}/queue", base.trim_end_matches('/'), arr.version);
    let mut url = reqwest::Url::parse(&url).map_err(|err| format!("invalid URL: {err}"))?;
    let page = page.to_string();
    let size = PAGE.to_string();
    let mut pairs = [
        (arr.unknown, "true"),
        ("page", page.as_str()),
        ("pageSize", size.as_str()),
        ("sortDirection", "ascending"),
        ("sortKey", "timeleft"),
    ];
    pairs.sort_unstable();
    url.query_pairs_mut().extend_pairs(pairs);
    Ok(url)
}

/// The queue counted page by page, at most [`PAGE`] records taken from
/// each (a page of more is the app's mistake, and counting only a page's
/// worth keeps [`MAX_PAGES`] a bound on what is counted), or starr's text
/// for the first failure.
///
/// Page 1 is asked alone. After a full page, every page its total says
/// is left is asked, [`IN_FLIGHT`] at a time, and the answers are counted
/// in page order (`StreamExt::buffered`,
/// <https://docs.rs/futures-util/0.3.34/futures_util/stream/trait.StreamExt.html#method.buffered>),
/// so the requests, the counts and the failure named are those of asking
/// one page after another while the queue holds still: one round trip
/// for each 100 records cost a large queue a second or more with motd's
/// https instances (performance research, round 2, item 4). After a
/// short page the next is asked alone, as before. Counting stops at the
/// first page that ends the queue (the total reached, or an empty page),
/// and the pages still being asked are dropped.
async fn fetch(shared: &Shared, instance: &Instance, arr: Arr) -> Result<Queue, String> {
    let key = secret_header(instance.apikey.as_deref().unwrap_or_default())?;
    count_pages(|page| get_page(shared, instance, arr, &key, page)).await
}

/// [`fetch`]'s paging and counting over `ask`, which gives page `n`.
async fn count_pages<F, Fut>(mut ask: F) -> Result<Queue, String>
where
    F: FnMut(usize) -> Fut,
    Fut: Future<Output = Result<Page, String>>,
{
    use futures_util::StreamExt as _;
    let mut queue = Queue::default();
    let mut next = 1;
    let mut last = 1;
    while next <= MAX_PAGES {
        let mut pages = futures_util::stream::iter(next..=last)
            .map(&mut ask)
            .buffered(IN_FLIGHT);
        while let Some(page) = pages.next().await {
            let page = page?;
            let records = page.records.unwrap_or_default();
            let got = records.len();
            for record in records.into_iter().take(PAGE) {
                queue.records += 1;
                *queue
                    .statuses
                    .entry(record.status.unwrap_or_default())
                    .or_default() += 1;
            }
            let total = usize::try_from(page.total_records.unwrap_or(0)).unwrap_or(0);
            if queue.records >= total || got == 0 {
                return Ok(queue);
            }
            next += 1;
            // The next batch's last page (the running one's range is
            // fixed): every page the latest total says is left, after a
            // full page; one, after a short one.
            last = if got >= PAGE {
                total.div_ceil(PAGE).min(MAX_PAGES).max(next)
            } else {
                next
            };
        }
    }
    Ok(queue)
}

/// Page `page` of the queue, decoded, or starr's text for its failure.
async fn get_page(
    shared: &Shared,
    instance: &Instance,
    arr: Arr,
    key: &reqwest::header::HeaderValue,
    page: usize,
) -> Result<Page, String> {
    let failed = |why: String| format!("api.Get({}/queue): {why}", arr.version);
    let url = page_url(&instance.url, arr, page)?;
    let client = shared.client().await?;
    let response = client
        .get(url)
        .header("X-Api-Key", key.clone())
        .header("Accept", "application/json")
        .timeout(shared.timeout(instance, DEFAULT_TIMEOUT))
        .send()
        .await
        .map_err(|err| failed(sb_config::http::error_chain(&err.without_url())))?;
    let status = response.status();
    let body = sb_config::http::body(response).await.map_err(failed)?;
    if !status.is_success() {
        return Err(failed(invalid_status(status.as_u16(), &body)));
    }
    serde_json::from_slice(&body)
        .map_err(|err| failed(format!("decoding Starr JSON response body: {err}")))
}

/// starr's `ReqError` text (`parseNon200`): `invalid status code, N >=
/// 300` (or `< 200`), then the answer's `message`; or its
/// `propertyName: errorMessage`, alone or the first of a list; or its
/// body's first 400 bytes.
fn invalid_status(code: u16, body: &[u8]) -> String {
    #[derive(Deserialize)]
    struct Message {
        message: Option<String>,
    }
    #[derive(Deserialize)]
    struct Property {
        #[serde(rename = "errorMessage")]
        message: Option<String>,
        #[serde(rename = "propertyName")]
        name: Option<String>,
    }
    let base = if code >= 300 {
        format!("invalid status code, {code} >= 300")
    } else {
        format!("invalid status code, {code} < 200")
    };
    if let Ok(Message {
        message: Some(message),
    }) = serde_json::from_slice::<Message>(body)
        && !message.is_empty()
    {
        return format!("{base}, {message}");
    }
    let property = serde_json::from_slice::<Property>(body).ok().or_else(|| {
        serde_json::from_slice::<Vec<Property>>(body)
            .ok()
            .and_then(|list| list.into_iter().next())
    });
    if let Some(Property {
        message: Some(message),
        name,
    }) = property
        && !message.is_empty()
    {
        return match name.filter(|name| !name.is_empty()) {
            Some(name) => format!("{base}, {name}: {message}"),
            None => format!("{base}, {message}"),
        };
    }
    let text = String::from_utf8_lossy(&body[..body.len().min(400)]).into_owned();
    if text.is_empty() {
        base
    } else {
        format!("{base}, {text}")
    }
}

/// The most statuses a line names; the rest are left out (`…`), and the
/// whole line is cut to sb-config's limit for remote text. Real queues
/// have a handful.
const MAX_STATUSES: usize = 20;

/// The `--json` value (motd spec, `--json`): `{app, items, statuses}`,
/// each status the app's text made safe as the line's, with its count;
/// statuses that read the same once made safe add up.
fn value(queue: &Queue, arr: Arr, shared: &Shared) -> serde_json::Value {
    let mut counts: std::collections::BTreeMap<String, usize> = std::collections::BTreeMap::new();
    for (status, n) in &queue.statuses {
        *counts
            .entry(shared.remote(&first_line(status.as_bytes())))
            .or_default() += n;
    }
    // `counts` is a `BTreeMap` keyed by the safe text, so the JSON object's
    // keys are already in sorted order (motd spec, `--json`).
    let statuses: serde_json::Map<String, serde_json::Value> = counts
        .into_iter()
        .map(|(status, n)| (status, n.into()))
        .collect();
    serde_json::json!({ "app": arr.key, "items": queue.records, "statuses": statuses })
}

/// sb-go's `formatDetailedQueueOutput` line: `N item(s) in queue`, then
/// each status's count, statuses sorted, lowercased and read with their
/// count ([`counted`]); counts in the value colour. The statuses are the
/// app's text: one line safe to draw, credentials hidden. The line is cut
/// to sb-config's limit before the counts are painted
/// (`text::capped_painted`).
fn summary(queue: &Queue, shared: &Shared, paint: &Paint) -> String {
    let noun = if queue.records == 1 { "item" } else { "items" };
    let records = queue.records.to_string();
    let head = format!(" {noun} in queue");
    let statuses: Vec<(String, String)> = queue
        .statuses
        .iter()
        .take(MAX_STATUSES)
        .map(|(status, n)| {
            // Lowercased after the credentials are hidden (a credential
            // lowercased wouldn't match), the mark kept as it is.
            let shown = shared
                .remote(&first_line(status.as_bytes()))
                .to_lowercase()
                .replace(
                    &sb_config::secret::REDACTED.to_lowercase(),
                    sb_config::secret::REDACTED,
                );
            (n.to_string(), format!(" {}", counted(&shown, *n)))
        })
        .collect();
    let mut parts: Vec<(&str, bool)> = vec![(&records, true), (&head, false)];
    for (count, status) in &statuses {
        parts.extend([
            (", ", false),
            (count.as_str(), true),
            (status.as_str(), false),
        ]);
    }
    if queue.statuses.len() > MAX_STATUSES {
        parts.push((", …", false));
    }
    crate::text::capped_painted(&parts, |text| paint.value(text))
}

/// A status as it reads after its count (the maintainer, 2026-11-17;
/// Difference 32): a status that is a noun or a state reads oddly there
/// (`7 warning`), so `warning` and `downloadClientUnavailable` (Sonarr's
/// and Radarr's `QueueStatus`) read `with a warning` or `with warnings`
/// and `with the download client unavailable`, and `error` (not in
/// `QueueStatus`; kept, as the maintainer named it, for an app that
/// sends it: Lidarr's and Readarr's `status` is a free string in their
/// `OpenAPI` documents) reads `with an error` or `with errors`. The rest of
/// `QueueStatus` (`unknown`, `queued`, `paused`, `downloading`,
/// `completed`, `failed`, `delay`, `fallback`: the maintainer kept
/// `delay` as named, and a `fallback` item is the fallback) and any
/// status sb doesn't know stay as the app names them, lowercased.
fn counted(status: &str, count: usize) -> String {
    match (status, count) {
        ("warning", 1) => "with a warning".to_string(),
        ("warning", _) => "with warnings".to_string(),
        ("error", 1) => "with an error".to_string(),
        ("error", _) => "with errors".to_string(),
        ("downloadclientunavailable", _) => "with the download client unavailable".to_string(),
        _ => status.to_string(),
    }
}

#[cfg(test)]
mod tests;
