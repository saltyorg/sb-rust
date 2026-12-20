//! Docker and Traefik (motd spec, Sections; decisions 13 and 15;
//! Differences 10 and 11), where sb-go ran `systemctl is-active docker`,
//! `docker ps` and `curl` (`motd/info.go:916-1047`, `:1187-1307`).
//!
//! - Both sections read one listing of sb-docker's (`connect::standings`:
//!   `sb docker ps`'s containers and statuses without their ports, a
//!   running container's from the list alone), made once per run however
//!   many of the two are shown (tokio's `OnceCell`,
//!   <https://docs.rs/tokio/1.54.1/tokio/sync/struct.OnceCell.html>).
//!   Each container's state and role are `ps::status`'s, the module's one
//!   classification (decision 13).
//! - The listing is limited to sb-go's 5 s for `docker ps`, a child
//!   under its `ExecCommand`.
//! - Traefik's routers come from reqwest, `GET <base>/api/http/routers`
//!   with sb-go's `curl --connect-timeout 3` inside the same 5 s, the
//!   body read through sb-config's 1 MiB cap. Why not
//!   `sb_config::http::Http`: it sets one limit for the whole request and
//!   none for the connection, where this call has curl's connect limit
//!   as well
//!   (<https://docs.rs/reqwest/0.13.5/reqwest/struct.ClientBuilder.html#method.connect_timeout>).
//!   Its proxy is chosen as sb-config's is, a parameter, so the tests
//!   never meet a developer's proxy.
//! - Names, statuses and router errors are text from outside sb: term-ui's
//!   `DisplayText` (decision 24).

use std::sync::Arc;
use std::time::Duration;

use reqwest::StatusCode;
use sb_config::http::Proxy;
use sb_docker::connect::Listing;
use sb_docker::ps::Standing;
use serde_json::{Value, json};
use tokio::sync::OnceCell;

use crate::text::one_line;
use crate::{Out, Paint};

/// Traefik's API where Saltbox serves it, the base sb-go's `curl` asked.
const TRAEFIK_BASE: &str = "http://traefik:8080";

/// sb-go's line for a Traefik container that isn't up.
const TRAEFIK_DOWN: &str = "Traefik container is not running";

/// sb-go's `curl --connect-timeout 3` (decision 11).
const TRAEFIK_CONNECT: Duration = Duration::from_secs(3);

/// sb-go's limit for each child (`motd/utils.go`, `ExecCommand`; decision
/// 11), which bounded its `docker ps` and its `curl`: here the listing's
/// and Traefik's call's.
const LIMIT: Duration = crate::packages::CHILD_TIMEOUT;

/// Where the two sections read: Docker's address settings, Traefik's
/// base URL and the proxy, from the environment (the tests point them at
/// fakes, with no proxy).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Settings {
    /// `DOCKER_HOST`, `DOCKER_TLS_VERIFY` and `DOCKER_CERT_PATH`, read as
    /// `sb docker ps` reads them (sb-docker's `connect::address`).
    pub docker_host: Option<String>,
    pub tls_verify: Option<String>,
    pub cert_path: Option<String>,
    /// Traefik's base URL: `SB_MOTD_TRAEFIK_URL`, or Saltbox's
    /// `http://traefik:8080`.
    pub traefik_base: String,
    /// The proxy for Traefik's API: reqwest's own reading of the proxy
    /// variables in a run, as sb-go's `curl` read them (sb-config's
    /// `Proxy::System`, with its listed differences), none in the tests.
    pub proxy: Proxy,
}

impl Default for Settings {
    /// No Docker settings, Saltbox's Traefik, no proxy.
    fn default() -> Self {
        Self {
            docker_host: None,
            tls_verify: None,
            cert_path: None,
            traefik_base: TRAEFIK_BASE.to_string(),
            proxy: Proxy::Off,
        }
    }
}

impl Settings {
    /// The settings this run's environment gives.
    #[must_use]
    pub fn from_env() -> Self {
        Self::from_vars(|name| std::env::var(name).ok())
    }

