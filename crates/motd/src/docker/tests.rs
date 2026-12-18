use super::*;
use sb_config::testing::{Answer, Fake};
use sb_docker::testing::{FakeEngine, Options};
use serde_json::json;

fn painted() -> Paint {
    let theme = sb_cli_core::theme::Theme::resolve(
        &sb_cli_core::theme::Palette::default(),
        sb_cli_core::theme::Profile::TrueColor,
    );
    Paint::new(&theme, true)
}

/// A container's inspect as dockerd answers it, with `state`.
fn container(n: u8, name: &str, state: &Value) -> Value {
    json!({
        "Id": format!("{n:02x}").repeat(32),
        "Name": format!("/{name}"),
        "State": state,
        "Config": { "Labels": {} },
        "NetworkSettings": { "Ports": {} },
    })
}

fn running(n: u8, name: &str) -> Value {
    container(
        n,
        name,
        &json!({ "Status": "running", "Running": true, "ExitCode": 0 }),
    )
}

/// Settings that reach `engine`, and Traefik at `traefik`.
fn settings(engine: &FakeEngine, traefik: &str) -> Settings {
    Settings {
        docker_host: Some(engine.host()),
        traefik_base: traefik.to_string(),
        ..Settings::default()
    }
}

fn engine(inspects: Vec<Value>) -> FakeEngine {
    FakeEngine::start(Options {
        inspects,
        ..Options::default()
    })
    .unwrap()
}

/// A loopback URL nothing listens on, with the socket that holds its
/// port: bound and never listening, so a connect to it is refused
/// (connect(2), `ECONNREFUSED`: "no one listening on the remote
/// address", <https://man7.org/linux/man-pages/man2/connect.2.html>) and,
/// while the caller keeps the socket, no other test's server can be given
/// the port, as a port bound and freed again could be. tokio's `TcpSocket`
/// binds without listening
/// (<https://docs.rs/tokio/1.54.1/tokio/net/struct.TcpSocket.html#method.bind>);
/// std's `TcpListener::bind` always listens. The port stays held because
/// the socket has no `SO_REUSEADDR` (tokio's `TcpSocket` leaves it off),
/// and Linux lets a second socket share the address only when both set it
/// (socket(7), <https://man7.org/linux/man-pages/man7/socket.7.html>);
/// the assertion below checks it.
fn refused() -> (tokio::net::TcpSocket, String) {
    let socket = tokio::net::TcpSocket::new_v4().expect("socket");
    socket
        .bind(std::net::SocketAddr::from((
            std::net::Ipv4Addr::LOCALHOST,
            0,
        )))
        .expect("bind");
    let addr = socket.local_addr().expect("addr");
    // The port is held: nothing else can bind it while the socket lives.
    let second = std::net::TcpListener::bind(addr).map(|_| ());
    assert_eq!(
        second.map_err(|e| e.kind()),
        Err(std::io::ErrorKind::AddrInUse),
        "{addr} not held"
    );
    (socket, format!("http://{addr}"))
}

/// A daemon at a socket that isn't there.
fn nowhere(dir: &tempfile::TempDir) -> Settings {
    Settings {
        docker_host: Some(format!("unix://{}", dir.path().join("none.sock").display())),
        traefik_base: "http://traefik.invalid".into(),
        ..Settings::default()
    }
}

#[test]
fn the_settings_come_from_the_environment() {
    let vars = |pairs: &'static [(&'static str, &'static str)]| {
        move |name: &str| {
            pairs
                .iter()
                .find(|(n, _)| *n == name)
                .map(|(_, v)| (*v).to_string())
        }
    };
    let none = Settings::from_vars(vars(&[]));
    assert_eq!(none.traefik_base, "http://traefik:8080");
    assert_eq!(none.proxy, Proxy::System);
    assert_eq!(none.docker_host, None);
    let empty = Settings::from_vars(vars(&[("SB_MOTD_TRAEFIK_URL", "")]));
    assert_eq!(empty.traefik_base, "http://traefik:8080");
    let set = Settings::from_vars(vars(&[
        ("SB_MOTD_TRAEFIK_URL", "http://fake"),
        ("DOCKER_HOST", "unix:///d.sock"),
        ("DOCKER_TLS_VERIFY", "1"),
        ("DOCKER_CERT_PATH", "/c"),
    ]));
    assert_eq!(
        set,
        Settings {
            docker_host: Some("unix:///d.sock".into()),
            tls_verify: Some("1".into()),
            cert_path: Some("/c".into()),
            traefik_base: "http://fake".into(),
            proxy: Proxy::System,
        }
    );
    assert_eq!(Settings::default().proxy, Proxy::Off);
    // A change detector (kept as one, the maintainer, 2026-11-26): sb-go's 3 s connect timeout.
    assert_eq!(TRAEFIK_CONNECT, Duration::from_secs(3));
}

