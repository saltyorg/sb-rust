//! Asking the controller for a job and waiting for it (sb-go's
//! `requestDockerJob`, `waitForJobCompletion` and `getJobStatus`).

use std::time::Duration;

use super::{
    Action, ContainerOutcome, ControlError, Controller, FailedContainer, Failure, Job, Report,
};

/// How many failed polls in a row the wait rides out before it gives up
/// (docker spec decision 10; docker-M2): a poll that can't reach the
/// controller, times out, gets a non-200 or no status. One alone can be
/// a blip: a pooled connection the controller was just closing
/// (docker-L4), a moment of load. Three that fail at once take 10 s (two
/// 5 s intervals between them); three that time out take 40 s (three
/// 10 s request limits and the two intervals): long enough to mean the
/// controller is gone or stuck, short beside the wait's 300 s or 600 s.
/// They don't lengthen the wait: its limit is one of time.
pub(super) const FAILED_POLLS_IN_A_ROW: u32 = 3;

impl Controller {
    /// Ask the controller for a job: `POST <base>/start` or `/stop`, each
    /// non-empty name in `ignore` as an `ignore` query value. The
    /// request's limit covers reading the answer too, so a timeout part way
    /// through the body is a decode error, as Go's client gives it through
    /// its `Decoder`. Each request and its answer go to the run log.
    ///
    /// # Errors
    ///
    /// The [`ControlError`] that names what failed: the request, its
    /// status, its answer's decoding or a missing job ID.
    pub async fn request(&self, action: Action, ignore: &[String]) -> Result<Job, ControlError> {
        let mut url = self.url(&[action.segment()])?;
        let names: Vec<&String> = ignore.iter().filter(|name| !name.is_empty()).collect();
        // Only with names: an empty `query_pairs_mut` would leave a bare
        // `?`, where sb-go's `Encode` of nothing gives no query.
        if !names.is_empty() {
            let mut query = url.query_pairs_mut();
            for name in &names {
                query.append_pair("ignore", name);
            }
        }
        tracing::info!(method = "POST", path = url.path(), ignored = ?names, "controller request");
        let response = self
            .http
            .post(url)
            .header(reqwest::header::CONTENT_TYPE, "application/json")
            .timeout(self.request_timeout)
            .send()
            .await
            .map_err(|err| ControlError::Send(cause(&err)))?;
        let status = response.status();
        tracing::info!(status = status.as_u16(), "controller answer");
        if status != reqwest::StatusCode::OK {
            return Err(ControlError::RequestStatus(status.as_u16()));
        }
        let body = self.body(response).await.map_err(ControlError::DecodeJob)?;
        let answer: Option<JobAnswer> = first_value(&body).map_err(ControlError::DecodeJob)?;
        match answer.and_then(|a| a.job_id) {
            Some(id) if !id.trim().is_empty() => {
                tracing::info!(job = %sb_cli_core::config::escape_controls(&id), "controller job");
                Ok(Job { id, action })
            }
            _ => Err(ControlError::MissingJobId),
        }
    }

    /// Wait for `job` to end (sb-go's `waitForJobCompletion`, for as long
    /// as the controller gives the job and its ending:
    /// [`Controller::window`]): its status asked at once, then after
    /// `first_wait`, each wait twice the last up to `poll_interval`
    /// ([`wait_until`]). Cancelled
    /// by dropping the future (the step's token, `run_until_cancelled`:
    /// <https://docs.rs/tokio-util/0.7.20/tokio_util/sync/struct.CancellationToken.html#method.run_until_cancelled>).
    /// Each status goes to the run log.
    ///
    /// A completed job's [`Report`] is what the controller said of it:
    /// each container's outcome (`--json`, docker spec).
    ///
    /// # Errors
    ///
    /// The [`ControlError`] that ended the wait: the job failed (with what
    /// the controller said of it), an unknown status, the last of
    /// [`FAILED_POLLS_IN_A_ROW`] failed polls (or a failed last poll), or
    /// the job still pending or running at the limit.
    pub async fn wait(&self, job: &Job) -> Result<Report, ControlError> {
        let url = self.url(&["job_status", job.id()])?;
        let window = self.window(job.action());
        wait_until(window, self.first_wait, self.poll_interval, || {
            self.status(url.clone(), job)
        })
        .await
    }