    /// The settings the variables `var` reads give: an unset or empty
    /// `SB_MOTD_TRAEFIK_URL` is Saltbox's base.
    fn from_vars(var: impl Fn(&str) -> Option<String>) -> Self {
        Self {
            docker_host: var("DOCKER_HOST"),
            tls_verify: var("DOCKER_TLS_VERIFY"),
            cert_path: var("DOCKER_CERT_PATH"),
            traefik_base: var("SB_MOTD_TRAEFIK_URL")
                .filter(|url| !url.is_empty())
                .unwrap_or_else(|| TRAEFIK_BASE.to_string()),
            proxy: Proxy::System,
        }
    }
}

/// Why there is no listing.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Down {
    /// The daemon couldn't be reached (or its address is one sb refuses).
    Unreachable(String),
    /// Its socket answered with a permission error: the socket, named
    /// (Difference 33). Never read as the daemon being down.
    Denied(String),
    /// It answered, but its container list failed.
    NoList,
}

/// The run's one listing, shared by the Docker and Traefik sections, and
/// the one client Traefik's three requests share (built once, at the
/// first request; with the platform's roots only where [`needs_roots`]).
#[derive(Debug)]
pub struct Containers {
    settings: Settings,
    listing: OnceCell<Result<Listing<Standing>, Down>>,
    client: OnceCell<Result<reqwest::Client, String>>,
    /// The listing's limit: [`LIMIT`], shorter in the tests.
    limit: Duration,
}

impl Containers {
    /// A listing to be made from `settings` when a section first asks.
    #[must_use]
    pub fn new(settings: Settings) -> Arc<Self> {
        Self::within(settings, LIMIT)
    }

    /// The same with the listing limited to `limit`.
    fn within(settings: Settings, limit: Duration) -> Arc<Self> {
        Arc::new(Self {
            settings,
            listing: OnceCell::new(),
            client: OnceCell::new(),
            limit,
        })
    }

    /// Traefik's client, built once on the blocking pool so TLS root
    /// certificate loading does not stall the runtime's single thread:
    /// curl's connect limit inside the 5 s, no redirect followed, the
    /// settings' proxy.
    async fn client(&self) -> &Result<reqwest::Client, String> {
        self.client
            .get_or_init(|| async {
                let roots = needs_roots(
                    [self.settings.traefik_base.as_str()],
                    &self.settings.proxy,
                    |name| std::env::var_os(name),
                );
                let proxy = self.settings.proxy.clone();
                sb_cli_core::spawn::blocking(move || traefik_client(&proxy, roots))
                    .await
                    .unwrap_or_else(|err| Err(format!("failed to build client: {err}")))
            })
            .await
    }

    /// Whether the `traefik` row is up, or the line Traefik's section
    /// shows instead.
    async fn traefik_up(&self, paint: &Paint) -> Result<(), String> {
        let listing = match self.listing().await {
            Ok(listing) => listing,
            Err(Down::Unreachable(_)) => return Err("Docker service is not running".into()),
            Err(Down::Denied(resource)) => return Err(denied(resource, paint)),
            Err(Down::NoList) => return Err(TRAEFIK_DOWN.into()),
        };
        // `docker ps` without `-a` lists paused and restarting containers too.
        let up = listing.rows.iter().any(|row| {
            row.name == "traefik"
                && matches!(row.state.as_str(), "running" | "paused" | "restarting")
        });
        if up { Ok(()) } else { Err(TRAEFIK_DOWN.into()) }
    }

    /// `path` under Traefik's base URL.
    fn traefik_url(&self, path: &str) -> String {
        format!("{}{path}", self.settings.traefik_base.trim_end_matches('/'))
    }

    /// The listing, made by the first caller.
    async fn listing(&self) -> &Result<Listing<Standing>, Down> {
        self.listing
            .get_or_init(|| async {
                // A daemon that takes the connection and doesn't answer
                // (docker.socket while dockerd starts) would hold the
                // login for the section's 30 s.
                tokio::time::timeout(self.limit, list(&self.settings))
                    .await
                    .unwrap_or_else(|_| {
                        tracing::warn!(limit_ms = %self.limit.as_millis(), "docker's listing timed out");
                        Err(Down::NoList)
                    })
            })
            .await
    }
}

