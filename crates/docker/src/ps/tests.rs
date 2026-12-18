use super::*;
use crate::testing::fixture_rows;
use bollard::models::{ContainerStateStatusEnum as S, Health, HealthStatusEnum as H, PortBinding};

fn state(status: Option<S>, health: Option<H>) -> ContainerState {
    ContainerState {
        status,
        health: health.map(|status| Health {
            status: Some(status),
            ..Health::default()
        }),
        ..ContainerState::default()
    }
}

fn exited(code: i64, oom: bool) -> ContainerState {
    stopped_as(S::EXITED, code, oom)
}

fn stopped_as(word: S, code: i64, oom: bool) -> ContainerState {
    ContainerState {
        exit_code: Some(code),
        oom_killed: Some(oom),
        ..state(Some(word), None)
    }
}

/// Every row of the spec's status table.
#[test]
fn running_states_follow_their_health() {
    let cases = [
        (Some(H::HEALTHY), "running (healthy)", Role::Ok),
        (Some(H::STARTING), "running (starting)", Role::Warn),
        (Some(H::UNHEALTHY), "running (unhealthy)", Role::Problem),
        (Some(H::NONE), "running", Role::Ok),
        (Some(H::EMPTY), "running", Role::Ok),
        (None, "running", Role::Ok),
    ];
    for (health, text, role) in cases {
        assert_eq!(
            status(&state(Some(S::RUNNING), health)),
            (text.to_string(), role),
            "{health:?}"
        );
    }
}

/// An exit code decides whether a stopped container is a problem.
#[test]
fn exited_containers_name_their_code() {
    assert_eq!(status(&exited(0, false)), ("exited".into(), Role::Idle));
    assert_eq!(
        status(&exited(137, false)),
        ("exited (code 137)".into(), Role::Problem)
    );
    assert_eq!(
        status(&exited(137, true)),
        ("exited (out of memory)".into(), Role::Problem)
    );
}

/// Podman's `stopped` follows the same rule under its own word.
#[test]
fn stopped_containers_name_their_code() {
    let stopped = |code, oom| status(&stopped_as(S::STOPPED, code, oom));
    assert_eq!(stopped(0, false), ("stopped".into(), Role::Idle));
    assert_eq!(
        stopped(1, false),
        ("stopped (code 1)".into(), Role::Problem)
    );
    assert_eq!(
        stopped(137, true),
        ("stopped (out of memory)".into(), Role::Problem)
    );
}

/// A failed first start leaves the container `created` with its error
/// (moby's daemon/start.go; platform note).
#[test]
fn a_failed_start_is_a_problem() {
    let failed = ContainerState {
        error: Some("port is already allocated".into()),
        exit_code: Some(128),
        ..state(Some(S::CREATED), None)
    };
    assert_eq!(
        status(&failed),
        ("created (failed to start)".into(), Role::Problem)
    );
    let empty_error = ContainerState {
        error: Some(String::new()),
        ..state(Some(S::CREATED), None)
    };
    assert_eq!(status(&empty_error), ("created".into(), Role::Idle));
}

#[test]
fn the_other_states() {
    let cases = [
        (Some(S::CREATED), "created", Role::Idle),
        (Some(S::PAUSED), "paused", Role::Idle),
        (Some(S::RESTARTING), "restarting", Role::Problem),
        (Some(S::DEAD), "dead", Role::Problem),
        (Some(S::REMOVING), "removing", Role::Warn),
        (Some(S::STOPPING), "stopping", Role::Warn),
        (Some(S::EMPTY), "unknown", Role::Warn),
        (None, "unknown", Role::Warn),
    ];
    for (s, text, role) in cases {
        assert_eq!(status(&state(s, None)), (text.to_string(), role), "{s:?}");
    }
}

fn labels(pairs: &[(&str, &str)]) -> HashMap<String, String> {
    pairs
        .iter()
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect()
}

