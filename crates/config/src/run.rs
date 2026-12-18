//! The validation run (config spec, "Behaviour"): every Saltbox config
//! file in sb-go's order, checked against its schema, then the credential
//! checks, drawn as term-ui steps. sb's command builds the runner and the
//! settings and calls `run`; nothing is decided twice.

use std::cell::RefCell;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use sb_cli_core::cancel::CancellationToken;
use sb_cli_core::config::{read_inventory, read_small, yaml};
use sb_cli_core::exit::Exit;
use sb_term_ui::{Labels, Runner, Step};

use crate::cloudflare::{self, Check};
use crate::defaults::Root;
use crate::dockerhub;
use crate::http::Http;
use crate::issue::{Issue, escape_controls};
use crate::parse;
use crate::rules::{self, Login, Report, Request};
use crate::schema::{self, SchemaError, Validator};
use crate::tree::{self, Tree};
use crate::validators::Saltbox;

/// One config file: its path under the Saltbox root, its schema under
/// `schema/` (none: duplicate keys only), whether that schema may be
/// missing (then duplicate keys only, with a notice), whether the file
/// must exist, whether it is read up to cli-core's 1 MiB cap
/// (`read_small`) or at any length (`read_inventory`: the inventory,
/// hardening plan decision 41), and the default under the root copied
/// in when it is missing (`defaults::copy_default`).
#[derive(Clone, Copy, Debug)]
pub struct File {
    pub path: &'static str,
    pub schema: Option<&'static str>,
    pub schema_optional: bool,
    pub required: bool,
    pub capped: bool,
    pub default: Option<&'static str>,
}

impl File {
    /// A required, capped file checked against `schema`, with Saltbox's
    /// default, `default`, copied in when it is missing.
    const fn saltbox(path: &'static str, schema: &'static str, default: &'static str) -> Self {
        Self {
            path,
            schema: Some(schema),
            schema_optional: false,
            required: true,
            capped: true,
            default: Some(default),
        }
    }
}

/// The files, in sb-go's order, with `providers.yml` after
/// `hetzner_vlan.yml` (config spec, decision 10: sb-go doesn't check it).
/// The six Saltbox ships a default for get it when missing (decision
/// 11); `providers.yml`'s schema is missing from a Saltbox checkout
/// without it (master, and develop before 5cd8b0a84).
pub const FILES: [File; 8] = [
    File::saltbox(
        "accounts.yml",
        "accounts.schema.yml",
        "defaults/accounts.yml.default",
    ),
    File::saltbox(
        "adv_settings.yml",
        "adv_settings.schema.yml",
        "defaults/adv_settings.yml.default",
    ),
    File::saltbox(
        "backup_config.yml",
        "backup_config.schema.yml",
        "defaults/backup_config.yml.default",
    ),
    File::saltbox(
        "hetzner_vlan.yml",
        "hetzner_vlan.schema.yml",
        "defaults/hetzner_vlan.yml.default",
    ),
    File {
        schema_optional: true,
        ..File::saltbox(
            "providers.yml",
            "providers.schema.yml",
            "defaults/providers.yml.default",
        )
    },
    File::saltbox(
        "settings.yml",
        "settings.schema.yml",
        "defaults/settings.yml.default",
    ),
    File {
        path: "motd.yml",
        schema: Some("motd.schema.yml"),
        schema_optional: false,
        required: false,
        capped: true,
        default: None,
    },
    File {
        path: INVENTORY,
        schema: None,
        schema_optional: false,
        required: false,
        capped: false,
        default: None,
    },
];

/// The notice under a file whose optional schema is missing.
fn schema_missing(schema: &str) -> String {
    format!("schema/{schema} not found; checked for duplicate keys only")
}

/// What the run needs from its caller.
#[derive(Clone)]
pub struct Settings {
    /// The Saltbox root (`SB_SALTBOX_DIR` or `/srv/git/saltbox`).
    pub root: PathBuf,
    /// `SB_SANDBOX_DIR`'s value, read by the binary: the Sandbox checkout
    /// when set and not empty, else `<server_appdata_path>/sandbox`, as
    /// the inventory says when the file is checked (cli-core's
    /// `sandbox_dir`).
    pub sandbox_var: Option<OsString>,
    /// The zoneinfo places for `timezone` (`validators::Saltbox::zoneinfo_places`).
    pub zoneinfo: Vec<PathBuf>,
    pub http: Http,
    /// Cloudflare's API base (`CLOUDFLARE_BASE_URL` or `cloudflare::BASE_URL`).
    pub cloudflare_url: String,
    /// Docker Hub's login URL (`SB_DOCKERHUB_URL` or `dockerhub::LOGIN_URL`).
    pub dockerhub_url: String,
    /// The Cloudflare retries' backoff (`cloudflare::backoff`).
    pub backoff: fn(u32) -> Duration,
}

/// The URLs as the log has them (`http::loggable_url`, any credentials
/// out); the client is left out (reqwest's lists its proxies, which can
/// carry credentials), as is the backoff.
impl std::fmt::Debug for Settings {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Settings")
            .field("root", &self.root)
            .field("sandbox_var", &self.sandbox_var)
            .field("zoneinfo", &self.zoneinfo)
            .field(
                "cloudflare_url",
                &crate::http::loggable_url(&self.cloudflare_url),
            )
            .field(
                "dockerhub_url",
                &crate::http::loggable_url(&self.dockerhub_url),
            )
            .finish_non_exhaustive()
    }
}

