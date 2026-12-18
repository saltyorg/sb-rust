//! apt and dpkg (host spec, "apt"; sb-go's host/apt.go): the installed-state
//! query the desktop check uses; and apt-get under sb-go's policy, `install`,
//! `remove`, `autoremove` and `update_lists`, streamed into the caller's
//! step.

use std::path::PathBuf;
use std::time::Duration;

use anyhow::Context as _;
use sb_exec::{Cmd, Ending};
use sb_term_ui::Step;
use tokio_util::sync::CancellationToken;

mod sources;

pub use sources::SourcesError;

/// `package_list`'s and `package_policy`'s limit (host spec, "apt",
/// amendment H2).
const QUERY_TIMEOUT: Duration = Duration::from_secs(10);

/// apt's own wait for the dpkg frontend lock on install, remove and
/// autoremove (host spec, decision 3 and difference 1): apt retries the
/// lock once a second, printing `Waiting for cache lock: <holder>`, for
/// up to 240 s. Verified on apt 2.4, 2.8 and 3.2 against an `fcntl` lock
/// (docs/platform-notes/apt.md).
const LOCK_TIMEOUT: &str = "DPkg::Lock::Timeout=240";

/// `lsb_release`'s limit (host spec, difference 7).
const CODENAME_TIMEOUT: Duration = Duration::from_secs(5);

/// How many times `update_lists` runs `apt-get update` for a timeout or a
/// mirror error (sb-go's `UpdatePackageLists`).
const ATTEMPTS: u32 = 3;

/// The mirror errors worth another attempt, in apt's stderr (sb-go's).
const MIRROR_ERRORS: [&str; 3] = [
    "Mirror sync in progress",
    "File has unexpected size",
    "Hashes of expected file",
];

/// apt's error when another process holds the package lists' lock, which
/// `DPkg::Lock::Timeout` doesn't cover (host spec, decision 5). Checked on
/// apt 2.4, 2.8 and 3.2: on stderr, at once (docs/platform-notes/apt.md).
const LISTS_LOCKED: &str = "Could not get lock /var/lib/apt/lists/lock";

/// `update_lists`' times.
#[derive(Debug, Clone, Copy)]
struct UpdateTiming {
    /// Each attempt's limit.
    attempt: Duration,
    /// The first delay before another attempt; it doubles.
    delay: Duration,
    /// The wait before another try on a locked package lists.
    lock_retry: Duration,
    /// The total wait for a locked package lists.
    lock_budget: Duration,
}

/// sb-go's times, and the dpkg lock's 240 s for the lists lock.
const UPDATE_TIMING: UpdateTiming = UpdateTiming {
    attempt: Duration::from_secs(120),
    delay: Duration::from_secs(5),
    lock_retry: Duration::from_secs(5),
    lock_budget: Duration::from_secs(240),
};

/// A package's state couldn't be read, in sb-go's words.
#[derive(Debug, thiserror::Error)]
#[error("query package {name}: {cause}")]
pub struct PackageQueryError {
    name: String,
    cause: String,
}

/// `package_list`'s format: four tab-separated fields a row, in dpkg's own
/// escapes, which dpkg-query expands (python-env amendment H2).
const LIST_FORMAT: &str =
    r"-f=${binary:Package}\t${source:Package}\t${db:Status-Abbrev}\t${Version}\n";

/// One package in dpkg's database, as [`Apt::package_list`] reads it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PackageRow {
    /// `${binary:Package}`: the name, with its architecture when it is
    /// multi-arch (`libc6:amd64`).
    pub binary: String,
    /// `${source:Package}`: its source package.
    pub source: String,
    /// `${db:Status-Abbrev}` without its trailing blank: `ii`, `rc`,
    /// `un`, ... (a third letter is dpkg's error flag).
    pub status: String,
    /// `${Version}`; empty for a package that isn't installed.
    pub version: String,
}

/// The package list couldn't be read (python-env amendment H2).
#[derive(Debug, thiserror::Error)]
#[error("list packages: {cause}")]
pub struct PackageListError {
    cause: String,
}

