//! rTorrent (sb-go's `motd/rtorrent.go`, through go-rtorrent): XML-RPC
//! `POST <url>`, Basic auth when both `user` and `password` are set.
//! `system.hostname` first, as the quick check (1 s), then the data (the
//! instance's `timeout`, or sb-go's 20 s): one `d.multicall2` over the
//! main view with the three fields counted, and the two global rates.
//! sb-go made a `d.is_active` call per torrent; the multicall has it
//! (Difference 13), so the data is exactly three calls, sent as one
//! `system.multicall` request, so one round trip where sb-go made three
//! in a row (each call's answer and error as when asked alone).

use std::string::FromUtf8Error;
use std::sync::Arc;
use std::time::Duration;

use super::xmlrpc::{self, Value};
use super::{Answer, DEFAULT_TIMEOUT, Shared, Summary, bytes, rate_bytes, torrents_summary};
use crate::config::{AppSection, Instance};
use crate::{Out, Paint};

/// sb-go's limit for the data, after the 1 s check.
pub const DATA_TIMEOUT: Duration = Duration::from_secs(20);

/// The data's answers may list every torrent: they are read up to this
/// many bytes (about 130,000 torrents: each row is about 120 bytes here),
/// not sb-config's 1 MiB.
pub const MAX_DATA: usize = 16 << 20;

/// The two global rates' methods.
const DOWN_RATE: &str = "throttle.global_down.rate";
const UP_RATE: &str = "throttle.global_up.rate";

/// Which limit a call has: the fixed 1 s check, or the data's (the
/// instance's `timeout` or 20 s), each cut to what is left of the
/// section's 30 s when the call starts.
#[derive(Clone, Copy, Debug)]
enum Limit {
    Check,
    Data,
}

/// rTorrent's section value.
pub async fn rtorrent(section: Option<&AppSection>, shared: &Arc<Shared>, paint: &Paint) -> Out {
    let paint_each = paint.clone();
    let answers = super::ask_each(
        "rtorrent",
        section,
        "rTorrent",
        shared,
        |instance| !instance.url.is_empty(),
        move |shared, instance| {
            let paint = paint_each.clone();
            async move { ask(&shared, &instance, &paint).await }
        },
    )
    .await;
    super::listing(answers, paint)
}

async fn ask(shared: &Shared, instance: &Instance, paint: &Paint) -> Answer {
    fetch(shared, instance)
        .await
        .map(|counts| Summary {
            text: counts.summary(paint),
            value: counts.value(),
        })
        .map_err(|err| shared.error_text(&shared.hide_login(instance, &err)))
}

/// The torrents, counted, and the two rates.
#[derive(Debug, Default, PartialEq, Eq)]
struct Counts {
    downloading: usize,
    seeding: usize,
    stopped: usize,
    errored: usize,
    down: i64,
    up: i64,
}

impl Counts {
    fn summary(&self, paint: &Paint) -> String {
        let speed = |rate: i64| format!("{}/s", bytes(rate_bytes(rate)));
        torrents_summary(
            paint,
            [self.downloading, self.seeding, self.stopped, self.errored],
            &speed(self.down),
            &speed(self.up),
        )
    }

    /// The `--json` value (motd spec, `--json`).
    fn value(&self) -> serde_json::Value {
        let speed = |rate: i64| format!("{}/s", bytes(rate_bytes(rate)));
        super::torrents_value(
            [self.downloading, self.seeding, self.stopped, self.errored],
            &speed(self.down),
            &speed(self.up),
        )
    }
}

/// One XML-RPC call's first parameter.
async fn call(
    shared: &Shared,
    instance: &Instance,
    method: &str,
    params: &[&str],
    limit: Limit,
) -> Result<Value, String> {
    let body = xmlrpc::method_call(method, params).map_err(|err| err.to_string())?;
    first_param(post(shared, instance, body, limit).await?)
}

/// A call's first parameter, of those its answer holds.
fn first_param(params: Vec<Value>) -> Result<Value, String> {
    params
        .into_iter()
        .next()
        .ok_or_else(|| "an answer without a value".to_string())
}

/// `calls` as one `system.multicall`: each call's first parameter or its
/// error, in order, as [`call`] would give it alone (fewer when the
/// answer has fewer entries). A failed request is the whole call's
/// error.
async fn multicall(
    shared: &Shared,
    instance: &Instance,
    calls: &[(&str, &[&str])],
    limit: Limit,
) -> Result<Vec<Result<Value, String>>, String> {
    let body = xmlrpc::multicall(calls).map_err(|err| err.to_string())?;
    let answer = first_param(post(shared, instance, body, limit).await?)?;
    Ok(xmlrpc::multicall_results(answer)
        .map_err(|err| err.to_string())?
        .into_iter()
        .map(|result| result.map_err(|err| err.to_string()).and_then(first_param))
        .collect())
}