/// The proxy setting reaches the client: an unusable proxy fails the
/// call, so the API reads as not accessible.
#[tokio::test]
async fn traefiks_call_takes_the_settings_proxy() {
    let engine = engine(vec![running(1, "traefik")]);
    let api = Fake::start().unwrap();
    api.script("/api/http/routers", Answer::json(200, "[]"));
    let mut proxied = settings(&engine, api.url());
    proxied.proxy = Proxy::Via("http://proxy.invalid:1".into());
    assert_eq!(
        traefik(&Containers::new(proxied), &Paint::plain())
            .await
            .text,
        "Traefik container is running but API is not accessible"
    );
    assert_eq!(api.seen(), Vec::new());
    // A proxy reqwest can't take builds no client: the same line, and
    // nothing asked.
    let mut broken = settings(&engine, api.url());
    broken.proxy = Proxy::Via("not a proxy url \u{0}".into());
    std::assert_matches!(traefik_client(&broken.proxy, true), Err(_));
    std::assert_matches!(traefik_client(&broken.proxy, false), Err(_));
    assert_eq!(
        traefik(&Containers::new(broken), &Paint::plain())
            .await
            .text,
        "Traefik container is running but API is not accessible"
    );
    assert_eq!(api.seen(), Vec::new());
}

/// Every state through `ps::status`: the Problem and Warn roles need
/// attention, the Idle ones (exited 0, created, paused) are counted
/// only (Difference 10).
#[tokio::test]
async fn containers_are_counted_and_the_ones_needing_attention_listed() {
    let engine = engine(vec![
        running(1, "plex"),
        container(2, "sonarr", &json!({ "Status": "exited", "ExitCode": 1 })),
        container(3, "radarr", &json!({ "Status": "exited", "ExitCode": 0 })),
        container(
            4,
            "authelia",
            &json!({ "Status": "running", "Running": true,
            "Health": { "Status": "unhealthy" } }),
        ),
        container(
            5,
            "lidarr",
            &json!({ "Status": "created", "Error": "port is taken" }),
        ),
        container(6, "paused", &json!({ "Status": "paused" })),
        container(7, "bazarr", &json!({ "Status": "restarting" })),
        container(
            8,
            "overseerr",
            &json!({ "Status": "running", "Running": true,
            "Health": { "Status": "starting" } }),
        ),
        container(9, "created", &json!({ "Status": "created" })),
    ]);
    let containers = Containers::new(settings(&engine, "http://traefik.invalid"));
    assert_eq!(
        docker(&containers, &Paint::plain()).await.text,
        "9 containers (3 running, 5 need attention)\n\
         authelia: running (unhealthy)\n\
         bazarr: restarting\n\
         lidarr: created (failed to start)\n\
         overseerr: running (starting)\n\
         sonarr: exited (code 1)"
    );
    let paint = painted();
    let text = docker(&containers, &paint).await.text;
    assert!(text.starts_with(&format!(
        "{} containers ({} running, {} need attention)\n",
        paint.warning("9"),
        paint.value("3"),
        paint.warning("5")
    )));
    assert!(text.ends_with(&format!("sonarr: {}", paint.error("exited (code 1)"))));
}

#[tokio::test]
async fn all_well_is_the_counts_alone() {
    let engine = engine(vec![
        running(1, "plex"),
        container(2, "radarr", &json!({ "Status": "exited", "ExitCode": 0 })),
    ]);
    let containers = Containers::new(settings(&engine, "http://traefik.invalid"));
    let paint = painted();
    assert_eq!(
        docker(&containers, &paint).await.text,
        format!(
            "{} containers ({} running)",
            paint.value("2"),
            paint.value("1")
        )
    );
}

#[tokio::test]
async fn no_containers_says_so() {
    let engine = engine(Vec::new());
    let containers = Containers::new(settings(&engine, "http://traefik.invalid"));
    assert_eq!(
        docker(&containers, &Paint::plain()).await.text,
        "Docker is running but no containers found"
    );
}

/// A failed inspect is a container needing attention, by short ID.
/// Only a container that isn't running is inspected (on API 1.52 and
/// later); one running at an older API is too.
#[tokio::test]
async fn a_failed_inspect_needs_attention() {
    // Stopped: a running container's row comes from the list, with
    // no inspect to fail.
    let mut failing = running(2, "sonarr");
    failing["State"]["Status"] = json!("exited");
    let id = failing["Id"].as_str().unwrap().to_string();
    let engine = FakeEngine::start(Options {
        inspects: vec![running(1, "plex"), failing],
        failing: [id].into_iter().collect(),
        ..Options::default()
    })
    .unwrap();
    let containers = Containers::new(settings(&engine, "http://traefik.invalid"));
    assert_eq!(
        docker(&containers, &Paint::plain()).await.text,
        "2 containers (1 running, 1 need attention)\n020202020202: inspect failed"
    );
    let failing = running(2, "sonarr");
    let id = failing["Id"].as_str().unwrap().to_string();
    let engine = FakeEngine::start(Options {
        api_versions: ((1, 40), (1, 51)),
        inspects: vec![running(1, "plex"), failing],
        failing: [id].into_iter().collect(),
        ..Options::default()
    })
    .unwrap();
    let containers = Containers::new(settings(&engine, "http://traefik.invalid"));
    assert_eq!(
        docker(&containers, &Paint::plain()).await.text,
        "2 containers (1 running, 1 need attention)\n020202020202: inspect failed"
    );
}

