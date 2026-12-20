use std::time::Duration;

use super::*;

fn err(r: anyhow::Result<String>) -> String {
    r.expect_err("an error").to_string()
}

/// Unset or empty: bollard's default socket, as sb-go.
#[test]
fn no_docker_host_means_the_default_socket() {
    assert_eq!(
        address(None, None, None).unwrap(),
        "unix:///var/run/docker.sock"
    );
    assert_eq!(
        address(Some(""), Some(""), Some("")).unwrap(),
        "unix:///var/run/docker.sock"
    );
}

#[test]
fn unix_tcp_and_http_hosts_are_followed() {
    for host in [
        "unix:///tmp/d.sock",
        "tcp://198.51.100.7:2375",
        "http://198.51.100.7:2375",
    ] {
        assert_eq!(address(Some(host), None, None).unwrap(), host);
    }
}

/// No TLS compiled in: a TLS or ssh setting is an error naming it,
/// never a silent plain-text connection.
#[test]
fn tls_and_ssh_settings_are_errors() {
    assert!(err(address(None, Some("1"), None)).contains("DOCKER_TLS_VERIFY"));
    assert!(err(address(None, None, Some("/certs"))).contains("DOCKER_CERT_PATH"));
    for host in [
        "https://198.51.100.7:2376",
        "ssh://user@198.51.100.7",
        "npipe:////./pipe/x",
        "nonsense",
    ] {
        let e = err(address(Some(host), None, None));
        assert!(e.contains("DOCKER_HOST") && e.contains(host), "{e}");
    }
    // TLS wins over an otherwise good host.
    assert!(
        err(address(Some("tcp://198.51.100.7:2376"), Some("1"), None))
            .contains("DOCKER_TLS_VERIFY")
    );
}

use crate::testing::{FakeEngine, Options, inspects, summary};
use serde_json::json;

fn fake(options: Options) -> FakeEngine {
    FakeEngine::start(options).expect("fake Engine API")
}

async fn ps(engine: &FakeEngine) -> anyhow::Result<Listing> {
    let daemon = connect(&engine.host()).await?;
    list(&daemon).await
}

fn names(listing: &Listing) -> Vec<&str> {
    listing.rows.iter().map(|r| r.name.as_str()).collect()
}

/// Every fixture container, sorted by name, from one version call, a
/// list and an inspect each, every path prefixed with the version
/// chosen (docker spec, "API version": bollard's 1.57 on a daemon that
/// serves it; if this fails after a bollard upgrade, re-check the
/// spec's bullet before moving the pin).
#[tokio::test]
async fn every_container_is_listed_and_inspected_versioned() {
    let engine = fake(Options::default());
    let listing = ps(&engine).await.expect("ps");
    assert_eq!(
        names(&listing),
        [
            "0123456789ab",
            "authelia",
            "lidarr",
            "plex",
            "radarr",
            "sonarr"
        ]
    );
    assert_eq!(listing.failures, [] as [Failure; 0]);
    let paths = engine.paths();
    assert_eq!(paths[0], "/v1.57/version");
    // Every container, running or not.
    assert_eq!(paths[1], "/v1.57/containers/json?all=true&size=false");
    assert_eq!(paths.len(), 2 + 6);
    assert!(
        paths.iter().all(|p| p.starts_with("/v1.57/")),
        "unversioned paths (see the docker spec's API version bullet): {paths:?}"
    );
}