/// Whether [`validate_file`] runs accounts.yml's credential checks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Checks {
    /// As concurrent sibling steps (validate-config, `sb update`).
    Run,
    /// None: no request is made, and a file with credentials set says so
    /// in a notice (`sb edit`).
    Skip,
}

/// The notice [`Checks::Skip`] adds under a file with credentials set.
pub const CHECKS_SKIPPED: &str = "credential checks skipped; sb validate-config runs them";

/// One file, checked ([`check_file`]).
pub struct Checked {
    /// The issues, sorted, the warnings, and the credential checks the
    /// file asks for: empty but for the issues when the file couldn't be
    /// parsed, and empty for a file with no schema and no duplicates.
    pub report: Report,
    /// The parsed tree, for a schema-backed file that parsed: a caller
    /// that needs the values reads the file once.
    pub tree: Option<Tree>,
    /// The info notices its check gives (a schema the host's Saltbox
    /// doesn't have).
    pub notices: Vec<String>,
}

impl Checked {
    /// The file's issue count.
    #[must_use]
    pub fn issue_count(&self) -> usize {
        self.report.issues.len()
    }
}

/// The counts only: the report's requests hold credentials, and the tree
/// values.
impl std::fmt::Debug for Checked {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Checked")
            .field("issues", &self.report.issues.len())
            .field("warnings", &self.report.warnings.len())
            .field("checks", &self.report.requests.len())
            .field("tree", &self.tree.is_some())
            .field("notices", &self.notices.len())
            .finish_non_exhaustive()
    }
}

/// Why a file wasn't checked, worded as validate-config words it.
#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum FileError {
    /// An optional file that isn't there (validate-config's info notice).
    #[error("{0} not found; skipped")]
    Skipped(&'static str),
    /// A required file that isn't there: its path.
    #[error("required config file not found: {0}")]
    Missing(String),
    /// The file couldn't be read (the cap included), or the YAML reader's
    /// deep-stack thread couldn't start.
    #[error("{0}")]
    Read(String),
    /// Its schema couldn't be read or loaded.
    #[error("{0}")]
    Schema(String),
}

/// A file's issues, the error [`validate_file`] fails its step with: one
/// per line, the failure block.
#[derive(Debug, thiserror::Error)]
#[error("{block}")]
pub struct Issues {
    count: usize,
    block: String,
}

impl Issues {
    fn new(issues: &[Issue]) -> Self {
        let lines: Vec<String> = issues.iter().map(ToString::to_string).collect();
        Self {
            count: issues.len(),
            block: lines.join("\n"),
        }
    }

    /// How many issues the file has, for the caller's log.
    #[must_use]
    pub fn count(&self) -> usize {
        self.count
    }
}

/// Validate every file under `runner`, motd.yml migrated first from its
/// older format with its backup in `backups` ([`validate_file_migrating`]):
/// `Exit(1)` when any failed (each failed file and check has shown its
/// block).
///
/// # Errors
///
/// `Exit(1)` when a file or credential check failed, or the run was
/// interrupted or stopped.
pub async fn run(runner: &mut Runner, settings: &Settings, backups: &Path) -> Result<(), Exit> {
    run_recording(runner, settings, backups).await.0
}

/// [`run`], and what it found: each file's outcome and issues and each
/// credential check's, for validate-config's `--json` (spec, Behaviour).
/// A run that stopped has the results of what ran before.
#[must_use = "the run's result says whether validation failed"]
pub async fn run_recording(
    runner: &mut Runner,
    settings: &Settings,
    backups: &Path,
) -> (Result<(), Exit>, Results) {
    let results = RefCell::new(Results::default());
    let labels = Labels::new(
        "Validating Saltbox configuration",
        "Saltbox configuration validated",
    );
    let result = runner
        .step(labels, async |step| {
            let mut failed = false;
            // One root for every file's default copy (`defaults::Root`).
            let root = Root::new(&settings.root);
            let mut precheck: Option<Precheck> = None;
            let first = FILES[0];
            let first_result = step
                .step(file_labels(first), async |step| {
                    let before = Before {
                        results: Some(&results),
                        precheck_slot: Some(&mut precheck),
                        ..Before::default()
                    };
                    validate_file_into(step, settings, &root, first, Checks::Run, backups, before)
                        .await
                })
                .await;
            failed |= first_result.is_err();
            let mut prechecked = match precheck {
                Some(precheck) => precheck.finish(step.token().is_cancelled()).await,
                None => Vec::new(),
            };
            let mut prechecked_iter = prechecked.drain(..);
            for file in &FILES[1..] {
                let before = Before {
                    results: Some(&results),
                    prechecked: prechecked_iter.next().flatten(),
                    ..Before::default()
                };
                let result = step
                    .step(file_labels(*file), async |step| {
                        validate_file_into(
                            step,
                            settings,
                            &root,
                            *file,
                            Checks::Run,
                            backups,
                            before,
                        )
                        .await
                    })
                    .await;
                failed |= result.is_err();
            }
            if failed { Err(Exit(1).into()) } else { Ok(()) }
        })
        .await;
    (result, results.into_inner())
}