/// sb-go's rule: the service's load-balancer port, not the `-http`
/// redirect services; empty values dropped, deduplicated, numbers in
/// numeric order, then any other text.
#[test]
fn traefik_ports_follow_sb_go_rule() {
    let l = labels(&[
        (
            "traefik.http.services.plex.loadbalancer.server.port",
            "32400",
        ),
        (
            "traefik.http.services.plex-http.loadbalancer.server.port",
            "80",
        ),
        ("traefik.http.services.web.loadbalancer.server.port", "8080"),
        ("traefik.http.services.api.loadbalancer.server.port", "8080"),
        ("traefik.http.services.alt.loadbalancer.server.port", "900"),
        ("traefik.http.services.odd.loadbalancer.server.port", "web"),
        ("traefik.http.services.none.loadbalancer.server.port", ""),
        ("traefik.http.routers.plex.rule", "Host(`x`)"),
        ("com.example.loadbalancer.server.port", "1"),
    ]);
    assert_eq!(traefik_ports(&l), ["900", "8080", "32400", "web"]);
    assert_eq!(traefik_ports(&HashMap::new()), [] as [String; 0]);
}

fn port_map(entries: &[(&str, &[(&str, &str)])]) -> PortMap {
    entries
        .iter()
        .map(|(port, bs)| {
            let list = bs
                .iter()
                .map(|(ip, host)| PortBinding {
                    host_ip: (!ip.is_empty()).then(|| ip.to_string()),
                    host_port: Some(host.to_string()),
                })
                .collect();
            (port.to_string(), Some(list))
        })
        .collect()
}

fn order(ports: &PortMap) -> Vec<String> {
    bindings(ports)
        .into_iter()
        .map(|b| format!("{}:{}->{}", b.host_ip, b.host_port, b.container()))
        .collect()
}

/// Bindings without a host port are left out; an unset address is
/// 0.0.0.0.
#[test]
fn bindings_keep_only_published_ports() {
    let mut ports = port_map(&[
        ("80/tcp", &[("", "8080")]),
        ("9000/tcp", &[("0.0.0.0", "")]),
    ]);
    ports.insert("9999/tcp".into(), None);
    assert_eq!(order(&ports), ["0.0.0.0:8080->80/tcp"]);
}

/// The list's ports give the inspect's bindings, in the same order:
/// each binding's entry (an empty address as `0.0.0.0`, IPv6 kept),
/// without the entries of a port with no host port (exposed only, or
/// routed with port 0). Built from the inspect's map as moby builds
/// the list's (`testing::summary`).
#[test]
fn listed_bindings_are_the_inspects() {
    let mut ports = port_map(&[
        ("32400/tcp", &[("0.0.0.0", "32400"), ("::", "32400")]),
        (
            "53/udp",
            &[
                ("", "5353"),
                ("198.51.100.10", "53"),
                ("198.51.100.9", "53"),
            ],
        ),
        ("53/tcp", &[("2001:db8::1", "53")]),
        ("9000/tcp", &[("0.0.0.0", "")]),
    ]);
    ports.insert("1900/udp".into(), None);
    let inspect = serde_json::json!({
        "Id": "c1",
        "NetworkSettings": { "Ports": serde_json::to_value(&ports).expect("ports") },
    });
    let summary: ContainerSummary =
        serde_json::from_value(crate::testing::summary(&inspect)).expect("summary");
    let listed = summary.ports.as_deref().expect("ports");
    assert_eq!(listed.len(), 8);
    assert_eq!(listed_bindings(listed), bindings(&ports));
    assert_eq!(bindings(&ports).len(), 6);
    let routed = PortSummary {
        ip: Some("0.0.0.0".into()),
        private_port: 80,
        public_port: Some(0),
        typ: None,
    };
    assert_eq!(listed_bindings(&[routed]), []);
}

