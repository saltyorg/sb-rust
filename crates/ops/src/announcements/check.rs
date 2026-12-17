//! `sb announcements check [file]` (ops spec, "`sb announcements check`";
//! decision 35): every problem in an announcement file, for developers
//! and Saltbox's CI. The file is loaded by the loader `update` uses (its
//! own words for a file that doesn't load); each entry's fields, date,
//! conditions, Markdown (sb-tui's `markdown::problems`) and migration are
//! checked, and its migration tag against the repository's tags as the
//! tags cache holds them for the checkout's commit (sb-ansible's install
//! validation), never rebuilt: a cache that isn't fresh skips that check
//! and says so. Each problem carries its stable code (Saltbox's contract,
//! `schema/announcements.v1.md`; [`codes`]), which its line ends with.

use std::collections::{HashMap, HashSet};
use std::io::Write;
use std::path::{Path, PathBuf};

use sb_ansible::{Hint, Known, Routed, TagCache};
use sb_cli_core::cancel::Shutdown;
use sb_cli_core::config::read_small;
use sb_cli_core::exit;
use sb_config::roles::Roles;

use super::codes;
use super::conditions::{self, Conditions};
use super::{Announcement, Parsed, UnknownKey, own_file, parse_checked};
use crate::{Checkout, Checkouts};

/// What a check reads.
#[derive(Debug)]
pub struct Check<'a> {
    /// The Saltbox root (the tags cache) and both checkouts, with their
    /// files.
    pub checkouts: &'a Checkouts,
    /// The file to check (`[file]`), else both checkouts' own files.
    pub file: Option<&'a Path>,
    /// The repository a given file's migration tags belong to (`--repo`).
    pub repo: Option<Checkout>,
}

/// One problem of an entry: its number from 1, its rule's code and what
/// is wrong.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Problem {
    pub entry: usize,
    pub code: &'static str,
    pub text: String,
}

/// The repositories' tags as the cache holds them for their checkouts'
/// commits; `None` for a repository whose tags aren't there.
#[derive(Clone, Debug, Default)]
pub struct Tags {
    pub saltbox: Option<Vec<String>>,
    pub sandbox: Option<Vec<String>>,
}

impl Tags {
    /// Each checkout's cached tags if they are fresh for its HEAD
    /// (sb-ansible's `TagCache::fresh`): read, never rebuilt.
    pub async fn cached(checkouts: &Checkouts, shutdown: &Shutdown) -> Self {
        let cache = TagCache::load(checkouts.root());
        let token = shutdown.token();
        let fresh = async |checkout: Checkout| {
            let repo = sb_repo::Repo::open(checkout.name(), checkouts.path(checkout)).ok()?;
            let head = repo.head(&token).await.ok()?;
            cache.fresh(&checkouts.playbooks(checkout), &head)
        };
        // Read Saltbox and Sandbox HEADs concurrently
        // (<https://docs.rs/tokio/1.54.2/tokio/macro.join.html>).
        let (saltbox, sandbox) = tokio::join!(fresh(Checkout::Saltbox), fresh(Checkout::Sandbox));
        Self { saltbox, sandbox }
    }

    fn of(&self, checkout: Checkout) -> Option<&[String]> {
        match checkout {
            Checkout::Saltbox => self.saltbox.as_deref(),
            Checkout::Sandbox => self.sandbox.as_deref(),
        }
    }
}

/// The note for a repository whose tags can't be checked.
fn unchecked(repo: Checkout) -> String {
    format!(
        "migration tags not checked: no cached tags for {} at its checkout's commit (sb list caches them)",
        repo.name()
    )
}