/// `rows` (sb docker ps, motd): the running containers' rows come
/// from the list, so only the others are inspected, and every row is
/// `list`'s but for the restart count and times, which neither shows:
/// the table and the JSON are the same.
#[tokio::test]
async fn rows_inspect_only_what_the_list_does_not_say() {
    let engine = fake(Options::default());
    let daemon = connect(&engine.host()).await.expect("connect");
    let full = list(&daemon).await.expect("list");
    let before = engine.paths().len();
    let shown = rows(&daemon).await.expect("rows");
    let paths = engine.paths()[before..].to_vec();
    assert_eq!(paths[0], "/v1.57/containers/json?all=true&size=false");
    let mut inspected: Vec<_> = paths[1..]
        .iter()
        .map(|p| p.trim_start_matches("/v1.57/containers/").to_string())
        .collect();
    inspected.sort();
    // The exited, the created and the stateless one.
    assert_eq!(inspected.len(), 3, "{paths:?}");
    let running: Vec<&str> = full
        .rows
        .iter()
        .filter(|r| r.state == "running")
        .map(|r| r.id.as_str())
        .collect();
    assert!(
        inspected
            .iter()
            .all(|p| !running.iter().any(|id| p.starts_with(id))),
        "{paths:?}"
    );
    assert_eq!(names(&shown), names(&full));
    assert_eq!(
        crate::json::json(&shown.rows, &[]),
        crate::json::json(&full.rows, &[])
    );
    let theme = sb_cli_core::theme::Theme::resolve(
        &sb_cli_core::theme::Palette::default(),
        sb_cli_core::theme::Profile::TrueColor,
    );
    let table = |rows: &[Row]| crate::ps::table(rows).render(&theme, true, None);
    assert_eq!(table(&shown.rows), table(&full.rows));
    let without_times = |mut rows: Vec<Row>| {
        for row in &mut rows {
            row.restart_count = 0;
            row.created = None;
            row.started_at = None;
            row.finished_at = None;
        }
        rows
    };
    assert_eq!(without_times(shown.rows), without_times(full.rows));
}

/// A daemon below API 1.52 has no health in its list: `rows` inspects
/// every container, as `list` does.
#[tokio::test]
async fn rows_inspect_every_container_below_api_1_52() {
    let engine = fake(Options {
        api_versions: ((1, 40), (1, 51)),
        ..Options::default()
    });
    let daemon = connect(&engine.host()).await.expect("connect");
    assert_eq!(daemon.request_version.to_string(), "1.51");
    let listing = rows(&daemon).await.expect("rows");
    assert_eq!(listing.rows.len(), 6);
    assert_eq!(engine.paths().len(), 2 + 1 + 6, "{:?}", engine.paths());
}

/// The connection keeps bollard's 120 s timeout and records the
/// daemon's own version, not a capped one.
#[tokio::test]
async fn the_daemon_version_is_its_own() {
    let engine = fake(Options {
        api_versions: ((1, 40), (1, 59)),
        ..Options::default()
    });
    let daemon = connect(&engine.host()).await.expect("connect");
    assert_eq!(daemon.api_version.as_deref(), Some("1.59"));
    // Asked at bollard's own version, which the daemon serves.
    assert_eq!(daemon.request_version.to_string(), "1.57");
    assert_eq!(daemon.version.as_deref(), Some("0.0.0-fake"));
    assert_eq!(daemon.docker.timeout(), std::time::Duration::from_secs(120));
}

/// An older daemon (refusing versions above its own) refuses bollard's
/// 1.57; its unversioned `/version` names its own, which every later
/// request uses.
#[tokio::test]
async fn an_old_daemon_answers_at_its_own_version() {
    let engine = fake(Options {
        api_versions: ((1, 40), (1, 41)),
        ..Options::default()
    });
    assert_eq!(ps(&engine).await.expect("ps").rows.len(), 6);
    let paths = engine.paths();
    assert_eq!(
        paths[..3],
        [
            "/v1.57/version",
            "/version",
            "/v1.41/containers/json?all=true&size=false"
        ]
    );
    assert!(
        paths[3..].iter().all(|p| p.starts_with("/v1.41/")),
        "{paths:?}"
    );
}

/// A daemon refusing unversioned paths (Docker's planned removal)
/// answers every request: none is unversioned.
#[tokio::test]
async fn a_daemon_refusing_unversioned_paths_answers() {
    let engine = fake(Options {
        refuse_unversioned: true,
        ..Options::default()
    });
    assert_eq!(ps(&engine).await.expect("ps").rows.len(), 6);
    assert!(
        engine.paths().iter().all(|p| p.starts_with("/v1.57/")),
        "{:?}",
        engine.paths()
    );
}