/// A running container's row from its list entry is the inspect's
/// row, but for the restart count and the times, for every health the
/// list can say; any other state, and an entry without its health
/// (older API), needs the inspect.
#[test]
fn a_running_containers_row_comes_from_its_list_entry() {
    let inspects = crate::testing::inspects();
    let mut seen = 0;
    for inspect in &inspects {
        let summary: ContainerSummary =
            serde_json::from_value(crate::testing::summary(inspect)).expect("summary");
        let full: ContainerInspectResponse =
            serde_json::from_value(inspect.clone()).expect("inspect");
        let row = Row::from_summary(&summary);
        if inspect.pointer("/State/Status") != Some(&serde_json::json!("running")) {
            assert_eq!(row, None, "{inspect}");
            continue;
        }
        seen += 1;
        let mut expected = Row::new(&summary, &full);
        expected.restart_count = 0;
        expected.created = None;
        expected.started_at = None;
        expected.finished_at = None;
        assert_eq!(row, Some(expected));
        let mut older = summary.clone();
        older.health = None;
        assert_eq!(Row::from_summary(&older), None);
    }
    assert_eq!(seen, 3);
    for (word, text, role) in [
        ("healthy", "running (healthy)", Role::Ok),
        ("starting", "running (starting)", Role::Warn),
        ("unhealthy", "running (unhealthy)", Role::Problem),
        ("none", "running", Role::Ok),
        ("", "running", Role::Ok),
    ] {
        let summary: ContainerSummary = serde_json::from_value(serde_json::json!({
            "Id": "0123456789abcdef",
            "State": "running",
            "Health": { "Status": word },
        }))
        .expect("summary");
        let row = Row::from_summary(&summary).expect("a row");
        assert_eq!((row.status.as_str(), row.role), (text, role), "{word}");
        assert_eq!(row.name, "0123456789ab");
        assert_eq!(
            row.health.as_deref(),
            Some(word).filter(|w| !matches!(*w, "none" | ""))
        );
        assert_eq!((row.exit_code, row.oom_killed), (0, false));
    }
    for state in ["restarting", "paused", "exited", "created", "dead"] {
        let summary: ContainerSummary = serde_json::from_value(serde_json::json!({
            "Id": "c1", "State": state, "Health": { "Status": "healthy" },
        }))
        .expect("summary");
        assert_eq!(Row::from_summary(&summary), None, "{state}");
    }
}

/// Container ports in numeric order, not text order.
#[test]
fn bindings_order_container_ports_by_number() {
    let ports = port_map(&[
        ("10000/tcp", &[("0.0.0.0", "1")]),
        ("9000/tcp", &[("0.0.0.0", "2")]),
    ]);
    assert_eq!(
        order(&ports),
        ["0.0.0.0:2->9000/tcp", "0.0.0.0:1->10000/tcp"]
    );
}

/// Then by protocol.
#[test]
fn bindings_order_by_protocol_next() {
    let ports = port_map(&[
        ("53/udp", &[("0.0.0.0", "1")]),
        ("53/tcp", &[("0.0.0.0", "2")]),
    ]);
    assert_eq!(order(&ports), ["0.0.0.0:2->53/tcp", "0.0.0.0:1->53/udp"]);
}

/// Then IPv4 before IPv6 (an IPv6 address that sorts first as text),
/// then addresses numerically (.9 before .10).
#[test]
fn bindings_order_ipv4_first_and_addresses_by_number() {
    let ports = port_map(&[(
        "80/tcp",
        &[
            ("2001:db8::1", "80"),
            ("198.51.100.10", "80"),
            ("198.51.100.9", "80"),
        ],
    )]);
    assert_eq!(
        order(&ports),
        [
            "198.51.100.9:80->80/tcp",
            "198.51.100.10:80->80/tcp",
            "2001:db8::1:80->80/tcp"
        ]
    );
}

/// The address decides before the host port; the host port breaks a
/// tie on the same address, numerically.
#[test]
fn bindings_order_by_address_then_host_port() {
    let ports = port_map(&[(
        "80/tcp",
        &[
            ("198.51.100.20", "80"),
            ("198.51.100.10", "9000"),
            ("198.51.100.10", "10000"),
        ],
    )]);
    assert_eq!(
        order(&ports),
        [
            "198.51.100.10:9000->80/tcp",
            "198.51.100.10:10000->80/tcp",
            "198.51.100.20:80->80/tcp"
        ]
    );
}

