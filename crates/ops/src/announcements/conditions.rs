//! An entry's `conditions` (the announcement-conditions spec, "The
//! `conditions` key" and "Deciding an entry"): the type and its decoder
//! from the file's nodes. A malformed `conditions` isn't a file-level
//! issue: the entry keeps the first problem found, and the gate hides it
//! (decision D3), so the rest of the file still loads.

use std::fmt;
use std::io;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use saphyr::{MarkedYamlOwned, ScalarStyle, YamlDataOwned};
use sb_config::scalar::{Value, resolve};

use super::codes;
use super::{get, kind, null, untagged};
use crate::Checkout;

mod walk;
pub use walk::{Context, MAX_ENTRIES, MAX_RUN_ENTRIES};

/// Nesting limit: a condition in `conditions` is at depth 1, and each
/// `any`, `all` or `not` adds one.
pub const MAX_DEPTH: usize = 4;

/// Conditions per entry, `any`, `all` and `not` counted with their
/// members.
pub const MAX_CONDITIONS: usize = 32;

/// The `conditions` contract versions sb reads (decision D21).
const SUPPORTED_SCHEMAS: [i128; 1] = [1];

/// The kinds, in the spec's order, for the unknown-kind message.
const KINDS: &str = "folder, file, folder_match, file_match, role, variable, any, all and not";

/// What an entry's `conditions` came to when the file was read.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum Conditions {
    /// No `conditions` key, or a null one.
    #[default]
    None,
    /// Every one must hold; an empty list holds.
    Valid(Vec<Condition>),
    /// The first problem found: the entry is hidden (D3).
    Invalid(Problem),
    /// The file names a contract version sb doesn't support: the
    /// conditions are unknown, so the entry is shown (D22).
    Unknown(String),
}

/// One condition (the spec's "Kinds").
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Condition {
    Folder(PathSpec),
    File(PathSpec),
    FolderMatch(Pattern),
    FileMatch(Pattern),
    Role(RoleName),
    Variable(VariableName),
    Any(Vec<Condition>),
    All(Vec<Condition>),
    Not(Box<Condition>),
}

/// A path or a pattern: where it starts, then its components, each a
/// name for a path and a `regex` pattern for a pattern (compiled when the
/// pattern is evaluated). Only the decoder builds one, so no component is
/// empty, `.`, `..` or holds a placeholder.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PathSpec {
    base: Base,
    components: Vec<String>,
}

/// A role's name: a lower-case ASCII letter, then lower-case letters,
/// digits and `_`, as schema 1 names roles (sb-config's `is_role_name`).
/// Only the decoder builds one.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RoleName(String);

/// A variable's name, as `localhost.yml` writes the key: an ASCII letter
/// or `_`, then ASCII letters, digits, `_` and `-`, at most 255 bytes
/// (the spec's D37). Only the decoder builds one.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VariableName(String);

/// The longest variable name, as a path component's.
const MAX_VARIABLE: usize = 255;

impl PathSpec {
    /// Where the path starts in this run, for an entry of `env`'s
    /// checkout: `/`, `{appdata}`'s value, or each configured instance's
    /// location for `{role:…}`; `None` for a start sb can't tell.
    fn starts(&self, env: &Env<'_>) -> walk::Starts {
        match &self.base {
            Base::Root => Rc::from([Some(PathBuf::from("/"))]),
            Base::Appdata => Rc::from([env.context.appdata().map(PathBuf::from)]),
            Base::Role(name) => env.context.role(env.repo, &name.0),
        }
    }
}

/// Kleene's `any` over `starts` (the spec's "`{role:…}`": one path per
/// instance, holding if any of them does): `check` on each known start,
/// the first that holds deciding; else unknown when a start is unknown
/// or a check is; else fails. With the verdict, the path that gave it:
/// the holding one, the first unknown one's, or the first failing one's.
fn any_start(
    starts: &[Option<PathBuf>],
    mut check: impl FnMut(&Path) -> (Verdict, Option<PathBuf>),
) -> (Verdict, Option<PathBuf>) {
    let mut unknown = None;
    let mut failed = None;
    for start in starts {
        let Some(start) = start else {
            unknown.get_or_insert(None);
            continue;
        };
        match check(start) {
            (Verdict::Holds, path) => return (Verdict::Holds, path),
            (Verdict::Unknown, path) => {
                unknown.get_or_insert(path);
            }
            (Verdict::Fails, path) => {
                failed.get_or_insert(path);
            }
        }
    }
    match (unknown, failed) {
        (Some(path), _) => (Verdict::Unknown, path),
        (None, path) => (Verdict::Fails, path.flatten()),
    }
}

