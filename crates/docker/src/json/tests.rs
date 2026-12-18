use super::*;
use crate::testing::fixture_rows;

/// The documented shape, exactly: key order, `null` health without a
/// health check, the short ID for an unnamed container, bindings with
/// numeric ports and the address as Docker gives it.
#[test]
fn rows_print_the_documented_shape() {
    let text = json(&fixture_rows(), &[]);
    assert!(text.ends_with("]}\n") && !text.contains('\x1b'), "{text}");
    let expected = concat!(
        r#"{"schema":1,"containers":[{"name":"0123456789ab","id":"0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef","#,
        r#""state":"created","health":null,"exit_code":128,"oom_killed":false,"#,
        r#""status":"created (failed to start)","role":"problem","traefik_ports":[],"bindings":[]},"#,
        r#"{"name":"authelia","id":"c3d4e5f6a1b2c3d4e5f6a1b2c3d4e5f6a1b2c3d4e5f6a1b2c3d4e5f6a1b2c3d4","#,
        r#""state":"running","health":null,"exit_code":0,"oom_killed":false,"#,
        r#""status":"running","role":"ok","traefik_ports":["9091"],"#,
        r#""bindings":[{"host_ip":"198.51.100.7","host_port":9091,"container_port":9091,"protocol":"tcp"}]},"#,
        r#"{"name":"lidarr","id":"e5f6a1b2c3d4e5f6a1b2c3d4e5f6a1b2c3d4e5f6a1b2c3d4e5f6a1b2c3d4e5f6","#,
        r#""state":"","health":null,"exit_code":0,"oom_killed":false,"#,
        r#""status":"unknown","role":"warn","traefik_ports":[],"bindings":[]},"#,
        r#"{"name":"plex","id":"a1b2c3d4e5f6a1b2c3d4e5f6a1b2c3d4e5f6a1b2c3d4e5f6a1b2c3d4e5f6a1b2","#,
        r#""state":"running","health":"healthy","exit_code":0,"oom_killed":false,"#,
        r#""status":"running (healthy)","role":"ok","traefik_ports":["32400"],"#,
        r#""bindings":[{"host_ip":"0.0.0.0","host_port":32400,"container_port":32400,"protocol":"tcp"},"#,
        r#"{"host_ip":"::","host_port":32400,"container_port":32400,"protocol":"tcp"}]},"#,
        r#"{"name":"radarr","id":"d4e5f6a1b2c3d4e5f6a1b2c3d4e5f6a1b2c3d4e5f6a1b2c3d4e5f6a1b2c3d4e5","#,
        r#""state":"running","health":null,"exit_code":0,"oom_killed":false,"#,
        r#""status":"running","role":"ok","traefik_ports":[],"#,
        r#""bindings":[{"host_ip":"0.0.0.0","host_port":7878,"container_port":7878,"protocol":"tcp"}]},"#,
        r#"{"name":"sonarr","id":"b2c3d4e5f6a1b2c3d4e5f6a1b2c3d4e5f6a1b2c3d4e5f6a1b2c3d4e5f6a1b2c3","#,
        r#""state":"exited","health":null,"exit_code":1,"oom_killed":false,"#,
        r#""status":"exited (code 1)","role":"problem","traefik_ports":["8989"],"bindings":[]}],"errors":[]}"#,
        "\n"
    );
    assert_eq!(text, expected);
}

#[test]
fn no_containers_print_an_empty_list() {
    assert_eq!(
        json(&[], &[]),
        "{\"schema\":1,\"containers\":[],\"errors\":[]}\n"
    );
}

/// Failed inspects are in the document (decision 16), after the rest:
/// each container's short ID and the cause, controls escaped.
#[test]
fn failed_inspects_are_listed_under_errors() {
    let mut rows = fixture_rows();
    rows.truncate(1);
    let failures = [
        Failure {
            short_id: "c3d4e5f6a1b2".into(),
            cause: "Docker responded with status code 500: boom\u{1b}[2J".into(),
        },
        Failure {
            short_id: "d4e5f6a1b2c3".into(),
            cause: "timed out".into(),
        },
    ];
    let text = json(&rows, &failures);
    assert!(
        text.starts_with(r#"{"schema":1,"containers":[{"name":"0123456789ab","#),
        "{text}"
    );
    assert!(
        text.ends_with(concat!(
            r#"],"errors":[{"id":"c3d4e5f6a1b2","error":"Docker responded with status code 500: boom\u001b[2J"},"#,
            r#"{"id":"d4e5f6a1b2c3","error":"timed out"}]}"#,
            "\n"
        )),
        "{text}"
    );
}

/// A port that isn't a number (never seen from Docker) is `null`.
#[test]
fn a_port_that_is_not_a_number_is_null() {
    let mut rows = fixture_rows();
    rows.truncate(2);
    rows[1].bindings[0].host_port = "web".into();
    assert!(json(&rows, &[]).contains(r#""host_port":null,"container_port":9091"#));
    rows[1].bindings[0].container_port = "web".into();
    assert!(json(&rows, &[]).contains(r#""host_port":null,"container_port":null"#));
}