/// sb-go's format: host and container ports padded to one width (the
/// arrows line up in the right-aligned column); every IPv6 address
/// bracketed.
#[test]
fn binding_lines_line_up() {
    let ports = port_map(&[
        ("80/tcp", &[("", "8080"), ("::1", "8080")]),
        ("32400/tcp", &[("::", "32400")]),
    ]);
    assert_eq!(
        binding_lines(&bindings(&ports)),
        [
            "0.0.0.0: 8080->   80/tcp",
            "[::1]: 8080->   80/tcp",
            "[::]:32400->32400/tcp",
        ]
    );
    assert_eq!(binding_lines(&[]), [] as [String; 0]);
    // A port Docker gave without a protocol keeps no slash.
    let bare = port_map(&[("80", &[("", "80")])]);
    assert_eq!(binding_lines(&bindings(&bare)), ["0.0.0.0:80->80"]);
}

/// sb-go's `containerDisplayName` and `TestShortContainerID` cases.
#[test]
fn names_fall_back_to_the_short_id() {
    assert_eq!(display_name("abc", &["/plex".into()]), "plex");
    assert_eq!(display_name("abc", &["/".into()]), "abc");
    assert_eq!(display_name("abc", &["//odd".into()]), "/odd");
    assert_eq!(display_name("123456789012345", &[]), "123456789012");
    assert_eq!(short_id("short"), "short");
    assert_eq!(short_id(""), "unknown");
    assert_eq!(short_id("123456789012345"), "123456789012");
    assert_eq!(short_id("123456789012"), "123456789012");
}

/// A row from an inspect (`state` is its `State` object), with the
/// picker's fields given.
fn picker_row(inspect: &serde_json::Value) -> Row {
    let summary: ContainerSummary =
        serde_json::from_value(crate::testing::summary(inspect)).expect("summary");
    let inspect: ContainerInspectResponse =
        serde_json::from_value(inspect.clone()).expect("inspect");
    Row::new(&summary, &inspect)
}

fn at(text: &str) -> Timestamp {
    text.parse().expect("timestamp")
}

#[test]
fn rows_carry_the_restart_count_and_the_times() {
    let row = picker_row(&serde_json::json!({
        "Id": "a".repeat(64),
        "Name": "/sonarr",
        "Created": "2026-11-01T10:00:00.123456789Z",
        "RestartCount": 3,
        "State": {
            "Status": "running",
            "StartedAt": "2026-11-13T09:58:00.5Z",
            "FinishedAt": "2026-11-13T09:57:59Z",
        },
    }));
    assert_eq!(row.restart_count, 3);
    assert_eq!(row.created, Some(at("2026-11-01T10:00:00.123456789Z")));
    assert_eq!(row.started_at, Some(at("2026-11-13T09:58:00.5Z")));
    assert_eq!(row.finished_at, Some(at("2026-11-13T09:57:59Z")));
}

/// Docker writes its zero time for "never"; that, a value that doesn't
/// parse and a missing one read as no time.
#[test]
fn the_zero_time_and_unparsable_times_are_none() {
    let row = picker_row(&serde_json::json!({
        "Id": "b".repeat(64),
        "Name": "/lidarr",
        "Created": "yesterday",
        "State": {
            "Status": "created",
            "StartedAt": "0001-01-01T00:00:00Z",
        },
    }));
    assert_eq!(row.restart_count, 0);
    assert_eq!(
        (row.created, row.started_at, row.finished_at),
        (None, None, None)
    );
}

/// `"5s"`-style text, enough to see which duration was formatted.
fn secs(d: Duration) -> String {
    format!("{}s", d.as_secs())
}

const NOW: &str = "2026-11-13T10:00:00Z";

fn picker(state: &serde_json::Value, restarts: i64) -> PickerStatus {
    let row = picker_row(&serde_json::json!({
        "Id": "c".repeat(64),
        "Name": "/radarr",
        "RestartCount": restarts,
        "State": state,
    }));
    picker_status(&row, at(NOW), secs)
}

fn want(symbol: char, text: &str, role: Role, attention: bool) -> PickerStatus {
    PickerStatus {
        symbol,
        text: text.into(),
        role,
        attention,
    }
}

