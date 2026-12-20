use super::*;
use crate::testing::{FakeEngine, Options};
use axum::http::StatusCode;
use axum::response::IntoResponse;
use bollard::query_parameters::ListContainersOptionsBuilder;
use serde_json::json;

const TIMEOUT: Duration = Duration::from_secs(10);

fn bollard_on(socket: &str, timeout: u64) -> bollard::Docker {
    bollard::Docker::connect_with_unix(socket, timeout, bollard::API_DEFAULT_VERSION)
        .expect("client")
}

/// Requests as a listing makes them, each answer read up to `cap`.
fn requests(socket: &str, version: ClientVersion, timeout: Duration, cap: usize) -> Requests<'_> {
    Requests {
        cap,
        ..Requests::new(socket, version, timeout, 16)
    }
}

/// The list as a [`Row`](crate::ps::Row)'s entries read it.
async fn entries(
    socket: &str,
    version: &ClientVersion,
    timeout: Duration,
) -> Result<Vec<ContainerSummary>, Error> {
    entries_within(socket, version, timeout, MAX_ANSWER).await
}

async fn entries_within(
    socket: &str,
    version: &ClientVersion,
    timeout: Duration,
    cap: usize,
) -> Result<Vec<ContainerSummary>, Error> {
    requests(socket, *version, timeout, cap)
        .list::<Entry>()
        .await
}

/// A container ID in Docker's form.
const ID: &str = "4d5e6f708192a3b4c5d6e7f8091a2b3c4d5e6f708192a3b4c5d6e7f8091a2b3c";

async fn inspect_on(
    socket: &str,
    timeout: Duration,
    cap: usize,
) -> Result<ContainerInspectResponse, Error> {
    requests(socket, *bollard::API_DEFAULT_VERSION, timeout, cap)
        .inspect(ID)
        .await
}

async fn bollards(docker: &bollard::Docker) -> Result<Vec<ContainerSummary>, Error> {
    let options = ListContainersOptionsBuilder::default().all(true).build();
    docker.list_containers(Some(options)).await
}

/// The fields a row reads, as bollard's model has them; of the
/// labels, those `service_port` keeps.
fn read(summary: &ContainerSummary) -> ContainerSummary {
    ContainerSummary {
        id: summary.id.clone(),
        names: summary.names.clone(),
        state: summary.state,
        health: summary.health.clone(),
        labels: summary.labels.as_ref().map(|labels| {
            labels
                .iter()
                .filter(|(key, _)| service_port(key))
                .map(|(key, value)| (key.clone(), value.clone()))
                .collect()
        }),
        ports: summary.ports.clone(),
        ..ContainerSummary::default()
    }
}

/// The fake's containers (every state, health in the list, Traefik
/// labels and others), and a list with nulls and fields left out:
/// what bollard's model reads, field by field, at the request's
/// version.
#[tokio::test]
async fn the_entries_are_what_bollards_model_reads() {
    let odd = json!([
        {"Id": "a", "Names": null, "State": "exited", "Labels": null, "Ports": null},
        {"Id": "b", "State": "", "Labels": {"x": "1", "traefik.http.services.b.loadbalancer.server.port": "80"}},
        {"Image": "only"},
    ]);
    for options in [
        Options::default(),
        Options {
            list: Some(odd),
            ..Options::default()
        },
    ] {
        let fake = FakeEngine::start(options).expect("fake");
        let host = fake.host();
        let socket = host.strip_prefix("unix://").expect("a socket");
        let version = ClientVersion {
            major_version: 1,
            minor_version: 52,
        };
        let slim = entries(socket, &version, TIMEOUT).await.expect("entries");
        let full = bollards(&bollard_on(&host, 10)).await.expect("bollard");
        assert_ne!(slim.len(), 0);
        assert_eq!(slim, full.iter().map(read).collect::<Vec<_>>());
        // The Traefik column from either, not through `service_port`.
        let ports = |summaries: &[ContainerSummary]| -> Vec<Vec<String>> {
            summaries
                .iter()
                .map(|s| s.labels.as_ref().map_or_default(crate::ps::traefik_ports))
                .collect()
        };
        assert_eq!(ports(&slim), ports(&full));
        assert!(ports(&full).iter().any(|found| !found.is_empty()));
        assert_eq!(
            fake.paths().first().map(String::as_str),
            Some("/v1.52/containers/json?all=true&size=false")
        );
    }
}