/// A pattern: its path, and for each component whether it is matched by
/// a regex (the spec's "Paths and patterns") or joined as it is. Only the
/// decoder builds one ([`compile`]), having checked that each regex
/// compiles; the walk compiles a component again only when it reaches
/// it, so a file's patterns don't all stay compiled for the run.
#[derive(Clone, Debug)]
pub struct Pattern {
    spec: PathSpec,
    regex: Vec<bool>,
}

/// Two patterns are equal when written alike: a regex compiles to the
/// same one from the same text.
impl PartialEq for Pattern {
    fn eq(&self, other: &Self) -> bool {
        self.spec == other.spec
    }
}

impl Eq for Pattern {}

impl fmt::Display for Pattern {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.spec.fmt(f)
    }
}

impl Pattern {
    /// Whether no component has a metacharacter, so a `folder` or `file`
    /// says the same (`check`'s hint).
    pub(crate) fn is_literal(&self) -> bool {
        !self.regex.contains(&true)
    }
}

/// How deep a component's groups and classes may nest. Below regex's own
/// limit (250), so a component that parses alone also compiles inside
/// `^(?:…)$`, and the reason it doesn't is always regex-syntax's one line.
const NEST_LIMIT: u32 = 200;

/// The most a component's regex may compile to (the spec's "Limits"):
/// enough for any name pattern (`[a-z0-9._-]{1,255}` is well under it),
/// and small enough that a file of patterns can't exhaust memory.
const REGEX_SIZE: usize = 64 * 1024;

/// The longest component and the longest path or pattern (Linux's
/// `NAME_MAX` and `PATH_MAX`): nothing longer can exist, so a longer one
/// is a mistake (the spec's "Limits").
const MAX_NAME: usize = 255;
const MAX_PATH: usize = 4096;

/// `component` parsed alone, with Unicode off, so a name is matched as
/// its bytes (else the problem's code and the reason, on one line), `.`
/// matching any byte but `\n`
/// (<https://docs.rs/regex/1.13.1/regex/bytes/index.html>). Past
/// [`NEST_LIMIT`] is its own problem: regex-syntax's
/// `ErrorKind::NestLimitExceeded`
/// (<https://docs.rs/regex-syntax/0.8.11/regex_syntax/ast/enum.ErrorKind.html#variant.NestLimitExceeded>).
fn parse(component: &str) -> Result<regex_syntax::hir::Hir, (&'static str, String)> {
    regex_syntax::ParserBuilder::new()
        .unicode(false)
        .utf8(false)
        .nest_limit(NEST_LIMIT)
        .build()
        .parse(component)
        .map_err(|err| match err {
            regex_syntax::Error::Parse(err) => {
                let code = if matches!(
                    err.kind(),
                    regex_syntax::ast::ErrorKind::NestLimitExceeded(_)
                ) {
                    codes::REGEX_TOO_DEEP
                } else {
                    codes::REGEX_INVALID
                };
                (code, err.kind().to_string())
            }
            regex_syntax::Error::Translate(err) => (codes::REGEX_INVALID, err.kind().to_string()),
            other => (codes::REGEX_INVALID, other.to_string()),
        })
}

/// `hir` compiled as it is matched, anchored at both ends, within
/// [`REGEX_SIZE`]. The anchors are added to the parsed component, not to
/// its text, so nothing inside it can undo them (`a)|(?:.*` doesn't
/// parse) or swallow them (`(?x)a#c`'s comment would, in text). The
/// parsed form's text is a regex that parses back to the same thing
/// (<https://docs.rs/regex-syntax/0.8.11/regex_syntax/hir/struct.Hir.html#impl-Display-for-Hir>).
fn build(hir: regex_syntax::hir::Hir) -> Result<regex::bytes::Regex, regex::Error> {
    use regex_syntax::hir::{Hir, Look};
    let anchored = Hir::concat(vec![Hir::look(Look::Start), hir, Hir::look(Look::End)]);
    regex::bytes::RegexBuilder::new(&anchored.to_string())
        .unicode(false)
        .size_limit(REGEX_SIZE)
        .build()
}