/// Why connecting to `address` failed with `err`: a permission error
/// (EACCES or EPERM) names the socket rather than reading as a daemon
/// that is down (Difference 33). bollard keeps the OS error in the chain
/// for a refused connect; its "socket not found" check (`Path::exists`)
/// doesn't, so for a Unix socket `probe` (a `stat` of the path, which
/// can't block) tells a directory on its path that refuses search apart.
/// Anything else stays unreachable, with its cause.
fn connect_failure(
    address: &str,
    cause: String,
    err: &(dyn std::error::Error + 'static),
    probe: impl FnOnce(&std::path::Path) -> std::io::Result<()>,
) -> Down {
    let Some(path) = address.strip_prefix("unix://") else {
        return Down::Unreachable(cause);
    };
    let typed = std::iter::successors(Some(err), |e| e.source())
        .filter_map(|e| e.downcast_ref::<std::io::Error>())
        .any(crate::text::is_denial);
    if typed || probe(std::path::Path::new(path)).is_err_and(|e| crate::text::is_denial(&e)) {
        Down::Denied(format!("Docker's socket ({path})"))
    } else {
        Down::Unreachable(cause)
    }
}

/// The Docker and Traefik line for a socket that answered with a
/// permission error (Difference 33).
fn denied(resource: &str, paint: &Paint) -> String {
    paint.error(&format!(
        "Error: permission denied on {}",
        one_line(resource.as_bytes())
    ))
}

/// sb-docker's listing of every container, or why there is none (the
/// cause in the run log).
async fn list(settings: &Settings) -> Result<Listing<Standing>, Down> {
    let address = sb_docker::connect::address(
        settings.docker_host.as_deref(),
        settings.tls_verify.as_deref(),
        settings.cert_path.as_deref(),
    )
    .map_err(|err| {
        tracing::warn!(error = %format!("{err:#}"), "docker's address refused");
        Down::Unreachable(format!("{err:#}"))
    })?;
    let daemon = sb_docker::connect::connect(&address).await.map_err(|err| {
        tracing::warn!(error = %format!("{err:#}"), "docker not reached");
        connect_failure(&address, format!("{err:#}"), err.as_ref(), |path| {
            std::fs::metadata(path).map(drop)
        })
    })?;
    sb_docker::connect::standings(&daemon).await.map_err(|err| {
        tracing::warn!(error = %format!("{err:#}"), "docker containers not listed");
        Down::NoList
    })
}

/// Docker: `N containers (R running)`, or with containers needing
/// attention `N containers (R running, A need attention)` and one
/// `name: status` line for each, sorted by name (sb-go's text; which
/// ones need attention is Difference 10's: the Problem and Warn roles).
/// A container whose inspect failed needs attention too. An unreachable
/// daemon reads `Error: <cause>` in the error colour.
///
/// Its `--json` value (motd spec, `--json`) is `{total, running,
/// need_attention: [{name, status}]}`; no daemon, or no list, is an error.
pub async fn docker(containers: &Containers, paint: &Paint) -> Out {
    let listing = match containers.listing().await {
        Ok(listing) => listing,
        Err(Down::Unreachable(cause)) => {
            return Out::error(paint.error(&format!("Error: {}", one_line(cause.as_bytes()))));
        }
        Err(Down::Denied(resource)) => return Out::error(denied(resource, paint)),
        Err(Down::NoList) => {
            return Out::error("Docker is running but container list is unavailable".into());
        }
    };
    let total = listing.rows.len() + listing.failures.len();
    if total == 0 {
        return Out::value(
            "Docker is running but no containers found".into(),
            json!({ "total": 0, "running": 0, "need_attention": [] }),
        );
    }
    let running = listing
        .rows
        .iter()
        .filter(|row| row.state == "running")
        .count();
    let mut attention: Vec<(String, String)> = listing
        .rows
        .iter()
        .filter(|row| {
            matches!(
                row.role,
                sb_cli_core::theme::Role::Problem | sb_cli_core::theme::Role::Warn
            )
        })
        .map(|row| {
            (
                one_line(row.name.as_bytes()),
                one_line(row.status.as_bytes()),
            )
        })
        .collect();
    attention.extend(listing.failures.iter().map(|failure| {
        (
            one_line(failure.short_id.as_bytes()),
            "inspect failed".to_string(),
        )
    }));
    attention.sort();
    let value = json!({
        "total": total,
        "running": running,
        "need_attention": attention
            .iter()
            .map(|(name, status)| json!({ "name": name, "status": status }))
            .collect::<Vec<_>>(),
    });
    let summary = summary(
        total,
        running,
        attention.len(),
        "containers",
        "running",
        paint,
    );
    Out::value(lines(summary, &attention, paint), value)
}

/// sb-go's summary line: the total and the good count in the value
/// colour, or the total and the attention count in the warning colour
/// when any need attention.
fn summary(
    total: usize,
    good: usize,
    attention: usize,
    things: &str,
    state: &str,
    paint: &Paint,
) -> String {
    if attention == 0 {
        format!(
            "{} {things} ({} {state})",
            paint.value(&total.to_string()),
            paint.value(&good.to_string())
        )
    } else {
        format!(
            "{} {things} ({} {state}, {} need attention)",
            paint.warning(&total.to_string()),
            paint.value(&good.to_string()),
            paint.warning(&attention.to_string())
        )
    }
}

/// The summary, then one `name: problem` line per entry, the problem in
/// the error colour.
fn lines(summary: String, entries: &[(String, String)], paint: &Paint) -> String {
    let mut out = summary;
    for (name, problem) in entries {
        out.push('\n');
        out.push_str(name);
        out.push_str(": ");
        out.push_str(&paint.error(problem));
    }
    out
}

/// One router of Traefik's answer: Go's `json.Unmarshal` leaves a field
/// it doesn't find, or finds `null`, at its zero value.
#[derive(Debug, serde::Deserialize)]
struct Router {
    name: Option<String>,
    status: Option<String>,
    error: Option<Value>,
}

/// Traefik: with its container running, its routers counted, sb-go's
/// texts for each way there is no count (Difference 11 for an answer
/// that isn't JSON).
///
/// Its `--json` value (motd spec, `--json`) is `{running, total, active,
/// need_attention: [{name, problem}], text}`: `running` false, and the
/// counts `null`, when Traefik's container isn't up; no daemon, no API
/// and an answer that isn't the routers are errors.
pub async fn traefik(containers: &Containers, paint: &Paint) -> Out {
    if let Err(line) = containers.traefik_up(paint).await {
        if line == TRAEFIK_DOWN {
            let value = json!({
                "running": false,
                "total": null,
                "active": null,
                "need_attention": [],
                "text": line,
            });
            return Out::value(line, value);
        }
        return Out::error(line);
    }
    let url = containers.traefik_url("/api/http/routers");
    let (status, body) = match fetch(containers, &url).await {
        Ok(answer) => answer,
        Err(err) => {
            tracing::warn!(error = %err, "traefik's api not reached");
            return Out::error("Traefik container is running but API is not accessible".into());
        }
    };
    routers(status, &body, paint)
}

/// The answer's status and body (at most sb-config's 1 MiB), or why
/// there is none, on the run's Traefik client.
async fn fetch(containers: &Containers, url: &str) -> Result<(StatusCode, Vec<u8>), String> {
    let client = containers.client().await.as_ref().map_err(Clone::clone)?;
    let response = client
        .get(url)
        .send()
        .await
        .map_err(|err| sb_config::http::error_chain(&err.without_url()))?;
    let status = response.status();
    Ok((status, sb_config::http::body(response).await?))
}

/// The proxy variables reqwest's system proxy reads for an http URL
/// (<https://docs.rs/reqwest/0.13.5/reqwest/#proxies>; hyper-util 0.1.21's
/// `Matcher::from_env`, which reqwest's system proxy is). Why not ask
/// that `Matcher` whether Traefik's URL would be proxied: it would make
/// hyper-util a direct dependency of motd, held to reqwest's version, to
/// save the roots in the rare case of a proxy variable that `NO_PROXY`
/// or CGI's `REQUEST_METHOD` turns off for Traefik; this list errs
/// towards loading them, which is always safe.
const HTTP_PROXY_VARS: [&str; 4] = ["HTTP_PROXY", "http_proxy", "ALL_PROXY", "all_proxy"];

/// Whether a client asking `bases` may verify a certificate: a base that
/// isn't plain http, or a proxy (which may be an https one). Saltbox's
/// `http://traefik:8080` with no proxy verifies none, so Traefik's client
/// is built without the platform's roots (about 15 M instructions and
/// 5 ms on the runtime's thread, the step before Traefik's requests), and
/// so is the providers' for a motd.yml whose instances are all plain
/// http. `var` reads the environment.
pub(crate) fn needs_roots<'a, V>(
    bases: impl IntoIterator<Item = &'a str>,
    proxy: &Proxy,
    var: impl Fn(&str) -> Option<V>,
) -> bool {
    // As reqwest reads the request's URL (its `Url`, the url crate's);
    // Saltbox's https URLs answer at the first, before the environment
    // is read.
    let verified = bases
        .into_iter()
        .any(|base| !reqwest::Url::parse(base).is_ok_and(|url| url.scheme() == "http"));
    verified
        || match proxy {
            Proxy::Off => false,
            Proxy::Via(_) => true,
            Proxy::System => HTTP_PROXY_VARS.iter().any(|name| var(name).is_some()),
        }
}

