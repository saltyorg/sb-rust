//! The credential checks' HTTP client (config spec, "HTTP"): one reqwest
//! client, rustls with the platform's roots, response bodies read up to
//! 1 MiB, remote text escaped and cut before it is shown. The proxy comes
//! as a parameter (`Proxy`), so tests never meet a developer's proxy.

use std::sync::{Arc, OnceLock};
use std::time::Duration;

use http_body_util::{BodyExt as _, LengthLimitError, Limited};

/// Response bodies are read up to this many bytes.
pub const MAX_BODY: usize = 1 << 20;

/// Remote text shown in an issue is cut to this many characters.
pub const MAX_TEXT: usize = 2000;

/// Each request's limit (sb-go's 10 s, for Docker Hub and Cloudflare).
pub const TIMEOUT: Duration = Duration::from_secs(10);

/// Which proxy the client uses.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Proxy {
    /// reqwest's own handling of the proxy variables (`HTTP_PROXY`,
    /// `HTTPS_PROXY`, `ALL_PROXY`, `NO_PROXY`, lowercase names too, and
    /// none under CGI's `REQUEST_METHOD`;
    /// <https://docs.rs/reqwest/0.13.5/reqwest/#proxies>: production.
    /// Unlike Go, it proxies loopback addresses too (a listed difference;
    /// sb's end-to-end tests remove the variables).
    System,
    /// None: unit tests.
    Off,
    /// Every request through this proxy URL (the proxy's own test).
    Via(String),
}

/// The client, built at its first request: building one loads the
/// platform's roots (rustls-platform-verifier reads every certificate in
/// the system's store), which a run whose checks make no request (motd's
/// and `sb edit`'s file checks, validate-config without credentials)
/// doesn't need. Clones share the one built, through std's `OnceLock`
/// (<https://doc.rust-lang.org/std/sync/struct.OnceLock.html#method.get_or_init>).
#[derive(Clone)]
pub struct Http {
    lazy: Arc<Lazy>,
}

/// What the client is built from, and the client once built (or why it
/// couldn't be).
struct Lazy {
    proxy: Mode,
    /// Whether the client loads the platform's root certificates.
    roots: bool,
    timeout: Duration,
    client: OnceLock<Result<reqwest::Client, String>>,
}

/// The proxy as the builder takes it; `Via`'s URL already checked.
enum Mode {
    System,
    Off,
    // Boxed: reqwest's `Proxy` is far larger than the other variants.
    Via(Box<reqwest::Proxy>),
}

/// No field is shown: a proxy URL can carry credentials (and reqwest's
/// client lists its proxies), so only whether the client is built.
impl std::fmt::Debug for Http {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Http")
            .field("built", &self.lazy.client.get().is_some())
            .finish_non_exhaustive()
    }
}

impl Http {
    /// A client with `proxy`, each request limited to `timeout`, following
    /// no redirects (neither service redirects, and following one would
    /// send the credentials on): reqwest's own proxy handling for
    /// `System`, `no_proxy` for `Off`, and `Proxy::all` for `Via`
    /// (<https://docs.rs/reqwest/0.13.5/reqwest/struct.ClientBuilder.html#method.no_proxy>,
    /// <https://docs.rs/reqwest/0.13.5/reqwest/struct.Proxy.html#method.all>,
    /// <https://docs.rs/reqwest/0.13.5/reqwest/redirect/struct.Policy.html#method.none>).
    /// The proxy URL is checked here; the client is built at its first
    /// request ([`Http::client`]).
    ///
    /// # Errors
    ///
    /// The text shown when the proxy URL is invalid.
    pub fn new(proxy: &Proxy, timeout: Duration) -> Result<Self, String> {
        Self::with_roots(proxy, timeout, true)
    }

    /// [`Http::new`] whose client loads none of the platform's root
    /// certificates (reqwest's `tls_certs_only` with none,
    /// <https://docs.rs/reqwest/0.13.5/reqwest/struct.ClientBuilder.html#method.tls_certs_only>),
    /// for a caller whose every request is plain http with no proxy: it
    /// verifies no certificate, and loading them costs about 15 M
    /// instructions. An https request through it fails its handshake.
    ///
    /// # Errors
    ///
    /// As [`Http::new`].
    pub fn without_roots(proxy: &Proxy, timeout: Duration) -> Result<Self, String> {
        Self::with_roots(proxy, timeout, false)
    }

    fn with_roots(proxy: &Proxy, timeout: Duration, roots: bool) -> Result<Self, String> {
        let proxy = match proxy {
            Proxy::System => Mode::System,
            Proxy::Off => Mode::Off,
            Proxy::Via(url) => Mode::Via(Box::new(
                reqwest::Proxy::all(url).map_err(|err| transport_error(&err))?,
            )),
        };
        Ok(Http {
            lazy: Arc::new(Lazy {
                proxy,
                roots,
                timeout,
                client: OnceLock::new(),
            }),
        })
    }

    /// The reqwest client, built at the first call and kept.
    ///
    /// # Errors
    ///
    /// The text shown when the client can't be built (the same text, at
    /// every call).
    pub fn client(&self) -> Result<&reqwest::Client, String> {
        self.lazy
            .client
            .get_or_init(|| self.lazy.build())
            .as_ref()
            .map_err(Clone::clone)
    }

    /// Whether the client has been built (the laziness's tests).
    #[cfg(any(test, feature = "testing"))]
    #[must_use]
    pub fn built(&self) -> bool {
        self.lazy.client.get().is_some()
    }
}