    /// One poll (sb-go's `getJobStatus`): the job's status, escaped for
    /// the log and the screen.
    async fn status(&self, url: reqwest::Url, job: &Job) -> Result<Polled, ControlError> {
        let response = self
            .http
            .get(url)
            .timeout(self.request_timeout)
            .send()
            .await
            .map_err(|err| ControlError::Poll(cause(&err)))?;
        let code = response.status();
        if code != reqwest::StatusCode::OK {
            tracing::info!(status = code.as_u16(), "job status answer");
            return Err(ControlError::StatusCheck(code.as_u16()));
        }
        let body = self
            .body(response)
            .await
            .map_err(ControlError::DecodeStatus)?;
        let answer: Option<StatusAnswer> =
            first_value(&body).map_err(ControlError::DecodeStatus)?;
        let Some(answer) = answer else {
            return Err(ControlError::MissingStatus);
        };
        match answer.status.as_deref() {
            Some(status) if !status.is_empty() => {
                let status = sb_cli_core::config::escape_controls(status);
                tracing::info!(
                    job = %sb_cli_core::config::escape_controls(job.id()),
                    status = %status,
                    "job status"
                );
                Ok(match status.as_str() {
                    "completed" => Polled::Completed(answer.report()),
                    "failed" => Polled::Failed(answer.failure()),
                    "pending" | "running" => Polled::Waiting,
                    _ => Polled::Unknown(status),
                })
            }
            _ => Err(ControlError::MissingStatus),
        }
    }

    /// `base` with `segments` added to its path, one segment each (escaped
    /// as path segments; `pop_if_empty` so a bare base gives `/start`, not
    /// `//start`:
    /// <https://docs.rs/url/2.5.8/url/struct.PathSegmentsMut.html#method.pop_if_empty>).
    pub(super) fn url(&self, segments: &[&str]) -> Result<reqwest::Url, ControlError> {
        let mut url = self.base.clone();
        url.path_segments_mut()
            .map_err(|()| ControlError::ParseUrl(format!("{}: can't take a path", self.base)))?
            .pop_if_empty()
            .extend(segments);
        Ok(url)
    }

    /// At most `body_limit` bytes of `response`'s body, read chunk by chunk
    /// (<https://docs.rs/reqwest/0.13.5/reqwest/struct.Response.html#method.chunk>),
    /// as sb-go's `LimitReader` reads it; the cause when reading fails.
    /// Why not `http_body_util::Limited`: it fails past the limit, where
    /// sb-go keeps the first part. Why not sb-config's `http::body`, which
    /// does the same with its own error text: sb-docker may not depend on
    /// sb-config (deny.toml).
    pub(super) async fn body(&self, mut response: reqwest::Response) -> Result<Vec<u8>, String> {
        let mut body = Vec::new();
        while body.len() < self.body_limit {
            match response.chunk().await {
                Ok(Some(chunk)) => append_within(&mut body, &chunk, self.body_limit),
                Ok(None) => break,
                Err(err) => return Err(cause(&err)),
            }
        }
        Ok(body)
    }
}

/// The part of `chunk` that still fits under `cap` added to `body`, so
/// the body's length never exceeds `cap` (a chunk can be far larger than
/// what is left); its capacity can still grow by `Vec`'s amortized
/// doubling.
fn append_within(body: &mut Vec<u8>, chunk: &[u8], cap: usize) {
    let room = cap.saturating_sub(body.len());
    body.extend_from_slice(&chunk[..chunk.len().min(room)]);
}

/// The job-creation answer's one field sb reads.
#[derive(serde::Deserialize)]
struct JobAnswer {
    job_id: Option<String>,
}

/// What one poll said of the job.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Polled {
    Completed(Report),
    Failed(Failure),
    /// `pending` or `running`.
    Waiting,
    /// Another status, escaped.
    Unknown(String),
}

