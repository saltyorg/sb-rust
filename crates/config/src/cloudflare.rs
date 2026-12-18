//! The Cloudflare check (config spec, "Cloudflare"; sb-go's
//! `validateCloudflareCredentialsWithOptions` on cloudflare-go v7.13.1):
//! a global key's `GET /user`, with it the zone of `user.domain` (its
//! registrable domain under the public suffix list), then the zone's
//! SSL/TLS mode, each request retried as cloudflare-go retries. sb-go's guidance follows
//! any zone or SSL failure; the credentials never appear in what it
//! reports.

use std::time::Duration;

use reqwest::header::HeaderMap;

use crate::http::{Http, body, error_chain, remote_text};
use crate::issue::escape_controls;
use crate::secret::hide;

/// Cloudflare's API base (cloudflare-go's default).
pub const BASE_URL: &str = "https://api.cloudflare.com/client/v4/";

/// The credentials a check uses (the structure checks have passed).
#[derive(Clone, PartialEq, Eq)]
pub enum Credentials {
    /// A global API key and its user's email.
    Global { key: String, email: String },
    /// A scoped API token.
    Token(String),
}

impl std::fmt::Debug for Credentials {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Credentials::Global { .. } => "Credentials::Global",
            Credentials::Token(_) => "Credentials::Token",
        })
    }
}

/// How long to wait before retry `count` (0-based) when the answer names
/// no delay: cloudflare-go's backoff, or a test's.
pub type Backoff<'a> = dyn Fn(u32) -> Duration + Sync + 'a;

/// Where and how the check runs.
pub struct Check<'a> {
    pub http: &'a Http,
    /// The API base (`CLOUDFLARE_BASE_URL` or `BASE_URL`); `base_url`'s
    /// slash rule is applied to it.
    pub base_url: &'a str,
    pub backoff: &'a Backoff<'a>,
}

/// The backoff, a closure, is left out.
impl std::fmt::Debug for Check<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Check")
            .field("http", self.http)
            .field("base_url", &self.base_url)
            .finish_non_exhaustive()
    }
}

/// A base URL as cloudflare-go's `WithBaseURL` takes it: a path without a
/// trailing slash gets one, so its last segment survives resolution.
#[must_use]
pub fn base_url(text: &str) -> String {
    match reqwest::Url::parse(text) {
        Ok(url) if !url.path().is_empty() && !url.path().ends_with('/') => {
            let mut url = url;
            let path = format!("{}/", url.path());
            url.set_path(&path);
            url.to_string()
        }
        _ => text.to_string(),
    }
}

/// cloudflare-go's backoff (`retryDelay`): 0.5 s doubling per retry, at
/// most 8 s, less a random quarter at most, drawn with fastrand
/// (<https://docs.rs/fastrand/2.5.0/fastrand/fn.u64.html>), which the
/// facts half's temp names brought into sb-config.
#[must_use]
pub fn backoff(count: u32) -> Duration {
    let full = Duration::from_millis(500)
        .saturating_mul(2u32.saturating_pow(count))
        .min(Duration::from_secs(8));
    let quarter = u64::try_from((full / 4).as_nanos())
        .unwrap_or(u64::MAX)
        .max(1);
    // Below a quarter of `full`, so nothing saturates.
    full.saturating_sub(Duration::from_nanos(fastrand::u64(0..quarter)))
}

/// The longest a delay the server names is waited (maintainer,
/// 2026-11-05; a listed difference: cloudflare-go waits as long as it
/// says, so one answer could hold the step for an hour).
const MAX_NAMED_DELAY: Duration = Duration::from_secs(60);