/// The fields motd's rows read, at the same entries: bollard's four, and
/// no labels or ports whatever the daemon sent there.
#[tokio::test]
async fn the_standing_entries_have_no_labels_or_ports() {
    let fake = FakeEngine::start(Options::default()).expect("fake");
    let host = fake.host();
    let socket = host.strip_prefix("unix://").expect("a socket");
    let standing = requests(socket, *bollard::API_DEFAULT_VERSION, TIMEOUT, MAX_ANSWER)
        .list::<StandingEntry>()
        .await
        .expect("entries");
    let full = bollards(&bollard_on(&host, 10)).await.expect("bollard");
    assert_ne!(standing.len(), 0);
    assert!(full.iter().any(|s| s.ports.is_some() && s.labels.is_some()));
    let four: Vec<_> = full
        .iter()
        .map(|summary| ContainerSummary {
            labels: None,
            ports: None,
            ..read(summary)
        })
        .collect();
    assert_eq!(standing, four);
}

/// Every fixture's inspect, and ones with nulls and fields left out, give
/// the row bollard's inspect gives.
#[tokio::test]
async fn the_inspects_give_the_rows_bollards_give() {
    let mut all = crate::testing::inspects();
    for (n, mut odd) in [
        json!({}),
        json!({"State": null, "Config": null, "NetworkSettings": null, "Created": null}),
        json!({"State": {}, "Config": {}, "NetworkSettings": {}}),
        json!({
            "State": {
                "Status": "exited", "OOMKilled": true, "ExitCode": 137,
                "Error": "out of handles", "StartedAt": "2026-01-02T03:04:05Z",
                "FinishedAt": "2026-01-02T04:05:06.789Z",
                "Health": {"Status": "", "FailingStreak": 3, "Log": [{"Output": "x"}]},
            },
            "RestartCount": 7,
            "Created": "2026-01-02T03:00:00Z",
            "Config": {"Labels": null, "Env": ["A=b"]},
            "NetworkSettings": {"Ports": {"80/tcp": null, "81/udp": [{"HostIp": "::", "HostPort": "81"}]}},
        }),
    ]
    .into_iter()
    .enumerate()
    {
        odd["Id"] = json!(format!("{n:064x}"));
        odd["Name"] = json!(format!("/odd{n}"));
        all.push(odd);
    }
    let fake = FakeEngine::start(Options {
        inspects: all.clone(),
        ..Options::default()
    })
    .expect("fake");
    let host = fake.host();
    let socket = host.strip_prefix("unix://").expect("a socket");
    let slim = requests(socket, *bollard::API_DEFAULT_VERSION, TIMEOUT, MAX_ANSWER);
    let docker = bollard_on(&host, 10);
    let summary = ContainerSummary::default();
    let mut traefik = 0;
    for inspect in &all {
        let id = inspect["Id"].as_str().expect("an ID");
        let ours = slim.inspect(id).await.expect("slim");
        let full = docker
            .inspect_container(
                id,
                None::<bollard::query_parameters::InspectContainerOptions>,
            )
            .await
            .expect("bollard");
        let row = crate::ps::Row::new(&summary, &ours);
        assert_eq!(row, crate::ps::Row::new(&summary, &full), "{id}");
        traefik += row.traefik.len();
    }
    assert_ne!(traefik, 0);
    let paths = fake.paths();
    assert_eq!(paths[0], paths[1], "the path bollard asks");
}

/// Docker's IDs go into the path; anything that could end or leave the
/// segment, or make it no path at all, doesn't.
#[test]
fn only_letters_and_digits_go_into_a_path() {
    assert!(plain_id(ID));
    assert!(plain_id("0123456789ab"));
    for id in [
        "",
        ".",
        "..",
        "a/../../version",
        "a/json?x=",
        "a?b",
        "a#b",
        "a%2fb",
        "a b",
        "a\r\nHost: x",
        "a-b",
        "\u{e9}",
        &"a".repeat(65),
    ] {
        assert!(!plain_id(id), "{id:?}");
    }
}

/// One answer for every request, on a socket of its own.
struct Answering {
    _dir: tempfile::TempDir,
    socket: String,
}

/// Called inside the test's runtime, which serves it.
fn answering(status: StatusCode, body: &'static str) -> Answering {
    let dir = tempfile::tempdir().expect("dir");
    let socket = dir.path().join("d.sock");
    let listener = tokio::net::UnixListener::bind(&socket).expect("bind");
    let app = axum::Router::new().fallback(move || async move { (status, body).into_response() });
    tokio::spawn(async move { axum::serve(listener, app).await });
    Answering {
        _dir: dir,
        socket: socket.display().to_string(),
    }
}

