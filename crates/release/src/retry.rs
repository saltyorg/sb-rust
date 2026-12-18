//! The retry policy for metadata and downloads (release spec, "Download"
//! and decision 7), as sb-go's release/retry.go: up to [`ATTEMPTS`]
//! attempts on a network error, 403, 429, 5xx or a short body; waits of
//! 1, 2 and 4 s, or what `Retry-After` asks (seconds or an HTTP date), or
//! until `X-RateLimit-Reset` when `X-RateLimit-Remaining` is `0`; a wait
//! over [`MAX_WAIT`] gives up with the reason.
//!
//! Why not reqwest's `retry` module: it classifies and budgets only, with
//! no `Retry-After`, no backoff and no retry of a short body
//! (<https://docs.rs/reqwest/0.13.5/reqwest/retry/index.html>). Its
//! default stays on underneath: a request the server refused unprocessed
//! (an HTTP/2 `GOAWAY` or `REFUSED_STREAM`) is sent again within one attempt,
//! which is safe for these GETs. Why not tower's `retry`: its
//! `ExponentialBackoff` always adds jitter (sb-go's waits are exact), and
//! a `Policy` sees the call, not the body, so a short body is out of its
//! reach (<https://docs.rs/tower/0.5.3/tower/retry/index.html>). The loop
//! is ours; its waits are tokio's `sleep`, cancelled with the step.

use std::time::Duration;

use jiff::Timestamp;
use reqwest::StatusCode;
use reqwest::header::{HeaderMap, RETRY_AFTER};

/// Attempts per request, the first included.
pub(crate) const ATTEMPTS: u32 = 4;
/// The first wait; each later one doubles it.
const BASE: Duration = Duration::from_secs(1);
/// A longer wait gives up instead.
pub(crate) const MAX_WAIT: Duration = Duration::from_secs(60);

/// A status worth another attempt: 403 (GitHub's rate limit), 429, 5xx.
pub(crate) fn retryable(status: StatusCode) -> bool {
    status == StatusCode::FORBIDDEN
        || status == StatusCode::TOO_MANY_REQUESTS
        || status.is_server_error()
}

/// The wait after failed attempt `attempt` (from 1): the backoff, or what
/// the failed response's `headers` ask, measured from `now`. `Err` with
/// the wait when it is over [`MAX_WAIT`]. A header that can't be read, or
/// a time already past, leaves the backoff (sb-go's `retryDelay`).
pub(crate) fn wait(
    attempt: u32,
    headers: Option<&HeaderMap>,
    now: Timestamp,
) -> Result<Duration, Duration> {
    // The cap only keeps the shift in range; any attempt past 7 is over
    // the limit anyway.
    let doubling = 1u32 << attempt.saturating_sub(1).min(16);
    let mut wait = BASE.saturating_mul(doubling);
    if let Some(headers) = headers {
        let text = |name: &str| {
            headers
                .get(name)
                .and_then(|value| value.to_str().ok())
                .map(str::trim)
        };
        let retry_after = text(RETRY_AFTER.as_str()).unwrap_or_default();
        if let Ok(seconds) = retry_after.parse::<u64>() {
            wait = Duration::from_secs(seconds);
        } else if let Some(at) = http_date(retry_after) {
            wait = until(now, at).unwrap_or(wait);
        } else if text("x-ratelimit-remaining") == Some("0")
            && let Some(reset) = text("x-ratelimit-reset")
                .and_then(|reset| reset.parse::<i64>().ok())
                .and_then(|reset| Timestamp::from_second(reset).ok())
        {
            wait = until(now, reset).unwrap_or(wait);
        }
    }
    if wait > MAX_WAIT { Err(wait) } else { Ok(wait) }
}

/// An HTTP date (`Sun, 06 Nov 1994 08:49:37 GMT`), read by jiff's RFC 2822
/// parser, of which RFC 9110's preferred form is a subset
/// (<https://docs.rs/jiff/1.1.1/jiff/fmt/rfc2822/struct.DateTimeParser.html#method.parse_timestamp>).
/// RFC 9110's two obsolete forms aren't read: they leave the backoff.
fn http_date(text: &str) -> Option<Timestamp> {
    jiff::fmt::rfc2822::DateTimeParser::new()
        .parse_timestamp(text)
        .ok()
}

/// From `now` to `at`, when `at` is later.
fn until(now: Timestamp, at: Timestamp) -> Option<Duration> {
    Duration::try_from(at.duration_since(now))
        .ok()
        .filter(|wait| !wait.is_zero())
}

/// Why a retry was given up: the wait it would have needed, in whole
/// seconds rounded up, against the limit.
pub(crate) fn too_long(wait: Duration) -> String {
    let seconds = wait.as_secs() + u64::from(wait.subsec_nanos() > 0);
    format!(
        "retry wait {seconds}s exceeds the {}s limit",
        MAX_WAIT.as_secs()
    )
}

#[cfg(test)]
mod tests;
