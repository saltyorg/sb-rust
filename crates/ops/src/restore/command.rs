//! `sb restore` (ops spec, "`sb restore` (hidden)"; decision 32): on a
//! terminal, tui's restore screen (the form, the live list, the file
//! view), then the final list in the line form; without one, the flags'
//! answers and the line form as sb-go's (cmd/restore.go,
//! `validateAndRestore`). Both run the same loop ([`fetch_all`]).

use std::io::{self, Write as _};
use std::path::{Path, PathBuf};
use std::time::Duration;

use http_body_util::{BodyExt as _, LengthLimitError, Limited};
use sb_cli_core::cancel::{CancellationToken, Shutdown};
use sb_cli_core::config::escape_controls;
use sb_cli_core::exit::{self, Exit};
use sb_cli_core::theme::{self, Theme};
use sb_config::http::{error_chain, transport_error};
use sb_tui::Ending;
use sb_tui::restore::{Prefill, Setup, Status, Update};

use zeroize::Zeroizing;

use super::{FILES, UserKey, answers, decrypt, place, user_key};

/// The restore service (ops spec, "Protocol"), unless `SB_RESTORE_URL`
/// moves it (the caller's).
pub const SERVICE: &str = "https://crs.saltbox.dev";

/// Each request's limit (sb-go's 30 s).
const TIMEOUT: Duration = Duration::from_secs(30);

/// A body's cap (sb-go's 16 MiB): one byte more and the file fails.
pub const MAX_BODY: usize = 16 << 20;

/// sb-go's line for a wrong password.
const WRONG_PASSWORD: &str = "Decryption failed. This likely means the password was incorrect";

/// sb-go's error when nothing was restored.
const NOTHING: &str = "restore process failed: no files were downloaded or decrypted";

// `sb restore`'s flags (ops spec, "Flags"; decision 8): no password
// flag, no `-v`. `Debug` never shows the user name (decision 10).
// Not a doc comment: clap's derive would take it as the command's
// description, over the variant's (sb's `Command` defers it).
#[derive(clap::Args, Clone)]
pub struct RestoreArgs {
    /// Restore service user name (asked on a terminal when not given)
    #[arg(long, value_name = "name")]
    pub user: Option<String>,
    /// Read the password from this file, or stdin with '-' (asked on a terminal when not given)
    #[arg(long, value_name = "path|-")]
    pub password_file: Option<PathBuf>,
}

impl std::fmt::Debug for RestoreArgs {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RestoreArgs")
            .field("user", &self.user.as_ref().map(|_| "[REDACTED]"))
            .field("password_file", &self.password_file)
            .finish()
    }
}

/// How one file went.
#[derive(Debug, PartialEq, Eq)]
enum Outcome {
    /// Fetched, decrypted and placed.
    Done,
    /// A status other than 200: a file never uploaded.
    Ignored,
    /// Fetched but unusable: why (the screen's), and the line the line
    /// form shows under it, where sb-go showed one.
    Failed {
        reason: String,
        note: Option<String>,
    },
}

impl Outcome {
    /// A failure with the line sb-go showed under it, which is the
    /// reason too.
    fn noted(note: String) -> Self {
        Outcome::Failed {
            reason: note.trim_start().to_owned(),
            note: Some(note),
        }
    }

    /// A failure sb-go showed no line for.
    fn quiet(reason: String) -> Self {
        Outcome::Failed { reason, note: None }
    }

    /// The screen's status for it.
    fn status(&self) -> Status {
        match self {
            Outcome::Done => Status::Done,
            Outcome::Ignored => Status::Ignored,
            Outcome::Failed { reason, .. } => Status::Failed(reason.clone()),
        }
    }
}

/// What the loop reports of each file.
enum Report<'a> {
    Started(usize),
    Finished(usize, &'a Outcome),
}