/// A package's apt policy couldn't be read (python-env amendment H2).
#[derive(Debug, thiserror::Error)]
#[error("query package policy {name}: {cause}")]
pub struct PackagePolicyError {
    name: String,
    cause: String,
}

/// apt and dpkg, as sb runs them.
#[derive(Debug, Clone)]
pub struct Apt {
    dpkg_query: PathBuf,
    /// apt-get's program (a field named `apt_get` would repeat the type's
    /// name).
    get_program: PathBuf,
    /// apt-cache's program.
    cache_program: PathBuf,
    /// `package_list`'s and `package_policy`'s limit.
    query_timeout: Duration,
    update: UpdateTiming,
    lsb_release: PathBuf,
    codename_timeout: Duration,
    sources: sources::Roots,
}

impl Default for Apt {
    fn default() -> Self {
        Self::new()
    }
}

impl Apt {
    /// The programs from `PATH`.
    #[must_use]
    pub fn new() -> Self {
        Self {
            dpkg_query: PathBuf::from("dpkg-query"),
            get_program: PathBuf::from("apt-get"),
            cache_program: PathBuf::from("apt-cache"),
            query_timeout: QUERY_TIMEOUT,
            update: UPDATE_TIMING,
            lsb_release: PathBuf::from("lsb_release"),
            codename_timeout: CODENAME_TIMEOUT,
            sources: sources::Roots::default(),
        }
    }

    /// Run `program` as dpkg-query instead (tests).
    #[cfg(any(test, feature = "testing"))]
    #[must_use]
    pub fn with_dpkg_query(mut self, program: impl Into<PathBuf>) -> Self {
        self.dpkg_query = program.into();
        self
    }

    /// Run `program` as apt-get instead (tests).
    #[cfg(any(test, feature = "testing"))]
    #[must_use]
    pub fn with_apt_get(mut self, program: impl Into<PathBuf>) -> Self {
        self.get_program = program.into();
        self
    }

    /// Run `program` as apt-cache instead (tests).
    #[cfg(any(test, feature = "testing"))]
    #[must_use]
    pub fn with_apt_cache(mut self, program: impl Into<PathBuf>) -> Self {
        self.cache_program = program.into();
        self
    }

    /// `update_lists` with these times in place of 2 min attempts, 5 s
    /// and 10 s delays, and a 5 s lists-lock retry within 240 s (tests).
    #[cfg(any(test, feature = "testing"))]
    #[must_use]
    pub fn with_update_timing(
        mut self,
        attempt: Duration,
        delay: Duration,
        lock_retry: Duration,
        lock_budget: Duration,
    ) -> Self {
        self.update = UpdateTiming {
            attempt,
            delay,
            lock_retry,
            lock_budget,
        };
        self
    }

    /// Run `program` as `lsb_release` instead (tests).
    #[cfg(any(test, feature = "testing"))]
    #[must_use]
    pub fn with_lsb_release(mut self, program: impl Into<PathBuf>) -> Self {
        self.lsb_release = program.into();
        self
    }

    /// `add_repositories` and `remove_sources_mentioning` on `etc_apt` and
    /// `var_backups` in place of `/etc/apt` and `/var/backups`, with
    /// directories owned by `owner` in place of root (tests; the real
    /// paths are never arguments).
    #[cfg(any(test, feature = "testing"))]
    #[must_use]
    pub fn with_sources_roots(
        mut self,
        etc_apt: impl Into<PathBuf>,
        var_backups: impl Into<PathBuf>,
        owner: u32,
    ) -> Self {
        self.sources = sources::Roots {
            etc_apt: etc_apt.into(),
            var_backups: var_backups.into(),
            owner,
            ..sources::Roots::default()
        };
        self
    }