/// An old daemon that also refuses unversioned paths can't be asked
/// its version: an error with both refusals, nothing sent after.
#[tokio::test]
async fn an_old_daemon_refusing_unversioned_paths_is_an_error() {
    let engine = fake(Options {
        api_versions: ((1, 40), (1, 41)),
        refuse_unversioned: true,
        ..Options::default()
    });
    let err = format!("{:#}", ps(&engine).await.expect_err("an error"));
    assert!(
        err.contains("couldn't get Docker's version at unix://"),
        "{err}"
    );
    assert!(
        err.contains("API without a version prefix is not supported"),
        "{err}"
    );
    assert!(err.contains("client version 1.57 is too new"), "{err}");
    assert_eq!(engine.paths(), ["/v1.57/version", "/version"]);
}

/// A daemon whose oldest version is newer than bollard's: an error
/// naming both and that a newer sb is needed, nothing listed.
#[tokio::test]
async fn a_daemon_newer_than_bollard_allows_is_an_error() {
    let engine = fake(Options {
        api_versions: ((1, 58), (1, 59)),
        ..Options::default()
    });
    let err = format!("{:#}", ps(&engine).await.expect_err("an error"));
    assert!(
        err.contains("Docker's API at unix://")
            && err.contains("starts at 1.58, newer than sb's 1.57: a newer sb is needed"),
        "{err}"
    );
    assert_eq!(engine.paths(), ["/v1.57/version", "/version"]);
}

/// A scheme `connect_with_host` doesn't serve gets no client.
#[test]
fn only_unix_tcp_and_http_get_a_client() {
    let err = pinned("ssh://box", API_DEFAULT_VERSION).expect_err("an error");
    assert!(
        matches!(&err, Error::UnsupportedURISchemeError { uri } if uri == "ssh://box"),
        "{err}"
    );
    assert!(pinned("tcp://localhost:2375", API_DEFAULT_VERSION).is_ok());
    assert!(pinned("http://localhost:2375", API_DEFAULT_VERSION).is_ok());
}

/// The version text: two numbers, compared as numbers.
#[test]
fn versions_are_parsed() {
    let v = |major, minor| ClientVersion {
        major_version: major,
        minor_version: minor,
    };
    assert_eq!(api_version("1.41"), Some(v(1, 41)));
    assert_eq!(api_version("1.5"), Some(v(1, 5)));
    assert!(api_version("1.5") < api_version("1.41"));
    for bad in ["", "1", "1.x", "v1.41", "1.41.0"] {
        assert_eq!(api_version(bad), None, "{bad}");
    }
}

/// dockerd's "too old" 400 names its oldest version; anything else
/// isn't one.
#[test]
fn a_too_old_refusal_names_the_oldest() {
    let refusal = |status_code, message: &str| Error::DockerResponseServerError {
        status_code,
        message: message.to_owned(),
    };
    let old = refusal(
        400,
        "client version 1.53 is too old. Minimum supported API version is 1.54",
    );
    assert_eq!(too_old(&old), Some("1.54"));
    let new = refusal(
        400,
        "client version 1.53 is too new. Maximum supported API version is 1.41",
    );
    assert_eq!(too_old(&new), None);
    let other = refusal(
        500,
        "client version 1.53 is too old. Minimum supported API version is 1.54",
    );
    assert_eq!(too_old(&other), None);
}

/// A daemon past bollard's that serves no unversioned path either: its
/// first refusal said how old sb is, so the error is the newer-sb one.
#[tokio::test]
async fn a_newer_daemon_refusing_unversioned_paths_needs_a_newer_sb() {
    let engine = fake(Options {
        api_versions: ((1, 58), (1, 59)),
        refuse_unversioned: true,
        ..Options::default()
    });
    let err = format!("{:#}", ps(&engine).await.expect_err("an error"));
    assert!(
        err.contains("starts at 1.58, newer than sb's 1.57: a newer sb is needed"),
        "{err}"
    );
    assert_eq!(engine.paths(), ["/v1.57/version", "/version"]);
}

/// A daemon whose oldest version is exactly bollard's is served.
#[tokio::test]
async fn a_daemon_starting_at_bollards_version_is_served() {
    let engine = fake(Options {
        api_versions: ((1, 57), (1, 59)),
        ..Options::default()
    });
    assert_eq!(ps(&engine).await.expect("ps").rows.len(), 6);
    assert!(engine.paths().iter().all(|p| p.starts_with("/v1.57/")));
}