/// `spec`'s components checked, for the condition at `path`.
///
/// Each component is [`parse`]d alone first. One that
/// parses to a literal equal to its own text has no metacharacters there
/// (`sonarr-4k`: regex-syntax's `is_meta_character` also counts `-`, `#`,
/// `&` and `~`, which mean nothing outside a class) and is joined as it
/// is. An escape is never joined as what it stands for (`\.\.` would be
/// `..`). Any other must [`build`]; the regex is dropped here. The reason
/// a component doesn't compile is on one line, as sb-config words regex
/// errors: the syntax error's kind, or the size limit. Why not
/// sb-config's helper: it compiles `regex::Regex` with Unicode on.
pub(super) fn compile(spec: PathSpec, path: &str) -> Result<Pattern, Problem> {
    let regex = spec
        .components
        .iter()
        .map(|component| {
            let fault = |(code, reason): (&'static str, String)| {
                problem(
                    path,
                    code,
                    format!("`{spec}` component `{component}` doesn't compile: {reason}"),
                )
            };
            let hir = parse(component).map_err(fault)?;
            if let regex_syntax::hir::HirKind::Literal(literal) = hir.kind()
                && *literal.0 == *component.as_bytes()
            {
                return Ok(false);
            }
            build(hir).map(|_| true).map_err(|err| {
                fault(match err {
                    regex::Error::CompiledTooBig(limit) => (
                        codes::REGEX_TOO_BIG,
                        format!("it compiles to more than the {limit}-byte limit"),
                    ),
                    other => (codes::REGEX_INVALID, other.to_string()),
                })
            })
        })
        .collect::<Result<_, _>>()?;
    Ok(Pattern { spec, regex })
}

/// As written: `{appdata}/a`, `{role:x}`, `/srv/a`.
impl fmt::Display for PathSpec {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.base {
            Base::Root if self.components.is_empty() => return f.write_str("/"),
            Base::Root => {}
            Base::Appdata => f.write_str("{appdata}")?,
            Base::Role(name) => write!(f, "{{role:{}}}", name.0)?,
        }
        for component in &self.components {
            write!(f, "/{component}")?;
        }
        Ok(())
    }
}

/// Whether `path` is a directory (`directory`) or something else, links
/// followed (`std::fs::metadata`,
/// <https://doc.rust-lang.org/std/fs/fn.metadata.html>; the spec's
/// "Paths"): missing or the wrong kind fails; any other error (permission
/// denied, a path under a file, a link loop, a name too long) is unknown,
/// as sb-go's `shouldShowAnnouncement` treats a path it can't check.
/// Why not
/// `Path::is_dir` or `Path::try_exists`: they fold those errors into an
/// answer.
fn kind_at(path: &std::path::Path, directory: bool) -> Verdict {
    match std::fs::metadata(path) {
        Ok(meta) if meta.is_dir() == directory => Verdict::Holds,
        Ok(_) => Verdict::Fails,
        Err(err) if err.kind() == io::ErrorKind::NotFound => Verdict::Fails,
        Err(_) => Verdict::Unknown,
    }
}

/// A path's first component.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Base {
    /// `/`.
    Root,
    /// `{appdata}`: `server_appdata_path`.
    Appdata,
    /// `{role:<name>}`: each configured instance's `_paths_location`.
    Role(RoleName),
}

/// Why a `conditions` is invalid: where (`conditions[0].any[1]`), the
/// rule's code (`check` prints it; [`codes`]) and what.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Problem {
    pub path: String,
    pub code: &'static str,
    pub message: String,
}

/// Why a file's `schema:` isn't a version sb supports: the file's own
/// problem, whatever its entries (the maintainer, 2026-12-10), with its
/// code ([`codes`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Unsupported {
    pub code: &'static str,
    pub reason: String,
}

/// The file's top-level `schema:` (D21): `None` when sb supports it,
/// which a missing or null key is (version 1), else why the file's
/// conditions are unknown.
pub(super) fn unsupported_schema(root: &MarkedYamlOwned) -> Option<Unsupported> {
    let node = get(root, "schema").filter(|n| !null(n))?;
    let (code, reason) = match &untagged(node).data {
        YamlDataOwned::Representation(text, style, tag) => {
            match resolve(text, *style, tag.as_ref()) {
                Ok(Value::Int(version)) if SUPPORTED_SCHEMAS.contains(&version) => return None,
                Ok(Value::Int(_)) => (
                    codes::SCHEMA_UNSUPPORTED,
                    format!("the file's `schema: {text}` isn't a version sb supports"),
                ),
                _ => (
                    codes::SCHEMA_NOT_A_NUMBER,
                    format!("the file's `schema:` '{text}' isn't a version number"),
                ),
            }
        }
        _ => (
            codes::SCHEMA_NOT_A_NUMBER,
            format!(
                "the file's `schema:` is {}, not a version number",
                kind(node)
            ),
        ),
    };
    Some(Unsupported { code, reason })
}