#[tokio::test]
async fn a_list_that_fails_says_the_list_is_unavailable() {
    let engine = FakeEngine::start(Options {
        list: Some(json!({ "not": "a list" })),
        ..Options::default()
    })
    .unwrap();
    let containers = Containers::new(settings(&engine, "http://traefik.invalid"));
    assert_eq!(
        docker(&containers, &Paint::plain()).await.text,
        "Docker is running but container list is unavailable"
    );
    assert_eq!(
        traefik(&containers, &Paint::plain()).await.text,
        "Traefik container is not running"
    );
}

/// A socket that answers with a permission error (Difference 33): both
/// sections name it and the socket, in the error colour; neither says
/// the daemon is down.
#[tokio::test]
async fn a_denied_socket_is_named_as_a_permission_error() {
    let containers = Containers {
        settings: Settings::default(),
        listing: OnceCell::new_with(Some(Err(Down::Denied(
            "Docker's socket (/run/docker.sock)".into(),
        )))),
        client: OnceCell::new(),
        limit: LIMIT,
    };
    let text = "Error: permission denied on Docker's socket (/run/docker.sock)";
    assert_eq!(docker(&containers, &Paint::plain()).await.text, text);
    assert_eq!(traefik(&containers, &Paint::plain()).await.text, text);
    let paint = painted();
    assert_eq!(docker(&containers, &paint).await.text, paint.error(text));
    assert_eq!(traefik(&containers, &paint).await.text, paint.error(text));
}

/// A failed connection to a Unix socket is a permission error when
/// its chain holds EACCES or EPERM, or, for bollard's "socket not
/// found" (no OS error), when a `stat` of the path is refused; anything
/// else, and any other address, stays unreachable with its cause.
#[test]
fn a_failed_connection_is_denied_only_on_a_permission_error() {
    /// An error around `cause`, as sb-docker's context wraps bollard's.
    #[derive(Debug, thiserror::Error)]
    #[error("couldn't reach Docker")]
    struct Wrapped(#[source] std::io::Error);
    let socket = "unix:///run/docker.sock";
    let named = Down::Denied("Docker's socket (/run/docker.sock)".into());
    let fine = |_: &std::path::Path| Ok(());
    let refused =
        |_: &std::path::Path| Err(std::io::Error::from(std::io::ErrorKind::PermissionDenied));
    let eacces = Wrapped(std::io::Error::from(std::io::ErrorKind::PermissionDenied));
    assert_eq!(connect_failure(socket, "x".into(), &eacces, fine), named);
    let eperm = Wrapped(std::io::Error::from_raw_os_error(1));
    assert_eq!(connect_failure(socket, "x".into(), &eperm, fine), named);
    // bollard's "socket not found" holds no OS error: the stat decides.
    let not_found = std::fmt::Error;
    assert_eq!(
        connect_failure(socket, "x".into(), &not_found, refused),
        named
    );
    assert_eq!(
        connect_failure(socket, "gone".into(), &not_found, fine),
        Down::Unreachable("gone".into())
    );
    let missing = Wrapped(std::io::Error::from(std::io::ErrorKind::NotFound));
    assert_eq!(
        connect_failure(socket, "gone".into(), &missing, fine),
        Down::Unreachable("gone".into())
    );
    assert_eq!(
        connect_failure("tcp://docker:2375", "gone".into(), &eacces, refused),
        Down::Unreachable("gone".into())
    );
}

/// No daemon, or settings sb refuses: `Error: <cause>`, and Traefik
/// says Docker isn't running.
#[tokio::test]
async fn an_unreachable_daemon_shows_its_cause() {
    let dir = tempfile::tempdir().unwrap();
    let containers = Containers::new(nowhere(&dir));
    let paint = painted();
    let text = docker(&containers, &Paint::plain()).await.text;
    assert!(
        text.starts_with("Error: couldn't reach Docker at unix://"),
        "{text}"
    );
    assert!(!text.contains('\n'));
    assert!(docker(&containers, &paint).await.text.starts_with("\x1b["));
    assert_eq!(
        traefik(&containers, &Paint::plain()).await.text,
        "Docker service is not running"
    );
    let refused = Containers::new(Settings {
        tls_verify: Some("1".into()),
        ..Settings::default()
    });
    assert_eq!(
        docker(&refused, &Paint::plain()).await.text,
        "Error: DOCKER_TLS_VERIFY is set, but sb talks to Docker without TLS"
    );
}

/// The two sections share one listing: the daemon is listed once.
#[tokio::test]
async fn both_sections_read_one_listing() {
    let engine = engine(vec![running(1, "plex")]);
    let containers = Containers::new(settings(&engine, "http://traefik.invalid"));
    let plain = Paint::plain();
    let (shown, routers) = tokio::join!(docker(&containers, &plain), traefik(&containers, &plain));
    assert_eq!(shown.text, "1 containers (1 running)");
    assert_eq!(routers.text, "Traefik container is not running");
    let lists = engine
        .paths()
        .iter()
        .filter(|path| path.contains("/containers/json"))
        .count();
    assert_eq!(lists, 1);
}

/// A daemon that takes the connection and never answers: after the
/// limit the list reads as unavailable, as sb-go's `docker ps` past
/// its 5 s did.
#[tokio::test]
async fn a_daemon_that_never_answers_is_given_up_on() {
    let dir = tempfile::tempdir().unwrap();
    let socket = dir.path().join("docker.sock");
    // Bound, never accepted: the connection waits in the backlog.
    let _listener = std::os::unix::net::UnixListener::bind(&socket).unwrap();
    let containers = Containers::within(
        Settings {
            docker_host: Some(format!("unix://{}", socket.display())),
            ..Settings::default()
        },
        Duration::from_millis(200),
    );
    let start = std::time::Instant::now();
    assert_eq!(
        docker(&containers, &Paint::plain()).await.text,
        "Docker is running but container list is unavailable"
    );
    assert_eq!(
        traefik(&containers, &Paint::plain()).await.text,
        "Traefik container is not running"
    );
    assert!(
        start.elapsed() < Duration::from_secs(5),
        "{:?}",
        start.elapsed()
    );
    // A change detector (kept as one, the maintainer, 2026-11-26): sb-go's 5 s limit.
    assert_eq!(LIMIT, Duration::from_secs(5));
}

/// A paused or restarting Traefik is listed by `docker ps`, so its API
/// is asked, as sb-go asked it.
#[tokio::test]
async fn a_restarting_traefik_is_still_asked() {
    for state in ["paused", "restarting"] {
        let engine = engine(vec![container(1, "traefik", &json!({ "Status": state }))]);
        let (_held, url) = refused();
        let containers = Containers::new(settings(&engine, &url));
        assert_eq!(
            traefik(&containers, &Paint::plain()).await.text,
            "Traefik container is running but API is not accessible",
            "{state}"
        );
    }
}

/// The `traefik` container must be running, by its exact name.
#[tokio::test]
async fn traefik_needs_its_container_running() {
    for inspects in [
        vec![running(1, "traefik2"), running(2, "my-traefik")],
        vec![container(
            1,
            "traefik",
            &json!({ "Status": "exited", "ExitCode": 0 }),
        )],
    ] {
        let engine = engine(inspects);
        let containers = Containers::new(settings(&engine, "http://traefik.invalid"));
        assert_eq!(
            traefik(&containers, &Paint::plain()).await.text,
            "Traefik container is not running"
        );
    }
}

/// Traefik's routers from a fake API: errors in each of the forms
/// sb-go reads, a disabled router, and healthy ones.
#[tokio::test]
async fn routers_are_counted_and_the_ones_needing_attention_listed() {
    let engine = engine(vec![running(1, "traefik")]);
    let api = Fake::start().unwrap();
    api.script(
        "/api/http/routers",
        Answer::json(
            200,
            r#"[
                  {"name":"plex@docker","status":"enabled"},
                  {"name":"sonarr@docker","status":"enabled","error":["  ","middleware \"x\" does not exist"]},
                  {"name":"radarr@docker","status":"disabled"},
                  {"name":"api@internal","status":"enabled","error":null},
                  {"name":"bad\u001b[2J@docker","status":"enabled","error":"  no service  "}
                ]"#,
        ),
    );
    let containers = Containers::new(settings(&engine, &format!("{}/", api.url())));
    assert_eq!(
        traefik(&containers, &Paint::plain()).await.text,
        "5 routers (2 active, 3 need attention)\n\
         sonarr@docker: middleware \"x\" does not exist\n\
         radarr@docker: router is disabled\n\
         bad@docker: no service"
    );
    let seen = api.seen();
    assert_eq!(seen.len(), 1);
    assert_eq!(
        (seen[0].method.as_str(), seen[0].target.as_str()),
        ("GET", "/api/http/routers")
    );
}