#[tokio::test]
async fn an_unreachable_daemon_is_an_error_naming_the_address() {
    let dir = tempfile::tempdir().expect("temp dir");
    let address = format!("unix://{}", dir.path().join("none.sock").display());
    let err = connect(&address).await.expect_err("an error").to_string();
    assert!(err.contains(&address), "{err}");
}

/// A socket nobody answers on any more: the version call fails.
#[tokio::test]
async fn a_stale_socket_fails_the_version_call() {
    let dir = tempfile::tempdir().expect("temp dir");
    let path = dir.path().join("stale.sock");
    drop(std::os::unix::net::UnixListener::bind(&path).expect("bind"));
    let address = format!("unix://{}", path.display());
    let err = format!("{:#}", connect(&address).await.expect_err("an error"));
    assert!(
        err.contains(&format!("couldn't get Docker's version at {address}")),
        "{err}"
    );
}

/// The list's failure names the daemon's address.
#[tokio::test]
async fn a_failed_list_names_the_address() {
    let engine = fake(Options {
        list: Some(json!({ "not": "a list" })),
        ..Options::default()
    });
    let err = format!("{:#}", ps(&engine).await.expect_err("an error"));
    assert!(
        err.contains(&format!(
            "couldn't list the containers of Docker at {}",
            engine.host()
        )),
        "{err}"
    );
}

fn fixture_id(name: &str) -> String {
    inspects()
        .into_iter()
        .find(|i| i["Name"] == format!("/{name}").as_str())
        .and_then(|i| i["Id"].as_str().map(str::to_string))
        .expect("fixture")
}

/// Removed since the list: left out, no failure.
#[tokio::test]
async fn a_vanished_container_is_left_out() {
    let engine = fake(Options {
        vanished: [fixture_id("plex")].into(),
        ..Options::default()
    });
    let listing = ps(&engine).await.expect("ps");
    assert!(!names(&listing).contains(&"plex"));
    assert_eq!(listing.rows.len(), 5);
    assert_eq!(listing.failures, [] as [Failure; 0]);
}

/// Any other failure: kept, with the short ID and the cause.
#[tokio::test]
async fn a_failing_inspect_is_kept_with_its_short_id() {
    let id = fixture_id("sonarr");
    let engine = fake(Options {
        failing: [id.clone()].into(),
        ..Options::default()
    });
    let listing = ps(&engine).await.expect("ps");
    assert_eq!(listing.rows.len(), 5);
    assert_eq!(listing.failures.len(), 1);
    assert_eq!(listing.failures[0].short_id, id[..12]);
    assert!(listing.failures[0].cause.contains("fake inspect failure"));
}

/// Several failures come back in short-ID order, whatever order the
/// list and the inspects finished in.
#[tokio::test]
async fn failures_are_ordered_by_short_id() {
    // The list's order is plex (a1…), sonarr (b2…), then the unnamed
    // one (01…): sorted, the unnamed one comes first.
    let ids: Vec<String> = ["plex", "sonarr"].iter().map(|n| fixture_id(n)).collect();
    let unnamed = inspects()[3]["Id"].as_str().unwrap_or_default().to_string();
    let engine = fake(Options {
        failing: [ids[0].clone(), ids[1].clone(), unnamed.clone()].into(),
        ..Options::default()
    });
    let listing = ps(&engine).await.expect("ps");
    let order: Vec<_> = listing
        .failures
        .iter()
        .map(|f| f.short_id.clone())
        .collect();
    assert_eq!(
        order,
        [
            unnamed[..12].to_string(),
            ids[0][..12].to_string(),
            ids[1][..12].to_string()
        ]
    );
}

/// A newer daemon's shape: a field bollard expects left out, one it
/// doesn't know added.
#[tokio::test]
async fn a_newer_daemons_shape_parses() {
    let mut newer = inspects();
    for inspect in &mut newer {
        inspect["SomethingNew"] = json!({ "x": 1 });
        if let Some(object) = inspect.as_object_mut() {
            object.remove("Config");
        }
    }
    let engine = fake(Options {
        inspects: newer,
        ..Options::default()
    });
    let listing = ps(&engine).await.expect("ps");
    assert_eq!(listing.rows.len(), 6);
    assert!(listing.rows.iter().all(|r| r.traefik.is_empty()));
}