    /// Moves the apt sources that mention `needle` into a root-only backup.
    ///
    /// Each regular file directly in `/etc/apt/sources.list.d` whose
    /// content contains `needle`, and each symlink there whose target's
    /// content does, goes into `/var/backups/sb/<backup>/<run id>/`, and
    /// the result says where each now is (host spec, "apt",
    /// `remove_sources_mentioning`, amendment H3; python-env passes
    /// `/deadsnakes/ppa` and `deadsnakes`). A link moves as a link: its target is read
    /// through no other link, at most 1 MiB of it, and never written or
    /// moved. `needle` and `backup` are written in sb's code, never input;
    /// `run_id` is the run log's, as for [`Apt::add_repositories`].
    /// Subdirectories, and links that reach no regular file in one step
    /// (dangling, chained, to a directory or a device), are left alone;
    /// each name is logged before it moves. The files are a few small
    /// ones, so the work runs on the caller's thread.
    ///
    /// # Errors
    ///
    /// [`SourcesError`]: a refused directory, an existing run directory,
    /// a bad run id or folder, a file that couldn't be read or moved, or a
    /// directory that couldn't be synced afterwards. Nothing has moved
    /// unless the error is a move's or a sync's; each move before it is in
    /// the run log.
    pub fn remove_sources_mentioning(
        &self,
        needle: &'static str,
        backup: &'static str,
        run_id: &str,
    ) -> Result<Vec<PathBuf>, SourcesError> {
        sources::remove_mentioning(&self.sources, needle, backup, run_id)
    }

    /// The apt sources that still mention `needle`, read-only.
    ///
    /// Each regular file directly in `/etc/apt/sources.list.d`, and each
    /// symlink there, that [`Apt::remove_sources_mentioning`] would move,
    /// by the same rule and checks, as its path there, in name order:
    /// python-env's re-check after its deadsnakes cleanup (host spec,
    /// "apt", `sources_mentioning`, amended 2026-11-15). Nothing is
    /// created or moved; an empty `needle` and a missing directory name
    /// nothing. The paths hold the names as they are: escape them to show
    /// them. The files are a few small ones, so the work runs on the
    /// caller's thread.
    ///
    /// # Errors
    ///
    /// [`SourcesError`]: a refused `sources.list.d`, or an entry (or a
    /// link's target) that couldn't be read.
    pub fn sources_mentioning(&self, needle: &'static str) -> Result<Vec<PathBuf>, SourcesError> {
        sources::sources_mentioning(&self.sources, needle)
    }

    /// Saltbox's apt repositories for this release (host spec, "apt",
    /// `add_repositories`): the codename from `lsb_release -sc`'s stdout
    /// (5 s), then [`sources`]' rules, with the moved entries' count and
    /// backup directory in `step`. `run_id` is the run log's, naming the
    /// backup directory. The files are a few small ones, so the work runs
    /// on this task.
    ///
    /// # Errors
    ///
    /// [`SourcesError`]: the codename, an unsupported release, a refused
    /// directory, or a file that couldn't be moved, read or written.
    pub async fn add_repositories(
        &self,
        step: &mut Step,
        run_id: &str,
    ) -> Result<(), SourcesError> {
        let codename = self.codename(&step.token()).await?;
        let mut report = sources::Report::default();
        let applied = sources::apply(&self.sources, &codename, run_id, &mut report);
        // Where the entries went, even when a later part failed.
        if let Some(backup) = report.backup.as_ref().filter(|_| !report.moved.is_empty()) {
            step.info(format!(
                "Moved {} entries from {} to {}",
                report.moved.len(),
                self.sources.etc_apt.join("sources.list.d").display(),
                backup.display()
            ));
        }
        applied
    }

    /// `lsb_release -sc`'s stdout, trimmed (difference 3: not stderr).
    async fn codename(&self, token: &CancellationToken) -> Result<String, SourcesError> {
        let ran = Cmd::new(self.lsb_release.as_os_str())
            .arg("-sc")
            .timeout(self.codename_timeout)
            .capture(token)
            .await
            .map_err(|err| SourcesError::Codename(format!("{err}: {}", err.cause())))?;
        let ran = ran
            .check()
            .map_err(|failed| SourcesError::Codename(crate::child_failure(&failed)))?;
        Ok(ran.stdout.trim().to_string())
    }