/// Read-only pre-check of the static schema-backed files in `FILES[1..]`
/// run on tokio's blocking pool while `accounts.yml`'s credential checks
/// wait on the network, sharing one compiled regex cache across schemas.
/// Skips `motd.yml` (may migrate on disk), `INVENTORY` (uncapped length,
/// emits resolver run-log records and may depend on earlier default copies),
/// and missing files with Saltbox defaults (copied in step order).
struct Precheck {
    cancel: CancellationToken,
    handle: tokio::task::JoinHandle<Vec<Option<Result<Checked, FileError>>>>,
}

impl Precheck {
    fn start(step: &Step, settings: &Settings) -> Self {
        let settings = settings.clone();
        // Child token observes parent cancellation and lets `Drop`/`finish`
        // stop remaining files independently
        // (<https://docs.rs/tokio-util/0.7.20/tokio_util/sync/struct.CancellationToken.html#method.child_token>).
        let cancel = step.token().child_token();
        let worker_cancel = cancel.clone();
        // Carry the caller's active tracing dispatcher onto the blocking
        // worker
        // (<https://docs.rs/tracing/0.1.45/tracing/dispatcher/fn.with_default.html>).
        let dispatch = tracing::dispatcher::get_default(Clone::clone);
        let handle = sb_cli_core::spawn::blocking(move || {
            tracing::dispatcher::with_default(&dispatch, || {
                let _compiled = schema::Compiled::start();
                let _skip_docs = schema::SkipDocs::start();
                let mut results = Vec::with_capacity(FILES.len() - 1);
                for &file in &FILES[1..] {
                    if worker_cancel.is_cancelled() {
                        break;
                    }
                    if file.path == crate::migrate::MOTD.path || file.path == INVENTORY {
                        results.push(None);
                        continue;
                    }
                    let entry = match check_file_quiet(&settings, file, None) {
                        // Missing files with a Saltbox default get copied in
                        // their own step; leave them un-cached so the step
                        // checks the copied file in order.
                        Err(FileError::Missing(_) | FileError::Skipped(_))
                            if file.default.is_some() =>
                        {
                            None
                        }
                        Ok(mut checked) => {
                            // `validate_checked` never reads the tree; drop it
                            // now rather than holding every file's tree at once.
                            checked.tree = None;
                            Some(Ok(checked))
                        }
                        other => Some(other),
                    };
                    results.push(entry);
                }
                results
            })
        });
        Self { cancel, handle }
    }

    async fn finish(mut self, cancelled: bool) -> Vec<Option<Result<Checked, FileError>>> {
        if cancelled {
            self.cancel.cancel();
            self.handle.abort();
        }
        // Always join so background reads never outlive `run_recording`
        // (every pre-checked file is <= 1 MiB). Propagate panics rather
        // than swallowing them.
        match (&mut self.handle).await {
            Ok(results) => results,
            Err(err) if err.is_panic() => std::panic::resume_unwind(err.into_panic()),
            Err(_) => Vec::new(),
        }
    }
}

impl Drop for Precheck {
    fn drop(&mut self) {
        self.cancel.cancel();
        self.handle.abort();
    }
}

/// What a run found (validate-config's `--json`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Results {
    /// Each file checked, in [`FILES`]' order.
    pub files: Vec<FileResult>,
    /// Each credential check accounts.yml asked for or skipped.
    pub checks: Vec<CheckResult>,
}

impl Results {
    /// The files with issues (an edit fixes those), in [`FILES`]' order:
    /// validate-config's `Fix with:` line. A missing or unreadable file,
    /// or one whose credential check alone failed, has none.
    pub fn with_issues(&self) -> impl Iterator<Item = &'static str> + '_ {
        self.files
            .iter()
            .filter(|file| !file.issues.is_empty())
            .map(|file| file.file)
    }
}

/// A file's outcome.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileResult {
    /// The file, as [`FILES`] names it.
    pub file: &'static str,
    pub outcome: Outcome,
    /// Why it was skipped, or the error that stopped its check.
    pub detail: Option<String>,
    pub issues: Vec<Issue>,
    pub warnings: Vec<String>,
    /// The info notices its step showed (a default copied in, a schema
    /// the host's Saltbox doesn't have).
    pub notices: Vec<String>,
}

/// A credential check's outcome.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CheckResult {
    /// `cloudflare` or `dockerhub`.
    pub check: &'static str,
    pub outcome: Outcome,
    /// Why it was skipped, or its step's error.
    pub detail: Option<String>,
}

/// How a file or a check ended; its `--json` word is serde's
/// `lowercase` of the name (<https://serde.rs/container-attrs.html#rename_all>).
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Outcome {
    Validated,
    Skipped,
    Failed,
}