/// `--share` over Traefik's line (criterion 7): a router's error
/// naming the user's domain and an address shows them masked, the
/// router names kept.
#[tokio::test]
async fn shared_router_errors_mask_hosts_and_addresses() {
    let engine = engine(vec![running(1, "traefik")]);
    let api = Fake::start().unwrap();
    api.script(
        "/api/http/routers",
        Answer::json(
            200,
            r#"[{"name":"plex-secure@docker","status":"enabled","error":"unable to obtain ACME certificate for domains \"plex.mine.io\" from 203.0.113.5"}]"#,
        ),
    );
    let containers = Containers::new(settings(&engine, &format!("{}/", api.url())));
    let line = traefik(&containers, &Paint::plain()).await.text;
    assert_eq!(
        crate::redact::Share::default().mask(&line, true),
        "1 routers (0 active, 1 need attention)\n\
         plex-secure@docker: unable to obtain ACME certificate for domains \"[HOST]\" from xxx.xxx.xxx.xxx"
    );
}

#[tokio::test]
async fn healthy_routers_are_the_counts_alone() {
    let engine = engine(vec![running(1, "traefik")]);
    let api = Fake::start().unwrap();
    api.script(
        "/api/http/routers",
        Answer::json(
            200,
            r#"[{"name":"a","status":"enabled","extra":1},{"name":null}]"#,
        ),
    );
    let containers = Containers::new(settings(&engine, api.url()));
    let paint = painted();
    assert_eq!(
        traefik(&containers, &paint).await.text,
        format!("{} routers ({} active)", paint.value("2"), paint.value("2"))
    );
}