/// An entry's `conditions` node, decoded.
pub(super) fn decode(node: Option<&MarkedYamlOwned>) -> Conditions {
    let path = "conditions";
    let Some(node) = node.filter(|n| !null(n)) else {
        return Conditions::None;
    };
    // Counted before any is decoded, so an entry past the limit compiles
    // none of its patterns.
    let count = tally(node, 0);
    if count > MAX_CONDITIONS {
        return Conditions::Invalid(problem(
            path,
            codes::TOO_MANY,
            format!("has {count} conditions; at most {MAX_CONDITIONS}"),
        ));
    }
    match list(node, path, 0) {
        Ok(list) => Conditions::Valid(list),
        Err(problem) => Conditions::Invalid(problem),
    }
}

/// The conditions in the list `node` whose members are at `depth + 1`,
/// each `any`, `all` and `not` counted with its members, read from the
/// YAML as [`list`] would decode it. A node that isn't a condition counts
/// as one (decoding refuses it), and nothing is walked past
/// [`MAX_DEPTH`].
fn tally(node: &MarkedYamlOwned, depth: usize) -> usize {
    let YamlDataOwned::Sequence(items) = &untagged(node).data else {
        return 0;
    };
    items.iter().map(|item| tally_one(item, depth + 1)).sum()
}

/// One condition at `depth` and every one inside it, as [`tally`] counts.
fn tally_one(node: &MarkedYamlOwned, depth: usize) -> usize {
    if depth >= MAX_DEPTH {
        return 1;
    }
    let YamlDataOwned::Mapping(map) = &untagged(node).data else {
        return 1;
    };
    let inside = match map.iter().next() {
        Some((key, value)) if map.len() == 1 && !null(value) => match key_text(key).as_str() {
            "any" | "all" => tally(value, depth),
            "not" => tally_one(value, depth + 1),
            _ => 0,
        },
        _ => 0,
    };
    1 + inside
}

/// What a condition, and an entry, comes to (the spec's "Deciding an
/// entry").
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Verdict {
    Holds,
    Fails,
    /// sb can't tell: the entry is shown.
    Unknown,
}

/// `not`: holds and fails swap; unknown stays.
impl std::ops::Not for Verdict {
    type Output = Self;

    fn not(self) -> Self {
        match self {
            Self::Holds => Self::Fails,
            Self::Fails => Self::Holds,
            Self::Unknown => Self::Unknown,
        }
    }
}

/// The word the run log gives it.
impl fmt::Display for Verdict {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Holds => "holds",
            Self::Fails => "fails",
            Self::Unknown => "unknown",
        })
    }
}

/// An entry's verdict and the condition that gave it.
#[derive(Debug)]
pub(crate) struct Decision<'a> {
    pub(crate) verdict: Verdict,
    /// None for an empty list, which holds.
    pub(crate) deciding: Option<Deciding<'a>>,
}

/// The leaf condition a verdict came from: its own answer, which a `not`
/// above it turns around, and the path it checked.
#[derive(Debug)]
pub(crate) struct Deciding<'a> {
    pub(crate) condition: &'a Condition,
    pub(crate) verdict: Verdict,
    pub(crate) path: Option<PathBuf>,
}

/// An entry's `conditions`, every one of which must hold: Kleene's `all`
/// (the spec's "Deciding an entry").
#[must_use]
pub(crate) fn decide<'a>(list: &'a [Condition], context: &Context, repo: Checkout) -> Decision<'a> {
    decide_capped(list, context, repo, MAX_ENTRIES)
}

/// [`decide`], each pattern reading at most `entries` directory entries.
fn decide_capped<'a>(
    list: &'a [Condition],
    context: &Context,
    repo: Checkout,
    entries: usize,
) -> Decision<'a> {
    combine(
        list,
        Verdict::Fails,
        &Env {
            context,
            repo,
            entries,
        },
    )
}