/// One request's answer, read within its cap and parsed on tokio's
/// blocking pool through cli-core's `spawn::blocking` (the run's span
/// carried), as a multicall can be large
/// (<https://docs.rs/tokio/1.54.1/tokio/task/fn.spawn_blocking.html>).
async fn post(
    shared: &Shared,
    instance: &Instance,
    body: Vec<u8>,
    limit: Limit,
) -> Result<Vec<Value>, String> {
    let (timeout, cap) = match limit {
        Limit::Check => (shared.within(DEFAULT_TIMEOUT), sb_config::http::MAX_BODY),
        Limit::Data => (shared.timeout(instance, DATA_TIMEOUT), MAX_DATA),
    };
    let client = shared.client().await?;
    let mut request = client
        .post(instance.url.as_str())
        .header("Content-Type", "text/xml")
        .body(body)
        .timeout(timeout);
    let user = instance.user.as_deref().unwrap_or_default();
    let password = instance.password.as_deref().unwrap_or_default();
    if !user.is_empty() && !password.is_empty() {
        request = request.basic_auth(user, Some(password));
    }
    let response = request.send().await.map_err(|err| {
        format!(
            "POST failed: {}",
            sb_config::http::error_chain(&err.without_url())
        )
    })?;
    let status = response.status();
    if status != reqwest::StatusCode::OK {
        return Err(format!("rTorrent returned status code {}", status.as_u16()));
    }
    let body = sb_config::http::body_within(response, cap).await?;
    sb_cli_core::spawn::blocking(move || {
        // Checked first: the lossy conversion goes byte by byte.
        let text = String::from_utf8(body).unwrap_or_else(FromUtf8Error::into_utf8_lossy);
        xmlrpc::response(&text).map_err(|err| err.to_string())
    })
    .await
    .map_err(|err| err.to_string())?
}

async fn fetch(shared: &Shared, instance: &Instance) -> Result<Counts, String> {
    let hostname = call(shared, instance, "system.hostname", &[], Limit::Check)
        .await
        .map_err(|err| {
            format!("could not connect to rtorrent: system.hostname XMLRPC call failed: {err}")
        })?;
    if first(&hostname).str().is_none() {
        return Err("could not connect to rtorrent: result isn't string".to_string());
    }
    let fields = ["", "main", "d.is_active=", "d.complete=", "d.message="];
    let calls: [(&str, &[&str]); 3] = [("d.multicall2", &fields), (DOWN_RATE, &[]), (UP_RATE, &[])];
    let rows_failed =
        |err: String| format!("could not get torrents: d.multicall2 XMLRPC call failed: {err}");
    let mut answers = multicall(shared, instance, &calls, Limit::Data)
        .await
        .map_err(rows_failed)?
        .into_iter();
    let mut next = || {
        answers
            .next()
            .unwrap_or_else(|| Err("an answer without a value".to_string()))
    };
    // The calls' errors in the order sb-go met them: the rows, their
    // count, then each rate.
    let rows = next().map_err(rows_failed)?;
    let mut counts = count(&rows)?;
    drop(rows);
    let rate = |answer: Result<Value, String>, method: &str, what: &str| {
        let value = answer.map_err(|err| {
            format!("could not get {what} rate: {method} XMLRPC call failed: {err}")
        })?;
        first(&value)
            .int()
            .ok_or_else(|| format!("could not get {what} rate: result isn't int"))
    };
    counts.down = rate(next(), DOWN_RATE, "download")?;
    counts.up = rate(next(), UP_RATE, "upload")?;
    Ok(counts)
}

/// A single value, or the first of a list (go-rtorrent's reading of a
/// scalar answer).
fn first(value: &Value) -> &Value {
    match value {
        Value::Array(items) => items.first().unwrap_or(value),
        other => other,
    }
}

/// sb-go's counting of the multicall's rows (`[is_active, complete,
/// message]` each): a message is an error; else active and complete is
/// seeding, active is downloading, inactive is stopped.
fn count(rows: &Value) -> Result<Counts, String> {
    let bad = || "could not get torrents: unexpected answer from rTorrent".to_string();
    let Value::Array(rows) = rows else {
        return Err(bad());
    };
    let mut counts = Counts::default();
    for row in rows {
        let Value::Array(fields) = row else {
            return Err(bad());
        };
        let [active, complete, message] = fields.as_slice() else {
            return Err(bad());
        };
        let (Some(active), Some(complete), Some(message)) =
            (active.int(), complete.int(), message.str())
        else {
            return Err(bad());
        };
        if !message.is_empty() {
            counts.errored += 1;
        } else if active == 1 {
            if complete > 0 {
                counts.seeding += 1;
            } else {
                counts.downloading += 1;
            }
        } else {
            counts.stopped += 1;
        }
    }
    Ok(counts)
}

#[cfg(test)]
mod tests;
