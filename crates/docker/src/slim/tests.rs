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
        limit(MAX_LIST),
        "64 MiB",
        "a whole number of MiB reads as MiB"
    );
    assert_eq!(limit(0), "0 bytes");
    assert_eq!(limit((3 << 20) + 1), "3145729 bytes");
}