/// cloudflare-go's `retryDelay`: the answer's `Retry-After-Ms`
/// (milliseconds), else its `Retry-After` (seconds, or an HTTP date read
/// with jiff's RFC 2822 parser, a little looser than Go's RFC 1123:
/// <https://docs.rs/jiff/1.1.1/jiff/fmt/rfc2822/struct.DateTimeParser.html#method.parse_timestamp>),
/// never negative and at most [`MAX_NAMED_DELAY`]; else
/// `backoff(count)`. As in Go, a value that doesn't parse as a float
/// (`1e400` overflows) is skipped, and one past Go's Duration (`inf`,
/// `1e300`) converts to a negative duration on amd64, hence 0.
pub(crate) fn retry_delay(
    headers: Option<&HeaderMap>,
    count: u32,
    backoff: &Backoff<'_>,
) -> Duration {
    let named = headers.and_then(|headers| {
        let value = |name: &str| {
            headers
                .get(name)
                .and_then(|v| v.to_str().ok())
                .filter(|v| !v.is_empty())
        };
        if let Some(ms) = value("retry-after-ms") {
            return go_float(ms).map(|ms| ms / 1000.0);
        }
        let after = value("retry-after")?;
        go_float(after).or_else(|| {
            let at = jiff::fmt::rfc2822::DateTimeParser::new()
                .parse_timestamp(after)
                .ok()?;
            Some(jiff::Timestamp::now().duration_until(at).as_secs_f64())
        })
    });
    match named {
        // Go's Duration holds about 292 years of nanoseconds; past it (or
        // NaN) the conversion goes negative on amd64. (Go's `time.Until`
        // saturates a far-future date instead, waiting ~292 years, which
        // the cap would make a minute: here a date ~292 years out doesn't
        // wait. A listed difference that no real server sends.)
        Some(seconds) if seconds * 1e9 < 9.223_372_036_854_775e18 => {
            Duration::from_secs_f64(seconds.max(0.0)).min(MAX_NAMED_DELAY)
        }
        Some(_) => Duration::ZERO,
        None => backoff(count),
    }
}

/// Go's `strconv.ParseFloat(_, 64)`: what it reads (`rules`' check, its
/// infinities included), as a number; `None` for an overflow like
/// `1e400`, which Go refuses.
fn go_float(text: &str) -> Option<f64> {
    crate::rules::go_parses_float(text)
        .then(|| text.replace('_', "").parse().ok())
        .flatten()
}

/// cloudflare-go's `shouldRetry`: a connection error (or a timeout);
/// `x-should-retry` when it says `true` or `false`; else 408, 409, 429
/// and 5xx.
fn should_retry(response: Option<&reqwest::Response>) -> bool {
    let Some(response) = response else {
        return true;
    };
    match response
        .headers()
        .get("x-should-retry")
        .and_then(|v| v.to_str().ok())
    {
        Some("true") => true,
        Some("false") => false,
        _ => {
            let status = response.status().as_u16();
            matches!(status, 408 | 409 | 429) || status >= 500
        }
    }
}

/// cloudflare-go's attempts: the first and two retries. The loop is ours:
/// reqwest's own retries have no backoff (its policy's future is
/// `Ready<()>`) and their classifier sees no headers, so neither
/// `x-should-retry` nor `Retry-After` could be honoured
/// (<https://docs.rs/reqwest/0.13.5/reqwest/retry/index.html>); no retry
/// middleware crate is in the tree (docs/platform-notes/cloudflare-go-retries.md).
const ATTEMPTS: u32 = 3;

/// cloudflare-go's auth headers, each marked sensitive (kept out of any
/// debug output): `authorization: Bearer` for a token, `X-Auth-Key` and
/// `X-Auth-Email` for a global key. A value no header can hold is refused
/// before any request (Go would send it to fail and retry).
fn auth_headers(credentials: &Credentials) -> Result<HeaderMap, String> {
    let value = |text: &str, key: &str| {
        let mut value = reqwest::header::HeaderValue::from_str(text)
            .map_err(|_| format!("cloudflare.{key} isn't a valid header value"))?;
        value.set_sensitive(true);
        Ok::<_, String>(value)
    };
    let mut headers = HeaderMap::new();
    match credentials {
        Credentials::Global { key, email } => {
            headers.insert("x-auth-key", value(key, "api")?);
            headers.insert("x-auth-email", value(email, "email")?);
        }
        Credentials::Token(token) => {
            headers.insert(
                reqwest::header::AUTHORIZATION,
                value(&format!("Bearer {token}"), "scoped_token")?,
            );
        }
    }
    Ok(headers)
}