/// `sb restore` from `base` (`SERVICE` or the override) into `root`:
/// with `terminal` (the caller's: stdout is one) and an answer the flags
/// don't give, the screen, then the final list on stdout; else (no
/// terminal, or both flags given) the flags' answers and the line form, `<name padded to 20>
/// [DONE]`, ` [IGNORED]` or ` [FAIL]`, then the count. A first signal
/// stops the loop between files and the run ends interrupted (cli-core's
/// ending); nothing half-written is left (`place`).
///
/// # Errors
///
/// In the line form, an answer the flags don't give (naming the flag),
/// an empty user name or the password file's error; the HTTP client that
/// can't be built; the screen's I/O error; no file restored (`restore
/// process failed: no files were downloaded or decrypted`); `Exit(130)`
/// after Ctrl-C on the screen; or a failed write to stdout.
pub async fn restore(
    args: &RestoreArgs,
    root: &Path,
    base: &str,
    user_agent: &str,
    terminal: bool,
    shutdown: &Shutdown,
) -> anyhow::Result<()> {
    let base = base.trim_end_matches('/');
    let client = client(user_agent, http_allowed(base)?)?;
    // Both flags given: the line form, screen or not (decision 32).
    let given = args.user.as_deref().filter(|user| !user.is_empty());
    let password = if terminal {
        let password = answers::given_password(args.password_file.as_deref())?;
        if given.is_none() || password.is_none() {
            let prefill = Prefill {
                user: given.map(str::to_owned),
                password,
            };
            return on_screen(prefill, root, base, &client, shutdown).await;
        }
        password
    } else {
        None
    };
    let user = answers::user(args.user.as_deref())?;
    let password = match password {
        Some(password) => password,
        None => answers::password(args.password_file.as_deref())?,
    };
    let key = user_key(&user);
    drop(user);
    let mut out = sb_cli_core::tail::Tracked::stdout(io::stdout());
    writeln!(out, "Fetching files from {}...", escape_controls(base))
        .map_err(exit::output_error)?;
    let mut failed = None;
    let restored = fetch_all(
        &client,
        base,
        &key,
        &password,
        root,
        &shutdown.token(),
        |report| {
            let written = match report {
                Report::Started(index) => {
                    let file = FILES[index];
                    write!(out, "{file:<20.20}").and_then(|()| out.flush())
                }
                Report::Finished(_, outcome) => line(&mut out, outcome),
            };
            if let Err(err) = written {
                failed.get_or_insert(err);
            }
        },
    )
    .await;
    if let Some(err) = failed {
        return Err(exit::output_error(err).into());
    }
    let Some(restored) = restored else {
        writeln!(out).map_err(exit::output_error)?;
        return Ok(());
    };
    anyhow::ensure!(restored > 0, NOTHING);
    writeln!(
        out,
        "Restore process completed: {restored} files successfully restored."
    )
    .map_err(exit::output_error)?;
    Ok(())
}

/// `outcome`'s mark and note, sb-go's line form.
fn line(out: &mut impl io::Write, outcome: &Outcome) -> io::Result<()> {
    let (mark, note) = match outcome {
        Outcome::Done => (" [DONE]", None),
        Outcome::Ignored => (" [IGNORED]", None),
        Outcome::Failed { note, .. } => (" [FAIL]", note.as_deref()),
    };
    writeln!(out, "{mark}")?;
    if let Some(note) = note {
        writeln!(out, "{note}")?;
    }
    Ok(())
}