    /// apt-get under sb-go's policy: the two conffile options, and
    /// `DEBIAN_FRONTEND=noninteractive` and `NEEDRESTART_MODE=l` added to
    /// the inherited environment (host spec, "apt").
    fn apt_get(&self) -> Cmd {
        Cmd::new(self.get_program.as_os_str())
            .arg("-o")
            .arg("Dpkg::Options::=--force-confdef")
            .arg("-o")
            .arg("Dpkg::Options::=--force-confold")
            .env("DEBIAN_FRONTEND", "noninteractive")
            .env("NEEDRESTART_MODE", "l")
    }

    /// [`Apt::apt_get`] with apt's wait for the dpkg lock.
    fn apt_get_waiting(&self) -> Cmd {
        self.apt_get().arg("-o").arg(LOCK_TIMEOUT)
    }

    /// `apt-get install -y <packages>` (sb's own package names, never a
    /// user's: no `--` before them, as sb-go), apt waiting up to 240 s for the
    /// dpkg lock, streamed into `step` with no timeout (an install's
    /// length depends on the packages and the mirror; Ctrl-C stops it).
    ///
    /// # Errors
    ///
    /// exec's spawn error or `Failed`, under sb-go's `failed to install
    /// packages '<a, b>'`.
    pub async fn install(&self, step: &mut Step, packages: &[&str]) -> anyhow::Result<()> {
        let cmd = self.apt_get_waiting().arg("install").arg("-y");
        run(step, with_values(cmd, packages))
            .await
            .with_context(|| format!("failed to install packages '{}'", packages.join(", ")))
    }

    /// `apt-get remove -y <packages>`, as [`Apt::install`] runs (python-env's
    /// deadsnakes cleanup, which adds its own text).
    ///
    /// # Errors
    ///
    /// exec's spawn error or `Failed`.
    pub async fn remove(&self, step: &mut Step, packages: &[&str]) -> anyhow::Result<()> {
        let cmd = self.apt_get_waiting().arg("remove").arg("-y");
        run(step, with_values(cmd, packages)).await
    }

    /// `apt-get autoremove -y`, as [`Apt::install`] runs.
    ///
    /// # Errors
    ///
    /// exec's spawn error or `Failed`.
    pub async fn autoremove(&self, step: &mut Step) -> anyhow::Result<()> {
        run(step, self.apt_get_waiting().arg("autoremove").arg("-y")).await
    }

    /// `apt-get update` with sb-go's retries (`UpdatePackageLists`),
    /// streamed into `step`:
    /// - up to 3 attempts of 2 min each, another after a timeout or a
    ///   mirror error in apt's stderr ([`MIRROR_ERRORS`]), 5 s and then
    ///   10 s later, with sb-go's line in the step;
    /// - apt's lists-lock error tried again every 5 s within 240 s,
    ///   outside the attempts (decision 5): `DPkg::Lock::Timeout` doesn't
    ///   cover `/var/lib/apt/lists/lock`;
    /// - an interrupted attempt is never tried again.
    ///
    /// # Errors
    ///
    /// The last attempt's error, or `context cancelled during retry:
    /// interrupted` when the step is cancelled while waiting, under
    /// sb-go's `failed to update package lists`.
    pub async fn update_lists(&self, step: &mut Step) -> anyhow::Result<()> {
        self.update_attempts(step)
            .await
            .context("failed to update package lists")
    }

    /// Why not backon (<https://docs.rs/backon/1.6.0/backon/>): not in the
    /// tree, and the lists-lock retry runs on its own budget outside the
    /// attempts, with sb-go's numbered lines and the step's token.
    async fn update_attempts(&self, step: &mut Step) -> anyhow::Result<()> {
        let timing = self.update;
        let token = step.token();
        let (mut attempt, mut delay, mut lock_waited) = (1, timing.delay, Duration::ZERO);
        loop {
            let ran = self
                .apt_get()
                .arg("update")
                .timeout(timing.attempt)
                .stream(step)
                .await?;
            let decision = next(ran.outcome.ending, &ran.stderr_tail);
            let Err(failed) = ran.check() else {
                return Ok(());
            };
            let line = match decision {
                Next::ListsLocked if lock_waited < timing.lock_budget => {
                    tracing::info!(
                        waited_ms = lock_waited.as_millis(),
                        budget_ms = timing.lock_budget.as_millis(),
                        "apt-get update: the package lists are locked, trying again"
                    );
                    wait(&token, timing.lock_retry).await?;
                    lock_waited += timing.lock_retry;
                    continue;
                }
                Next::TimedOut if attempt < ATTEMPTS => format!(
                    "apt-get update timed out after {} (attempt {attempt}/{ATTEMPTS}), retrying in {}...",
                    go_duration(timing.attempt),
                    go_duration(delay)
                ),
                Next::MirrorError if attempt < ATTEMPTS => format!(
                    "apt-get update failed (attempt {attempt}/{ATTEMPTS}), retrying in {} due to \
                     transient mirror sync error...",
                    go_duration(delay)
                ),
                _ => return Err(failed.into()),
            };
            step.info(line);
            wait(&token, delay).await?;
            delay *= 2;
            attempt += 1;
        }
    }