impl Check<'_> {
    /// `GET` the path `segments` (relative to the base, as Go's URL
    /// resolution, <https://docs.rs/url/2.5.8/url/struct.Url.html#method.join>)
    /// with `credentials`, retried as cloudflare-go retries: the JSON
    /// answer, or the cause (the status and Cloudflare's messages, or the
    /// transport error), with the credentials taken out, escaped and cut.
    async fn get(
        &self,
        credentials: &Credentials,
        segments: &[&str],
        query: Option<(&str, &str)>,
    ) -> Result<serde_json::Value, String> {
        let (first, rest) = segments.split_first().unwrap_or((&"", &[]));
        let mut url = reqwest::Url::parse(&base_url(self.base_url))
            .and_then(|base| base.join(first))
            .map_err(|err| format!("invalid Cloudflare base URL: {err}"))?;
        if let Ok(mut path) = url.path_segments_mut() {
            path.extend(rest);
        }
        if let Some((name, value)) = query {
            url.query_pairs_mut().append_pair(name, value);
        }
        let secrets = |text: &str| match credentials {
            Credentials::Global { key, .. } => hide(text, key),
            Credentials::Token(token) => hide(text, token),
        };
        let headers = auth_headers(credentials)?;
        // Built at the first request (`Http::client`).
        let client = self.http.client()?;
        let mut retry = 0;
        let outcome = loop {
            let sent = client
                .get(url.clone())
                .headers(headers.clone())
                .send()
                .await;
            if retry + 1 >= ATTEMPTS || !should_retry(sent.as_ref().ok()) {
                break sent;
            }
            let delay = retry_delay(
                sent.as_ref().ok().map(reqwest::Response::headers),
                retry,
                self.backoff,
            );
            // The answer is dropped before the wait, as cloudflare-go closes it.
            drop(sent);
            // reqwest runs on tokio; its timer waits between attempts.
            tokio::time::sleep(delay).await;
            retry += 1;
        };
        let response = outcome.map_err(|err| remote_text(&secrets(&error_chain(&err))))?;
        let status = response.status();
        let bytes = body(response).await.map_err(|err| secrets(&err))?;
        let answer = serde_json::from_slice::<serde_json::Value>(&bytes);
        if status.is_success() {
            return answer.map_err(|_| "the answer isn't JSON".to_string());
        }
        let mut cause = format!(
            "HTTP {} {}",
            status.as_u16(),
            status.canonical_reason().unwrap_or("")
        )
        .trim_end()
        .to_string();
        let messages: Vec<String> = answer
            .ok()
            .as_ref()
            .and_then(|answer| answer.get("errors"))
            .and_then(serde_json::Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(|error| {
                let message = error.get("message")?.as_str()?;
                Some(
                    match error.get("code").and_then(serde_json::Value::as_i64) {
                        Some(code) => format!("{message} ({code})"),
                        None => message.to_string(),
                    },
                )
            })
            .collect();
        if !messages.is_empty() {
            cause.push_str(": ");
            cause.push_str(&messages.join("; "));
        }
        Err(remote_text(&secrets(&cause)))
    }
}

/// The check: nothing, or why not (sb-go's text, guidance included; the
/// domain and zone echoed escaped).
///
/// # Errors
///
/// The text shown when the check fails: the credentials or the zone
/// refused, the service unreachable or answering unexpectedly.
pub async fn check(
    check: &Check<'_>,
    credentials: &Credentials,
    domain: &str,
) -> Result<(), String> {
    let zone = root_domain(domain);
    // A global key's own check, and beside it the zone lookup (a listed
    // difference, the maintainer's of 2026-11-20: sb-go asks one after
    // the other), each answer taken in sb-go's order: the key's failure
    // first, the zone's after a key that passed. `try_join!` ends at the
    // key's failure, dropping the lookup, and never at the lookup's,
    // which it holds until the key's answer
    // (<https://docs.rs/tokio/1.54.1/tokio/macro.try_join.html>).
    let user = async {
        check
            .get(credentials, &["user"], None)
            .await
            .map_err(|cause| format!("cloudflare Global API key verification failed: {cause}"))
    };
    let looked_up = match (credentials, &zone) {
        (Credentials::Global { .. }, Ok(zone)) => {
            let zones = async {
                Ok::<_, String>(
                    check
                        .get(credentials, &["zones"], Some(("name", zone)))
                        .await,
                )
            };
            let (_user, zones) = tokio::try_join!(user, zones)?;
            Some(zones)
        }
        // A domain with no zone: the key's answer first, as sb-go.
        (Credentials::Global { .. }, Err(_)) => {
            user.await?;
            None
        }
        (Credentials::Token(_), _) => None,
    };
    let zone = zone?;
    let shown = escape_controls(&zone);
    let guidance = |operation: &str, setting: &str, cause: String| {
        guidance(credentials, operation, setting, &shown, &cause)
    };
    let zones = match looked_up {
        Some(zones) => zones,
        None => {
            check
                .get(credentials, &["zones"], Some(("name", &zone)))
                .await
        }
    }
    .map_err(|cause| guidance("Cloudflare zone lookup failed", "Zone", cause))?;
    let Some(id) = zones
        .get("result")
        .and_then(serde_json::Value::as_array)
        .and_then(|zones| zones.first())
        .and_then(|first| first.get("id"))
        .and_then(serde_json::Value::as_str)
    else {
        return Err(guidance(
            "Cloudflare zone lookup failed",
            "Zone",
            format!("zone {shown} was not returned for these credentials"),
        ));
    };
    let ssl = check
        .get(credentials, &["zones", id, "settings", "ssl"], None)
        .await
        .map_err(|cause| {
            guidance(
                "Cloudflare SSL/TLS mode lookup failed",
                "Zone Settings",
                cause,
            )
        })?;
    let mode = ssl
        .pointer("/result/value")
        .and_then(serde_json::Value::as_str)
        .unwrap_or("");
    if matches!(mode, "flexible" | "off") {
        // sb-go's text, its lines run together as it writes them.
        return Err(format!(
            "incompatible SSL/TLS mode detected: '{mode}'\n  This SSL/TLS mode is not compatible with Saltbox.  Please update your Cloudflare settings:  1. Log in to your Cloudflare dashboard  2. Go to the SSL/TLS section for domain '{shown}'  3. Change the encryption mode to 'Full' or 'Full (strict)'  4. Save your changes"
        ));
    }
    Ok(())
}