/// No routers, an answer that isn't JSON (Difference 11), and an API
/// that refuses the connection.
#[tokio::test]
async fn traefiks_other_answers() {
    let engine = engine(vec![running(1, "traefik")]);
    let api = Fake::start().unwrap();
    let containers = Containers::new(settings(&engine, api.url()));
    // The fake serves its answers in order.
    for body in ["[]", "  \n", ""] {
        api.script("/api/http/routers", Answer::json(200, body));
    }
    api.script(
        "/api/http/routers",
        Answer::new(404, "404 page not found\n"),
    );
    api.script("/api/http/routers", Answer::json(200, r#"[{"name":5}]"#));
    for body in ["[]", "  \n", ""] {
        assert_eq!(
            traefik(&containers, &Paint::plain()).await.text,
            "Traefik is running with no routers configured",
            "{body:?}"
        );
    }
    assert_eq!(
        traefik(&containers, &Paint::plain()).await.text,
        "Error: unexpected answer from Traefik (HTTP 404)"
    );
    let paint = painted();
    assert_eq!(
        traefik(&containers, &paint).await.text,
        paint.error("Error: unexpected answer from Traefik (HTTP 200)")
    );
    let (_held, url) = refused();
    let refused = Containers::new(settings(&engine, &url));
    assert_eq!(
        traefik(&refused, &Paint::plain()).await.text,
        "Traefik container is running but API is not accessible"
    );
}

/// sb-go's `extractTraefikRouterError`, form by form.
#[test]
fn router_errors_read_as_sb_go_reads_them() {
    let cases = [
        (json!(null), ""),
        (json!("  text  "), "text"),
        (json!([]), ""),
        (json!(["", " second "]), "second"),
        (json!({ "message": " m " }), "m"),
        (json!({ "b": 1, "a": "x" }), r#"{"a":"x","b":1}"#),
        (json!({ "message": 7 }), r#"{"message":7}"#),
        (json!(42), "42"),
        (json!(true), "true"),
        (json!([1, "x"]), r#"[1,"x"]"#),
        // Go's `json.Marshal` sorts a map's keys, nested ones too.
        (
            json!([{ "b": 1, "a": { "d": 2, "c": 3 } }]),
            r#"[{"a":{"c":3,"d":2},"b":1}]"#,
        ),
    ];
    for (raw, shown) in cases {
        assert_eq!(router_error(&raw), shown, "{raw}");
    }
}

// --- certificates (decision 27) ---

fn http(status: u16) -> StatusCode {
    StatusCode::from_u16(status).unwrap()
}

/// The run's clock in the certificates tests.
fn now() -> jiff::Timestamp {
    "2026-11-17T12:00:00Z".parse().expect("now")
}

/// `now` moved by `seconds`, as Traefik writes a `notAfter`.
fn after(seconds: i64) -> String {
    now()
        .checked_add(jiff::SignedDuration::from_secs(seconds))
        .expect("time")
        .to_string()
}

const DAY: i64 = 86_400;

/// A fake Traefik with these counts and this first `notAfter` (none:
/// the certificates request answers 404).
fn certificate_api(overview: &str, first: Option<&str>) -> Fake {
    let api = Fake::start().unwrap();
    api.script("/api/overview", Answer::json(200, overview));
    match first {
        Some(not_after) => api.script(
            "/api/certificates",
            Answer::json(
                200,
                format!(r#"[{{"commonName":"x.example","notAfter":"{not_after}"}}]"#),
            ),
        ),
        None => api.script(
            "/api/certificates",
            Answer::json(404, "404 page not found\n"),
        ),
    }
    api
}

fn counts(total: u32, warnings: u32, errors: u32) -> String {
    format!(
        r#"{{"http":{{"routers":{{"total":3,"warnings":0,"errors":0}}}},"certificates":{{"total":{total},"warnings":{warnings},"errors":{errors}}}}}"#
    )
}

/// The line Traefik's answers make, plain, with `traefik` running.
async fn certificate_line(api: &Fake, paint: &Paint) -> String {
    let engine = engine(vec![running(1, "traefik")]);
    let containers = Containers::new(settings(&engine, api.url()));
    certificates_at(&containers, paint, now()).await.text
}

/// Each form of the line (the motd spec, Certificates): all valid,
/// some expiring soon, some expired, one certificate, the days in each
/// direction, and none served.
#[tokio::test]
async fn the_certificates_line_reads_each_case() {
    let cases: [(&str, String, Option<String>); 10] = [
        ("all valid", counts(3, 0, 0), Some(after(38 * DAY + 3600))),
        ("expiring", counts(3, 1, 0), Some(after(12 * DAY + 60))),
        ("expired", counts(3, 1, 1), Some(after(-3 * DAY - 3600))),
        ("one", counts(1, 0, 0), Some(after(61 * DAY))),
        ("in one day", counts(1, 1, 0), Some(after(DAY + 300))),
        ("today", counts(1, 1, 0), Some(after(5 * 3600))),
        ("expired today", counts(1, 0, 1), Some(after(-2 * 3600))),
        ("one day ago", counts(2, 0, 1), Some(after(-DAY - 3600))),
        ("none served", counts(0, 0, 0), None),
        ("no first", counts(3, 0, 0), None),
    ];
    let mut shown = Vec::new();
    for (name, overview, first) in cases {
        let api = certificate_api(&overview, first.as_deref());
        shown.push(format!(
            "{name}: {}",
            certificate_line(&api, &Paint::plain()).await
        ));
    }
    insta::assert_snapshot!(shown.join("\n"), @r"
        all valid: 3 certificates (3 valid), next expires in 38 days
        expiring: 3 certificates (2 valid, 1 expiring soon), next expires in 12 days
        expired: 3 certificates (1 valid, 1 expiring soon, 1 expired), earliest expired 3 days ago
        one: 1 certificate (1 valid), next expires in 61 days
        in one day: 1 certificate (1 expiring soon), next expires in 1 day
        today: 1 certificate (1 expiring soon), next expires today
        expired today: 1 certificate (1 expired), earliest expired today
        one day ago: 2 certificates (1 valid, 1 expired), earliest expired 1 day ago
        none served: Traefik is serving no certificates
        no first: 3 certificates (3 valid)
        ");
}

/// The colours are the Traefik line's slots: the counts in the value
/// colour when all are valid; an expiring count, its total and its
/// days in the warning colour; an expired count, its total and its
/// days in the error colour.
#[tokio::test]
async fn the_certificates_line_takes_the_traefik_lines_colours() {
    let paint = painted();
    let api = certificate_api(&counts(3, 0, 0), Some(&after(38 * DAY)));
    assert_eq!(
        certificate_line(&api, &paint).await,
        format!(
            "{} certificates ({} valid), next expires in {} days",
            paint.value("3"),
            paint.value("3"),
            paint.value("38")
        )
    );
    let api = certificate_api(&counts(3, 1, 0), Some(&after(12 * DAY)));
    assert_eq!(
        certificate_line(&api, &paint).await,
        format!(
            "{} certificates ({} valid, {} expiring soon), next expires in {} days",
            paint.warning("3"),
            paint.value("2"),
            paint.warning("1"),
            paint.warning("12")
        )
    );
    let api = certificate_api(&counts(3, 1, 1), Some(&after(-3 * DAY)));
    assert_eq!(
        certificate_line(&api, &paint).await,
        format!(
            "{} certificates ({} valid, {} expiring soon, {} expired), earliest expired {} days ago",
            paint.error("3"),
            paint.value("1"),
            paint.warning("1"),
            paint.error("1"),
            paint.error("3")
        )
    );
}

/// Hidden where the Traefik line already says why, or where Traefik
/// has no certificates to count (before v3.7.0, or no TLS manager).
#[tokio::test]
async fn the_certificates_line_hides_when_there_is_nothing_to_count() {
    let api = certificate_api(r#"{"http":{"routers":{"total":1}}}"#, None);
    assert_eq!(certificate_line(&api, &Paint::plain()).await, "");
    // Traefik isn't running: no request at all.
    let idle = engine(vec![]);
    let api = certificate_api(&counts(3, 0, 0), Some(&after(38 * DAY)));
    let containers = Containers::new(settings(&idle, api.url()));
    assert_eq!(
        certificates_at(&containers, &Paint::plain(), now())
            .await
            .text,
        ""
    );
    assert_eq!(api.seen(), [] as [sb_config::testing::Seen; 0]);
    // Traefik's API isn't there.
    let (_held, url) = refused();
    let up = engine(vec![running(1, "traefik")]);
    let containers = Containers::new(settings(&up, &url));
    assert_eq!(
        certificates_at(&containers, &Paint::plain(), now())
            .await
            .text,
        ""
    );
}

/// An overview that isn't Traefik's JSON is Difference 11's error; a
/// first certificate whose date doesn't parse leaves the counts alone.
#[tokio::test]
async fn the_certificates_line_reads_unexpected_answers() {
    let api = Fake::start().unwrap();
    api.script("/api/overview", Answer::json(500, "oops"));
    assert_eq!(
        certificate_line(&api, &Paint::plain()).await,
        "Error: unexpected answer from Traefik (HTTP 500)"
    );
    let api = certificate_api(&counts(3, 0, 0), Some("not a date"));
    assert_eq!(
        certificate_line(&api, &Paint::plain()).await,
        "3 certificates (3 valid)"
    );
    // A list that isn't JSON, or holds no certificate: the counts alone.
    for body in ["oops", "[]", r#"[{"commonName":"x"}]"#] {
        let api = Fake::start().unwrap();
        api.script("/api/overview", Answer::json(200, counts(3, 0, 0)));
        api.script("/api/certificates", Answer::json(200, body));
        assert_eq!(
            certificate_line(&api, &Paint::plain()).await,
            "3 certificates (3 valid)",
            "{body}"
        );
    }
}

/// At Traefik's edges: exactly 30 days left is no longer a warning,
/// and a certificate that expires this second hasn't expired yet.
#[tokio::test]
async fn the_certificates_line_at_traefiks_edges() {
    let paint = painted();
    let api = certificate_api(&counts(1, 0, 0), Some(&after(30 * DAY)));
    assert_eq!(
        certificate_line(&api, &paint).await,
        format!(
            "{} certificate ({} valid), next expires in {} days",
            paint.value("1"),
            paint.value("1"),
            paint.value("30")
        )
    );
    let api = certificate_api(&counts(1, 1, 0), Some(&after(0)));
    assert_eq!(
        certificate_line(&api, &paint).await,
        format!(
            "{} certificate ({} expiring soon), next expires {}",
            paint.warning("1"),
            paint.warning("1"),
            paint.warning("today")
        )
    );
}

/// The platform's roots only where a certificate may be verified: an
/// https base, or any proxy (it may be an https one). Saltbox's plain
/// base with no proxy variable has none, and still reaches Traefik.
#[tokio::test]
async fn traefiks_client_loads_roots_only_for_https_or_a_proxy() {
    let none = |_: &str| None::<String>;
    let set = |name: &str| (name == "http_proxy").then(|| "http://198.51.100.7:3128".to_string());
    assert!(!needs_roots(["http://traefik:8080"], &Proxy::System, none));
    assert!(!needs_roots(["HTTP://traefik:8080"], &Proxy::Off, set));
    assert!(!needs_roots(["http:traefik:8080"], &Proxy::Off, none));
    assert!(needs_roots(["http://traefik:8080"], &Proxy::System, set));
    assert!(needs_roots(
        ["http://traefik:8080"],
        &Proxy::Via("http://p:1".into()),
        none
    ));
    assert!(needs_roots(
        ["https://traefik.example.com"],
        &Proxy::Off,
        none
    ));
    assert!(needs_roots(["traefik:8080"], &Proxy::Off, none));
    // The providers' instances: roots when any one isn't plain http.
    assert!(!needs_roots(
        ["http://a:1", "http://b:2/x"],
        &Proxy::Off,
        none
    ));
    assert!(needs_roots(["http://a:1", "https://b"], &Proxy::Off, none));
    assert!(needs_roots(["https://b", "http://a:1"], &Proxy::Off, none));
    assert!(!needs_roots([], &Proxy::Off, none));
    assert!(needs_roots([], &Proxy::Via("http://p:1".into()), none));
    for name in HTTP_PROXY_VARS {
        assert!(needs_roots(
            ["http://traefik:8080"],
            &Proxy::System,
            |var: &str| { (var == name).then_some("http://p:1") }
        ));
    }
    assert!(!needs_roots(
        ["http://traefik:8080"],
        &Proxy::System,
        |var: &str| { (var == "HTTPS_PROXY").then_some("http://p:1") }
    ));
    let engine = engine(vec![running(1, "traefik")]);
    let api = Fake::start().unwrap();
    api.script("/api/http/routers", Answer::json(200, "[]"));
    let containers = Containers::new(settings(&engine, api.url()));
    traefik(&containers, &Paint::plain()).await;
    assert_eq!(api.seen().len(), 1);
}

/// The section's job, on the host's clock.
#[tokio::test]
async fn the_certificates_section_reads_the_clock() {
    let in_400 = jiff::Timestamp::now()
        .checked_add(jiff::SignedDuration::from_hours(400 * 24 + 1))
        .expect("time")
        .to_string();
    let api = certificate_api(&counts(1, 0, 0), Some(&in_400));
    let engine = engine(vec![running(1, "traefik")]);
    let containers = Containers::new(settings(&engine, api.url()));
    assert_eq!(
        certificates(&containers, &Paint::plain()).await.text,
        "1 certificate (1 valid), next expires in 400 days"
    );
}

/// The two requests: the overview, and one certificate, the first to
/// expire (Traefik sorts by `notAfter`, ascending by default).
#[tokio::test]
async fn the_certificates_line_asks_for_the_first_to_expire() {
    let api = certificate_api(&counts(3, 0, 0), Some(&after(38 * DAY)));
    certificate_line(&api, &Paint::plain()).await;
    let mut targets: Vec<String> = api.seen().into_iter().map(|seen| seen.target).collect();
    targets.sort();
    assert_eq!(
        targets,
        [
            "/api/certificates?sortBy=validUntil&per_page=1",
            "/api/overview"
        ]
    );
}

/// The routers and the certificates take one client between them,
/// built once for all three requests.
#[tokio::test]
async fn traefiks_requests_share_one_client() {
    let engine = engine(vec![running(1, "traefik")]);
    let api = certificate_api(&counts(3, 0, 0), Some(&after(38 * DAY)));
    api.script("/api/http/routers", Answer::json(200, "[]"));
    let containers = Containers::new(settings(&engine, api.url()));
    traefik(&containers, &Paint::plain()).await;
    // Built by the routers' request, before this test asks for it.
    assert!(containers.client.initialized());
    let first: *const reqwest::Client = containers.client().await.as_ref().unwrap();
    certificates_at(&containers, &Paint::plain(), now()).await;
    let second: *const reqwest::Client = containers.client().await.as_ref().unwrap();
    assert_eq!(first, second);
}

// --- `--json` (motd spec, `--json`) ---

/// Docker's value: the counts and each container needing attention.
#[tokio::test]
async fn dockers_value_counts_and_lists_attention() {
    // Stopped: a running container's row comes from the list, with
    // no inspect to fail.
    let mut failing = running(2, "sonarr");
    failing["State"]["Status"] = json!("exited");
    let id = failing["Id"].as_str().unwrap().to_string();
    let engine = FakeEngine::start(Options {
        inspects: vec![running(1, "plex"), failing],
        failing: [id].into_iter().collect(),
        ..Options::default()
    })
    .unwrap();
    let containers = Containers::new(settings(&engine, "http://traefik.invalid"));
    assert_eq!(
        docker(&containers, &Paint::plain()).await.json,
        crate::Json::Value(json!({
            "total": 2,
            "running": 1,
            "need_attention": [{"name": "020202020202", "status": "inspect failed"}],
        }))
    );
    let plain = Paint::plain();
    let (_, routers) = tokio::join!(docker(&containers, &plain), traefik(&containers, &plain));
    assert_eq!(
        routers.json,
        crate::Json::Value(json!({
            "running": false,
            "total": null,
            "active": null,
            "need_attention": [],
            "text": "Traefik container is not running",
        }))
    );
}

/// Traefik's value: the routers counted, each needing attention with
/// its problem; an answer that isn't the routers is an error.
#[test]
fn traefiks_value_counts_the_routers() {
    let body =
        br#"[{"name":"a@docker","status":"enabled"},{"name":"b@docker","status":"disabled"}]"#;
    assert_eq!(
        routers(http(200), body, &Paint::plain()).json,
        crate::Json::Value(json!({
            "running": true,
            "total": 2,
            "active": 1,
            "need_attention": [{"name": "b@docker", "problem": "router is disabled"}],
            "text": "2 routers (1 active, 1 need attention)\nb@docker: router is disabled",
        }))
    );
    assert_eq!(
        routers(http(502), b"<html>", &Paint::plain()).json,
        crate::Json::Error("Error: unexpected answer from Traefik (HTTP 502)".to_owned())
    );
    assert!(matches!(
        routers(http(200), b"[]", &Paint::plain()).json,
        crate::Json::Value(value) if value["total"] == 0
    ));
}

/// Certificates' value: the counts, the first `notAfter` and the days
/// to it, below 0 once passed; none served has no date.
#[test]
fn certificates_value_has_the_counts_and_the_first_date() {
    let overview = br#"{"certificates":{"total":3,"warnings":1,"errors":1}}"#;
    let first: jiff::Timestamp = after(-2 * DAY - 60).parse().unwrap();
    let (out, counted) =
        certificates_line(http(200), overview, Some(first), now(), &Paint::plain());
    assert!(counted);
    assert_eq!(
        out.json,
        crate::Json::Value(json!({
            "total": 3,
            "valid": 1,
            "expiring_soon": 1,
            "expired": 1,
            "first_not_after": first.to_string(),
            // Rounded down: 2 days and a minute ago is -3.
            "days": -3,
        }))
    );
    let days = |seconds: i64| {
        let at: jiff::Timestamp = after(seconds).parse().unwrap();
        certificates_line(http(200), overview, Some(at), now(), &Paint::plain())
            .0
            .json
    };
    for (seconds, expected) in [
        (-12 * 3600, -1),
        (-1, -1),
        (0, 0),
        (DAY - 1, 0),
        (38 * DAY, 38),
    ] {
        assert!(
            matches!(days(seconds), crate::Json::Value(ref v) if v["days"] == expected),
            "{seconds}: {:?}",
            days(seconds)
        );
    }
    let none = br#"{"certificates":{"total":0,"warnings":0,"errors":0}}"#;
    assert_eq!(
        certificates_line(http(200), none, None, now(), &Paint::plain())
            .0
            .json,
        crate::Json::Value(json!({
            "total": 0,
            "valid": 0,
            "expiring_soon": 0,
            "expired": 0,
            "first_not_after": null,
            "days": null,
        }))
    );
    assert_eq!(
        certificates_line(http(200), b"{}", None, now(), &Paint::plain())
            .0
            .json,
        crate::Json::Empty
    );
}

/// An answer that isn't a success is the error line, whatever its
/// body: a JSON error isn't an overview without certificates, nor an
/// empty one a Traefik without routers.
#[test]
fn traefiks_failed_answers_are_errors() {
    let (out, counted) = certificates_line(
        http(401),
        br#"{"message":"x"}"#,
        None,
        now(),
        &Paint::plain(),
    );
    assert!(!counted);
    assert_eq!(
        out.json,
        crate::Json::Error("Error: unexpected answer from Traefik (HTTP 401)".to_owned())
    );
    assert_eq!(
        routers(http(500), b"", &Paint::plain()).json,
        crate::Json::Error("Error: unexpected answer from Traefik (HTTP 500)".to_owned())
    );
    assert_eq!(
        routers(http(404), b"[]", &Paint::plain()).json,
        crate::Json::Error("Error: unexpected answer from Traefik (HTTP 404)".to_owned())
    );
    // Any success reads its body.
    assert!(matches!(
        routers(http(299), b"[]", &Paint::plain()).json,
        crate::Json::Value(value) if value["total"] == 0
    ));
    let none = br#"{"certificates":{"total":0,"warnings":0,"errors":0}}"#;
    assert!(matches!(
        certificates_line(http(299), none, None, now(), &Paint::plain()).0.json,
        crate::Json::Value(value) if value["total"] == 0
    ));
}
