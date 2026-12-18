use sb_config::testing::{Answer as Reply, Fake};

use super::*;
use crate::providers::tests::{instance, painted, refused, section, shared};

/// The line for `queue`, as the job draws it.
fn summary(queue: &Queue, shared: &Shared, paint: &Paint) -> String {
    Fields::of(queue, shared).summary(paint)
}

fn with_key(name: &str, url: &str, key: &str) -> Instance {
    Instance {
        apikey: Some(key.to_string()),
        ..instance(name, url)
    }
}

#[test]
fn the_key_goes_in_the_query_over_the_bases_own() {
    assert_eq!(
        api_url("http://sab:8080/", "k y&").unwrap().as_str(),
        "http://sab:8080/api?apikey=k+y%26&mode=queue&output=json"
    );
    assert_eq!(
        api_url("http://sab/sabnzbd/?mode=x&keep=1&b=2&b=1", "k")
            .unwrap()
            .as_str(),
        "http://sab/sabnzbd/api?apikey=k&b=2&b=1&keep=1&mode=queue&output=json"
    );
    assert!(
        api_url("sab", "k")
            .unwrap_err()
            .starts_with("invalid SABnzbd URL: ")
    );
}

#[tokio::test]
async fn sabnzbd_asks_its_queue() {
    let fake = Fake::start().unwrap();
    fake.script(
        "/api",
        Reply::json(
            200,
            r#"{"queue":{"status":"Downloading","speed":"1.2 M","size":"3.0 GB","sizeleft":"1.0 GB","noofslots_total":2}}"#,
        ),
    );
    let one = section(vec![with_key("SABnzbd", fake.url(), "sab-key-canary")]);
    let out = sabnzbd(Some(&one), &shared(&[]), &Paint::plain()).await;
    let text = out.text.clone();
    // `--json` (motd spec): the same answer, typed.
    assert_eq!(
        crate::providers::tests::instances(&out),
        r#"[{"name":"SABnzbd","value":{"items":2,"left":"1.0 GB","size":"3.0 GB","speed":"1.2 M/s","paused":false}}]"#
    );
    assert_eq!(
        text,
        "Downloading at 1.2 M/s, 2 items in queue (1.0 GB remaining / 3.0 GB total)"
    );
    let seen = fake.seen();
    assert_eq!(seen[0].method, "GET");
    assert_eq!(
        seen[0].target,
        "/api?apikey=sab-key-canary&mode=queue&output=json"
    );
}

#[test]
fn the_summary_reads_as_sb_gos() {
    let queue = |status: &str, speed: &str, items| Queue {
        status: Some(status.into()),
        speed: Some(speed.into()),
        size: Some("2 GB".into()),
        sizeleft: Some("1 GB".into()),
        noofslots_total: Some(items),
    };
    let plain = Paint::plain();
    let shared = shared(&["sab-key-canary"]);
    assert_eq!(
        summary(&queue("Idle", "0", 0), &shared, &plain),
        "Queue is empty"
    );
    assert_eq!(
        summary(&Queue::default(), &shared, &plain),
        "Queue is empty"
    );
    assert_eq!(
        summary(&queue("PAUSED", "0", 1), &shared, &plain),
        "Paused, 1 item in queue (1 GB remaining / 2 GB total)"
    );
    assert_eq!(
        summary(&queue("Downloading", "5 MB/s", 3), &shared, &plain),
        "Downloading at 5 MB/s, 3 items in queue (1 GB remaining / 2 GB total)"
    );
    let paint = painted();
    assert_eq!(
        summary(&queue("x", "1", 1), &shared, &paint),
        format!(
            "Downloading at {}, {} item in queue ({} remaining / {} total)",
            paint.value("1/s"),
            paint.value("1"),
            paint.value("1 GB"),
            paint.value("2 GB")
        )
    );
    // Remote text is drawn safe, as it came (not trimmed, as sb-go
    // shows it), a credential in it hidden before it is painted, and a
    // long field cut.
    assert_eq!(
        summary(&queue("x", "1\x1b[2J", 1), &shared, &plain),
        "Downloading at 1/s, 1 item in queue (1 GB remaining / 2 GB total)"
    );
    assert_eq!(
        summary(&queue("x", "0  ", 1), &shared, &plain),
        "Downloading at 0  /s, 1 item in queue (1 GB remaining / 2 GB total)"
    );
    assert_eq!(
        summary(&queue("x", "sab-key-canary", 1), &shared, &paint),
        format!(
            "Downloading at {}, {} item in queue ({} remaining / {} total)",
            paint.value("[REDACTED]/s"),
            paint.value("1"),
            paint.value("1 GB"),
            paint.value("2 GB")
        )
    );
    let long = "9".repeat(sb_config::http::MAX_TEXT + 5);
    let text = summary(&queue("x", &long, 1), &shared, &plain);
    assert!(
        text.contains(&format!("{}…/s", &long[..sb_config::http::MAX_TEXT])),
        "{text}"
    );
}

/// The key is in the URL sent, never in what is shown: a status
/// error, a refused port.
#[tokio::test]
async fn sabnzbd_errors_hide_the_key() {
    let fake = Fake::start().unwrap();
    fake.script("/api", Reply::new(403, "sab-key-canary"));
    let shared = shared(&["sab-key-canary"]);
    let one = section(vec![with_key("SABnzbd", fake.url(), "sab-key-canary")]);
    assert_eq!(
        sabnzbd(Some(&one), &shared, &Paint::plain()).await.text,
        "Error: SABnzbd API returned status code 403"
    );
    let gone = section(vec![with_key("SABnzbd", &refused(), "sab-key-canary")]);
    let text = sabnzbd(Some(&gone), &shared, &Paint::plain()).await.text;
    assert!(
        text.starts_with("Error: failed to connect to SABnzbd: "),
        "{text}"
    );
    assert!(!text.contains("canary"), "{text}");
    let unusable = section(vec![
        instance("SABnzbd", fake.url()),
        with_key("S", "", "k"),
    ]);
    assert_eq!(
        sabnzbd(Some(&unusable), &shared, &Paint::plain())
            .await
            .text,
        ""
    );
    fake.script("/x/api", Reply::json(200, "nope"));
    let bad = section(vec![with_key("S", &format!("{}/x", fake.url()), "k")]);
    let text = sabnzbd(Some(&bad), &shared, &Paint::plain()).await.text;
    assert!(
        text.starts_with("Error: failed to parse SABnzbd response: "),
        "{text}"
    );
}