#[test]
fn a_running_container_shows_its_uptime() {
    let state = serde_json::json!({ "Status": "running", "StartedAt": "2026-11-13T09:00:00Z" });
    assert_eq!(
        picker(&state, 0),
        want('✓', "running · up 3600s", Role::Ok, false)
    );
    let unhealthy = serde_json::json!({
        "Status": "running",
        "StartedAt": "2026-11-13T09:00:00Z",
        "Health": { "Status": "unhealthy" },
    });
    assert_eq!(
        picker(&unhealthy, 0),
        want('✗', "running (unhealthy) · up 3600s", Role::Problem, true)
    );
    let starting = serde_json::json!({
        "Status": "running",
        "StartedAt": "2026-11-13T09:59:00Z",
        "Health": { "Status": "starting" },
    });
    assert_eq!(
        picker(&starting, 0),
        want('◌', "running (starting) · up 60s", Role::Warn, false)
    );
}

/// The 10-minute rule: restarted and up for less than 10 minutes.
#[test]
fn a_recent_restart_needs_attention_for_ten_minutes() {
    let up = |since: &str| serde_json::json!({ "Status": "running", "StartedAt": since });
    assert_eq!(
        picker(&up("2026-11-13T09:51:00Z"), 3),
        want('↻', "running · restarted 3× · up 540s", Role::Problem, true)
    );
    assert_eq!(
        picker(&up("2026-11-13T09:50:01Z"), 1),
        want('↻', "running · restarted 1× · up 599s", Role::Problem, true)
    );
    assert_eq!(
        picker(&up("2026-11-13T09:50:00Z"), 3),
        want('✓', "running · up 600s", Role::Ok, false)
    );
    assert_eq!(
        picker(&up("2026-11-13T09:49:00Z"), 3),
        want('✓', "running · up 660s", Role::Ok, false)
    );
}

/// A crash loop with a health check: the rule makes a starting
/// container a problem.
#[test]
fn a_recent_restart_with_a_health_check_is_a_problem() {
    let state = serde_json::json!({
        "Status": "running",
        "StartedAt": "2026-11-13T09:59:00Z",
        "Health": { "Status": "starting" },
    });
    assert_eq!(
        picker(&state, 2),
        want(
            '↻',
            "running (starting) · restarted 2× · up 60s",
            Role::Problem,
            true
        )
    );
}

/// A count below zero (never from Docker) is no restart.
#[test]
fn a_negative_restart_count_is_no_restart() {
    let state = serde_json::json!({ "Status": "running", "StartedAt": "2026-11-13T09:59:00Z" });
    assert_eq!(
        picker(&state, -1),
        want('✓', "running · up 60s", Role::Ok, false)
    );
}

#[test]
fn a_running_container_without_a_start_time_shows_no_uptime() {
    let state = serde_json::json!({ "Status": "running", "StartedAt": "0001-01-01T00:00:00Z" });
    assert_eq!(picker(&state, 2), want('✓', "running", Role::Ok, false));
}

/// A start time ahead of the clock (a clock moved back) is up 0 s.
#[test]
fn a_start_time_in_the_future_is_up_no_time() {
    let state = serde_json::json!({ "Status": "running", "StartedAt": "2026-11-13T10:05:00Z" });
    assert_eq!(
        picker(&state, 1),
        want('↻', "running · restarted 1× · up 0s", Role::Problem, true)
    );
}

#[test]
fn stopped_containers_show_how_long_ago() {
    let exited = |code: i64| {
        serde_json::json!({
            "Status": "exited",
            "ExitCode": code,
            "FinishedAt": "2026-11-13T08:00:00Z",
        })
    };
    assert_eq!(
        picker(&exited(3), 0),
        want('✗', "exited (code 3) · 7200s ago", Role::Problem, true)
    );
    assert_eq!(
        picker(&exited(0), 4),
        want('○', "exited · 7200s ago", Role::Idle, false)
    );
    let dead = serde_json::json!({ "Status": "dead", "FinishedAt": "2026-11-13T09:59:30Z" });
    assert_eq!(
        picker(&dead, 0),
        want('✗', "dead · 30s ago", Role::Problem, true)
    );
    let never = serde_json::json!({ "Status": "exited", "FinishedAt": "0001-01-01T00:00:00Z" });
    assert_eq!(picker(&never, 0), want('○', "exited", Role::Idle, false));
}