/// validate-config's `--json` document (spec, Behaviour, `--json`; decision
/// 9): schema 1, the files and the checks. Fields are only ever added
/// (scripts read them); serde keeps the fields' order.
#[must_use]
pub fn render_json(results: &Results) -> String {
    #[derive(serde::Serialize)]
    struct Document<'a> {
        schema: u32,
        files: Vec<FileJson<'a>>,
        checks: Vec<CheckJson<'a>>,
    }
    #[derive(serde::Serialize)]
    struct FileJson<'a> {
        file: &'a str,
        outcome: Outcome,
        #[serde(skip_serializing_if = "Option::is_none")]
        reason: Option<&'a str>,
        #[serde(skip_serializing_if = "Option::is_none")]
        error: Option<&'a str>,
        issues: Vec<IssueJson<'a>>,
        #[serde(skip_serializing_if = "<[String]>::is_empty")]
        notices: &'a [String],
    }
    #[derive(serde::Serialize)]
    struct IssueJson<'a> {
        file: &'a str,
        line: Option<usize>,
        column: Option<usize>,
        path: &'a str,
        severity: &'static str,
        message: &'a str,
    }
    #[derive(serde::Serialize)]
    struct CheckJson<'a> {
        check: &'a str,
        outcome: Outcome,
        #[serde(skip_serializing_if = "Option::is_none")]
        reason: Option<&'a str>,
        #[serde(skip_serializing_if = "Option::is_none")]
        message: Option<&'a str>,
    }
    let files = results
        .files
        .iter()
        .map(|file| {
            let detail = file.detail.as_deref();
            let skipped = file.outcome == Outcome::Skipped;
            let errors = file.issues.iter().map(|issue| IssueJson {
                file: &issue.file,
                line: Some(issue.line),
                column: Some(issue.column),
                path: &issue.path,
                severity: "error",
                message: &issue.message,
            });
            let warnings = file.warnings.iter().map(|warning| IssueJson {
                file: file.file,
                line: None,
                column: None,
                path: "",
                severity: "warning",
                message: warning,
            });
            FileJson {
                file: file.file,
                outcome: file.outcome,
                reason: detail.filter(|_| skipped),
                error: detail.filter(|_| !skipped),
                issues: errors.chain(warnings).collect(),
                notices: &file.notices,
            }
        })
        .collect();
    let checks = results
        .checks
        .iter()
        .map(|check| {
            let detail = check.detail.as_deref();
            CheckJson {
                check: check.check,
                outcome: check.outcome,
                reason: detail.filter(|_| check.outcome == Outcome::Skipped),
                message: detail.filter(|_| check.outcome == Outcome::Failed),
            }
        })
        .collect();
    sb_cli_core::json::line(&Document {
        schema: 1,
        files,
        checks,
    })
}

/// A file's step labels, as validate-config shows them: "Validating
/// <file>" → "Validated <file>", failing as "Validation of <file>".
#[must_use]
pub fn file_labels(file: File) -> Labels {
    let shown = shown(file);
    Labels::new(format!("Validating {shown}"), format!("Validated {shown}"))
        .failure(format!("Validation of {shown}"))
}

/// A file as its step names it.
fn shown(file: File) -> String {
    if file.schema.is_some() {
        file.path.to_string()
    } else {
        // The file alone: the whole path doesn't fit term-ui's label
        // column. Issues and notices keep the path. Not sb-go's
        // "(no duplicates)": the step also checks renamed variables.
        file.path
            .rsplit('/')
            .next()
            .unwrap_or(file.path)
            .to_string()
    }
}

/// `file` read and checked as validate-config checks it, with no network
/// request: cli-core's read (capped, or whole for the inventory), its
/// schema loaded strictly, the YAML pre-pass, the parse, duplicate keys,
/// the schema rules and the warnings. The issue count reaches the run log
/// ("config file checked"); a [`FileError`] doesn't, so a caller other
/// than [`validate_file`] (whose step records it) logs it itself.
///
/// # Errors
///
/// [`FileError`]: the file isn't there, or it or its schema can't be read
/// or loaded.
pub fn check_file(settings: &Settings, file: File) -> Result<Checked, FileError> {
    check_file_parsed(settings, file, None)
}

/// A text as [`parse_and_check`] parses it: through the pre-pass and,
/// where the caller's stack holds its tree (`yaml::SHALLOW`), loaded.
pub(crate) struct Parse {
    pub(crate) prepared: Result<yaml::Prepared, Vec<Issue>>,
    /// `parse::load`'s answer; none when the tree is deeper.
    pub(crate) loaded: Option<Result<saphyr::MarkedYamlOwned, Vec<Issue>>>,
}

/// A file's text and its [`Parse`]: motd.yml's migration hands its parse
/// of a file it keeps to the file's check ([`check_file_parsed`]), which
/// reads the file again and uses it when the text is the same.
pub(crate) struct Parsed {
    pub(crate) text: String,
    pub(crate) parse: Parse,
}

/// `file`'s text, read as cli-core reads Saltbox's files (capped at
/// 1 MiB, or whole for the inventory).
fn read_text(settings: &Settings, file: File) -> Result<String, FileError> {
    let path = settings.root.join(file.path);
    let read = if file.capped {
        read_small
    } else {
        read_inventory
    };
    match read(&path) {
        Ok(Some(text)) => Ok(text),
        Ok(None) if file.required => Err(FileError::Missing(escape_controls(
            &path.display().to_string(),
        ))),
        Ok(None) => Err(FileError::Skipped(file.path)),
        Err(err) => Err(FileError::Read(format!(
            "{}: {err}",
            escape_controls(&path.display().to_string())
        ))),
    }
}