    /// Whether dpkg has `name` installed and configured (`ii`), within
    /// `limit` (sb-go's `IsPackageInstalled`; the desktop check keeps
    /// sb-go's 5 s).
    ///
    /// # Errors
    ///
    /// [`PackageQueryError`] when dpkg-query can't run, times out, is
    /// interrupted or exits with anything but 0 or 1. Exit 1 (an unknown
    /// or never-installed package) is `Ok(false)`.
    pub(crate) async fn installed_within(
        &self,
        name: &str,
        limit: Duration,
        token: &CancellationToken,
    ) -> Result<bool, PackageQueryError> {
        let failed = |cause: String| PackageQueryError {
            name: name.to_string(),
            cause,
        };
        let ran = Cmd::new(self.dpkg_query.as_os_str())
            .arg("-W")
            .arg("-f=${db:Status-Abbrev}")
            .shown_value(name)
            .timeout(limit)
            .capture(token)
            .await
            .map_err(|err| failed(format!("{err}: {}", err.cause())))?;
        if ran.outcome.ending == Ending::Exited(1) {
            return Ok(false);
        }
        ran.check()
            .map(|ran| installed(&ran.stdout))
            .map_err(|failure| failed(crate::child_failure(&failure)))
    }

    /// Every package in dpkg's database, one [`PackageRow`] each, for
    /// python-env's deadsnakes cleanup (host spec, "apt", amendment H2):
    /// `dpkg-query -W` with [`LIST_FORMAT`], captured, 10 s.
    ///
    /// # Errors
    ///
    /// [`PackageListError`] when dpkg-query can't run, times out, is
    /// interrupted or fails; when its output was cut at exec's capture
    /// limit (a row could be missing); or when a row doesn't hold four
    /// fields.
    pub async fn package_list(
        &self,
        token: &CancellationToken,
    ) -> Result<Vec<PackageRow>, PackageListError> {
        let failed = |cause: String| PackageListError { cause };
        let ran = Cmd::new(self.dpkg_query.as_os_str())
            .arg("-W")
            .arg(LIST_FORMAT)
            .timeout(self.query_timeout)
            .capture(token)
            .await
            .map_err(|err| failed(format!("{err}: {}", err.cause())))?
            .check()
            .map_err(|failure| failed(crate::child_failure(&failure)))?;
        if ran.truncated {
            return Err(failed(
                "dpkg-query's output was cut at exec's limit".to_string(),
            ));
        }
        ran.stdout
            .lines()
            .map(|line| {
                package_row(line)
                    .ok_or_else(|| failed(format!("unexpected row \"{}\"", line.escape_debug())))
            })
            .collect()
    }

    /// `apt-cache policy <name>`'s text, for python-env to parse (host
    /// spec, "apt", amendment H2): captured, 10 s, with `LC_ALL=C` so the
    /// `***` and origin lines read the same whatever the locale. An
    /// unknown package is apt's empty answer, not an error.
    ///
    /// # Errors
    ///
    /// [`PackagePolicyError`] when apt-cache can't run, times out, is
    /// interrupted or fails.
    pub async fn package_policy(
        &self,
        name: &str,
        token: &CancellationToken,
    ) -> Result<String, PackagePolicyError> {
        let failed = |cause: String| PackagePolicyError {
            name: name.to_string(),
            cause,
        };
        let ran = Cmd::new(self.cache_program.as_os_str())
            .arg("policy")
            // The name can never be read as an option (apt 2.4 honours `--`).
            .arg("--")
            .shown_value(name)
            .env("LC_ALL", "C")
            .timeout(self.query_timeout)
            .capture(token)
            .await
            .map_err(|err| failed(format!("{err}: {}", err.cause())))?
            .check()
            .map_err(|failure| failed(crate::child_failure(&failure)))?;
        Ok(ran.stdout)
    }
}

