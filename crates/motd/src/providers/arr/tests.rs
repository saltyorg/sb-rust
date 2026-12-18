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