/// `file` read and parsed as [`check_file`] reads it, but not checked
/// against its schema, which isn't loaded: motd's read at login (motd
/// spec, decision 17, amended 2026-11-21; sb-go's motd doesn't validate
/// there either). Its issues are what keeps the file from being read:
/// the pre-pass's refusals, a syntax error, a duplicate key, a scalar
/// whose tag doesn't fit its text, each never showing the value of a key
/// named as a credential (`rules::secret_paths` without a schema).
/// validate-config, `sb edit` and `sb update` still check the file.
///
/// # Errors
///
/// [`FileError`]: the file isn't there or can't be read.
pub fn read_file(settings: &Settings, file: File) -> Result<Checked, FileError> {
    let text = read_text(settings, file)?;
    let issues = |issues| Checked {
        report: Report {
            issues,
            ..Report::default()
        },
        tree: None,
        notices: Vec::new(),
    };
    let checked = match parse::prepare(file.path, &text) {
        Err(found) => issues(found),
        Ok(prepared) => {
            let no_schema = schema::Rules::new();
            let built = yaml::with_stack(prepared.depth(), || {
                let root = parse::load(file.path, &prepared)?;
                tree::build(file.path, &root, &rules::secret_paths(&no_schema)).map(Tree::new)
            })
            .map_err(|err| {
                FileError::Read(format!("can't start the YAML reader's thread: {err}"))
            })?;
            match built {
                Ok(tree) => Checked {
                    report: Report::default(),
                    tree: Some(tree),
                    notices: Vec::new(),
                },
                Err(found) => issues(found),
            }
        }
    };
    tracing::info!(
        file = file.path,
        issues = checked.report.issues.len(),
        "config file read without its schema"
    );
    Ok(checked)
}

/// [`check_file`], with `parsed` used instead of a parse of its own when
/// its text is the file's.
fn check_file_parsed(
    settings: &Settings,
    file: File,
    parsed: Option<Parsed>,
) -> Result<Checked, FileError> {
    let checked = check_file_quiet(settings, file, parsed)?;
    log_checked(file, &checked);
    Ok(checked)
}

/// Records `file`'s check summary in the run log in step order.
fn log_checked(file: File, checked: &Checked) {
    tracing::info!(
        file = file.path,
        issues = checked.report.issues.len(),
        warnings = checked.report.warnings.len(),
        checks = checked.report.requests.len(),
        "config file checked"
    );
}

/// [`check_file_parsed`] without emitting the `"config file checked"` log
/// record, so pre-checked files log only when their own step runs.
fn check_file_quiet(
    settings: &Settings,
    file: File,
    parsed: Option<Parsed>,
) -> Result<Checked, FileError> {
    let _skip_docs = schema::SkipDocs::start();
    let text = read_text(settings, file)?;
    let mut notices = Vec::new();
    let rules = match file.schema {
        Some(schema) => {
            let path = settings.root.join("schema").join(schema);
            let shown = escape_controls(&path.display().to_string());
            // Flattened: a read error's text already carries its causes.
            match schema::load(&path, &shown) {
                Ok(rules) => Some(rules),
                // A Saltbox checkout without it (providers.yml): duplicate
                // keys only, with a notice (config spec, decision 10).
                Err(SchemaError::Missing { .. }) if file.schema_optional => {
                    notices.push(schema_missing(schema));
                    None
                }
                Err(SchemaError::Missing { .. }) => {
                    return Err(FileError::Schema(format!("schema file not found: {shown}")));
                }
                Err(err) => return Err(FileError::Schema(err.to_string())),
            }
        }
        None => None,
    };
    let mut checked = match parsed {
        Some(parsed) if parsed.text == text => check_parsed(
            settings,
            file,
            parsed.parse.prepared,
            parsed.parse.loaded,
            rules.as_ref(),
        )?,
        _ => parse_and_check(settings, file, &text, rules.as_ref())?,
    };
    checked.notices = notices;
    Ok(checked)
}

/// `text`, `file`'s, parsed and checked against `rules` (none: duplicate
/// keys only). Its tree is loaded and checked where its depth fits, and
/// handed back as a [`Tree`], which any stack can drop.
pub(crate) fn parse_and_check(
    settings: &Settings,
    file: File,
    text: &str,
    rules: Option<&schema::Rules>,
) -> Result<Checked, FileError> {
    check_parsed(settings, file, parse::prepare(file.path, text), None, rules)
}

/// [`parse_and_check`] from the text's pre-pass, `prepared`, and its
/// load when made already.
fn check_parsed(
    settings: &Settings,
    file: File,
    prepared: Result<yaml::Prepared, Vec<Issue>>,
    loaded: Option<Result<saphyr::MarkedYamlOwned, Vec<Issue>>>,
    rules: Option<&schema::Rules>,
) -> Result<Checked, FileError> {
    let only = |issues: Vec<Issue>| Checked {
        report: Report {
            issues,
            ..Report::default()
        },
        tree: None,
        notices: Vec::new(),
    };
    let prepared = match prepared {
        Ok(prepared) => prepared,
        Err(issues) => return Ok(only(issues)),
    };
    let validators = Saltbox::with_zoneinfo(settings.zoneinfo.clone());
    let checked = yaml::with_stack(prepared.depth(), || {
        // A file with no schema needs the load's verdict, not its tree
        // (the inventory's tree was its peak memory, performance round 5).
        let Some(rules) = rules else {
            match loaded {
                Some(loaded) => drop(loaded?),
                None => parse::check(file.path, &prepared)?,
            }
            return Ok(None);
        };
        let root = match loaded {
            Some(loaded) => loaded?,
            None => parse::load(file.path, &prepared)?,
        };
        let tree = tree::build(file.path, &root, &rules::secret_paths(rules))?;
        let report = rules::validate(file.path, &tree, rules, &validators);
        Ok(Some((report, Tree::new(tree))))
    })
    .map_err(|err| FileError::Read(format!("can't start the YAML reader's thread: {err}")))?;
    Ok(match checked {
        Ok(Some((report, tree))) => Checked {
            report,
            tree: Some(tree),
            notices: Vec::new(),
        },
        // The inventory: its renamed and ignored variables, which the
        // roles' metadata names (the config spec, decision 13).
        Ok(None) if file.path == INVENTORY => {
            let found = crate::roles::outdated::check(
                &settings.root,
                settings.sandbox_var.clone(),
                file.path,
                &prepared,
            );
            Checked {
                report: Report {
                    issues: found.issues,
                    warnings: found.warnings,
                    ..Report::default()
                },
                tree: None,
                notices: Vec::new(),
            }
        }
        Ok(None) => only(Vec::new()),
        Err(issues) => only(issues),
    })
}