/// The problems of `entries`, `repo`'s, in entry order: each rule of the
/// spec, the tag rule only when `tags` has `repo`'s, and the role rule
/// only with `roles`, the roles `repo`'s entries see (given for a
/// checkout's own file).
#[must_use]
pub fn problems(
    entries: &[Announcement],
    repo: Checkout,
    tags: &Tags,
    roles: Option<&Roles>,
) -> Vec<Problem> {
    let mut found = Vec::new();
    let mut seen: HashMap<(&str, &str), usize> = HashMap::new();
    let own = tags.of(repo).map(|list| {
        (
            list,
            list.iter().map(String::as_str).collect::<HashSet<_>>(),
        )
    });
    for (index, entry) in entries.iter().enumerate() {
        let number = index + 1;
        let mut add = |code: &'static str, text: String| {
            found.push(Problem {
                entry: number,
                code,
                text,
            });
        };
        fields(entry, &mut add);
        conditions_problems(&entry.conditions, roles, &mut add);
        for problem in sb_tui::markdown::problems(&entry.message) {
            let code = match problem {
                sb_tui::markdown::Problem::Html(_) => codes::MESSAGE_HTML,
                sb_tui::markdown::Problem::UndefinedLink(_) => codes::MESSAGE_UNDEFINED_LINK,
            };
            add(code, shown(&problem.to_string()));
        }
        let tag = &entry.migration.tag;
        if entry.migration.required && tag.trim().is_empty() {
            add(
                codes::MIGRATION_TAG_MISSING,
                "`migration.required` is true and `migration.tag` is empty".to_owned(),
            );
        }
        if !tag.trim().is_empty()
            && let Some((own_tags, own_set)) = own.as_ref()
            && !own_set.contains(tag.as_str())
            && let Some(text) = tag_problem(tag, repo, own_tags, tags)
        {
            add(codes::MIGRATION_TAG_UNKNOWN, text);
        }
        if !entry.date.is_empty() || !entry.title.is_empty() {
            let key = (entry.date.as_str(), entry.title.as_str());
            if let Some(first) = seen.get(&key) {
                add(
                    codes::DUPLICATE_ENTRY,
                    format!("same date and title as entry {first}"),
                );
            } else {
                seen.insert(key, number);
            }
        }
    }
    found
}