/// Traefik's client: sb-go's `curl --connect-timeout 3` inside the 5 s,
/// no redirect followed (curl follows none without -L), `proxy` as
/// sb-config's `Http::new` applies it, and without `roots` none of the
/// platform's root certificates (reqwest's `tls_certs_only` with none,
/// <https://docs.rs/reqwest/0.13.5/reqwest/struct.ClientBuilder.html#method.tls_certs_only>).
fn traefik_client(proxy: &Proxy, roots: bool) -> Result<reqwest::Client, String> {
    let builder = reqwest::Client::builder()
        .connect_timeout(TRAEFIK_CONNECT)
        .timeout(LIMIT)
        // curl follows no redirect without -L.
        .redirect(reqwest::redirect::Policy::none());
    let builder = if roots {
        builder
    } else {
        builder.tls_certs_only(std::iter::empty::<reqwest::Certificate>())
    };
    // As sb-config's `Http::new` applies it
    // (<https://docs.rs/reqwest/0.13.5/reqwest/struct.ClientBuilder.html#method.no_proxy>,
    // <https://docs.rs/reqwest/0.13.5/reqwest/struct.Proxy.html#method.all>).
    let builder = match proxy {
        Proxy::System => builder,
        Proxy::Off => builder.no_proxy(),
        Proxy::Via(via) => builder
            .proxy(reqwest::Proxy::all(via).map_err(|err| sb_config::http::error_chain(&err))?),
    };
    builder
        .build()
        .map_err(|err| sb_config::http::error_chain(&err))
}