/// An ID that can't go into a path as it is (no daemon gives one) is left
/// to bollard's own inspect: its escaped request or its refusal, never a
/// request for another path or a panic.
#[tokio::test]
async fn an_odd_id_is_left_to_bollard() {
    let odd = ["..", "a/../../version", "a/b", "a b", "\u{e9}", "a\r\nb"];
    let list: Vec<_> = odd
        .iter()
        .map(|id| json!({"Id": id, "State": "exited"}))
        .collect();
    let engine = fake(Options {
        list: Some(json!(list)),
        ..Options::default()
    });
    let listing = ps(&engine).await.expect("ps");
    // The dots are refused before they are sent; the fake has none of the
    // others.
    assert_eq!(listing.rows.len(), 0);
    assert_eq!(listing.failures.len(), 2, "{:?}", listing.failures);
    assert!(
        listing
            .failures
            .iter()
            .all(|f| f.cause.contains("must not contain `.` or `..`")),
        "{:?}",
        listing.failures
    );
    let paths = engine.paths();
    let mut asked: Vec<_> = paths[2..].iter().map(String::as_str).collect();
    asked.sort_unstable();
    assert_eq!(
        asked,
        [
            "/v1.57/containers/%C3%A9/json",
            "/v1.57/containers/a%0D%0Ab/json",
            "/v1.57/containers/a%20b/json",
            "/v1.57/containers/a%2Fb/json",
        ]
    );
}

/// motd's listing: `rows`' containers, requests and failures, each with
/// `rows`' name, state, status and role.
#[tokio::test]
async fn standings_are_the_rows_without_ports() {
    for api in [(1, 57), (1, 51)] {
        let engine = fake(Options {
            api_versions: ((1, 40), api),
            failing: [fixture_id("lidarr")].into(),
            ..Options::default()
        });
        let daemon = connect(&engine.host()).await.expect("connect");
        let before = engine.paths().len();
        let shown = rows(&daemon).await.expect("rows");
        let between = engine.paths().len();
        let standing = standings(&daemon).await.expect("standings");
        let paths = engine.paths();
        let sorted = |paths: &[String]| {
            let mut paths = paths.to_vec();
            paths.sort();
            paths
        };
        assert_eq!(sorted(&paths[before..between]), sorted(&paths[between..]));
        assert_eq!(standing.failures, shown.failures);
        assert_eq!(standing.failures.len(), 1);
        let expected: Vec<_> = shown
            .rows
            .into_iter()
            .map(|row| Standing {
                name: row.name,
                state: row.state,
                status: row.status,
                role: row.role,
            })
            .collect();
        assert_eq!(standing.rows, expected, "{api:?}");
    }
}

