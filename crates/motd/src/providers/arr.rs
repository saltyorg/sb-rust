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
    let mut statuses: serde_json::Map<String, serde_json::Value> = counts
        .into_iter()
        .map(|(status, n)| (status, n.into()))
        .collect();
    // The app's own texts as keys, sorted as shown (motd spec, `--json`):
    // made safe, they may sort otherwise than the queue's map did
    // (<https://docs.rs/serde_json/1.0.154/serde_json/struct.Map.html#method.sort_keys>).
    statuses.sort_keys();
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
mod tests {
    use std::collections::BTreeMap;

    use sb_config::testing::{Answer as Reply, Fake};

    use super::*;
    use crate::providers::tests::{instance, painted, refused, section, shared};

    /// The statuses are the app's own texts as keys, sorted as shown: a
    /// secret hidden in one may move it (motd spec, `--json`).
    #[test]
    fn the_statuses_are_sorted_as_shown() {
        let queue = Queue {
            records: 3,
            statuses: BTreeMap::from([("Asecret-status".to_owned(), 1), ("B".to_owned(), 2)]),
        };
        let value = value(&queue, ARRS[0], &shared(&["Asecret-status"]));
        let keys: Vec<&String> = value["statuses"].as_object().unwrap().keys().collect();
        assert_eq!(keys, ["B", "[REDACTED]"]);
    }

    /// Statuses that read the same once made safe (here their first line)
    /// add up under that key, so the counts still total the items.
    #[test]
    fn statuses_that_read_the_same_add_up() {
        let queue = Queue {
            records: 6,
            statuses: BTreeMap::from([
                ("queued\na".to_owned(), 2),
                ("queued\nb".to_owned(), 3),
                ("paused".to_owned(), 1),
            ]),
        };
        let value = value(&queue, ARRS[0], &shared(&[]));
        assert_eq!(
            value["statuses"],
            serde_json::json!({"paused": 1, "queued": 5})
        );
    }

    /// Every escape in `text` a whole SGR sequence (`ESC [`, digits and
    /// `;`, then `m`), with the last one a reset when there is any.
    fn whole_sgr(text: &str) -> bool {
        let mut last = None;
        for (at, _) in text.match_indices('\x1b') {
            let rest = &text[at..];
            let Some(body) = rest.strip_prefix("\x1b[") else {
                return false;
            };
            let end = body
                .find(|c: char| !(c.is_ascii_digit() || c == ';'))
                .unwrap_or(body.len());
            if !body[end..].starts_with('m') {
                return false;
            }
            last = Some(&body[..end]);
        }
        last.is_none_or(|params| params.is_empty() || params == "0")
    }

    /// A line past sb-config's limit for remote text is cut by what it
    /// shows, the colour added after the cut: the same text as without
    /// colour, and no escape cut in two or left open, wherever the cut
    /// falls (here on the text, on a count, and between a count and its
    /// status).
    #[test]
    fn a_long_line_is_cut_by_its_text_not_its_colour() {
        let limit = sb_config::http::MAX_TEXT;
        // "11 items in queue, " is 19 characters, then "1 " and the
        // first status, then ", 10 " and the second: the cut falls in the
        // second status, in its count, before its count, in the ", ", right
        // after the first status and in it.
        let cuts = [30, 24, 23, 22, 21, 19];
        for first in cuts.map(|back| limit - back) {
            let queue = Queue {
                records: 11,
                statuses: BTreeMap::from([("a".repeat(first), 1), ("b".repeat(limit), 10)]),
            };
            let plain = summary(&queue, &shared(&[]), &Paint::plain());
            assert_eq!(plain.chars().count(), limit + 1, "{first}");
            assert!(plain.ends_with('…'));
            let colour = summary(&queue, &shared(&[]), &painted());
            assert!(colour.contains('\x1b'), "{first}: painted");
            assert!(whole_sgr(&colour), "{first}: {colour:?}");
            assert_eq!(crate::text::first_line(colour.as_bytes()), plain, "{first}");
        }
    }

