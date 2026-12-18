//! `sb docker start`, `stop` and `restart` as term-ui steps (sb-go's
//! `cmd/dockerStart.go`, `dockerStop.go` and `dockerRestart.go`): the
//! spec's labels, the service check, then each job asked for and waited
//! on; an interrupted request or wait says the controller may still be
//! at work (decision 5). Each job asked for is recorded in the caller's
//! [`Jobs`] as its steps end, for `--json` (docker spec, decision 17).

use std::cell::Cell;

use sb_cli_core::exit::Exit;
use sb_term_ui::{Labels, Runner, Step};

use super::{Action, ControlError, Controller, Job, Jobs};

/// `sb docker start`: the service check, then a start job, recorded in
/// `jobs`.
///
/// # Errors
///
/// The [`Exit`] the run ends with when a step doesn't finish (term-ui's
/// endings: 1 for a failure, an interruption or a stop).
pub async fn start(runner: &mut Runner, controller: &Controller, jobs: &Jobs) -> Result<(), Exit> {
    let labels = Labels::new("Starting Docker containers", "Docker containers started")
        .failure("Docker container start");
    runner
        .step(labels, async |step| {
            check(step, controller).await?;
            job(
                step,
                controller,
                Action::Start,
                &[],
                &Tracked::default(),
                jobs,
            )
            .await?;
            Ok(())
        })
        .await
}

/// `sb docker stop`: the service check, then a stop job ignoring
/// `ignore`'s names, recorded in `jobs`.
///
/// # Errors
///
/// As [`start`].
pub async fn stop(
    runner: &mut Runner,
    controller: &Controller,
    ignore: &[String],
    jobs: &Jobs,
) -> Result<(), Exit> {
    let labels = Labels::new("Stopping Docker containers", "Docker containers stopped")
        .failure("Docker container stop");
    runner
        .step(labels, async |step| {
            check(step, controller).await?;
            job(
                step,
                controller,
                Action::Stop,
                ignore,
                &Tracked::default(),
                jobs,
            )
            .await?;
            Ok(())
        })
        .await
}

/// `sb docker restart`: the service check, then a stop job ignoring
/// `ignore`'s names, then a start job; a failed stop starts nothing.
/// Each job asked for is recorded in `jobs`.
///
/// # Errors
///
/// As [`start`].
pub async fn restart(
    runner: &mut Runner,
    controller: &Controller,
    ignore: &[String],
    jobs: &Jobs,
) -> Result<(), Exit> {
    let labels = Labels::new(
        "Restarting Docker containers",
        "Docker containers restarted",
    )
    .failure("Docker container restart");
    runner
        .step(labels, async |step| {
            check(step, controller).await?;
            let stopping = Labels::new("Stopping Docker containers", "Stopped Docker containers")
                .failure("Stop Docker containers");
            let stop = Tracked::default();
            let stopped = step
                .step(stopping, async |step| {
                    job(step, controller, Action::Stop, ignore, &stop, jobs).await
                })
                .await;
            // The floor (docker-M2): once the stop is asked for, a restart
            // ends with the start requested, or a line saying it wasn't
            // and why: a stop never asked for (its step skipped, the run
            // interrupted) or one that didn't end done.
            if let Err(exit) = stopped {
                let ended = stop.ended.get().unwrap_or(Ended::Interrupted);
                step.info(format!(
                    "the start wasn't requested: {}",
                    ended.why_no_start()
                ));
                return Err(exit.into());
            }
            start_after_stop(step, controller, jobs).await
        })
        .await
}

/// Restart's start, once its stop ended done. An interrupt as the stop's
/// last answer came (`run_until_cancelled` prefers the answer when both
/// are ready) or just after it skips the start's request undrawn: then a
/// line says so, as does a refused start, whose containers stay stopped.
async fn start_after_stop(
    step: &mut Step,
    controller: &Controller,
    jobs: &Jobs,
) -> anyhow::Result<()> {
    let starting = Labels::new("Starting Docker containers", "Started Docker containers")
        .failure("Start Docker containers");
    let start = Tracked::default();
    let started = step
        .step(starting, async |step| {
            job(step, controller, Action::Start, &[], &start, jobs).await
        })
        .await;
    if let Err(exit) = started {
        if !start.requested.get() {
            step.info("the start wasn't requested: the run was interrupted");
        } else if start.ended.get() == Some(Ended::Refused) {
            step.info(
                "the containers were stopped and stay stopped: the controller refused the start",
            );
        }
        return Err(exit.into());
    }
    Ok(())
}

/// The service check, under `step`. It takes the step's token, so exec
/// stops `systemctl` gracefully; no notice when interrupted, as no job
/// was asked for.
async fn check(step: &mut Step, controller: &Controller) -> Result<(), Exit> {
    let labels = Labels::new(
        "Checking Docker controller service",
        "Docker controller service ready",
    )
    .failure("Docker controller service check");
    step.step(labels, async |step| {
        Ok(controller.check_service(&step.token()).await?)
    })
    .await
}