/// The screen (ops spec, decision 32): `prefill` fills the form, the loop
/// runs once it is submitted, each file reported to the screen; then,
/// with the terminal back, the final list on stdout in the line form, a
/// failure's reason under its line, and the count or sb-go's error.
async fn on_screen(
    prefill: Prefill,
    root: &Path,
    base: &str,
    client: &reqwest::Client,
    shutdown: &Shutdown,
) -> anyhow::Result<()> {
    let token = shutdown.token();
    let setup = Setup {
        files: &FILES,
        root: root.to_path_buf(),
        base: base.to_owned(),
        theme: stdout_theme(),
    };
    let closed = sb_tui::restore::screen(shutdown, setup, prefill, |answers, updates| {
        let token = token.clone();
        async move {
            let key = user_key(&answers.user);
            let restored = fetch_all(
                client,
                base,
                &key,
                &answers.password,
                root,
                &token,
                |report| match report {
                    Report::Started(index) => updates.send(Update::Fetching(index)),
                    Report::Finished(index, outcome) => {
                        updates.send(Update::Finished(index, outcome.status()));
                    }
                },
            )
            .await;
            if let Some(restored) = restored {
                updates.send(Update::Summary(summary(restored)));
            }
        }
    })
    .await?;
    if closed.cancelled {
        writeln!(
            sb_cli_core::tail::Tracked::stdout(io::stdout()),
            "Restore cancelled."
        )
        .map_err(exit::output_error)?;
        return Ok(());
    }
    let mut out = sb_cli_core::tail::Tracked::stdout(io::stdout());
    if closed.started {
        writeln!(out, "Fetching files from {}...", escape_controls(base))
            .map_err(exit::output_error)?;
    }
    let mut restored = 0usize;
    for row in &closed.rows {
        let mark = match &row.status {
            Status::Done => {
                restored += 1;
                " [DONE]"
            }
            Status::Ignored => " [IGNORED]",
            Status::Failed(_) => " [FAIL]",
            Status::Waiting | Status::Fetching => continue,
        };
        writeln!(out, "{:<20.20}{mark}", row.name).map_err(exit::output_error)?;
        if let Status::Failed(reason) = &row.status {
            writeln!(out, "  {reason}").map_err(exit::output_error)?;
        }
    }
    match closed.ending {
        Ending::Interrupted => return Err(Exit(130).into()),
        Ending::Cancelled => return Ok(()),
        Ending::Quit => {}
    }
    if closed.summary.is_none() {
        return Ok(());
    }
    anyhow::ensure!(restored > 0, NOTHING);
    writeln!(out, "{}", summary(restored)).map_err(exit::output_error)?;
    Ok(())
}

/// The count line, or the screen's line for none.
fn summary(restored: usize) -> String {
    if restored == 0 {
        "No files were downloaded or decrypted.".to_owned()
    } else {
        format!("Restore process completed: {restored} files successfully restored.")
    }
}

/// The run's theme, or none when stdout gets no colour (`NO_COLOR`,
/// `--color=never`), as sb's log screens choose theirs.
fn stdout_theme() -> Theme {
    if sb_term_ui::colour_on(sb_term_ui::Stream::Stdout) {
        theme::current().clone()
    } else {
        Theme::plain()
    }
}