    /// A line names 20 statuses at most, and `…` only when there are
    /// more.
    #[test]
    fn a_line_names_twenty_statuses_then_an_ellipsis() {
        let queue = |n: usize| Queue {
            records: n,
            statuses: (0..n).map(|k| (format!("s{k:02}"), 1)).collect(),
        };
        let twenty = summary(&queue(20), &shared(&[]), &Paint::plain());
        assert!(twenty.ends_with(", 1 s19"), "{twenty}");
        let more = summary(&queue(21), &shared(&[]), &Paint::plain());
        assert!(more.ends_with(", 1 s19, …"), "{more}");
    }

    fn with_key(name: &str, url: &str, key: &str) -> Instance {
        Instance {
            apikey: Some(key.to_string()),
            ..instance(name, url)
        }
    }

    fn page(total: usize, statuses: &[&str]) -> Reply {
        let records: Vec<String> = statuses
            .iter()
            .map(|status| format!(r#"{{"status":"{status}","title":"x"}}"#))
            .collect();
        Reply::json(
            200,
            format!(
                r#"{{"page":1,"pageSize":100,"totalRecords":{total},"records":[{}]}}"#,
                records.join(",")
            ),
        )
    }

    /// Each app's path, version and parameters; pages of 100 until the
    /// total is in, each record once; every line named, sorted by name.
    #[tokio::test]
    async fn the_queues_are_paged_and_named() {
        let fake = Fake::start().unwrap();
        let downloading: Vec<&str> = vec!["downloading"; 100];
        fake.script("/sonarr/api/v3/queue", page(150, &downloading));
        let mut rest = vec!["completed"; 49];
        rest.push("Warning");
        fake.script("/sonarr/api/v3/queue", page(150, &rest));
        fake.script("/radarr/api/v3/queue", page(0, &[]));
        fake.script("/lidarr/api/v1/queue", page(1, &["queued"]));
        fake.script(
            "/readarr/api/v1/queue",
            Reply::new(401, r#"{"message":"Unauthorized"}"#),
        );
        let base = fake.url();
        let mut apps = BTreeMap::new();
        apps.insert(
            App::Sonarr,
            section(vec![with_key(
                "Sonarr",
                &format!("{base}/sonarr/"),
                "sonarr-key-canary",
            )]),
        );
        apps.insert(
            App::Radarr,
            section(vec![with_key("", &format!("{base}/radarr"), "k")]),
        );
        apps.insert(
            App::Lidarr,
            section(vec![with_key("Lidarr", &format!("{base}/lidarr"), "k")]),
        );
        apps.insert(
            App::Readarr,
            section(vec![with_key("Books", &format!("{base}/readarr"), "k")]),
        );
        let out = queues(&apps, &shared(&[]), &Paint::plain()).await;
        let text = out.text.clone();
        // `--json` (motd spec): the same answer, typed.
        assert_eq!(
            crate::providers::tests::instances(&out),
            r#"[{"name":"Books","error":"Error: api.Get(v1/queue): invalid status code, 401 >= 300, Unauthorized"},{"name":"Lidarr","value":{"app":"lidarr","items":1,"statuses":{"queued":1}}},{"name":"Radarr","value":{"app":"radarr","items":0,"statuses":{}}},{"name":"Sonarr","value":{"app":"sonarr","items":150,"statuses":{"Warning":1,"completed":49,"downloading":100}}}]"#
        );
        assert_eq!(
            text,
            "Books:  Error: api.Get(v1/queue): invalid status code, 401 >= 300, Unauthorized\n\
             Lidarr: 1 item in queue, 1 queued\n\
             Radarr: 0 items in queue\n\
             Sonarr: 150 items in queue, 1 with a warning, 49 completed, 100 downloading"
        );
        let seen = fake.seen();
        let sonarr: Vec<&str> = seen
            .iter()
            .filter(|s| s.target.starts_with("/sonarr"))
            .map(|s| s.target.as_str())
            .collect();
        assert_eq!(
            sonarr,
            [
                "/sonarr/api/v3/queue?includeUnknownSeriesItems=true&page=1&pageSize=100&sortDirection=ascending&sortKey=timeleft",
                "/sonarr/api/v3/queue?includeUnknownSeriesItems=true&page=2&pageSize=100&sortDirection=ascending&sortKey=timeleft",
            ]
        );
        let first = seen
            .iter()
            .find(|s| s.target.starts_with("/sonarr"))
            .unwrap();
        assert_eq!(first.header("x-api-key"), Some("sonarr-key-canary"));
        assert!(!first.target.contains("canary"));
        for (prefix, unknown) in [
            (
                "/radarr/api/v3/queue?includeUnknownMovieItems=true&page=1",
                "",
            ),
            (
                "/lidarr/api/v1/queue?includeUnknownArtistItems=true&page=1",
                "",
            ),
            (
                "/readarr/api/v1/queue?includeUnknownAuthorItems=true&page=1",
                "",
            ),
        ] {
            assert!(
                seen.iter().any(|s| s.target.starts_with(prefix)),
                "{prefix}{unknown}"
            );
        }
    }

    /// After a full first page, the pages its total says are left are
    /// asked at once (performance research, round 2, item 4): each answer
    /// is held until all three were asked, each page asked once.
    #[tokio::test]
    async fn the_later_pages_are_asked_at_once() {
        let fake = Fake::start().unwrap();
        let full = vec!["downloading"; 100];
        fake.script("/api/v3/queue", page(400, &full));
        fake.script("/api/v3/queue", page(400, &full).held());
        let mut apps = BTreeMap::new();
        apps.insert(
            App::Sonarr,
            section(vec![with_key("Sonarr", fake.url(), "k")]),
        );
        let shared = shared(&[]);
        let paint = Paint::plain();
        let asked = async {
            for _ in 0..500 {
                if fake.seen().len() >= 4 {
                    break;
                }
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            }
            let asked = fake.seen().len();
            fake.release();
            asked
        };
        let (out, asked) = tokio::join!(queues(&apps, &shared, &paint), asked);
        assert_eq!(asked, 4);
        assert_eq!(out.text, "Sonarr: 400 items in queue, 400 downloading");
        let mut pages: Vec<String> = fake
            .seen()
            .iter()
            .map(|seen| {
                let query = seen.target.split_once('?').map_or("", |(_, query)| query);
                query
                    .split('&')
                    .find(|pair| pair.starts_with("page="))
                    .unwrap_or_default()
                    .to_string()
            })
            .collect();
        pages.sort();
        assert_eq!(pages, ["page=1", "page=2", "page=3", "page=4"]);
    }

    /// A page of `total`'s queue, full.
    fn full(total: i64) -> Page {
        Page {
            total_records: Some(total),
            records: Some(
                (0..PAGE)
                    .map(|_| Record {
                        status: Some("downloading".to_string()),
                    })
                    .collect(),
            ),
        }
    }

    /// The later pages' answers are counted in page order, however soon
    /// each comes: page 2's late failure is the one named, not page 3's
    /// early one; and page 2 ending the queue, late, keeps page 3's early
    /// failure out of it.
    #[tokio::test(start_paused = true)]
    async fn the_pages_count_in_page_order() {
        let late = || tokio::time::sleep(std::time::Duration::from_millis(100));
        let failed = count_pages(|page| async move {
            match page {
                2 => {
                    late().await;
                    Err("page 2 failed".to_string())
                }
                3 => Err("page 3 failed".to_string()),
                _ => Ok(full(400)),
            }
        })
        .await;
        assert_eq!(failed, Err("page 2 failed".to_string()));
        let ended = count_pages(|page| async move {
            match page {
                2 => {
                    late().await;
                    Ok(Page {
                        total_records: Some(400),
                        records: Some(Vec::new()),
                    })
                }
                3 => Err("page 3 failed".to_string()),
                _ => Ok(full(400)),
            }
        })
        .await
        .expect("ended by page 2");
        assert_eq!(ended.records, PAGE);
    }

    /// An app that answers full pages for ever is asked [`MAX_PAGES`]
    /// pages, each once, and counted [`PAGE`] records a page.
    #[tokio::test]
    async fn at_most_max_pages_are_asked() {
        let asked = std::sync::Mutex::new(Vec::new());
        let queue = count_pages(|page| {
            asked.lock().unwrap().push(page);
            async { Ok(full(i64::MAX)) }
        })
        .await
        .expect("counted");
        assert_eq!(queue.records, MAX_PAGES * PAGE);
        assert_eq!(*asked.lock().unwrap(), (1..=MAX_PAGES).collect::<Vec<_>>());
    }

    /// A page of more than 100 records counts 100; a name is trimmed, as
    /// sb-go's `providerInstanceName`; a line of many statuses names 20.
    #[tokio::test]
    async fn a_page_counts_a_pages_worth_and_a_line_stays_short() {
        let fake = Fake::start().unwrap();
        let many: Vec<String> = (0..150).map(|n| format!("s{n:03}")).collect();
        let many: Vec<&str> = many.iter().map(String::as_str).collect();
        fake.script("/api/v3/queue", page(150, &many));
        fake.script("/api/v3/queue", page(150, &[]));
        let mut apps = BTreeMap::new();
        apps.insert(
            App::Radarr,
            section(vec![with_key("  Radarr 4K  ", fake.url(), "k")]),
        );
        let text = queues(&apps, &shared(&[]), &Paint::plain()).await.text;
        assert!(
            text.starts_with("Radarr 4K: 100 items in queue, 1 s000, "),
            "{text}"
        );
        assert!(text.ends_with(", 1 s019, …"), "{text}");
        assert_eq!(fake.seen().len(), 2);
        let mut spaces = BTreeMap::new();
        spaces.insert(App::Lidarr, section(vec![with_key(" ", fake.url(), "k")]));
        let fake2 = Fake::start().unwrap();
        fake2.script("/api/v1/queue", page(0, &[]));
        spaces.insert(App::Lidarr, section(vec![with_key(" ", fake2.url(), "k")]));
        assert_eq!(
            queues(&spaces, &shared(&[]), &Paint::plain()).await.text,
            "Lidarr: 0 items in queue"
        );
    }

    /// One instance is named too; an empty page ends the paging; no
    /// section, a disabled one, or no key shows nothing.
    #[tokio::test]
    async fn one_queue_is_named_and_an_empty_page_ends_it() {
        let fake = Fake::start().unwrap();
        fake.script("/api/v3/queue", page(500, &["delay"]));
        fake.script("/api/v3/queue", page(500, &[]));
        let mut apps = BTreeMap::new();
        apps.insert(
            App::Radarr,
            section(vec![with_key("Radarr", fake.url(), "k")]),
        );
        let paint = painted();
        let text = queues(&apps, &shared(&[]), &paint).await.text;
        assert_eq!(
            text,
            format!(
                "{}{} item in queue, {} delay",
                paint.app_name("Radarr: "),
                paint.value("1"),
                paint.value("1")
            )
        );
        assert_eq!(fake.seen().len(), 2);
        let none = BTreeMap::new();
        assert_eq!(queues(&none, &shared(&[]), &Paint::plain()).await.text, "");
        let mut unusable = BTreeMap::new();
        unusable.insert(App::Sonarr, section(vec![instance("S", fake.url())]));
        assert_eq!(
            queues(&unusable, &shared(&[]), &Paint::plain()).await.text,
            ""
        );
    }

    /// starr's error texts: a body without a message, an empty one, a
    /// status below 200; a body that isn't the page; a refused port; a
    /// status that is remote text, made safe and hidden.
    #[tokio::test]
    async fn queue_errors_are_starrs() {
        assert_eq!(invalid_status(500, b""), "invalid status code, 500 >= 300");
        assert_eq!(
            invalid_status(500, b"oops"),
            "invalid status code, 500 >= 300, oops"
        );
        assert_eq!(
            invalid_status(199, b"{}"),
            "invalid status code, 199 < 200, {}"
        );
        // starr's validation answers: one property, or a list whose first
        // names the field; a property without a name is its message alone.
        assert_eq!(
            invalid_status(400, br#"{"propertyName":"Path","errorMessage":"is empty"}"#),
            "invalid status code, 400 >= 300, Path: is empty"
        );
        assert_eq!(
            invalid_status(
                400,
                br#"[{"propertyName":"Path","errorMessage":"is empty"},{"errorMessage":"later"}]"#
            ),
            "invalid status code, 400 >= 300, Path: is empty"
        );
        assert_eq!(
            invalid_status(400, br#"[{"propertyName":"","errorMessage":"is empty"}]"#),
            "invalid status code, 400 >= 300, is empty"
        );
        assert_eq!(
            invalid_status(400, br#"{"errorMessage":"is empty"}"#),
            "invalid status code, 400 >= 300, is empty"
        );
        assert_eq!(
            invalid_status(404, &[b'x'; 500]),
            format!("invalid status code, 404 >= 300, {}", "x".repeat(400))
        );
        let fake = Fake::start().unwrap();
        fake.script("/a/api/v3/queue", Reply::json(200, "1"));
        fake.script(
            "/b/api/v3/queue",
            page(2, &["arr-key-canary-12345", "Down\\u001b[2Jloading"]),
        );
        let shared = shared(&["arr-key-canary-12345"]);
        let ask = |path: &str| {
            let url = format!("{}{path}", fake.url());
            let shared = Arc::clone(&shared);
            async move {
                let mut apps = BTreeMap::new();
                apps.insert(
                    App::Sonarr,
                    section(vec![with_key("S", &url, "arr-key-canary-12345")]),
                );
                queues(&apps, &shared, &Paint::plain()).await.text
            }
        };
        assert!(ask("/a").await.starts_with(
            "S: Error: api.Get(v3/queue): decoding Starr JSON response body: invalid type"
        ));
        assert_eq!(
            ask("/b").await,
            "S: 2 items in queue, 1 downloading, 1 [REDACTED]"
        );
        let gone = {
            let mut apps = BTreeMap::new();
            apps.insert(App::Sonarr, section(vec![with_key("S", &refused(), "k")]));
            queues(&apps, &shared, &Paint::plain()).await.text
        };
        assert!(
            gone.starts_with("S: Error: api.Get(v3/queue): error sending request"),
            "{gone}"
        );
        let bad = {
            let mut apps = BTreeMap::new();
            apps.insert(App::Sonarr, section(vec![with_key("S", "::", "k")]));
            queues(&apps, &shared, &Paint::plain()).await.text
        };
        assert!(bad.starts_with("S: Error: invalid URL: "), "{bad}");
    }

    /// The statuses that read oddly after a count are reworded (the
    /// maintainer, 2026-11-17; Difference 32): `warning`, `error` and
    /// `downloadClientUnavailable`. The rest stay as the app names them,
    /// lowercased, `delay` and an unknown one included.
    #[test]
    fn odd_statuses_read_with_their_count() {
        for (status, one, many) in [
            ("warning", "with a warning", "with warnings"),
            ("error", "with an error", "with errors"),
            (
                "downloadclientunavailable",
                "with the download client unavailable",
                "with the download client unavailable",
            ),
        ] {
            assert_eq!(counted(status, 1), one, "{status}");
            assert_eq!(counted(status, 2), many, "{status}");
        }
        for status in [
            "unknown",
            "queued",
            "paused",
            "downloading",
            "completed",
            "failed",
            "delay",
            "fallback",
            "s000",
            "[REDACTED]",
        ] {
            assert_eq!(counted(status, 3), status);
        }
        let queue = Queue {
            records: 3,
            statuses: [("Downloading".to_string(), 2), ("warning".to_string(), 1)].into(),
        };
        assert_eq!(
            summary(&queue, &shared(&[]), &Paint::plain()),
            "3 items in queue, 2 downloading, 1 with a warning"
        );
    }
}