/// One job under `step`: its request, then its wait, each a step whose
/// one label (sb-go gives these no others) stands for every ending.
/// Whether it was requested and how it ended short of done go in
/// `tracked`, for a restart's lines (the steps' own errors stay inside
/// the runner), and what the controller answered in `jobs`, for
/// `--json`, from the request on.
async fn job(
    step: &mut Step,
    controller: &Controller,
    action: Action,
    ignore: &[String],
    tracked: &Tracked,
    jobs: &Jobs,
) -> anyhow::Result<()> {
    let (requesting, waiting) = match action {
        Action::Start => (
            "Requesting Docker start job",
            "Waiting for Docker start job",
        ),
        Action::Stop => ("Requesting Docker stop job", "Waiting for Docker stop job"),
    };
    // Recorded before its step: a request the run's stop skips is never
    // printed (a stopped run writes no document).
    let at = jobs.begin(action);
    let asked: Job = step
        .step(Labels::new(requesting, requesting), async |step| {
            tracked.requested.set(true);
            let asked = stoppable(step, action, controller.request(action, ignore)).await;
            jobs.requested(at, &asked);
            tracked.noted(asked)
        })
        .await?;
    // A signal just as the job was accepted: the request ended done and
    // the wait would be skipped unseen (its token already cancelled), so
    // the notice goes here.
    if step.token().is_cancelled() {
        return tracked.noted(Err(interrupted(step, action).into()));
    }
    step.step(Labels::new(waiting, waiting), async |step| {
        let waited = stoppable(step, action, controller.wait(&asked)).await;
        jobs.waited(at, &waited);
        tracked.noted(waited.map(|_| ()))
    })
    .await?;
    Ok(())
}

/// `work` under `step`, ended early when the step is cancelled (Ctrl-C,
/// the command's request), as term-ui asks of a body
/// (<https://docs.rs/tokio-util/0.7.20/tokio_util/sync/struct.CancellationToken.html#method.run_until_cancelled>;
/// the request and the wait are cancelled by dropping them): then
/// decision 5's notice and `ControlError::Interrupted`.
async fn stoppable<T>(
    step: &mut Step,
    action: Action,
    work: impl Future<Output = Result<T, ControlError>>,
) -> anyhow::Result<T> {
    match step.token().run_until_cancelled(work).await {
        Some(Ok(done)) => Ok(done),
        Some(Err(err)) => {
            if no_final_status(&err) {
                notice(step, action);
            }
            Err(err.into())
        }
        None => Err(interrupted(step, action).into()),
    }
}

/// Whether `err` ended a request or a wait without a final job status, so
/// a job may have been accepted and go on without sb (docker spec
/// decision 10; docker-M2): a request that wasn't answered or whose
/// answer couldn't be read (it may have been accepted), a wait that gave
/// up (sb's timeout, failed polls, a status sb doesn't know). Not a refused request (its
/// status code is the controller's answer), nor a failed job (final), nor
/// a check or setup failure before any request.
fn no_final_status(err: &ControlError) -> bool {
    matches!(
        err,
        ControlError::Send(_)
            | ControlError::DecodeJob(_)
            | ControlError::MissingJobId
            | ControlError::Poll(_)
            | ControlError::StatusCheck(_)
            | ControlError::DecodeStatus(_)
            | ControlError::MissingStatus
            | ControlError::UnknownStatus(_)
            | ControlError::Timeout
    )
}

/// Decision 5's notice under `step`: the controller has no cancel, so a
/// job asked for may go on without sb.
fn interrupted(step: &mut Step, action: Action) -> ControlError {
    notice(step, action);
    ControlError::Interrupted
}

/// The notice that the controller may still be at work (decisions 5 and
/// 10), under `step`.
fn notice(step: &mut Step, action: Action) {
    let doing = match action {
        Action::Start => "starting",
        Action::Stop => "stopping",
    };
    step.info(format!(
        "the controller may still be {doing} containers; sb docker ps shows where they are"
    ));
}

/// What a restart needs to know of one job (the floor, docker-M2):
/// whether its request was made, and how it ended short of done.
#[derive(Default)]
struct Tracked {
    requested: Cell<bool>,
    ended: Cell<Option<Ended>>,
}

impl Tracked {
    /// `done` as it is, how it ended noted first.
    fn noted<T>(&self, done: anyhow::Result<T>) -> anyhow::Result<T> {
        if let Err(err) = &done {
            self.ended.set(Some(Ended::of(err)));
        }
        done
    }
}

/// How a job ended short of done.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Ended {
    Interrupted,
    JobFailed,
    /// The controller refused the request (its status code).
    Refused,
    /// No final job status ([`no_final_status`]).
    Unknown,
    /// Anything else (none reaches a job today: the URL and the client
    /// are checked before any request).
    Other,
}

impl Ended {
    fn of(err: &anyhow::Error) -> Self {
        match err.downcast_ref::<ControlError>() {
            Some(ControlError::Interrupted) => Ended::Interrupted,
            Some(ControlError::JobFailed(_)) => Ended::JobFailed,
            Some(ControlError::RequestStatus(_)) => Ended::Refused,
            Some(err) if no_final_status(err) => Ended::Unknown,
            _ => Ended::Other,
        }
    }

    /// Why a restart's start wasn't requested after a stop that ended so.
    fn why_no_start(self) -> &'static str {
        match self {
            Ended::Interrupted => "the run was interrupted",
            Ended::JobFailed => "the stop job failed",
            Ended::Refused => "the controller refused the stop",
            Ended::Unknown => "sb couldn't tell whether the stop finished",
            Ended::Other => "the stop wasn't done",
        }
    }
}

#[cfg(test)]
mod tests;