/// The inventory's path in [`FILES`], relative to the Saltbox root.
const INVENTORY: &str = "inventories/host_vars/localhost.yml";

/// `file` checked ([`check_file`]) and drawn under `step`, the file's own
/// step (opened with [`file_labels`]), exactly as validate-config draws it:
/// warnings and skipped checks as notices, the credential checks as
/// concurrent sibling steps with [`Checks::Run`], none with
/// [`Checks::Skip`]. Each file's outcome, issues and timing reach the run
/// log through term-ui's step records and `check_file`'s.
///
/// # Errors
///
/// The step's failure: [`Issues`] (its count for the caller's log, read
/// by `downcast_ref` inside the step's body, so it is returned as the
/// outermost error, never wrapped in context), a
/// [`FileError`] but [`FileError::Skipped`] (a notice), or `Exit(1)` after
/// a failed credential check's own block.
pub async fn validate_file(
    step: &mut Step,
    settings: &Settings,
    file: File,
    checks: Checks,
) -> anyhow::Result<()> {
    let root = Root::new(&settings.root);
    validate_checked(step, settings, &root, file, checks, Before::default()).await
}

/// Per-file state threaded into [`validate_checked`]: motd.yml's migration
/// parse and notes, an optional recorder (`--json`), an optional read-only
/// pre-check result, and (for `accounts.yml` in [`run_recording`]) the slot
/// to start pre-checking remaining files while credential checks wait on
/// the network.
#[derive(Default)]
struct Before<'a> {
    parsed: Option<Parsed>,
    notes: Notes,
    results: Option<&'a RefCell<Results>>,
    prechecked: Option<Result<Checked, FileError>>,
    precheck_slot: Option<&'a mut Option<Precheck>>,
}

/// Copies a missing default if needed, then returns either the read-only
/// pre-checked outcome (logging its summary in step order) or a fresh
/// [`check_file_parsed`] run.
fn check_or_prechecked(
    step: &mut Step,
    settings: &Settings,
    root: &Root<'_>,
    file: File,
    notes: &mut Notes,
    parsed: Option<Parsed>,
    prechecked: Option<Result<Checked, FileError>>,
) -> Result<Checked, FileError> {
    let copy_notes = Notes::of_copy(step, root, file);
    let copied = !copy_notes.notices.is_empty() || !copy_notes.warnings.is_empty();
    notes.append(copy_notes);
    match prechecked {
        Some(outcome) if !copied && parsed.is_none() => {
            if let Ok(checked) = &outcome {
                log_checked(file, checked);
            }
            outcome
        }
        _ => check_file_parsed(settings, file, parsed),
    }
}

/// [`validate_file`], its outcome recorded in `before.results` when given, a
/// missing file's default copied in through `root`.
async fn validate_checked(
    step: &mut Step,
    settings: &Settings,
    root: &Root<'_>,
    file: File,
    checks: Checks,
    before: Before<'_>,
) -> anyhow::Result<()> {
    let Before {
        parsed,
        mut notes,
        results,
        prechecked,
        precheck_slot,
    } = before;
    let record = |result: FileResult| {
        if let Some(results) = results {
            results.borrow_mut().files.push(result);
        }
    };
    let ended = |outcome, detail, notes: Notes| FileResult {
        file: file.path,
        outcome,
        detail,
        issues: Vec::new(),
        warnings: notes.warnings,
        notices: notes.notices,
    };
    let checked =
        match check_or_prechecked(step, settings, root, file, &mut notes, parsed, prechecked) {
            Ok(checked) => checked,
            Err(skipped @ FileError::Skipped(_)) => {
                record(ended(Outcome::Skipped, Some(skipped.to_string()), notes));
                step.info(skipped.to_string());
                return Ok(());
            }
            Err(err) => {
                record(ended(Outcome::Failed, Some(err.to_string()), notes));
                return Err(err.into());
            }
        };
    for notice in &checked.notices {
        step.info(notice.as_str());
    }
    notes.notices.extend(checked.notices.iter().cloned());
    let report = &checked.report;
    for warning in &report.warnings {
        step.warn(warning.as_str());
    }
    let (check_results, checks_failed) =
        run_credential_checks(step, settings, report, checks, precheck_slot).await;
    if let Some(results) = results {
        results.borrow_mut().checks.extend(check_results);
    }
    let outcome = if report.issues.is_empty() && !checks_failed {
        Outcome::Validated
    } else {
        Outcome::Failed
    };
    record(FileResult {
        file: file.path,
        outcome,
        detail: None,
        issues: report.issues.clone(),
        warnings: [notes.warnings, report.warnings.clone()].concat(),
        notices: notes.notices,
    });
    if !report.issues.is_empty() {
        return Err(Issues::new(&report.issues).into());
    }
    if checks_failed {
        return Err(Exit(1).into());
    }
    Ok(())
}

