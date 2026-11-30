//! `sb docker start`, `stop` and `restart --json` (docker spec, "`--json`";
//! decisions 16 and 17): each job sb asked for, recorded as its steps
//! end, and the document made of them.

use std::cell::RefCell;

use serde::Serialize;

use super::{Action, ContainerOutcome, ControlError, Job, Report};

/// How a job ended, as `--json` says it (its name in lower case, serde's
/// `rename_all`: <https://serde.rs/container-attrs.html#rename_all>); the
/// command's outcome is `Done` or `Failed`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum JobOutcome {
    /// The job completed.
    Done,
    /// The job failed (the controller's final status).
    Failed,
    /// The request's answer was another status code: no job.
    Refused,
    /// No final status: the request unanswered or unreadable, the wait at
    /// its limit, failed polls, a status sb doesn't know (or not over
    /// yet).
    #[default]
    Unknown,
}

/// The controller's final status for a job, as `--json` says it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum JobStatus {
    Completed,
    Failed,
}

/// Which command the document is of, as `--json` names it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Command {
    Start,
    Stop,
    Restart,
}

/// One job sb asked for: what the controller answered of it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct JobRecord {
    pub action: Action,
    /// The job ID as the controller sent it; `None` when it gave none.
    pub id: Option<String>,
    /// The controller's final status; `None` when sb read none.
    pub status: Option<JobStatus>,
    pub outcome: JobOutcome,
    /// Why it isn't done: the controller's `error` for a failed job, else
    /// sb's text for the failure; `None` when done.
    pub error: Option<String>,
    /// The containers the controller reported, in its order.
    pub containers: Vec<ContainerOutcome>,
}

impl JobRecord {
    fn new(action: Action) -> Self {
        Self {
            action,
            id: None,
            status: None,
            outcome: JobOutcome::Unknown,
            error: None,
            containers: Vec::new(),
        }
    }

    /// The request's answer: the job's ID, or why there is none.
    fn requested(&mut self, asked: &anyhow::Result<Job>) {
        match asked {
            Ok(job) => self.id = Some(job.id().to_owned()),
            Err(err) => self.ended(err),
        }
    }

    /// The wait's ending: done with the controller's report, or how not.
    fn waited(&mut self, waited: &anyhow::Result<Report>) {
        match waited {
            Ok(report) => {
                self.status = Some(JobStatus::Completed);
                self.outcome = JobOutcome::Done;
                self.containers.clone_from(&report.containers);
            }
            Err(err) => self.ended(err),
        }
    }

    /// A step's failure: a failed job with what the controller said, a
    /// refusal, or no final status, each with its text.
    fn ended(&mut self, err: &anyhow::Error) {
        match err.downcast_ref::<ControlError>() {
            Some(ControlError::JobFailed(failure)) => {
                self.status = Some(JobStatus::Failed);
                self.outcome = JobOutcome::Failed;
                self.error.clone_from(&failure.report.error);
                self.containers.clone_from(&failure.report.containers);
            }
            Some(refused @ ControlError::RequestStatus(_)) => {
                self.outcome = JobOutcome::Refused;
                self.error = Some(refused.to_string());
            }
            _ => {
                self.outcome = JobOutcome::Unknown;
                self.error = Some(err.to_string());
            }
        }
    }
}

/// The jobs a command asked for, in order, filled as its steps end
/// (current-thread: the runner's steps run on one task).
#[derive(Debug, Default)]
pub struct Jobs(RefCell<Vec<JobRecord>>);

impl Jobs {
    /// The records so far.
    #[must_use]
    pub fn records(&self) -> Vec<JobRecord> {
        self.0.borrow().clone()
    }

    /// A new job of `action`, about to be requested; its index.
    pub(super) fn begin(&self, action: Action) -> usize {
        let mut jobs = self.0.borrow_mut();
        jobs.push(JobRecord::new(action));
        jobs.len() - 1
    }

    /// The request's answer for job `at`.
    pub(super) fn requested(&self, at: usize, asked: &anyhow::Result<Job>) {
        if let Some(job) = self.0.borrow_mut().get_mut(at) {
            job.requested(asked);
        }
    }

    /// The wait's ending for job `at`.
    pub(super) fn waited(&self, at: usize, waited: &anyhow::Result<Report>) {
        if let Some(job) = self.0.borrow_mut().get_mut(at) {
            job.waited(waited);
        }
    }
}

/// The document's keys in the spec's order (serde keeps the fields').
#[derive(Serialize)]
struct Document<'a> {
    schema: u32,
    command: Command,
    outcome: JobOutcome,
    jobs: Vec<JobJson<'a>>,
}

#[derive(Serialize)]
struct JobJson<'a> {
    action: Action,
    id: Option<&'a str>,
    status: Option<JobStatus>,
    outcome: JobOutcome,
    error: Option<&'a str>,
    containers: Vec<ContainerJson<'a>>,
}

#[derive(Serialize)]
struct ContainerJson<'a> {
    name: &'a str,
    outcome: Option<&'a str>,
    reason: Option<&'a str>,
    error: Option<&'a str>,
}

/// `command`'s `--json` document for `jobs`, one line (cli-core's
/// `json::line`): `done` when there are jobs and every one is done.
#[must_use]
pub fn json(command: Command, jobs: &[JobRecord]) -> String {
    let done = !jobs.is_empty() && jobs.iter().all(|job| job.outcome == JobOutcome::Done);
    sb_cli_core::json::line(&Document {
        schema: 1,
        command,
        outcome: if done {
            JobOutcome::Done
        } else {
            JobOutcome::Failed
        },
        jobs: jobs
            .iter()
            .map(|job| JobJson {
                action: job.action,
                id: job.id.as_deref(),
                status: job.status,
                outcome: job.outcome,
                error: job.error.as_deref(),
                containers: job
                    .containers
                    .iter()
                    .map(|c| ContainerJson {
                        name: &c.name,
                        outcome: c.outcome.as_deref(),
                        reason: c.reason.as_deref(),
                        error: c.error.as_deref(),
                    })
                    .collect(),
            })
            .collect(),
    })
}

#[cfg(test)]
mod tests {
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
}