#[test]
fn a_restarting_container_shows_its_count() {
    let state = serde_json::json!({ "Status": "restarting", "StartedAt": "2026-11-13T09:59:00Z" });
    assert_eq!(
        picker(&state, 5),
        want('↻', "restarting (5×)", Role::Problem, true)
    );
}

/// The other states keep `ps`'s text, with the role's symbol.
#[test]
fn the_other_states_keep_their_text() {
    let cases = [
        ("created", '○', "created", Role::Idle, false),
        ("paused", '○', "paused", Role::Idle, false),
        ("removing", '◌', "removing", Role::Warn, false),
        ("stopping", '◌', "stopping", Role::Warn, false),
    ];
    for (state, symbol, text, role, attention) in cases {
        let state = serde_json::json!({
            "Status": state,
            "StartedAt": "2026-11-13T09:59:00Z",
            "FinishedAt": "2026-11-13T09:59:30Z",
        });
        assert_eq!(
            picker(&state, 2),
            want(symbol, text, role, attention),
            "{text}"
        );
    }
    let unknown = serde_json::json!({ "StartedAt": "2026-11-13T09:59:00Z" });
    assert_eq!(picker(&unknown, 1), want('◌', "unknown", Role::Warn, false));
    let failed = serde_json::json!({ "Status": "created", "Error": "port is already allocated" });
    assert_eq!(
        picker(&failed, 0),
        want('✗', "created (failed to start)", Role::Problem, true)
    );
}

#[test]
fn rows_come_from_the_list_and_the_inspect_sorted_by_name() {
    let rows = fixture_rows();
    let names: Vec<_> = rows.iter().map(|r| r.name.as_str()).collect();
    assert_eq!(
        names,
        [
            "0123456789ab",
            "authelia",
            "lidarr",
            "plex",
            "radarr",
            "sonarr"
        ]
    );
    let plex = &rows[3];
    assert_eq!(plex.id.len(), 64);
    assert_eq!(plex.state, "running");
    assert_eq!(plex.health.as_deref(), Some("healthy"));
    assert_eq!(
        (plex.status.as_str(), plex.role),
        ("running (healthy)", Role::Ok)
    );
    assert_eq!(plex.traefik, ["32400"]);
    assert_eq!(plex.bindings.len(), 2);
    // A health of `none`, or an empty one, is no health check.
    assert_eq!(rows[1].health, None);
    let radarr = &rows[4];
    assert_eq!(radarr.health, None);
    assert_eq!((radarr.status.as_str(), radarr.role), ("running", Role::Ok));
    // No state from Docker: an empty word, read as unknown.
    let lidarr = &rows[2];
    assert_eq!(lidarr.state, "");
    assert_eq!(
        (lidarr.status.as_str(), lidarr.role),
        ("unknown", Role::Warn)
    );
    let unnamed = &rows[0];
    assert_eq!(unnamed.status, "created (failed to start)");
    assert_eq!((unnamed.exit_code, unnamed.oom_killed), (128, false));
}

fn ascii() -> sb_cli_core::theme::Theme {
    sb_cli_core::theme::Theme::resolve(
        &sb_cli_core::theme::Palette::default(),
        sb_cli_core::theme::Profile::Ascii,
    )
}