/// One listing's requests share its connections (about the 16 kept, not one
/// each), and none is left open once it has ended.
#[tokio::test]
async fn a_listing_keeps_its_connections_to_itself() {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

    let dir = tempfile::tempdir().expect("dir");
    let socket = dir.path().join("d.sock");
    let listener = tokio::net::UnixListener::bind(&socket).expect("bind");
    let accepted = Arc::new(AtomicUsize::new(0));
    // Each connection holds a clone until its client closes it.
    let open = Arc::new(());
    let (counted, held) = (Arc::clone(&accepted), Arc::clone(&open));
    tokio::spawn(async move {
        while let Ok((mut stream, _)) = listener.accept().await {
            counted.fetch_add(1, Ordering::SeqCst);
            let held = Arc::clone(&held);
            tokio::spawn(async move {
                let mut request = Vec::new();
                while stream.read_buf(&mut request).await.is_ok_and(|n| n > 0) {
                    if !request.ends_with(b"\r\n\r\n") {
                        continue;
                    }
                    let text = String::from_utf8_lossy(&request).into_owned();
                    request.clear();
                    let path = text.split(' ').nth(1).unwrap_or_default();
                    let body = if path.ends_with("/version") {
                        json!({"ApiVersion": "1.57", "MinAPIVersion": "1.40"})
                    } else if path.contains("/containers/json") {
                        (0..80)
                            .map(|n| json!({"Id": format!("{n:064x}"), "State": "exited"}))
                            .collect()
                    } else {
                        json!({"State": {"Status": "exited"}})
                    }
                    .to_string();
                    let answer = format!(
                        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n{body}",
                        body.len()
                    );
                    stream.write_all(answer.as_bytes()).await.expect("answer");
                }
                drop(held);
            });
        }
    });
    let all_closed = || async {
        let closed = async {
            // This test's and the accept loop's are left.
            while Arc::strong_count(&open) > 2 {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        };
        tokio::time::timeout(Duration::from_secs(10), closed)
            .await
            .expect("every connection closed");
    };
    let daemon = connect(&format!("unix://{}", socket.display()))
        .await
        .expect("connect");
    for _ in 0..2 {
        all_closed().await;
        accepted.store(0, Ordering::SeqCst);
        let rows = list(&daemon).await.expect("list").rows;
        assert_eq!(rows.len(), 80);
        let used = accepted.load(Ordering::SeqCst);
        assert!(
            (1..=17).contains(&used),
            "{used} connections for 81 requests"
        );
    }
    all_closed().await;
}

/// bollard's enums are closed: an unknown state word in the list fails
/// the list call; met only in an inspect, that inspect.
#[tokio::test]
async fn an_unknown_state_word_fails_the_list_or_that_inspect() {
    let mut list: Vec<_> = inspects().iter().map(summary).collect();
    list[0]["State"] = json!("hibernating");
    let engine = fake(Options {
        list: Some(json!(list)),
        ..Options::default()
    });
    let err = format!("{:#}", ps(&engine).await.expect_err("list failure"));
    assert!(err.contains("couldn't list the containers"), "{err}");

    // The list as Docker gave it; the word appears only in one inspect.
    let list: Vec<_> = inspects().iter().map(summary).collect();
    let mut odd = inspects();
    odd[1]["State"]["Status"] = json!("hibernating");
    let engine = fake(Options {
        inspects: odd,
        list: Some(json!(list)),
        ..Options::default()
    });
    let listing = ps(&engine).await.expect("ps");
    assert_eq!((listing.rows.len(), listing.failures.len()), (5, 1));
}

/// At most 16 inspects at once, and more than one: with 20 containers
/// held open, the fake sees exactly 16.
#[tokio::test]
async fn at_most_sixteen_inspects_run_at_once() {
    let many: Vec<_> = (0..20)
        .map(|n| json!({ "Id": format!("{n:064x}"), "Name": format!("/c{n:02}") }))
        .collect();
    let engine = fake(Options {
        inspects: many,
        hold: true,
        ..Options::default()
    });
    let daemon = connect(&engine.host()).await.expect("connect");
    let task = tokio::spawn(async move { list(&daemon).await });
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while engine.open_inspects() < 16 && std::time::Instant::now() < deadline {
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    // Give a 17th the chance to arrive, then let them all answer.
    tokio::time::sleep(std::time::Duration::from_millis(200)).await;
    assert_eq!(engine.open_inspects(), 16);
    assert_eq!(engine.peak_inspects(), 16);
    engine.release();
    let listing = tokio::time::timeout(std::time::Duration::from_secs(10), task)
        .await
        .expect("answered after the release")
        .expect("join")
        .expect("ps");
    assert_eq!(listing.rows.len(), 20);
    assert_eq!(engine.open_inspects(), 0);
}

/// sb-go's headline, then each container's line, in order, as the
/// error block's causes.
#[test]
fn failures_become_one_error_with_a_line_each() {
    assert!(failures_error(&[]).is_none());
    let failures = [
        Failure {
            short_id: "aaaaaaaaaaaa".into(),
            cause: "boom".into(),
        },
        Failure {
            short_id: "bbbbbbbbbbbb".into(),
            cause: "bang".into(),
        },
    ];
    let err = failures_error(&failures).expect("an error");
    let lines: Vec<_> = err.chain().map(ToString::to_string).collect();
    assert_eq!(
        lines,
        [
            "failed to inspect 2 container(s)",
            "error inspecting container aaaaaaaaaaaa: boom",
            "error inspecting container bbbbbbbbbbbb: bang",
        ]
    );
}