/// The registrable domain of `name`, from psl's compiled-in list
/// (<https://docs.rs/psl/2.1.241/psl/fn.domain_str.html>), or `None`
/// when it has none.
///
/// sb's one call into psl: its lookup is generic, so each crate that
/// called `psl::domain_str` compiled its own copy of the list into the
/// binary (159 KB, this crate's and sb-motd's; ADR-026). Not inlined, so
/// link-time optimisation can't copy it into a caller again.
#[inline(never)]
#[must_use]
pub fn registrable_domain(name: &str) -> Option<&str> {
    psl::domain_str(name)
}

/// sb-go's `getRootDomain` with x/net's `EffectiveTLDPlusOne`: empty
/// labels and addresses refused in x/net's words, then the registrable
/// domain from psl, both sections
/// (<https://docs.rs/psl/2.1.241/psl/fn.domain_str.html>; why psl over
/// `publicsuffix`: the list is compiled in, with nothing to load).
/// Errors echo the domain escaped.
fn root_domain(domain: &str) -> Result<String, String> {
    if domain.is_empty() {
        return Err("empty domain name".to_string());
    }
    let refused = |reason: &str| {
        let shown = escape_controls(domain);
        format!("invalid domain format: {shown}: publicsuffix: {reason} \"{shown}\"")
    };
    if domain.starts_with('.') || domain.ends_with('.') || domain.contains("..") {
        return Err(refused("empty label in domain"));
    }
    if domain.parse::<std::net::IpAddr>().is_ok() {
        return Err(refused("cannot derive eTLD+1 for domain"));
    }
    registrable_domain(domain)
        .map(str::to_string)
        .ok_or_else(|| refused("cannot derive eTLD+1 for domain"))
}

/// sb-go's `cloudflarePermissionError`: the failure, then how to fix the
/// credential kind in use.
fn guidance(
    credentials: &Credentials,
    operation: &str,
    setting: &str,
    zone: &str,
    cause: &str,
) -> String {
    match credentials {
        Credentials::Global { .. } => format!(
            "{operation}: {cause}\n  Fix the Global API Key configuration:\n  1. Open User Profile → API Tokens in the Cloudflare dashboard.\n  2. In API Keys, find Global API Key and select View.\n  3. Confirm cloudflare.api in accounts.yml contains that key.\n  4. Confirm cloudflare.email contains the email for the same Cloudflare user.\n  5. Confirm that user has access to the {zone} zone.\n  6. Save accounts.yml and rerun the command.\n  Full instructions: https://docs.saltbox.dev/reference/domain/#preferred-global-api-key"
        ),
        Credentials::Token(_) => format!(
            "{operation}: {cause}\n  Fix the scoped token in the Cloudflare dashboard:\n  1. For an account-owned token, select the account and open Manage Account → Account API Tokens.\n     For a user-owned token, open My Profile → API Tokens.\n  2. Find the token used by Saltbox and select Edit.\n  3. Add or correct DNS and Zones → {setting} → Read.\n  4. Under Zone Resources, select Include → Specific zone → {zone}.\n  5. Save the token and rerun the command.\n  Full instructions: https://docs.saltbox.dev/reference/domain/#alternative-scoped-api-token"
        ),
    }
}

#[cfg(test)]
mod tests;