/// Records skipped/blocked credential checks, optionally starts overlapping
/// pre-checks while network requests run, and returns the sorted check
/// outcomes plus whether any check failed.
async fn run_credential_checks(
    step: &mut Step,
    settings: &Settings,
    report: &Report,
    checks: Checks,
    precheck_slot: Option<&mut Option<Precheck>>,
) -> (Vec<CheckResult>, bool) {
    let mut check_results = Vec::new();
    for validator in &report.skipped {
        if let Some((id, name)) = credential_check(*validator) {
            let reason = format!("no {name} credentials set; skipped");
            check_results.push(CheckResult {
                check: id,
                outcome: Outcome::Skipped,
                detail: Some(reason.clone()),
            });
            step.info(reason);
        }
    }
    let checks_failed = match checks {
        Checks::Run => {
            for blocked in &report.blocked {
                if let Some((id, name)) = credential_check(blocked.validator) {
                    let reason = format!("{name} check skipped: fix {} first", blocked.reads);
                    check_results.push(CheckResult {
                        check: id,
                        outcome: Outcome::Skipped,
                        detail: Some(reason.clone()),
                    });
                    step.info(reason);
                }
            }
            if let Some(slot) = precheck_slot
                && !report.requests.is_empty()
                && !step.token().is_cancelled()
            {
                *slot = Some(Precheck::start(step, settings));
            }
            let ran = run_checks(step, settings, &report.requests).await;
            let failed = ran.iter().any(|check| check.outcome == Outcome::Failed);
            check_results.extend(ran);
            failed
        }
        Checks::Skip => {
            if !report.requests.is_empty() || !report.blocked.is_empty() {
                step.info(CHECKS_SKIPPED);
            }
            false
        }
    };
    check_results.sort_by_key(|check| CHECK_ORDER.iter().position(|id| *id == check.check));
    (check_results, checks_failed)
}

/// The notices and warnings a file's step showed besides its check's
/// own warnings, for its record.
#[derive(Default)]
struct Notes {
    notices: Vec<String>,
    warnings: Vec<String>,
}

impl Notes {
    /// `other`'s notices and warnings after these.
    fn append(&mut self, other: Self) {
        self.notices.extend(other.notices);
        self.warnings.extend(other.warnings);
    }

    /// What motd.yml's migration shows under the file's step, in the
    /// order shown: the notice naming the backup, a warning when the
    /// folder couldn't be synced after it, or a warning when it failed.
    fn of_migration(outcome: Result<Option<crate::migrate::Migrated>, String>) -> Self {
        let mut notes = Self::default();
        match outcome {
            Ok(Some(migrated)) => {
                notes.notices.push(format!(
                    "Migrated motd.yml to the current format (backup: {})",
                    escape_controls(&migrated.backup.display().to_string())
                ));
                if let Some(err) = migrated.unsynced {
                    notes.warnings.push(format!(
                        "motd.yml migrated, but its folder wasn't synced: {err}"
                    ));
                }
            }
            Ok(None) => {}
            Err(err) => {
                tracing::warn!(error = %err, "motd.yml not migrated");
                notes.warnings.push(format!("motd.yml not migrated: {err}"));
            }
        }
        notes
    }

    /// The default copy's note ([`copy_missing`]), if any.
    fn of_copy(step: &mut Step, root: &Root<'_>, file: File) -> Self {
        let mut notes = Self::default();
        match copy_missing_in(step, root, file) {
            Some(CopyNote::Info(notice)) => notes.notices.push(notice),
            Some(CopyNote::Warning(warning)) => notes.warnings.push(warning),
            None => {}
        }
        notes
    }
}

/// What a default copy showed under its step ([`copy_missing`]), for
/// the caller's record.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CopyNote {
    /// `<file> was missing; copied Saltbox's default`.
    Info(String),
    /// `<file> not copied from Saltbox's default: <cause>`.
    Warning(String),
}

/// `file`'s default copied in under `step` when the file is missing
/// (`defaults::copy_default`; config spec, decisions 10 and 11): the info notice,
/// or a warning when the copy failed, shown and returned. Nothing for a
/// file that is there, has no default entry or no default file (its
/// missing-file issue says enough).
pub fn copy_missing(step: &mut Step, root: &Path, file: File) -> Option<CopyNote> {
    copy_missing_in(step, &Root::new(root), file)
}

/// [`copy_missing`] through a root already opened for the run's files.
fn copy_missing_in(step: &mut Step, root: &Root<'_>, file: File) -> Option<CopyNote> {
    use crate::defaults::{CopyOutcome, copy_default_in};
    match copy_default_in(root, file) {
        CopyOutcome::Copied => {
            let notice = format!("{} was missing; copied Saltbox's default", file.path);
            step.info(notice.as_str());
            Some(CopyNote::Info(notice))
        }
        CopyOutcome::Failed(why) => {
            let warning = format!(
                "{} not copied from Saltbox's default: {}",
                file.path,
                escape_controls(&why)
            );
            step.warn(warning.as_str());
            Some(CopyNote::Warning(warning))
        }
        CopyOutcome::NotNeeded | CopyOutcome::NoDefault => None,
    }
}