/// Each file in [`FILES`] fetched, decrypted and placed, each reported
/// as it starts and as it ends; the count restored, or `None` when
/// `token` was cancelled first (the loop stops between files, a request
/// under way dropped; a file being decrypted and placed is finished
/// first, as `place` leaves nothing half-written).
async fn fetch_all(
    client: &reqwest::Client,
    base: &str,
    key: &UserKey,
    password: &[u8],
    root: &Path,
    token: &CancellationToken,
    mut report: impl FnMut(Report<'_>),
) -> Option<usize> {
    let mut restored = 0usize;
    for (index, &file) in FILES.iter().enumerate() {
        report(Report::Started(index));
        let fetched = tokio::select! {
            biased;
            () = token.cancelled() => {
                tracing::info!(file, restored, "restore interrupted");
                return None;
            }
            fetched = fetch(client, base, key, file) => fetched,
        };
        let outcome = match fetched {
            Ok(body) => settle(body, password, root, file).await,
            Err(outcome) => outcome,
        };
        if outcome == Outcome::Done {
            restored += 1;
        }
        report(Report::Finished(index, &outcome));
    }
    tracing::info!(restored, "restore finished");
    Some(restored)
}

/// Whether `base` may be plain `http`: only an `http` URL whose host is
/// loopback (`localhost`, 127.0.0.0/8 or `::1`), which only
/// `SB_RESTORE_URL` can give (the ops spec: tests and debugging); any
/// other base gets an `https`-only client, [`SERVICE`] included. The host
/// is url's typed one (`Url::host`: a domain, or an IPv4 or IPv6 address
/// in its parsed form;
/// <https://docs.rs/url/2.5.9/url/struct.Url.html#method.host>), and
/// loopback is std's
/// (<https://doc.rust-lang.org/std/net/enum.IpAddr.html#method.is_loopback>).
/// A base that doesn't parse gets the `https`-only client; its requests
/// fail as before.
///
/// # Errors
///
/// An `http` base on any other host, naming the rule; its credentials
/// and secret query values are not shown (config's `loggable_url`).
fn http_allowed(base: &str) -> anyhow::Result<bool> {
    let Ok(url) = url::Url::parse(base) else {
        return Ok(false);
    };
    if url.scheme() != "http" {
        return Ok(false);
    }
    let loopback = match url.host() {
        Some(url::Host::Domain(name)) => name == "localhost",
        Some(url::Host::Ipv4(ip)) => std::net::IpAddr::from(ip).is_loopback(),
        Some(url::Host::Ipv6(ip)) => std::net::IpAddr::from(ip).is_loopback(),
        None => false,
    };
    if loopback {
        return Ok(true);
    }
    anyhow::bail!(
        "SB_RESTORE_URL {}: plain http is allowed only to a loopback host \
         (localhost, 127.0.0.0/8 or ::1); use https for any other",
        sb_config::http::loggable_url(base)
    )
}

/// The service's client: `TIMEOUT` per request, `user_agent`, no
/// redirects (difference 13), `https` only unless `http_allowed` (a
/// loopback base, reached directly, never through a proxy), else
/// reqwest's own proxy handling
/// (<https://docs.rs/reqwest/0.13.5/reqwest/struct.ClientBuilder.html>,
/// <https://docs.rs/reqwest/0.13.5/reqwest/redirect/struct.Policy.html#method.none>,
/// <https://docs.rs/reqwest/0.13.5/reqwest/struct.ClientBuilder.html#method.https_only>),
/// as bench's network client.
fn client(user_agent: &str, http_allowed: bool) -> anyhow::Result<reqwest::Client> {
    let builder = reqwest::Client::builder()
        .timeout(TIMEOUT)
        .user_agent(user_agent)
        .redirect(reqwest::redirect::Policy::none())
        .https_only(!http_allowed);
    // A loopback base goes to it directly: reqwest reads `HTTP_PROXY` and
    // `ALL_PROXY` with no loopback exemption of its own (hyper-util's
    // `Matcher::from_system`), which would send a local service's
    // requests, the key in their path, to the proxy
    // (<https://docs.rs/reqwest/0.13.5/reqwest/struct.ClientBuilder.html#method.no_proxy>).
    let builder = if http_allowed {
        builder.no_proxy()
    } else {
        builder
    };
    builder.build().map_err(|err| {
        // A missing CA bundle is said with its fix (cli-core's `tls`).
        let why = if sb_cli_core::tls::is_missing_ca(&err) {
            sb_cli_core::tls::MISSING_CA.to_owned()
        } else {
            error_chain(&err.without_url())
        };
        anyhow::anyhow!("can't build the HTTP client: {why}")
    })
}

/// The URL as the run log may show it: the key redacted (ops spec,
/// "Secrets").
fn logged(base: &str, file: &str) -> String {
    let base = sb_config::http::loggable_url(base);
    format!("{}/load/[REDACTED]/{file}", base.trim_end_matches('/'))
}

/// `file` fetched from `base` under `key`: its encrypted body, or the
/// file's outcome when there is none to decrypt.
async fn fetch(
    client: &reqwest::Client,
    base: &str,
    key: &UserKey,
    file: &str,
) -> Result<Vec<u8>, Outcome> {
    // The key's URL, as sb-go builds it, cleared on drop (reqwest's own
    // copy isn't: Known limits).
    let url = Zeroizing::new(format!("{base}/load/{}/{file}", key.as_str()));
    let shown = logged(base, file);
    let response = match client.get(url.as_str()).send().await {
        Ok(response) => response,
        Err(err) => {
            // The causes too (reqwest's own text is only the kind), never
            // the URL: they name the host, not the key's path.
            let error = transport_error(&err.without_url());
            tracing::warn!(url = shown, error, "restore fetch failed");
            return Err(Outcome::quiet(error));
        }
    };
    let status = response.status();
    if status != reqwest::StatusCode::OK {
        tracing::info!(
            url = shown,
            status = status.as_u16(),
            "restore file not there"
        );
        return Err(Outcome::Ignored);
    }
    let body = match body(response).await {
        Ok(body) => body,
        Err(why) => {
            tracing::warn!(url = shown, error = why, "restore fetch failed");
            return Err(Outcome::quiet(why));
        }
    };
    if !body.starts_with(b"Salted__") {
        tracing::warn!(
            url = shown,
            bytes = body.len(),
            "restore file has no Salted__ header"
        );
        return Err(Outcome::quiet(
            "not an encrypted file (no Salted__ header)".to_owned(),
        ));
    }
    Ok(body)
}

/// `body` decrypted with `password` and placed in `root` as `file`, on
/// the blocking pool through cli-core's `spawn::blocking` (which carries
/// the run's span), as release's and python-env's file work: PBKDF2, AES
/// and the synced writes would otherwise hold up the current-thread
/// runtime that draws the screen
/// (<https://docs.rs/tokio/1.54.2/tokio/task/fn.spawn_blocking.html>).
/// The password goes over in a copy cleared on drop.
async fn settle(body: Vec<u8>, password: &[u8], root: &Path, file: &'static str) -> Outcome {
    let (password, root) = (Zeroizing::new(password.to_vec()), root.to_path_buf());
    sb_cli_core::spawn::blocking(move || decrypt_and_place(&body, &password, &root, file))
        .await
        // A panic in the work is resumed here, as `JoinError::into_panic`'s
        // example does and release's copy (sb's runtime never cancels a
        // blocking task it awaits)
        // (<https://docs.rs/tokio/1.54.2/tokio/task/struct.JoinError.html#method.into_panic>).
        .unwrap_or_else(|err| std::panic::resume_unwind(err.into_panic()))
}

/// `body` decrypted with `password` and placed in `root` as `file`: the
/// file's outcome.
fn decrypt_and_place(body: &[u8], password: &[u8], root: &Path, file: &str) -> Outcome {
    #[cfg(test)]
    tests::worked_on(root);
    let plaintext = match decrypt(body, password) {
        Ok(plaintext) => plaintext,
        Err(err) if err.is_wrong_password() => {
            tracing::warn!(file, error = %err, "restore decryption failed");
            return Outcome::noted(WRONG_PASSWORD.to_owned());
        }
        Err(err) => {
            tracing::warn!(file, error = %err, "restore decryption failed");
            return Outcome::noted(format!("  (Technical error: decryption failed: {err})"));
        }
    };
    match place(root, file, &plaintext) {
        Ok(()) => {
            tracing::info!(file, bytes = plaintext.len(), "restore file placed");
            Outcome::Done
        }
        Err(err) => {
            tracing::warn!(file, error = %err, "restore placement failed");
            Outcome::noted(format!("  (Technical error: failed to move file: {err})"))
        }
    }
}

/// `response`'s body, up to [`MAX_BODY`]: http-body-util's `Limited`
/// fails once a byte more arrives
/// (<https://docs.rs/http-body-util/0.1.5/http_body_util/struct.Limited.html>),
/// so a larger body is refused without being read whole.
async fn body(response: reqwest::Response) -> Result<Vec<u8>, String> {
    match Limited::new(reqwest::Body::from(response), MAX_BODY)
        .collect()
        .await
    {
        Ok(collected) => Ok(collected.to_bytes().to_vec()),
        Err(err) if err.downcast_ref::<LengthLimitError>().is_some() => {
            Err(format!("the file is over {MAX_BODY} bytes"))
        }
        Err(err) => Err(match err.downcast::<reqwest::Error>() {
            Ok(err) => transport_error(&err.without_url()),
            Err(err) => err.to_string(),
        }),
    }
}

#[cfg(test)]
mod tests;
