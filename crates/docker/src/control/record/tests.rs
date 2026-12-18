use super::*;
use crate::control::Failure;

fn container(name: &str, outcome: &str, reason: Option<&str>) -> ContainerOutcome {
    ContainerOutcome {
        name: name.to_owned(),
        outcome: Some(outcome.to_owned()),
        reason: reason.map(ToOwned::to_owned),
        error: None,
    }
}

/// The spec's example: a restart whose stop completed and whose start
/// failed, in the documented key order, `null` where nothing was
/// given, one line.
#[test]
fn a_restart_prints_the_documented_shape() {
    let stop = Jobs::default();
    let at = stop.begin(Action::Stop);
    stop.requested(
        at,
        &Ok(Job {
            id: "5f0c1e2a".into(),
            action: Action::Stop,
        }),
    );
    stop.waited(
        at,
        &Ok(Report {
            error: None,
            containers: vec![
                container("plex", "ignored", Some("requested_ignore")),
                container("radarr", "changed", None),
            ],
        }),
    );
    let at = stop.begin(Action::Start);
    stop.requested(
        at,
        &Ok(Job {
            id: "9d3b7a41".into(),
            action: Action::Start,
        }),
    );
    let mut failed = container("radarr", "failed", Some("operation_failed"));
    failed.error = Some("port is already allocated".into());
    let report = Report {
        error: Some("one or more containers did not reach the requested state".into()),
        containers: vec![
            container("plex", "unchanged", Some("already_running")),
            failed,
        ],
    };
    stop.waited(
        at,
        &Err(ControlError::JobFailed(Failure {
            report,
            ..Failure::default()
        })
        .into()),
    );
    assert_eq!(
        json(Command::Restart, &stop.records()),
        concat!(
            r#"{"schema":1,"command":"restart","outcome":"failed","jobs":["#,
            r#"{"action":"stop","id":"5f0c1e2a","status":"completed","outcome":"done","error":null,"#,
            r#""containers":[{"name":"plex","outcome":"ignored","reason":"requested_ignore","error":null},"#,
            r#"{"name":"radarr","outcome":"changed","reason":null,"error":null}]},"#,
            r#"{"action":"start","id":"9d3b7a41","status":"failed","outcome":"failed","#,
            r#""error":"one or more containers did not reach the requested state","#,
            r#""containers":[{"name":"plex","outcome":"unchanged","reason":"already_running","error":null},"#,
            r#"{"name":"radarr","outcome":"failed","reason":"operation_failed","error":"port is already allocated"}]}]}"#,
            "\n"
        )
    );
}

/// A refused request: no ID, no status, the refusal's text; a job sb
/// couldn't see end: its ID, no status, sb's text. Either fails the
/// command; every job done is `done`.
#[test]
fn refused_and_unknown_jobs_fail_the_command() {
    let jobs = Jobs::default();
    let at = jobs.begin(Action::Start);
    jobs.requested(at, &Err(ControlError::RequestStatus(503).into()));
    assert_eq!(
        json(Command::Start, &jobs.records()),
        concat!(
            r#"{"schema":1,"command":"start","outcome":"failed","jobs":[{"action":"start","id":null,"#,
            r#""status":null,"outcome":"refused","#,
            r#""error":"docker controller request failed with status code: 503","containers":[]}]}"#,
            "\n"
        )
    );
    let jobs = Jobs::default();
    let at = jobs.begin(Action::Stop);
    jobs.requested(
        at,
        &Ok(Job {
            id: "job-s".into(),
            action: Action::Stop,
        }),
    );
    jobs.waited(at, &Err(ControlError::Timeout.into()));
    let record = &jobs.records()[0];
    assert_eq!(record.id.as_deref(), Some("job-s"));
    assert_eq!((record.status, record.outcome), (None, JobOutcome::Unknown));
    assert_eq!(
        record.error.as_deref(),
        Some("timeout waiting for job completion")
    );
    assert!(json(Command::Stop, &jobs.records()).contains(r#""outcome":"failed""#));
    let jobs = Jobs::default();
    let at = jobs.begin(Action::Stop);
    jobs.requested(at, &Err(ControlError::Send("refused".into()).into()));
    assert_eq!(jobs.records()[0].outcome, JobOutcome::Unknown);
    let done = Jobs::default();
    let at = done.begin(Action::Start);
    done.waited(at, &Ok(Report::default()));
    assert_eq!(done.records()[0].outcome, JobOutcome::Done);
    assert!(json(Command::Start, &done.records()).starts_with(
        r#"{"schema":1,"command":"start","outcome":"done","jobs":[{"action":"start","id":null,"status":"completed","outcome":"done","error":null,"containers":[]}]}"#
    ));
    // No job at all is no success (never printed: sb prints a
    // document only when a job was asked for).
    assert!(json(Command::Start, &[]).contains(r#""outcome":"failed","jobs":[]"#));
}

/// The controller's texts as sent: controls escaped by `json::line`,
/// nothing else changed.
#[test]
fn texts_go_out_as_the_controller_sent_them() {
    let jobs = Jobs::default();
    let at = jobs.begin(Action::Start);
    let mut odd = container("tautulli\u{1b}[31m", "failed", Some("operation_failed"));
    odd.error = Some("mkdir '/x': file exists".into());
    jobs.waited(
        at,
        &Ok(Report {
            error: None,
            containers: vec![odd],
        }),
    );
    let text = json(Command::Start, &jobs.records());
    assert!(
        text.contains(r#""name":"tautulli\u001b[31m","outcome":"failed","reason":"operation_failed","error":"mkdir '/x': file exists""#),
        "{text}"
    );
    assert!(!text.contains('\u{1b}'), "{text}");
}