impl Lazy {
    fn build(&self) -> Result<reqwest::Client, String> {
        let builder = reqwest::Client::builder()
            .timeout(self.timeout)
            .redirect(reqwest::redirect::Policy::none());
        let builder = if self.roots {
            builder
        } else {
            builder.tls_certs_only(std::iter::empty::<reqwest::Certificate>())
        };
        let builder = match &self.proxy {
            Mode::System => builder,
            Mode::Off => builder.no_proxy(),
            Mode::Via(proxy) => builder.proxy((**proxy).clone()),
        };
        // A missing CA bundle is said with its fix (cli-core's `tls`).
        builder.build().map_err(|err| {
            if sb_cli_core::tls::is_missing_ca(&err) {
                sb_cli_core::tls::MISSING_CA.to_owned()
            } else {
                transport_error(&err)
            }
        })
    }
}

/// `response`'s body, up to `MAX_BODY` bytes (read chunk by chunk, so a
/// larger body isn't read whole:
/// <https://docs.rs/reqwest/0.13.5/reqwest/struct.Response.html#method.chunk>).
/// Why not `http_body_util::Limited`: it fails past the limit, where the
/// spec keeps the first MiB.
///
/// # Errors
///
/// The text shown when reading the body fails part way.
pub async fn body(mut response: reqwest::Response) -> Result<Vec<u8>, String> {
    let mut body = Vec::new();
    while body.len() < MAX_BODY {
        match response.chunk().await {
            Ok(Some(chunk)) => append_within(&mut body, &chunk, MAX_BODY),
            Ok(None) => break,
            // Without its URL, as every motd provider error is built.
            Err(err) => return Err(transport_error(&err.without_url())),
        }
    }
    Ok(body)
}

/// `cap` in words: whole MiB as MiB, anything else in bytes. Why not
/// indicatif's `BinaryBytes`: it prints "1.00 MiB" and "1000 B", which
/// would change the text sb shows today.
fn size_words(cap: usize) -> String {
    if cap >= 1 << 20 && cap.is_multiple_of(1 << 20) {
        format!("{} MiB", cap >> 20)
    } else {
        format!("{cap} bytes")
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

/// `response`'s whole body, for an answer that can be larger than
/// [`MAX_BODY`] by design (motd's torrent clients list every torrent),
/// or an error once it passes `cap`: such an answer would be cut, and a
/// cut one can't be read. http-body-util's `Limited` fails once a byte
/// past `cap` arrives
/// (<https://docs.rs/http-body-util/0.1.5/http_body_util/struct.Limited.html>),
/// as ops' restore reads its file.
///
/// # Errors
///
/// The text shown when reading the body fails part way, or when it is
/// larger than `cap`.
pub async fn body_within(response: reqwest::Response, cap: usize) -> Result<Vec<u8>, String> {
    match Limited::new(reqwest::Body::from(response), cap)
        .collect()
        .await
    {
        Ok(collected) => Ok(Vec::from(collected.to_bytes())),
        Err(err) if err.downcast_ref::<LengthLimitError>().is_some() => {
            Err(format!("the answer is larger than {}", size_words(cap)))
        }
        Err(err) => Err(match err.downcast::<reqwest::Error>() {
            Ok(err) => transport_error(&err.without_url()),
            Err(err) => remote_text(&err.to_string()),
        }),
    }
}

/// Text from a remote service as an issue may show it: control
/// characters escaped, cut at `MAX_TEXT` characters with `…`.
#[must_use]
pub fn remote_text(text: &str) -> String {
    let escaped = crate::issue::escape_controls(text);
    if escaped.chars().count() > MAX_TEXT {
        let mut cut: String = escaped.chars().take(MAX_TEXT).collect();
        cut.push('…');
        cut
    } else {
        escaped
    }
}

/// A transport error with its causes on one line (`a: b: c`; cli-core's
/// `chain`), raw: hide secrets in it, then show it with `remote_text`.
/// Consecutive identical messages are collapsed (`reqwest::Body::from`
/// wraps a streaming response's body error in a second `Kind::Body`,
/// which otherwise repeats `"request or response body error"` twice).
pub fn error_chain(err: &reqwest::Error) -> String {
    let mut parts: Vec<String> = sb_cli_core::exit::chain(err)
        .map(ToString::to_string)
        .collect();
    parts.dedup();
    parts.join(": ")
}

/// A transport error with its causes, one line, shown as remote text.
#[must_use]
pub fn transport_error(err: &reqwest::Error) -> String {
    remote_text(&error_chain(err))
}

/// `text`, a service URL, as a log record may show it: its user name
/// and password taken out
/// (<https://docs.rs/url/2.5.8/url/struct.Url.html#method.set_password>);
/// text that isn't a URL is withheld whole, since it could be anything.
/// A query parameter whose name is a secret key (the shared rule,
/// `facts::secret`; ops decision 32) has its value replaced by
/// `[REDACTED]`; the others stay.
#[must_use]
pub fn loggable_url(text: &str) -> String {
    match reqwest::Url::parse(text) {
        Ok(mut url) => {
            // Both fail only for URLs that can't have credentials.
            let _ = url.set_username("");
            let _ = url.set_password(None);
            if url
                .query_pairs()
                .any(|(name, _)| crate::facts::secret::is_secret_key(&name))
            {
                let pairs: Vec<(String, String)> = url
                    .query_pairs()
                    .map(|(name, value)| {
                        let value = if crate::facts::secret::is_secret_key(&name) {
                            crate::secret::REDACTED.to_owned()
                        } else {
                            value.into_owned()
                        };
                        (name.into_owned(), value)
                    })
                    .collect();
                // url's serializer
                // (<https://docs.rs/url/2.5.8/url/struct.Url.html#method.query_pairs_mut>).
                url.query_pairs_mut().clear().extend_pairs(pairs);
            }
            url.to_string()
        }
        Err(_) => "(not a URL)".to_string(),
    }
}

#[cfg(test)]
mod tests;