/// What a condition is decided with: the run's context, and the entries
/// each pattern may read.
struct Env<'c> {
    context: &'c Context,
    /// The checkout whose file the entry is in, whose roles it names.
    repo: Checkout,
    entries: usize,
}

/// `any` (`decisive` holds) or `all` (`decisive` fails) over `list` in
/// three-valued logic: the first member that answers `decisive` decides,
/// and the rest aren't checked; else the first unknown one; else the
/// first member, all of whose verdicts are the other answer.
fn combine<'a>(list: &'a [Condition], decisive: Verdict, env: &Env<'_>) -> Decision<'a> {
    let mut unknown = None;
    let mut first = None;
    for condition in list {
        let (verdict, deciding) = condition.decide(env);
        if verdict == decisive {
            return Decision {
                verdict,
                deciding: Some(deciding),
            };
        }
        if verdict == Verdict::Unknown {
            unknown.get_or_insert(deciding);
        } else {
            first.get_or_insert(deciding);
        }
    }
    match unknown {
        Some(deciding) => Decision {
            verdict: Verdict::Unknown,
            deciding: Some(deciding),
        },
        None => Decision {
            verdict: !decisive,
            deciding: first,
        },
    }
}

/// `check`'s hints for an entry's `list`: each pattern with no
/// metacharacters, at its path, pointing at the kind that says the same.
pub(crate) fn hints(list: &[Condition]) -> Vec<String> {
    fn visit(condition: &Condition, path: &str, found: &mut Vec<String>) {
        match condition {
            Condition::FolderMatch(pattern) | Condition::FileMatch(pattern)
                if pattern.is_literal() =>
            {
                let plain = if matches!(condition, Condition::FolderMatch(_)) {
                    "folder"
                } else {
                    "file"
                };
                found.push(format!(
                    "{path}.{}: `{pattern}` has no metacharacters; use `{plain}`",
                    condition.kind()
                ));
            }
            Condition::Any(list) | Condition::All(list) => {
                for (index, member) in list.iter().enumerate() {
                    visit(
                        member,
                        &format!("{path}.{}[{index}]", condition.kind()),
                        found,
                    );
                }
            }
            Condition::Not(inner) => visit(inner, &format!("{path}.not"), found),
            _ => {}
        }
    }
    let mut found = Vec::new();
    for (index, condition) in list.iter().enumerate() {
        visit(condition, &format!("conditions[{index}]"), &mut found);
    }
    found
}

/// The roles `list` names, by a `role` or a `{role:…}` path, each with
/// the condition's path within the entry and its key (for example
/// `conditions[0].any[1].role`), in the file's order: what `check`'s role
/// rule reads metadata for.
pub(crate) fn named_roles(list: &[Condition]) -> Vec<(String, &str)> {
    fn visit<'a>(condition: &'a Condition, path: &str, found: &mut Vec<(String, &'a str)>) {
        let at = || format!("{path}.{}", condition.kind());
        match condition {
            Condition::Role(name) => found.push((at(), &name.0)),
            Condition::Folder(spec) | Condition::File(spec) => {
                if let Base::Role(name) = &spec.base {
                    found.push((at(), &name.0));
                }
            }
            Condition::FolderMatch(pattern) | Condition::FileMatch(pattern) => {
                if let Base::Role(name) = &pattern.spec.base {
                    found.push((at(), &name.0));
                }
            }
            Condition::Any(list) | Condition::All(list) => {
                for (index, member) in list.iter().enumerate() {
                    visit(member, &format!("{}[{index}]", at()), found);
                }
            }
            Condition::Not(inner) => visit(inner, &at(), found),
            // A variable names no role: a key no role knows isn't
            // reported (D37).
            Condition::Variable(_) => {}
        }
    }
    let mut found = Vec::new();
    for (index, condition) in list.iter().enumerate() {
        visit(condition, &format!("conditions[{index}]"), &mut found);
    }
    found
}