/// A day's seconds, for `--json`'s `days`.
const DAY_SECONDS: i64 = 86_400;

/// Traefik's warning: a certificate with under 30 days left
/// (`getCertificateStatus`, `pkg/api/certificate.go` at v3.7.16).
const SOON: jiff::SignedDuration = jiff::SignedDuration::from_hours(30 * 24);

/// The overview's `certificates` (`pkg/api/handler_overview.go`'s
/// `section`): every certificate served, those under 30 days from
/// expiring, and those expired.
#[derive(serde::Deserialize)]
struct Counted {
    total: u64,
    warnings: u64,
    errors: u64,
}

/// The part of Traefik's overview the line reads; `certificates` is left
/// out before v3.7.0, and when Traefik has no TLS manager.
#[derive(serde::Deserialize)]
struct Overview {
    certificates: Option<Counted>,
}

/// Certificates (motd spec, Certificates; decision 27): the certificates
/// Traefik serves, from its API, never from `acme.json`.
///
/// Its `--json` value (motd spec, `--json`) is `{total, valid,
/// expiring_soon, expired, first_not_after, days}`: the first
/// certificate's `notAfter` and the whole days to it (below 0 once
/// passed), `null` when not known; hidden is `empty`.
pub async fn certificates(containers: &Containers, paint: &Paint) -> Out {
    certificates_at(containers, paint, jiff::Timestamp::now()).await
}