/// The reviewed look: sb-go's columns, port columns right-aligned.
#[test]
fn the_table_draws_sb_go_columns() {
    insta::assert_snapshot!(table(&fixture_rows()).render(&ascii(), false, None), @r"
        ╭──────────────┬───────────────────────────┬──────────────┬─────────────────────────────╮
        │  Container   │          Status           │ Traefik Port │        Port Bindings        │
        ├──────────────┼───────────────────────────┼──────────────┼─────────────────────────────┤
        │ 0123456789ab │ created (failed to start) │              │                             │
        ├──────────────┼───────────────────────────┼──────────────┼─────────────────────────────┤
        │ authelia     │ running                   │         9091 │ 198.51.100.7:9091->9091/tcp │
        ├──────────────┼───────────────────────────┼──────────────┼─────────────────────────────┤
        │ lidarr       │ unknown                   │              │                             │
        ├──────────────┼───────────────────────────┼──────────────┼─────────────────────────────┤
        │ plex         │ running (healthy)         │        32400 │    0.0.0.0:32400->32400/tcp │
        │              │                           │              │       [::]:32400->32400/tcp │
        ├──────────────┼───────────────────────────┼──────────────┼─────────────────────────────┤
        │ radarr       │ running                   │              │      0.0.0.0:7878->7878/tcp │
        ├──────────────┼───────────────────────────┼──────────────┼─────────────────────────────┤
        │ sonarr       │ exited (code 1)           │         8989 │                             │
        ╰──────────────┴───────────────────────────┴──────────────┴─────────────────────────────╯
        ");
}

/// No containers: the headings alone, as sb-go.
#[test]
fn no_containers_draws_the_headings_alone() {
    insta::assert_snapshot!(table(&[]).render(&ascii(), false, None), @r"
        ╭───────────┬────────┬──────────────┬───────────────╮
        │ Container │ Status │ Traefik Port │ Port Bindings │
        ╰───────────┴────────┴──────────────┴───────────────╯
        ");
}

/// Fitted to 120, 70 and 50 columns; natural width without one.
#[test]
fn the_table_fits_the_terminal() {
    let rows = fixture_rows();
    let natural = table(&rows).render(&ascii(), false, None);
    let widest = natural
        .lines()
        .map(console::measure_text_width)
        .max()
        .unwrap_or(0);
    for width in [120, 70, 50] {
        let text = table(&rows).render(&ascii(), false, Some(width));
        assert!(
            text.lines()
                .all(|l| console::measure_text_width(l) <= width),
            "{width}: {text}"
        );
    }
    assert!(widest > 50, "the sample is wider than 50: {natural}");
    // Wider than needed: the natural width, not stretched.
    let wide = table(&rows).render(&ascii(), false, Some(widest + 40));
    assert_eq!(wide, natural);
}

/// On a narrow terminal each binding wraps at any character, not at
/// its padding, and starts its own line (ui-L3).
#[test]
fn padded_bindings_wrap_whole_on_a_narrow_terminal() {
    let mut plex = fixture_rows().swap_remove(3);
    plex.bindings = bindings(&port_map(&[
        ("80/tcp", &[("", "8080"), ("::1", "8080")]),
        ("32400/tcp", &[("::", "32400")]),
    ]));
    insta::assert_snapshot!(table(&[plex]).render(&ascii(), false, Some(36)), @r"
        ╭────────┬────────┬────────┬───────╮
        │ Contai │ Status │ Traefi │ Port  │
        │  ner   │        │ k Port │ Bindi │
        │        │        │        │  ngs  │
        ├────────┼────────┼────────┼───────┤
        │ plex   │ runnin │  32400 │ 0.0.0 │
        │        │ g (hea │        │ .0: 8 │
        │        │ lthy)  │        │ 080-> │
        │        │        │        │    80 │
        │        │        │        │  /tcp │
        │        │        │        │ [::1] │
        │        │        │        │ : 808 │
        │        │        │        │   0-> │
        │        │        │        │  80/t │
        │        │        │        │    cp │
        │        │        │        │ [::]: │
        │        │        │        │ 32400 │
        │        │        │        │ ->324 │
        │        │        │        │ 00/tc │
        │        │        │        │     p │
        ╰────────┴────────┴────────┴───────╯
        ");
}

/// A label and a name holding escape sequences (san-H1): the table
/// shows none of them and keeps its one row; `--json` keeps the raw
/// values, as JSON escapes.
#[test]
fn hostile_labels_and_names_reach_the_table_sanitized() {
    let name = "/evil\x1b]52;c;ZGF0YQ==\x07\x1b[1B\r│ forged │ running │";
    let port = "8080\x1b]0;owned\x07\x1b[2J\u{9b}H\u{9d}0;t\u{9c}\u{7f}\t";
    let inspect = serde_json::json!({
        "Id": "0123456789abcdef",
        "Name": name,
        "State": { "Status": "running" },
        "Config": { "Labels": {
            "traefik.http.services.evil.loadbalancer.server.port": port
        } },
    });
    let summary: ContainerSummary =
        serde_json::from_value(crate::testing::summary(&inspect)).expect("summary");
    let inspect: ContainerInspectResponse = serde_json::from_value(inspect).expect("inspect");
    let rows = [Row::new(&summary, &inspect)];
    let theme = sb_cli_core::theme::Theme::resolve(
        &sb_cli_core::theme::Palette::default(),
        sb_cli_core::theme::Profile::TrueColor,
    );
    // Colour off: no escape and no control but the newlines.
    let plain = table(&rows).render(&theme, false, None);
    assert!(
        !plain.chars().any(|c| c.is_control() && c != '\n'),
        "{plain:?}"
    );
    // One row: top, headings, rule, the row, bottom; every line as wide
    // as the table. The CR keeps what follows it, as text in the cell.
    let widths: Vec<_> = plain.lines().map(console::measure_text_width).collect();
    assert_eq!(widths.len(), 5, "{plain}");
    assert!(widths.iter().all(|&w| w == widths[0]), "{plain}");
    assert!(
        plain.contains("forged") && plain.contains("8080"),
        "{plain}"
    );
    // Colour on: the same table in the table's own colour only.
    let coloured = table(&rows).render(&theme, true, None);
    assert_eq!(console::strip_ansi_codes(&coloured), plain);
    assert!(
        !coloured.contains("\x1b]") && !coloured.contains(['\r', '\t', '\u{9b}']),
        "{coloured:?}"
    );
    // `--json` keeps the raw values, every control character escaped
    // (C1 and DEL included).
    let json = crate::json::json(&rows, &[]);
    assert!(
        !json.chars().any(|c| c.is_control() && c != '\n'),
        "{json:?}"
    );
    let value: serde_json::Value = serde_json::from_str(&json).expect("json");
    assert_eq!(value["containers"][0]["name"], name.trim_start_matches('/'));
    assert_eq!(value["containers"][0]["traefik_ports"][0], port);
}

/// In the table each Traefik value is one line, capped at 64
/// characters (a port is at most five digits); `--json` keeps them
/// whole.
#[test]
fn traefik_values_are_one_short_line_in_the_table() {
    let long = "9".repeat(100);
    let mut rows = fixture_rows();
    rows.truncate(2);
    rows[1].traefik = vec!["80\n├ forged\r┤".into(), long.clone()];
    let text = table(&rows).render(&ascii(), false, None);
    // Two rows: top, headings, rule, a row, rule, a row, bottom.
    assert_eq!(text.lines().count(), 7, "{text}");
    let capped = format!("{}…", "9".repeat(63));
    assert!(
        text.contains(&format!("80 ├ forged ┤, {capped} │")),
        "{text}"
    );
    assert!(!text.contains(&"9".repeat(64)), "{text}");
    let value: serde_json::Value =
        serde_json::from_str(&crate::json::json(&rows, &[])).expect("json");
    assert_eq!(value["containers"][1]["traefik_ports"][1], long.as_str());
    assert_eq!(
        value["containers"][1]["traefik_ports"][0],
        "80\n├ forged\r┤"
    );
}

/// Colour off writes no escape codes; colour on paints each status in
/// its role.
#[test]
fn colour_follows_the_choice() {
    let theme = sb_cli_core::theme::Theme::resolve(
        &sb_cli_core::theme::Palette::default(),
        sb_cli_core::theme::Profile::TrueColor,
    );
    let rows = fixture_rows();
    assert!(!table(&rows).render(&theme, false, None).contains('\x1b'));
    let coloured = table(&rows).render(&theme, true, None);
    for (status, role) in [
        ("running (healthy)", Role::Ok),
        ("exited (code 1)", Role::Problem),
    ] {
        let painted = sb_term_ui::style::paint(&theme, role, true, status);
        assert!(coloured.contains(&painted), "{status}: {coloured:?}");
    }
}