impl Condition {
    /// The kind's key, as written in the file.
    #[must_use]
    pub(crate) fn kind(&self) -> &'static str {
        match self {
            Self::Folder(_) => "folder",
            Self::File(_) => "file",
            Self::FolderMatch(_) => "folder_match",
            Self::FileMatch(_) => "file_match",
            Self::Role(_) => "role",
            Self::Variable(_) => "variable",
            Self::Any(_) => "any",
            Self::All(_) => "all",
            Self::Not(_) => "not",
        }
    }

    /// The value as written: a path or pattern, or a role's name; empty
    /// for `any`, `all` and `not`.
    #[must_use]
    pub(crate) fn value(&self) -> String {
        match self {
            Self::Folder(path) | Self::File(path) => path.to_string(),
            Self::FolderMatch(pattern) | Self::FileMatch(pattern) => pattern.to_string(),
            Self::Role(RoleName(name)) | Self::Variable(VariableName(name)) => name.clone(),
            Self::Any(_) | Self::All(_) | Self::Not(_) => String::new(),
        }
    }

    /// This condition's verdict and the leaf that gave it.
    ///
    /// A path from `{role:…}` and a `role` are decided for each configured
    /// instance, holding if any does. A start sb can't tell (`{appdata}`
    /// or an instance the resolver answers unknown) is unknown, so an
    /// entry that uses it is shown unless another instance decides it
    /// (the spec's rule for what sb can't tell).
    fn decide(&self, env: &Env<'_>) -> (Verdict, Deciding<'_>) {
        let leaf = |verdict, path| {
            (
                verdict,
                Deciding {
                    condition: self,
                    verdict,
                    path,
                },
            )
        };
        match self {
            Self::Folder(spec) | Self::File(spec) => {
                let directory = matches!(self, Self::Folder(_));
                let (verdict, path) = any_start(&spec.starts(env), |start| {
                    let mut path = start.to_path_buf();
                    path.extend(&spec.components);
                    (kind_at(&path, directory), Some(path))
                });
                leaf(verdict, path)
            }
            Self::FolderMatch(pattern) | Self::FileMatch(pattern) => {
                // One budget for the condition, across its instances.
                let mut budget = env.entries.min(env.context.remaining());
                let (verdict, path) = any_start(&pattern.spec.starts(env), |start| {
                    let mut walk = walk::Walk::new(
                        &pattern.spec.components,
                        &pattern.regex,
                        matches!(self, Self::FolderMatch(_)),
                        budget,
                    );
                    let found = walk.run(start.to_path_buf());
                    env.context.spend(budget - walk.budget());
                    budget = walk.budget();
                    found
                });
                leaf(verdict, path)
            }
            Self::Role(name) => {
                let (verdict, path) = any_start(&env.context.role(env.repo, &name.0), |start| {
                    (kind_at(start, true), Some(start.to_path_buf()))
                });
                leaf(verdict, path)
            }
            // No path: the key's value is never shown or logged.
            Self::Variable(name) => leaf(env.context.variable(&name.0), None),
            Self::Any(list) | Self::All(list) => {
                let decisive = if matches!(self, Self::Any(_)) {
                    Verdict::Holds
                } else {
                    Verdict::Fails
                };
                let decision = combine(list, decisive, env);
                match decision.deciding {
                    Some(deciding) => (decision.verdict, deciding),
                    None => leaf(decision.verdict, None),
                }
            }
            Self::Not(inner) => {
                let (verdict, deciding) = inner.decide(env);
                (!verdict, deciding)
            }
        }
    }
}

fn problem(path: &str, code: &'static str, message: impl Into<String>) -> Problem {
    Problem {
        path: path.to_string(),
        code,
        message: message.into(),
    }
}

/// A list of conditions at `path`, whose members are at `depth + 1`.
fn list(node: &MarkedYamlOwned, path: &str, depth: usize) -> Result<Vec<Condition>, Problem> {
    let YamlDataOwned::Sequence(items) = &untagged(node).data else {
        return Err(problem(
            path,
            codes::NOT_A_LIST,
            format!("must be a list, not {}", kind(node)),
        ));
    };
    items
        .iter()
        .enumerate()
        .map(|(index, item)| condition(item, &format!("{path}[{index}]"), depth + 1))
        .collect()
}