/// [`certificates`] against `now`: hidden when Traefik isn't up or its API
/// isn't reached (the Traefik line says which), else the line from the
/// overview's counts and the first certificate to expire, both asked at
/// once.
async fn certificates_at(containers: &Containers, paint: &Paint, now: jiff::Timestamp) -> Out {
    let hidden = || Out::value(String::new(), json!({}));
    if containers.traefik_up(paint).await.is_err() {
        return hidden();
    }
    let overview = containers.traefik_url("/api/overview");
    let first = containers.traefik_url("/api/certificates?sortBy=validUntil&per_page=1");
    let (overview, first) = tokio::join!(fetch(containers, &overview), fetch(containers, &first));
    let (status, body) = match overview {
        Ok(answer) => answer,
        Err(err) => {
            tracing::warn!(error = %err, "traefik's overview not reached");
            return hidden();
        }
    };
    let first = match first {
        Ok((StatusCode::OK, body)) => first_expiry(&body),
        Ok((status, _)) => Err(format!(
            "traefik's certificates not listed (HTTP {})",
            status.as_u16()
        )),
        Err(err) => Err(format!("traefik's certificates not reached: {err}")),
    };
    let (line, counted) =
        certificates_line(status, &body, first.as_ref().ok().copied(), now, paint);
    // Only where the line counts certificates: a Traefik before v3.7.0
    // answers the list with a 404 at every login, and shows no line.
    if counted && let Err(why) = &first {
        tracing::warn!(why, "the first certificate's date not shown");
    }
    line
}

/// The `notAfter` of the one certificate listed, or why there is none.
fn first_expiry(body: &[u8]) -> Result<jiff::Timestamp, String> {
    let listed: Value = serde_json::from_slice(body)
        .map_err(|_| "traefik's certificates answer isn't JSON".to_string())?;
    let not_after = listed
        .get(0)
        .and_then(|first| first.get("notAfter"))
        .and_then(Value::as_str)
        .ok_or_else(|| "traefik's certificates answer has no date".to_string())?;
    not_after
        .parse::<jiff::Timestamp>()
        .map_err(|err| format!("traefik's certificate date not read: {err}"))
}

/// The error line for an answer from Traefik that isn't what was asked
/// for (Difference 11).
fn unexpected(status: StatusCode, paint: &Paint) -> Out {
    Out::error(paint.error(&format!(
        "Error: unexpected answer from Traefik (HTTP {})",
        status.as_u16()
    )))
}

/// The line for the overview's answer and the first `notAfter`, and
/// whether it counts certificates (a run-log warning about the date is
/// only worth it then).
fn certificates_line(
    status: StatusCode,
    body: &[u8],
    first: Option<jiff::Timestamp>,
    now: jiff::Timestamp,
    paint: &Paint,
) -> (Out, bool) {
    // A failed answer is no overview, whatever its body reads as.
    if !status.is_success() {
        return (unexpected(status, paint), false);
    }
    let Ok(overview) = serde_json::from_slice::<Overview>(body) else {
        return (unexpected(status, paint), false);
    };
    let Some(counted) = overview.certificates else {
        return (Out::value(String::new(), json!({})), false);
    };
    if counted.total == 0 {
        let value = json!({
            "total": 0,
            "valid": 0,
            "expiring_soon": 0,
            "expired": 0,
            "first_not_after": null,
            "days": null,
        });
        return (
            Out::value("Traefik is serving no certificates".into(), value),
            false,
        );
    }
    let valid = counted
        .total
        .saturating_sub(counted.warnings)
        .saturating_sub(counted.errors);
    let total = counted.total.to_string();
    let total = if counted.errors > 0 {
        paint.error(&total)
    } else if counted.warnings > 0 {
        paint.warning(&total)
    } else {
        paint.value(&total)
    };
    let noun = if counted.total == 1 {
        "certificate"
    } else {
        "certificates"
    };
    // Each count only when it is above 0 (the maintainer, 2026-11-17);
    // with a total above 0, one of them is.
    let mut parts = Vec::new();
    if valid > 0 {
        parts.push(format!("{} valid", paint.value(&valid.to_string())));
    }
    if counted.warnings > 0 {
        parts.push(format!(
            "{} expiring soon",
            paint.warning(&counted.warnings.to_string())
        ));
    }
    if counted.errors > 0 {
        parts.push(format!(
            "{} expired",
            paint.error(&counted.errors.to_string())
        ));
    }
    let mut line = format!("{total} {noun} ({})", parts.join(", "));
    if let Some(at) = first {
        line.push_str(", ");
        line.push_str(&expiry(now.duration_until(at), paint));
    }
    let value = json!({
        "total": counted.total,
        "valid": valid,
        "expiring_soon": counted.warnings,
        "expired": counted.errors,
        "first_not_after": first.map(|at| at.to_string()),
        // Whole days, rounded down: below 0 from the moment it passes.
        "days": first.map(|at| now.duration_until(at).as_secs().div_euclid(DAY_SECONDS)),
    });
    (Out::value(line, value), true)
}