/// [`validate_file`], with motd.yml first migrated from its older format
/// when it is in it and both its checks pass (`migrate::motd`), the
/// original copied into `backups`: validate-config's and `sb update`'s
/// way (motd spec, decision 4). A migration shows one notice under the
/// file's step, and a warning too when the folder couldn't be synced
/// after it; a failed write a warning, the file then checked as it is.
/// The record gets the same notice and warnings.
///
/// # Errors
///
/// As [`validate_file`].
pub async fn validate_file_migrating(
    step: &mut Step,
    settings: &Settings,
    file: File,
    checks: Checks,
    backups: &Path,
) -> anyhow::Result<()> {
    let root = Root::new(&settings.root);
    validate_file_into(
        step,
        settings,
        &root,
        file,
        checks,
        backups,
        Before::default(),
    )
    .await
}

/// [`validate_file_migrating`], its outcome recorded in `before.results`
/// when given.
async fn validate_file_into(
    step: &mut Step,
    settings: &Settings,
    root: &Root<'_>,
    file: File,
    checks: Checks,
    backups: &Path,
    mut before: Before<'_>,
) -> anyhow::Result<()> {
    if file.path == crate::migrate::MOTD.path {
        // The same notes on the screen and in the record (`--json`).
        let outcome = crate::migrate::motd(settings, backups, &mut before.parsed);
        before.notes = Notes::of_migration(outcome);
        for notice in &before.notes.notices {
            step.info(notice.as_str());
        }
        for warning in &before.notes.warnings {
            step.warn(warning.as_str());
        }
    }
    validate_checked(step, settings, root, file, checks, before).await
}

/// A check under `step`, ended early when the step is cancelled (Ctrl-C,
/// the command's request), as term-ui asks of a body
/// (<https://docs.rs/tokio-util/0.7.20/tokio_util/sync/struct.CancellationToken.html#method.run_until_cancelled>).
async fn stoppable(
    step: &Step,
    check: impl Future<Output = Result<(), String>>,
) -> anyhow::Result<()> {
    match step.token().run_until_cancelled(check).await {
        Some(result) => result.map_err(anyhow::Error::msg),
        None => anyhow::bail!("stopped before the service answered"),
    }
}

/// The credential check a validator stands for: its `--json` name and
/// the service as notices name it.
fn credential_check(validator: Validator) -> Option<(&'static str, &'static str)> {
    match validator {
        Validator::ValidateCloudflareConfig => Some(("cloudflare", "Cloudflare")),
        Validator::ValidateDockerhubConfig => Some(("dockerhub", "Docker Hub")),
        _ => None,
    }
}

/// The `--json` order of the checks: Cloudflare, then Docker Hub, skipped
/// or run.
const CHECK_ORDER: [&str; 2] = ["cloudflare", "dockerhub"];

/// The credential checks `requests` asks for, as concurrent steps under
/// `step` that all run to their end (decision 3): each one's outcome, with
/// its step's error when it failed (`GroupAll::join` gives each result in
/// spawn order, its error shown by its step: each body records its own
/// text here too).
async fn run_checks(
    step: &mut Step,
    settings: &Settings,
    requests: &[Request],
) -> Vec<CheckResult> {
    if requests.is_empty() {
        return Vec::new();
    }
    let errors: Arc<Mutex<Vec<Option<String>>>> = Arc::new(Mutex::new(vec![None; requests.len()]));
    let mut names = Vec::with_capacity(requests.len());
    let mut group = step.group_all::<()>();
    for (index, request) in requests.iter().enumerate() {
        let errors = Arc::clone(&errors);
        let noted = move |result: anyhow::Result<()>| {
            if let (Err(err), Ok(mut errors)) = (&result, errors.lock()) {
                errors[index] = Some(format!("{err:#}"));
            }
            result
        };
        let http = settings.http.clone();
        // The login the rules accepted, carried by the request: nothing to
        // parse again, so no ready section can go unchecked.
        match request.login.clone() {
            Login::Cloudflare {
                credentials,
                domain,
            } => {
                let (base_url, backoff) = (settings.cloudflare_url.clone(), settings.backoff);
                let labels = Labels::new(
                    "Validating Cloudflare API credentials",
                    "Cloudflare API credentials validated",
                )
                .failure("Cloudflare API credentials validation");
                names.push("cloudflare");
                group.spawn(labels, move |step| async move {
                    let check = Check {
                        http: &http,
                        base_url: &base_url,
                        backoff: &backoff,
                    };
                    noted(stoppable(&step, cloudflare::check(&check, &credentials, &domain)).await)
                });
            }
            Login::Dockerhub(login) => {
                let url = settings.dockerhub_url.clone();
                let labels = Labels::new(
                    "Validating Docker Hub credentials",
                    "Docker Hub credentials validated",
                )
                .failure("Docker Hub credentials validation");
                names.push("dockerhub");
                group.spawn(labels, move |step| async move {
                    noted(stoppable(&step, dockerhub::login(&http, &url, &login)).await)
                });
            }
        }
    }
    let joined = group.join().await;
    let errors = errors.lock().map_or_default(|errors| errors.clone());
    joined
        .iter()
        .zip(names)
        .enumerate()
        .map(|(index, (result, check))| CheckResult {
            check,
            outcome: if result.is_ok() {
                Outcome::Validated
            } else {
                Outcome::Failed
            },
            detail: result.as_ref().err().map(|exit| {
                errors
                    .get(index)
                    .cloned()
                    .flatten()
                    .unwrap_or_else(|| format!("ended with {}", exit.0))
            }),
        })
        .collect()
}

#[cfg(test)]
mod tests;