/// One condition at `path` and `depth`: a mapping with exactly one kind.
fn condition(node: &MarkedYamlOwned, path: &str, depth: usize) -> Result<Condition, Problem> {
    if depth > MAX_DEPTH {
        return Err(problem(
            path,
            codes::TOO_DEEP,
            format!("nested deeper than {MAX_DEPTH}"),
        ));
    }
    let YamlDataOwned::Mapping(map) = &untagged(node).data else {
        return Err(problem(
            path,
            codes::NOT_A_MAPPING,
            format!("must be a mapping with one kind, not {}", kind(node)),
        ));
    };
    let keys: Vec<String> = map.keys().map(key_text).collect();
    let [key] = keys.as_slice() else {
        let message = if keys.is_empty() {
            "has no kind; a condition has exactly one".to_string()
        } else {
            format!(
                "has {} kinds ({}); a condition has exactly one",
                keys.len(),
                keys.join(", ")
            )
        };
        return Err(problem(path, codes::KIND_COUNT, message));
    };
    let value = map.values().next();
    let here = format!("{path}.{key}");
    match key.as_str() {
        "folder" => Ok(Condition::Folder(path_spec(value, &here)?)),
        "file" => Ok(Condition::File(path_spec(value, &here)?)),
        "folder_match" => Ok(Condition::FolderMatch(compile(
            path_spec(value, &here)?,
            &here,
        )?)),
        "file_match" => Ok(Condition::FileMatch(compile(
            path_spec(value, &here)?,
            &here,
        )?)),
        "role" => Ok(Condition::Role(role_name(string(value, &here)?, &here)?)),
        "variable" => Ok(Condition::Variable(variable_name(
            string(value, &here)?,
            &here,
        )?)),
        "any" | "all" => {
            let members = match value.filter(|n| !null(n)) {
                Some(node) => list(node, &here, depth)?,
                None => Vec::new(),
            };
            if members.is_empty() {
                return Err(problem(&here, codes::EMPTY, "is empty"));
            }
            Ok(if key == "any" {
                Condition::Any(members)
            } else {
                Condition::All(members)
            })
        }
        "not" => {
            let inner = value
                .filter(|n| !null(n))
                .ok_or_else(|| problem(&here, codes::EMPTY, "is empty"))?;
            Ok(Condition::Not(Box::new(condition(
                inner,
                &here,
                depth + 1,
            )?)))
        }
        other => Err(problem(
            path,
            codes::UNKNOWN_KIND,
            format!("unknown kind `{other}`; the kinds are {KINDS}"),
        )),
    }
}

/// A mapping key's text (a collection as a key reads as its kind).
fn key_text(node: &MarkedYamlOwned) -> String {
    match &untagged(node).data {
        YamlDataOwned::Representation(text, ..) => text.clone(),
        _ => kind(node).to_string(),
    }
}

/// A string value: a quoted or tagged scalar that resolves to a string,
/// or a plain one Ansible's YAML 1.1 loader reads as a string (sb-config's
/// port of `PyYAML`'s implicit resolvers): not a bool (`yes`, `off`), a
/// number (`0755`, `1_000`, `1:30`, `1.5`), null or a timestamp (the
/// maintainer, 2026-12-10). Why not yaml.v3's typing alone, as sb-go
/// reads the file: Saltbox's own checkers read it with Ansible's loader.
fn string(node: Option<&MarkedYamlOwned>, path: &str) -> Result<String, Problem> {
    let Some(node) = node.filter(|n| !null(n)) else {
        return Err(problem(path, codes::EMPTY, "is empty"));
    };
    let YamlDataOwned::Representation(text, style, tag) = &untagged(node).data else {
        return Err(problem(
            path,
            codes::NOT_A_STRING,
            format!("must be a string, not {}", kind(node)),
        ));
    };
    let not_a_string = || {
        problem(
            path,
            codes::NOT_A_STRING,
            format!("`{text}` must be a string"),
        )
    };
    if *style == ScalarStyle::Plain && tag.is_none() {
        // Not null (above), so not empty.
        return if sb_config::scalar::is_yaml11_string(text) {
            Ok(text.clone())
        } else {
            Err(not_a_string())
        };
    }
    match resolve(text, *style, tag.as_ref()) {
        Ok(Value::Str(value)) if value.is_empty() => Err(problem(path, codes::EMPTY, "is empty")),
        Ok(Value::Str(value)) => Ok(value),
        Ok(_) => Err(not_a_string()),
        Err(message) => Err(problem(path, codes::NOT_A_STRING, message)),
    }
}

/// `name` as a [`RoleName`], when it is one.
fn role_name(name: String, path: &str) -> Result<RoleName, Problem> {
    if sb_config::roles::metadata::is_role_name(&name) {
        Ok(RoleName(name))
    } else {
        Err(problem(
            path,
            codes::ROLE_NAME,
            format!(
                "`{name}` isn't a role name (a lower-case letter, then lower-case letters, digits and _)"
            ),
        ))
    }
}