/// The problems of `entry`'s keys and their values: a missing field, a
/// date that isn't one, a legacy key, and each key the contract doesn't
/// define, in the file's order.
fn fields(entry: &Announcement, add: &mut impl FnMut(&'static str, String)) {
    for (field, value) in [
        ("date", &entry.date),
        ("title", &entry.title),
        ("message", &entry.message),
    ] {
        if value.trim().is_empty() {
            add(codes::FIELD_MISSING, format!("`{field}` is missing"));
        }
    }
    if !entry.date.is_empty() && super::long_date(&entry.date).is_none() {
        add(
            codes::DATE_FORMAT,
            format!("`date` '{}' isn't a date as YYYY-MM-DD", shown(&entry.date)),
        );
    }
    // Read only by sb-go (ADR-037): a checked file carries none.
    for (field, value) in [
        ("required_folder", &entry.required_folder),
        ("required_file", &entry.required_file),
    ] {
        if !value.is_empty() {
            add(
                codes::LEGACY_KEY,
                format!("`{field}` is read only by sb-go; use `conditions`"),
            );
        }
    }
    for key in &entry.unknown_keys {
        let text = match key {
            // sb doesn't merge a merge key's mapping into the entry, as
            // Ansible's loader would: unsupported, and said so (the
            // maintainer, 2026-12-10).
            UnknownKey::Merge => {
                "merge keys (`<<`) aren't supported in announcements files".to_string()
            }
            UnknownKey::Named(key) => format!(
                "`{}` isn't an entry key; the keys are date, title, message, migration and \
                 conditions",
                shown(key)
            ),
        };
        add(codes::UNKNOWN_KEY, text);
    }
}

/// The problems of an entry's `conditions`: the first invalid one, else
/// each pattern with no metacharacters and, with `roles`, each role
/// without metadata.
fn conditions_problems(
    found: &Conditions,
    roles: Option<&Roles>,
    add: &mut impl FnMut(&'static str, String),
) {
    match found {
        Conditions::Invalid(problem) => {
            add(
                problem.code,
                shown(&format!("{}: {}", problem.path, problem.message)),
            );
        }
        Conditions::Valid(list) => {
            for hint in conditions::hints(list) {
                add(codes::LITERAL_PATTERN, shown(&hint));
            }
            if let Some(roles) = roles {
                for (path, role) in conditions::named_roles(list) {
                    if roles.metadata(role).is_err() {
                        add(
                            codes::ROLE_UNKNOWN,
                            format!(
                                "{path}: `role` '{role}' has no metadata sb can read; the entry is shown to everyone running sb"
                            ),
                        );
                    }
                }
            }
        }
        // A file's version is the file's problem (`Parsed::version`).
        Conditions::None | Conditions::Unknown(_) => {}
    }
}

/// `tag`'s problem when `repo`'s tags (`own`) lack it: sb-ansible's
/// install validation over the two repositories' tags, its hint as the
/// spec words it.
fn tag_problem(tag: &str, repo: Checkout, own: &[String], tags: &Tags) -> Option<String> {
    let other = match repo {
        Checkout::Saltbox => Checkout::Sandbox,
        Checkout::Sandbox => Checkout::Saltbox,
    };
    let other_tags = tags.of(other).unwrap_or_default().to_vec();
    let (known, routed) = match repo {
        Checkout::Saltbox => (
            Known {
                saltbox: own.to_vec(),
                sandbox: other_tags,
            },
            Routed {
                saltbox: vec![tag.to_owned()],
                ..Routed::default()
            },
        ),
        Checkout::Sandbox => (
            Known {
                saltbox: other_tags,
                sandbox: own.to_vec(),
            },
            Routed {
                sandbox: vec![tag.to_owned()],
                ..Routed::default()
            },
        ),
    };
    let suggestion = sb_ansible::validate(&routed, &known).into_iter().next()?;
    let lacks = format!(
        "`migration.tag` '{}' isn't one of {}'s tags",
        shown(tag),
        repo.name()
    );
    // The hints name a tag as `sb install` takes it, Sandbox's with its
    // `sandbox-` prefix; a migration's tag is the bare one, as the file
    // gives it.
    let bare = |near: &str, sandbox: bool| {
        let near = if sandbox {
            near.strip_prefix("sandbox-").unwrap_or(near)
        } else {
            near
        };
        shown(near)
    };
    Some(match suggestion.hint {
        Hint::Typo(near) => format!(
            "{lacks}; did you mean '{}'?",
            bare(&near, repo == Checkout::Sandbox)
        ),
        Hint::Elsewhere(_) => format!("{lacks}; it is {}'s tag", other.name()),
        Hint::TypoElsewhere(near) => format!(
            "{lacks}; did you mean {}'s '{}'?",
            other.name(),
            bare(&near, other == Checkout::Sandbox)
        ),
        Hint::NotFound => lacks,
    })
}

/// File text in a problem line: on one line, controls escaped, quotes
/// as they are (cli-core's `escaped`, as sb's other output; text sb-config
/// escaped already stays as it is).
fn shown(text: &str) -> String {
    exit::escaped(text)
}

/// The entry as a problem line names it: `entry <n> (<date>, "<title>")`.
fn label(number: usize, entry: Option<&Announcement>) -> String {
    let (date, title) = entry.map_or((String::new(), String::new()), |entry| {
        (entry.date.clone(), entry.title.clone())
    });
    let date = if date.is_empty() {
        "no date".to_owned()
    } else {
        shown(&date)
    };
    let title = if title.is_empty() {
        "no title".to_owned()
    } else {
        format!("\"{}\"", shown(&title))
    };
    format!("entry {number} ({date}, {title})")
}

/// The files to check, each with its repository and whether it is that
/// checkout's own file: the given one (its repository `--repo`'s, else
/// Sandbox's when it is Sandbox's own file, else Saltbox's), or both
/// checkouts' own files that are there, a checkout without its own file
/// named in a note.
fn targets(check: &Check<'_>, notes: &mut Vec<String>) -> Vec<(PathBuf, Checkout, bool)> {
    if let Some(file) = check.file {
        let same = |a: &Path, b: &Path| match (a.canonicalize(), b.canonicalize()) {
            (Ok(a), Ok(b)) => a == b,
            _ => false,
        };
        let own = |repo: Checkout| same(file, &own_file(repo, check.checkouts));
        let repo = check.repo.unwrap_or(if own(Checkout::Sandbox) {
            Checkout::Sandbox
        } else {
            Checkout::Saltbox
        });
        return vec![(file.to_path_buf(), repo, own(repo))];
    }
    let repos = match check.repo {
        Some(repo) => vec![repo],
        None => vec![Checkout::Saltbox, Checkout::Sandbox],
    };
    let mut found = Vec::new();
    for repo in repos {
        let path = own_file(repo, check.checkouts);
        if path.is_file() {
            found.push((path, repo, true));
        } else if path.parent().is_some_and(Path::is_dir) {
            notes.push(format!(
                "{} has no announcements file: {}",
                repo.name(),
                path.display()
            ));
        }
    }
    found
}

/// The file at `path` as `check` reads it, or its problems, each with its
/// code, in the loader's own words for a file that doesn't load.
fn read(path: &Path) -> Result<Parsed, Vec<(&'static str, String)>> {
    let name = path
        .file_name()
        .map_or_else(|| path.display().to_string(), |n| n.display().to_string());
    match read_small(path) {
        Ok(Some(text)) => parse_checked(&name, &text).map_err(|issues| {
            issues
                .iter()
                .map(|coded| {
                    (
                        coded.code,
                        format!("error parsing announcement YAML: {}", coded.issue),
                    )
                })
                .collect()
        }),
        Ok(None) => Err(vec![(
            codes::UNREADABLE,
            format!(
                "error reading announcement file: {} doesn't exist",
                path.display()
            ),
        )]),
        Err(err) => Err(vec![(
            codes::UNREADABLE,
            format!("error reading announcement file: {err}"),
        )]),
    }
}

/// `sb announcements check`: each file as `<path>:`, its problems as
/// `  entry <n> (<date>, "<title>"): <problem> [<code>]` (a file's own as
/// `  <problem> [<code>]`), its notes as `  note: ...`, then `  <n>
/// problems` or `  no problems`, on `out`.
///
/// # Errors
///
/// `announcements check found <n> problems` (exit 1) when there are
/// any; `no announcements file to check` when no file is there; a failed
/// write.
pub async fn check(
    check: &Check<'_>,
    shutdown: &Shutdown,
    out: &mut impl Write,
) -> anyhow::Result<()> {
    let mut notes = Vec::new();
    let files = targets(check, &mut notes);
    let write = crate::update::write_line;
    for note in &notes {
        write(out, &format!("note: {}", shown(note)))?;
    }
    if files.is_empty() {
        anyhow::bail!("no announcements file to check");
    }
    let tags = Tags::cached(check.checkouts, shutdown).await;
    let mut total = 0;
    // Each checkout's roles, as its own file's entries see them (the
    // role resolver's lookup order), read once per role.
    let saltbox = check.checkouts.path(Checkout::Saltbox);
    let saltbox_roles = Roles::saltbox(saltbox);
    let sandbox_roles = Roles::sandbox(check.checkouts.path(Checkout::Sandbox), saltbox);
    for (path, repo, own) in files {
        let roles = own.then_some(match repo {
            Checkout::Saltbox => &saltbox_roles,
            Checkout::Sandbox => &sandbox_roles,
        });
        write(out, &format!("{}:", shown(&path.display().to_string())))?;
        let count = match read(&path) {
            Err(lines) => {
                for (code, line) in &lines {
                    write(out, &format!("  {} [{code}]", shown(line)))?;
                }
                lines.len()
            }
            Ok(Parsed { entries, version }) => {
                if let Some(version) = &version {
                    write(
                        out,
                        &format!("  {} [{}]", shown(&version.reason), version.code),
                    )?;
                }
                let found = problems(&entries, repo, &tags, roles);
                for problem in &found {
                    let entry = entries.get(problem.entry - 1);
                    write(
                        out,
                        &format!(
                            "  {}: {} [{}]",
                            label(problem.entry, entry),
                            problem.text,
                            problem.code
                        ),
                    )?;
                }
                let tagged = entries.iter().any(|e| !e.migration.tag.trim().is_empty());
                if tagged && tags.of(repo).is_none() {
                    write(out, &format!("  note: {}", unchecked(repo)))?;
                }
                found.len() + usize::from(version.is_some())
            }
        };
        total += count;
        write(
            out,
            &match count {
                0 => "  no problems".to_owned(),
                1 => "  1 problem".to_owned(),
                n => format!("  {n} problems"),
            },
        )?;
    }
    tracing::info!(problems = total, "announcements checked");
    match total {
        0 => Ok(()),
        1 => anyhow::bail!("announcements check found 1 problem"),
        n => anyhow::bail!("announcements check found {n} problems"),
    }
}

#[cfg(test)]
mod tests;