/// Each failure is bollard's own error, worded as its list call
/// words it; a label sb doesn't read may hold anything.
#[tokio::test]
async fn each_answer_reads_as_bollards_list_reads_it() {
    let version = ClientVersion {
        major_version: 1,
        minor_version: 53,
    };
    for (status, body) in [
        (StatusCode::INTERNAL_SERVER_ERROR, r#"{"message": "boom"}"#),
        (StatusCode::BAD_REQUEST, "plain words"),
        (StatusCode::NOT_FOUND, ""),
        (StatusCode::INTERNAL_SERVER_ERROR, "{"),
        (StatusCode::INTERNAL_SERVER_ERROR, r#"{"other": 1}"#),
        (StatusCode::OK, "[{"),
        (StatusCode::OK, "{}"),
        (
            StatusCode::OK,
            r#"[{"Labels": {"traefik.http.services.a.loadbalancer.server.port": 80}}]"#,
        ),
        (StatusCode::OK, r#"[{"Labels": 7}]"#),
        (StatusCode::OK, "[7]"),
    ] {
        let server = answering(status, body);
        let slim = entries(&server.socket, &version, TIMEOUT).await;
        let full = bollards(&bollard_on(&format!("unix://{}", server.socket), 10)).await;
        let slim = slim.expect_err("an error").to_string();
        assert_eq!(
            slim,
            full.expect_err("an error").to_string(),
            "{status} {body}"
        );
    }
    let server = answering(
        StatusCode::OK,
        r#"[{"Id": "x", "Labels": {"other": [1, {"a": null}]}}]"#,
    );
    let slim = entries(&server.socket, &version, TIMEOUT)
        .await
        .expect("entries");
    assert_eq!(slim[0].id.as_deref(), Some("x"));
    assert_eq!(slim[0].labels, Some(HashMap::new()));
}

/// Each failed inspect is bollard's own error, worded as its inspect
/// words it; a field no row reads may hold anything.
#[tokio::test]
async fn each_answer_reads_as_bollards_inspect_reads_it() {
    for (status, body) in [
        (StatusCode::INTERNAL_SERVER_ERROR, r#"{"message": "boom"}"#),
        (StatusCode::BAD_REQUEST, "plain words"),
        (StatusCode::NOT_FOUND, ""),
        (StatusCode::NOT_FOUND, r#"{"message": "No such container"}"#),
        (StatusCode::NOT_MODIFIED, ""),
        (StatusCode::INTERNAL_SERVER_ERROR, "{"),
        (StatusCode::INTERNAL_SERVER_ERROR, r#"{"other": 1}"#),
        (StatusCode::OK, "{"),
        (StatusCode::OK, "7"),
        (StatusCode::OK, r#"{"State": {"Status": "hibernating"}}"#),
        (
            StatusCode::OK,
            r#"{"State": {"Health": {"Status": "odd"}}}"#,
        ),
        (StatusCode::OK, r#"{"RestartCount": "3"}"#),
        (StatusCode::OK, r#"{"State": 7}"#),
        (StatusCode::OK, r#"{"State": {"Health": 7}}"#),
        (StatusCode::OK, r#"{"Config": 7}"#),
        (StatusCode::OK, r#"{"Config": {"Labels": 7}}"#),
        (StatusCode::OK, r#"{"NetworkSettings": 7}"#),
        (StatusCode::OK, r#"{"NetworkSettings": {"Ports": 7}}"#),
    ] {
        let server = answering(status, body);
        let slim = inspect_on(&server.socket, TIMEOUT, MAX_ANSWER).await;
        let full = bollard_on(&format!("unix://{}", server.socket), 10)
            .inspect_container(
                ID,
                None::<bollard::query_parameters::InspectContainerOptions>,
            )
            .await;
        let slim = slim.expect_err("an error").to_string();
        assert_eq!(
            slim,
            full.expect_err("an error").to_string(),
            "{status} {body}"
        );
    }
    let server = answering(
        StatusCode::OK,
        r#"{"RestartCount": 2, "HostConfig": 7, "Config": {"Env": 7, "Labels": {"other": []}}}"#,
    );
    let read = inspect_on(&server.socket, TIMEOUT, MAX_ANSWER)
        .await
        .expect("inspect");
    assert_eq!(read.restart_count, Some(2));
}

/// An inspect past the cap is refused, saying so; one at the cap is read.
#[tokio::test]
async fn an_inspect_past_the_cap_is_refused() {
    const INSPECT: &str = r#"{"RestartCount": 2}"#;
    let server = answering(StatusCode::OK, INSPECT);
    let at = inspect_on(&server.socket, TIMEOUT, INSPECT.len())
        .await
        .expect("at the cap");
    assert_eq!(at.restart_count, Some(2));
    let past = inspect_on(&server.socket, TIMEOUT, INSPECT.len() - 1)
        .await
        .expect_err("past the cap")
        .to_string();
    assert_eq!(
        past,
        format!(
            "the container's inspect is larger than {} bytes",
            INSPECT.len() - 1
        )
    );
}

/// An answer that doesn't come within the timeout is bollard's
/// timeout; a socket nobody listens on, its connection error.
#[tokio::test]
async fn a_late_answer_and_no_daemon_are_bollards_errors() {
    let dir = tempfile::tempdir().expect("dir");
    let socket = dir.path().join("silent.sock");
    // Bound, never accepted: the request's head never comes back.
    let _listener = std::os::unix::net::UnixListener::bind(&socket).expect("bind");
    let version = bollard::API_DEFAULT_VERSION;
    let late = entries(
        &socket.display().to_string(),
        version,
        Duration::from_millis(50),
    )
    .await;
    assert!(matches!(late, Err(Error::RequestTimeoutError)), "{late:?}");
    let late = inspect_on(
        &socket.display().to_string(),
        Duration::from_millis(50),
        MAX_ANSWER,
    )
    .await;
    assert!(matches!(late, Err(Error::RequestTimeoutError)), "{late:?}");
    let gone = dir.path().join("gone.sock");
    let none = entries(&gone.display().to_string(), version, TIMEOUT).await;
    let none = none.expect_err("no daemon").to_string();
    assert!(
        none.starts_with("Error in the hyper legacy client: "),
        "{none}"
    );
}

/// A daemon that sends its answer's head and then nothing: the body's
/// read ends at the timeout, as bollard's timeout.
#[tokio::test]
async fn a_body_that_stalls_after_the_head_is_a_timeout() {
    use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
    let dir = tempfile::tempdir().expect("dir");
    let socket = dir.path().join("stall.sock");
    let listener = tokio::net::UnixListener::bind(&socket).expect("bind");
    tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.expect("accept");
        let mut request = Vec::new();
        let mut buf = [0u8; 1024];
        while !request.windows(4).any(|w| w == b"\r\n\r\n") {
            let read = stream.read(&mut buf).await.expect("request");
            assert_ne!(read, 0, "the request ended early");
            request.extend_from_slice(&buf[..read]);
        }
        stream
            .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 100\r\n\r\n[")
            .await
            .expect("head");
        // The connection stays open, the rest of the body never sent.
        std::future::pending::<()>().await;
        drop(stream);
    });
    let socket = socket.display().to_string();
    let read = entries(
        &socket,
        bollard::API_DEFAULT_VERSION,
        Duration::from_millis(200),
    );
    let ended = tokio::time::timeout(Duration::from_secs(5), read)
        .await
        .expect("the read ended at its own timeout");
    assert!(
        matches!(ended, Err(Error::RequestTimeoutError)),
        "{ended:?}"
    );
}

/// A body the daemon cuts short is bollard's own error for it, as its
/// list call returns it, not an I/O error.
#[tokio::test]
async fn a_body_cut_short_is_bollards_error() {
    use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
    let dir = tempfile::tempdir().expect("dir");
    let socket = dir.path().join("cut.sock");
    let listener = tokio::net::UnixListener::bind(&socket).expect("bind");
    tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.expect("accept");
        let mut request = Vec::new();
        let mut buf = [0u8; 1024];
        while !request.windows(4).any(|w| w == b"\r\n\r\n") {
            let read = stream.read(&mut buf).await.expect("request");
            assert_ne!(read, 0, "the request ended early");
            request.extend_from_slice(&buf[..read]);
        }
        stream
            .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 100\r\n\r\n[")
            .await
            .expect("head");
        // Closed with the body 99 bytes short.
    });
    let socket = socket.display().to_string();
    let ended = entries(&socket, bollard::API_DEFAULT_VERSION, TIMEOUT).await;
    assert!(
        matches!(ended, Err(Error::HyperResponseError { .. })),
        "{ended:?}"
    );
}

/// A list past the cap is refused, saying so; one at the cap is read.
#[tokio::test]
async fn a_list_past_the_cap_is_refused() {
    const LIST: &str = r#"[{"Id": "x"}]"#;
    let version = ClientVersion {
        major_version: 1,
        minor_version: 52,
    };
    let server = answering(StatusCode::OK, LIST);
    let at = entries_within(&server.socket, &version, TIMEOUT, LIST.len())
        .await
        .expect("at the cap");
    assert_eq!(at[0].id.as_deref(), Some("x"));
    let past = entries_within(&server.socket, &version, TIMEOUT, LIST.len() - 1)
        .await
        .expect_err("past the cap")
        .to_string();
    assert_eq!(
        past,
        format!("the container list is larger than {} bytes", LIST.len() - 1)
    );
    let server = answering(StatusCode::INTERNAL_SERVER_ERROR, r#"{"message": "boom"}"#);
    let past = entries_within(&server.socket, &version, TIMEOUT, 4)
        .await
        .expect_err("past the cap")
        .to_string();
    assert_eq!(past, "the daemon's error answer is larger than 4 bytes");
    assert_eq!(
        limit(MAX_ANSWER),
        "64 MiB",
        "a whole number of MiB reads as MiB"
    );
    assert_eq!(limit(0), "0 bytes");
    assert_eq!(limit((3 << 20) + 1), "3145729 bytes");
}