/// A [`LIST_FORMAT`] row: exactly four tab-separated fields, the status's
/// trailing blank trimmed.
fn package_row(line: &str) -> Option<PackageRow> {
    let mut fields = line.split('\t');
    let row = PackageRow {
        binary: fields.next()?.to_string(),
        source: fields.next()?.to_string(),
        status: fields.next()?.trim_end().to_string(),
        version: fields.next()?.to_string(),
    };
    fields.next().is_none().then_some(row)
}

/// sb-go's desktop rule on dpkg's abbreviated status: only an installed
/// package (`ii`) counts; `rc` (removed, its configuration kept) and `un`
/// don't (host spec, difference 2).
fn installed(status: &str) -> bool {
    status.trim() == "ii"
}

/// What `update_lists` does after a failed `apt-get update`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Next {
    /// Another process holds the package lists' lock: try again, outside
    /// the attempts (decision 5).
    ListsLocked,
    /// The attempt timed out: another attempt.
    TimedOut,
    /// A transient mirror error: another attempt.
    MirrorError,
    /// Fail: any other error, and an interrupted or killed attempt, which
    /// is never retried.
    Fail,
}

/// The decision for an attempt that ended so, with this stderr.
fn next(ending: Ending, stderr: &str) -> Next {
    match ending {
        Ending::TimedOut => Next::TimedOut,
        Ending::Exited(code) if code != 0 => {
            if stderr.contains(LISTS_LOCKED) {
                Next::ListsLocked
            } else if MIRROR_ERRORS.iter().any(|text| stderr.contains(text)) {
                Next::MirrorError
            } else {
                Next::Fail
            }
        }
        _ => Next::Fail,
    }
}

/// A duration as Go's `time.Duration` prints a whole number of seconds or
/// milliseconds (`2m0s`, `5s`, `200ms`), for sb-go's retry lines. Why not
/// jiff's friendly format
/// (<https://docs.rs/jiff/1.1.1/jiff/fmt/friendly/struct.SpanPrinter.html>):
/// it leaves out a zero unit, so `2m`, not Go's `2m0s`.
fn go_duration(duration: Duration) -> String {
    let seconds = duration.as_secs();
    match (seconds / 60, seconds % 60) {
        (0, 0) => format!("{}ms", duration.as_millis()),
        (0, seconds) => format!("{seconds}s"),
        (minutes, seconds) => format!("{minutes}m{seconds}s"),
    }
}

/// `cmd` with `values` after its literal arguments.
fn with_values(cmd: Cmd, values: &[&str]) -> Cmd {
    values
        .iter()
        .fold(cmd, |cmd, value| cmd.shown_value(*value))
}

/// `cmd` streamed into `step` with no timeout; its output is in the step
/// and the run log.
async fn run(step: &mut Step, cmd: Cmd) -> anyhow::Result<()> {
    let _streamed = cmd.stream(step).await?.check()?;
    Ok(())
}

/// Wait `delay`, or fail if `token` is cancelled first (sb-go's
/// `context cancelled during retry`), with tokio-util's
/// [`CancellationToken::run_until_cancelled`]
/// (<https://docs.rs/tokio-util/0.7.20/tokio_util/sync/struct.CancellationToken.html#method.run_until_cancelled>).
async fn wait(token: &CancellationToken, delay: Duration) -> anyhow::Result<()> {
    token
        .run_until_cancelled(tokio::time::sleep(delay))
        .await
        .ok_or_else(|| anyhow::anyhow!("context cancelled during retry: interrupted"))
}

#[cfg(test)]
mod tests;