/// `name` as a `variable`'s value, or `ANN-C060` when it isn't a
/// variable name (D37).
fn variable_name(name: String, path: &str) -> Result<VariableName, Problem> {
    let mut bytes = name.bytes();
    let first = bytes
        .next()
        .is_some_and(|b| b.is_ascii_alphabetic() || b == b'_');
    if first
        && name.len() <= MAX_VARIABLE
        && bytes.all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
    {
        Ok(VariableName(name))
    } else {
        Err(problem(
            path,
            codes::VARIABLE_NAME,
            format!(
                "`{name}` isn't a variable name: an ASCII letter or `_`, then letters, digits, \
                 `_` and `-`, at most {MAX_VARIABLE} bytes"
            ),
        ))
    }
}

/// Whether a component is written as a placeholder: `{word}` or
/// `{word:…}`, the word lower-case letters and `_`, and no `}` after the
/// colon (the spec's "Paths and patterns", `\{[a-z_]+(?::[^}]*)?\}`). A regex repetition
/// (`{2}`, `a{2,3}`) isn't one.
fn placeholder(component: &str) -> Option<&str> {
    let inner = component.strip_prefix('{')?.strip_suffix('}')?;
    let (word, rest) = inner.split_once(':').unwrap_or((inner, ""));
    (!word.is_empty()
        && word.bytes().all(|b| b.is_ascii_lowercase() || b == b'_')
        && !rest.contains('}'))
    .then_some(inner)
}

/// Whether `component` holds a placeholder anywhere in it (`{appdata}-old`,
/// `{role:sonarr}.bak`).
fn holds_placeholder(component: &str) -> bool {
    component.match_indices('{').any(|(start, _)| {
        component[start..]
            .find('}')
            .is_some_and(|end| placeholder(&component[start..=start + end]).is_some())
    })
}

/// A path or pattern (the spec's "Paths and patterns"): absolute, or a
/// placeholder as its whole first component; no empty, `.` or `..`
/// component; no placeholder anywhere else. Split on `/` as written: why
/// not `std::path::Path::components`: it drops repeated separators and
/// `.` components, which the spec rejects with their own messages
/// (<https://doc.rust-lang.org/std/path/struct.Path.html#method.components>).
fn path_spec(node: Option<&MarkedYamlOwned>, path: &str) -> Result<PathSpec, Problem> {
    let text = string(node, path)?;
    if text.len() > MAX_PATH {
        return Err(problem(
            path,
            codes::VALUE_TOO_LONG,
            format!("the value is longer than {MAX_PATH} bytes"),
        ));
    }
    let (base, rest) = if let Some(rest) = text.strip_prefix('/') {
        (Base::Root, Some(rest))
    } else {
        let (first, rest) = text
            .split_once('/')
            .map_or((text.as_str(), None), |(first, rest)| (first, Some(rest)));
        let Some(inner) = placeholder(first) else {
            return Err(problem(
                path,
                codes::NOT_ABSOLUTE,
                format!("`{text}` isn't an absolute path or a placeholder"),
            ));
        };
        let base = match inner.split_once(':') {
            None if inner == "appdata" => Base::Appdata,
            Some(("role", name)) => Base::Role(role_name(name.to_string(), path)?),
            _ => {
                return Err(problem(
                    path,
                    codes::UNKNOWN_PLACEHOLDER,
                    format!(
                        "`{first}` isn't a placeholder; they are {{appdata}} and {{role:<name>}}"
                    ),
                ));
            }
        };
        (base, rest)
    };
    let mut components = Vec::new();
    for component in rest.map(|rest| rest.split('/')).into_iter().flatten() {
        let fault = match component {
            "" => Some((codes::EMPTY_COMPONENT, "has an empty component".to_string())),
            "." | ".." => Some((
                codes::DOT_COMPONENT,
                format!("has a `{component}` component"),
            )),
            _ if component.len() > MAX_NAME => Some((
                codes::COMPONENT_TOO_LONG,
                format!("has a component longer than {MAX_NAME} bytes"),
            )),
            _ if holds_placeholder(component) => Some((
                codes::MISPLACED_PLACEHOLDER,
                "has a placeholder that isn't its whole first component".to_string(),
            )),
            _ => None,
        };
        if let Some((code, fault)) = fault {
            return Err(problem(path, code, format!("`{text}` {fault}")));
        }
        components.push(component.to_string());
    }
    Ok(PathSpec { base, components })
}

#[cfg(test)]
mod tests;