/// The wait's schedule, over `poll` (one status each call): the first at
/// once, the second `first` after its answer, then each wait after an
/// answer twice the one before, up to `interval` (250 ms, 500 ms, 1 s,
/// 2 s, 4 s, then 5 s: a short job is seen soon after it ends, a long one
/// asked about every 5 s as sb-go does; a failed poll's wait is `interval`
/// and the ones after it too; `first` is above zero, or the waits would
/// stay at zero), the last one when `limit`
/// has passed since the wait began (the sleep before it cut short), so
/// a job is asked about up to its limit and no longer (docker spec
/// decision 12); no sleep after the last. A few failed polls in a row are
/// ridden out (decision 10). The time is tokio's, so a test's paused
/// clock runs it (<https://docs.rs/tokio/1.54.1/tokio/time/fn.pause.html>).
/// Why not `tokio::time::interval`: its period runs from the tick, where
/// sb-go's timer starts after each answer. Why not `tokio::time::timeout_at`
/// around the loop: it would drop a poll in flight at the limit, where the
/// last poll's own answer ends the wait. Why not tower's
/// `ExponentialBackoff` (in the tree under reqwest,
/// <https://docs.rs/tower/0.5.3/tower/retry/backoff/index.html>) for the
/// doubling: its `next_backoff` gives a `Sleep`, not a duration the
/// deadline can cut, and its count is private, so a failed poll can't put
/// the wait back to the full interval.
pub(super) async fn wait_until<F, P>(
    limit: Duration,
    first: Duration,
    interval: Duration,
    mut poll: F,
) -> Result<Report, ControlError>
where
    F: FnMut() -> P,
    P: Future<Output = Result<Polled, ControlError>>,
{
    let deadline = tokio::time::Instant::now() + limit;
    let mut failed = 0;
    let mut wait = first.min(interval);
    loop {
        let polled = poll().await;
        let now = tokio::time::Instant::now();
        let last = now >= deadline;
        match polled {
            Ok(Polled::Completed(report)) => return Ok(report),
            Ok(Polled::Failed(failure)) => return Err(ControlError::JobFailed(failure)),
            Ok(Polled::Unknown(status)) => return Err(ControlError::UnknownStatus(status)),
            Ok(Polled::Waiting) if last => return Err(ControlError::Timeout),
            Ok(Polled::Waiting) => failed = 0,
            // A few failed polls in a row are ridden out (docker spec
            // decision 10).
            Err(err) => {
                failed += 1;
                if failed >= FAILED_POLLS_IN_A_ROW || last {
                    return Err(err);
                }
                let error: &(dyn std::error::Error + 'static) = &err;
                tracing::warn!(error, failed, "job status poll failed; asking again");
                // The full interval after a failed poll, so a few in a
                // row still span decision 10's 10 s.
                wait = interval;
            }
        }
        tokio::time::sleep(wait.min(deadline.saturating_duration_since(now))).await;
        wait = wait.saturating_mul(2).min(interval);
    }
}

/// The status answer's fields sb reads: the status, and for a failed job
/// what the controller said of it (docs/platform-notes/docker-controller.md;
/// the controller's `jobStatusResponse`). Each one absent or `null` is
/// none.
#[derive(serde::Deserialize)]
struct StatusAnswer {
    status: Option<String>,
    error: Option<String>,
    failed: Option<Vec<String>>,
    outcomes: Option<Vec<OutcomeAnswer>>,
}

/// One container's entry in a job's `outcomes`.
#[derive(serde::Deserialize)]
struct OutcomeAnswer {
    container: Option<String>,
    outcome: Option<String>,
    reason: Option<String>,
    error: Option<String>,
}

/// The outcomes that keep a container from the requested state, the
/// controller's `blocked`, `failed` and `canceled`; `changed`,
/// `unchanged`, `ignored` and `protected` don't fail a job.
const FAILING: [&str; 3] = ["failed", "blocked", "canceled"];

impl StatusAnswer {
    /// The failed job's [`Failure`]: the containers its `failed` names, in
    /// its order, then any other whose outcome failed it, each with its
    /// `outcomes` entry where it has one. Every text made safe for one
    /// line (cli-core's `exit::escaped`, which keeps quotes as they are:
    /// Docker's errors quote paths); blank names and fields left out.
    fn failure(&self) -> Failure {
        let escape = |text: Option<&str>| {
            text.filter(|t| !t.trim().is_empty())
                .map(sb_cli_core::exit::escaped)
        };
        let outcomes = self.outcomes.as_deref().unwrap_or_default();
        let mut names: Vec<&str> = self
            .failed
            .iter()
            .flatten()
            .map(String::as_str)
            .filter(|name| !name.trim().is_empty())
            .collect();
        for o in outcomes {
            if let (Some(name), Some(outcome)) = (o.container.as_deref(), o.outcome.as_deref())
                && FAILING.contains(&outcome)
                && !name.trim().is_empty()
                && !names.contains(&name)
            {
                names.push(name);
            }
        }
        let containers = names
            .into_iter()
            .map(|name| {
                let entry = outcomes
                    .iter()
                    .find(|o| o.container.as_deref() == Some(name));
                let field = |pick: fn(&OutcomeAnswer) -> Option<&str>| escape(entry.and_then(pick));
                let outcome = field(|o| o.outcome.as_deref());
                FailedContainer {
                    name: sb_cli_core::exit::escaped(name),
                    // A reason or an error shows only with its outcome.
                    reason: outcome
                        .as_ref()
                        .and_then(|_| field(|o| o.reason.as_deref())),
                    error: outcome.as_ref().and_then(|_| field(|o| o.error.as_deref())),
                    outcome,
                }
            })
            .collect();
        Failure {
            error: escape(self.error.as_deref()),
            containers,
            report: self.report(),
        }
    }

    /// What the controller said of the job, as it said it (docker spec,
    /// `--json`): its `error`, and each `outcomes` entry in its order,
    /// then each name its `failed` lists without one. Blank names and
    /// blank fields are left out, as on screen; nothing is escaped here
    /// (`json::line` escapes the controls).
    fn report(&self) -> Report {
        let given =
            |text: Option<&str>| text.filter(|t| !t.trim().is_empty()).map(ToOwned::to_owned);
        let mut containers: Vec<ContainerOutcome> = self
            .outcomes
            .iter()
            .flatten()
            .filter_map(|o| {
                Some(ContainerOutcome {
                    name: given(o.container.as_deref())?,
                    outcome: given(o.outcome.as_deref()),
                    reason: given(o.reason.as_deref()),
                    error: given(o.error.as_deref()),
                })
            })
            .collect();
        for name in self.failed.iter().flatten() {
            if !name.trim().is_empty() && !containers.iter().any(|c| c.name == *name) {
                containers.push(ContainerOutcome {
                    name: name.clone(),
                    ..ContainerOutcome::default()
                });
            }
        }
        Report {
            error: given(self.error.as_deref()),
            containers,
        }
    }
}

/// The first JSON value in `body`, as Go's `Decoder` reads one: trailing
/// data is ignored (`serde_json`'s `StreamDeserializer`; `from_slice` would
/// refuse it:
/// <https://docs.rs/serde_json/1.0.154/serde_json/struct.StreamDeserializer.html>).
/// No value at all is Go's `EOF`.
pub(super) fn first_value<T: serde::de::DeserializeOwned>(body: &[u8]) -> Result<T, String> {
    match serde_json::Deserializer::from_slice(body)
        .into_iter::<T>()
        .next()
    {
        Some(Ok(value)) => Ok(value),
        Some(Err(err)) => Err(err.to_string()),
        None => Err("EOF".to_string()),
    }
}

/// A reqwest error with its causes on one line (`a: b: c`; cli-core's
/// `chain`), control characters escaped.
pub(super) fn cause(err: &reqwest::Error) -> String {
    let text = sb_cli_core::exit::chain(err)
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join(": ");
    sb_cli_core::config::escape_controls(&text)
}

#[cfg(test)]
mod tests;