/// When the first certificate expires, `left` from now: whole 24-hour
/// days, rounded down (jiff's `SignedDuration`,
/// <https://docs.rs/jiff/1.1.1/jiff/struct.SignedDuration.html#method.as_hours>);
/// the number, or `today`, in its state's colour (value, warning under
/// Traefik's 30 days, error once passed).
fn expiry(left: jiff::SignedDuration, paint: &Paint) -> String {
    let days = left.as_hours().unsigned_abs() / 24;
    let passed = left.is_negative();
    let paint_state = |text: &str| {
        if passed {
            paint.error(text)
        } else if left < SOON {
            paint.warning(text)
        } else {
            paint.value(text)
        }
    };
    let unit = if days == 1 { "day" } else { "days" };
    match (passed, days) {
        (true, 0) => format!("earliest expired {}", paint_state("today")),
        (true, _) => format!(
            "earliest expired {} {unit} ago",
            paint_state(&days.to_string())
        ),
        (false, 0) => format!("next expires {}", paint_state("today")),
        (false, _) => format!("next expires in {} {unit}", paint_state(&days.to_string())),
    }
}

/// The routers line for Traefik's answer: each router with an error, or
/// disabled, needs attention (sb-go's `GetTraefikInfo`).
fn routers(status: StatusCode, body: &[u8], paint: &Paint) -> Out {
    let none = || {
        let line = "Traefik is running with no routers configured".to_string();
        let value = json!({
            "running": true,
            "total": 0,
            "active": 0,
            "need_attention": [],
            "text": line,
        });
        Out::value(line, value)
    };
    // A failed answer, even an empty one, says nothing of the routers.
    if !status.is_success() {
        return unexpected(status, paint);
    }
    let text = String::from_utf8_lossy(body);
    let trimmed = text.trim();
    if trimmed.is_empty() || trimmed == "[]" {
        return none();
    }
    let Ok(routers) = serde_json::from_str::<Vec<Router>>(trimmed) else {
        return unexpected(status, paint);
    };
    if routers.is_empty() {
        return none();
    }
    let mut attention = Vec::new();
    for router in &routers {
        let name = one_line(router.name.as_deref().unwrap_or_default().as_bytes());
        let error = router.error.as_ref().map_or_default(router_error);
        if !error.is_empty() {
            attention.push((name, one_line(error.as_bytes())));
        } else if router.status.as_deref() == Some("disabled") {
            attention.push((name, "router is disabled".to_string()));
        }
    }
    let healthy = routers.len() - attention.len();
    let summary = summary(
        routers.len(),
        healthy,
        attention.len(),
        "routers",
        "active",
        paint,
    );
    let line = lines(summary, &attention, paint);
    let value = json!({
        "running": true,
        "total": routers.len(),
        "active": healthy,
        "need_attention": attention
            .iter()
            .map(|(name, problem)| json!({ "name": name, "problem": problem }))
            .collect::<Vec<_>>(),
        "text": line,
    });
    Out::value(line, value)
}

/// A router's `error` as sb-go's `extractTraefikRouterError` reads it: a
/// string, the first non-empty string of a list, an object's `message`
/// or the object itself as JSON, or else the JSON text without quotes.
/// The JSON is Go's `json.Marshal`'s: each object's keys sorted, as Go
/// sorts a map's (`Value::sort_all_objects`: sb's `serde_json` keeps the
/// answer's order, ADR-034;
/// <https://docs.rs/serde_json/1.0.154/serde_json/enum.Value.html#method.sort_all_objects>).
fn router_error(raw: &Value) -> String {
    let go_json = || {
        let mut sorted = raw.clone();
        sorted.sort_all_objects();
        sorted.to_string()
    };
    match raw {
        Value::Null => String::new(),
        Value::String(text) => text.trim().to_string(),
        Value::Array(items) if items.iter().all(Value::is_string) => items
            .iter()
            .filter_map(Value::as_str)
            .map(str::trim)
            .find(|text| !text.is_empty())
            .unwrap_or_default()
            .to_string(),
        Value::Object(fields) => match fields.get("message") {
            Some(Value::String(message)) => message.trim().to_string(),
            _ => go_json(),
        },
        _ => go_json().trim_matches('"').to_string(),
    }
}

#[cfg(test)]
mod tests;
