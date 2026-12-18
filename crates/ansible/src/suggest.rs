//! `sb install`'s tag validation (ansible spec, `sb install` step 5;
//! module build M33): each requested Saltbox and Sandbox tag checked
//! against the cached tag lists, sb-go's four suggestions for the ones
//! that aren't there (cmd/install.go, `validateAndSuggest`), and their
//! layout under `Tag validation found some issues:` (`formatSuggestions`).

use std::fmt::Write as _;

use sb_cli_core::exit::escaped;
use sb_cli_core::theme::{Role, Theme};
use sb_term_ui::Runner;

use crate::cache::{CacheError, LazyRunner, StartedListing, TagCache};
use crate::list::head_of;
use crate::{Ansible, Repos, Routed};

/// The most edits a typo may be from the tag it suggests (sb-go's
/// threshold).
const MOST_EDITS: usize = 2;

/// The two repositories whose tags are validated (mod tags never are).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Side {
    Saltbox,
    Sandbox,
}

impl Side {
    /// The prefix that routes a tag here (spec, step 4).
    fn prefix(self) -> &'static str {
        match self {
            Self::Saltbox => "",
            Self::Sandbox => "sandbox-",
        }
    }

    /// Its name in the suggestions.
    fn name(self) -> &'static str {
        match self {
            Self::Saltbox => "Saltbox",
            Self::Sandbox => "Sandbox",
        }
    }

    /// The other one.
    fn other(self) -> Self {
        match self {
            Self::Saltbox => Self::Sandbox,
            Self::Sandbox => Self::Saltbox,
        }
    }
}

/// What sb suggests for a requested tag its repository doesn't have, in
/// sb-go's order of preference (`suggestionType`), each with the tag it
/// suggests, the prefix that routes it included.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Hint {
    /// The other repository has it as typed: `Try: sandbox-X (from
    /// Sandbox)`.
    Elsewhere(String),
    /// Its own repository has one within two edits: `Did you mean: Y`.
    Typo(String),
    /// The other repository has one within two edits: `Did you mean:
    /// sandbox-Y (from Sandbox)`.
    TypoElsewhere(String),
    /// Neither has anything close: `Add: --no-cache if developing your
    /// own role`.
    NotFound,
}

/// One requested tag that isn't in its repository's tags.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Suggestion {
    /// The tag as typed, its prefix included (`sandbox-x`).
    pub typed: String,
    /// The repository it was routed to.
    pub repo: Side,
    /// What sb suggests.
    pub hint: Hint,
}

/// Saltbox's and Sandbox's tags, as validation reads them.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Known {
    /// Saltbox's tags, never empty.
    pub saltbox: Vec<String>,
    /// Sandbox's tags; none when they couldn't be had.
    pub sandbox: Vec<String>,
}

/// Saltbox's tags couldn't be had, or there are none: nothing can be
/// validated (sb-go's text). A failed rebuild has shown why in its step;
/// a HEAD that can't be read is the cause.
#[derive(Debug, thiserror::Error)]
#[error("saltbox install appears broken: tags cache missing or empty")]
pub struct SaltboxBroken {
    #[source]
    cause: Option<sb_repo::RepoError>,
}

/// Saltbox's and then Sandbox's tags through the cache, each rebuilt in a
/// top-level step of `runner` when stale (spec, step 5: both loaded even
/// when only one repository has requested tags), both listings at once
/// when both are stale on 2 or more physical cores (spec, "Both at
/// once"). Sandbox's failure counts as no tags, and is logged: a host
/// without Sandbox has none.
///
/// # Errors
///
/// [`SaltboxBroken`] when Saltbox's checkout or tags couldn't be had, or
/// it has none.
pub async fn known_tags<F: FnOnce() -> Runner>(
    cache: &mut TagCache,
    ansible: &Ansible,
    repos: &Repos,
    runner: &mut LazyRunner<F>,
) -> Result<Known, SaltboxBroken> {
    let broken = |cause| SaltboxBroken { cause };
    let checkout =
        sb_repo::Repo::open("Saltbox", repos.saltbox.dir()).map_err(|e| broken(Some(e)))?;
    let token = runner.token();
    let head = checkout
        .head(&token)
        .await
        .map_err(|err| broken(Some(err)))?;
    // Sandbox's HEAD is read before Saltbox's listing only when both may
    // run at once (Saltbox's stale, 2 or more physical cores): elsewhere
    // it is read after, and not at all when Saltbox's tags can't be had,
    // as before. Sandbox's stale too, its listing starts with Saltbox's.
    let mut sandbox_head = None;
    let mut started = None;
    if cache.fresh(&repos.saltbox, &head).is_none() && ansible.listings_at_once() {
        let read = head_of((&repos.sandbox, "Sandbox"), &token).await;
        if let Ok(Ok(head)) = &read
            && cache.fresh(&repos.sandbox, head).is_none()
        {
            started = Some(StartedListing::start(
                ansible,
                &repos.sandbox,
                head.clone(),
                &token,
            ));
        }
        sandbox_head = Some(read);
    }
    let saltbox = match cache
        .tags_at(ansible, &repos.saltbox, head, runner, started.as_mut())
        .await
    {
        Ok(listed) if !listed.tags.is_empty() => listed.tags,
        // The step has shown why, or there are no tags. Sandbox's listing
        // is stopped and waited for: sb exits right after.
        _ => {
            if let Some(started) = started {
                started.stop().await;
            }
            return Err(broken(None));
        }
    };
    let sandbox = if let Some(started) = started {
        cache
            .rebuild_started_on(started, runner)
            .await
            .map_err(anyhow::Error::from)
    } else {
        let read = match sandbox_head {
            Some(read) => read,
            None => head_of((&repos.sandbox, "Sandbox"), &token).await,
        };
        match read {
            Ok(Ok(head)) => cache
                .tags_at(ansible, &repos.sandbox, head, runner, None)
                .await
                .map(|listed| listed.tags)
                .map_err(anyhow::Error::from),
            // As the cache's own read of the HEAD fails.
            Ok(Err(err)) => Err(CacheError::from(err).into()),
            Err(err) => Err(err.into()),
        }
    };
    let sandbox = sandbox.unwrap_or_else(|err| {
        tracing::info!(error = %format!("{err:#}"), "Sandbox tags unavailable; counted as none");
        Vec::new()
    });
    Ok(Known { saltbox, sandbox })
}

/// Every routed Saltbox and Sandbox tag checked against `known`: Saltbox's
/// suggestions, then Sandbox's, each sorted by the typed tag, as sb-go
/// collects them (one `validateAndSuggest` per repository). Mod tags are
/// never validated. Empty when every tag is there.
#[must_use]
pub fn validate(routed: &Routed, known: &Known) -> Vec<Suggestion> {
    let mut all = check(
        &routed.saltbox,
        Side::Saltbox,
        &known.saltbox,
        &known.sandbox,
    );
    all.extend(check(
        &routed.sandbox,
        Side::Sandbox,
        &known.sandbox,
        &known.saltbox,
    ));
    all
}

/// `requested` (prefixes stripped) checked against `own`, `repo`'s tags,
/// and `other`, the other repository's, in sb-go's order: there, as
/// typed in the other, a typo of its own, a typo of the other's, nowhere.
/// Case counts, as in sb-go (`Plex` is a typo of `plex`).
fn check(requested: &[String], repo: Side, own: &[String], other: &[String]) -> Vec<Suggestion> {
    let there = repo.other().prefix();
    let mut suggestions: Vec<Suggestion> = requested
        .iter()
        .filter(|tag| !own.contains(tag))
        .map(|tag| {
            let hint = if other.contains(tag) {
                Hint::Elsewhere(format!("{there}{tag}"))
            } else if let Some(near) = closest(tag, own) {
                Hint::Typo(format!("{}{near}", repo.prefix()))
            } else if let Some(near) = closest(tag, other) {
                Hint::TypoElsewhere(format!("{there}{near}"))
            } else {
                Hint::NotFound
            };
            Suggestion {
                typed: format!("{}{tag}", repo.prefix()),
                repo,
                hint,
            }
        })
        .collect();
    // Stable, so equal typed tags (duplicates) keep their order; sb-go's
    // `sort.Slice` isn't, but equal ones are the same suggestion.
    suggestions.sort_by(|a, b| a.typed.cmp(&b.typed));
    suggestions
}

/// The first of `tags` with the fewest edits from `tag`, if at most
/// [`MOST_EDITS`]: a later tag replaces it only when strictly closer
/// (sb-go's loop). Edits are counted per Unicode scalar, as sb-go's
/// agnivade/levenshtein counts runes
/// (<https://docs.rs/strsim/0.11.1/strsim/fn.levenshtein.html>).
fn closest<'a>(tag: &str, tags: &'a [String]) -> Option<&'a str> {
    let tag_len = tag.chars().count();
    let mut best: Option<(usize, &str)> = None;
    for candidate in tags {
        // Edit distance is at least the scalar-count difference; skip
        // candidates that cannot beat `best` (or exceed `MOST_EDITS`).
        let Some(limit) = best.map_or(Some(MOST_EDITS), |(fewest, _)| fewest.checked_sub(1)) else {
            break;
        };
        if tag_len.abs_diff(candidate.chars().count()) > limit {
            continue;
        }
        let edits = strsim::levenshtein(tag, candidate);
        if edits <= limit {
            best = Some((edits, candidate));
        }
    }
    best.map(|(_, candidate)| candidate)
}

/// The suggestions as one error, sb-go's layout in sb's error block's
/// shape: `✗` in the problem colour and the heading in the warning
/// colour, then two lines for each suggestion, indented as the block's
/// lines are, with a blank line before each (sb-go 514ecd2, 5a8135e),
/// then the block's `details:` line with the run log's `pointer`, if any.
/// sb-go's colours by palette role: the labels (`Tag:`, `Try:`, `Did you
/// mean:`, `Add:`) muted, as the block's labels; the typed tag in the
/// problem colour and the suggestion in the ok colour, both bold;
/// `--no-cache` as code. Bold only with colour, as cli-core's help: the
/// plain theme writes no styling. Every tag is escaped (cli-core's
/// `escaped`): a typed tag is anyone's text. Why not cli-core's
/// `error_block`: it escapes each line whole, so it can't carry the
/// styled tags or the blank lines between suggestions.
#[must_use]
pub fn render(suggestions: &[Suggestion], theme: &Theme, pointer: Option<&str>) -> String {
    let bold = |role| match theme.color(role) {
        Some(_) => theme.style(role).bold(),
        None => theme.style(role),
    };
    let (mark, heading) = (theme.style(Role::Problem), theme.style(Role::Warn));
    let (label, typed, suggested) = (
        theme.style(Role::Muted),
        bold(Role::Problem),
        bold(Role::Ok),
    );
    let code = theme.style(Role::Code);
    let mut out =
        format!("{mark}✗{mark:#} {heading}Tag validation found some issues:{heading:#}\n");
    for suggestion in suggestions {
        let tag = escaped(&suggestion.typed);
        let (here, from) = (suggestion.repo.name(), suggestion.repo.other().name());
        let missing_from = match suggestion.hint {
            Hint::NotFound => "Saltbox or Sandbox",
            _ => here,
        };
        let _ = writeln!(
            out,
            "\n  {label}Tag:{label:#} {typed}{tag}{typed:#} not present in {missing_from}"
        );
        let shown = |near: &str| format!("{suggested}{}{suggested:#}", escaped(near));
        let _ = match &suggestion.hint {
            Hint::Elsewhere(near) => {
                writeln!(out, "  {label}Try:{label:#} {} (from {from})", shown(near))
            }
            Hint::Typo(near) => writeln!(out, "  {label}Did you mean:{label:#} {}", shown(near)),
            Hint::TypoElsewhere(near) => writeln!(
                out,
                "  {label}Did you mean:{label:#} {} (from {from})",
                shown(near)
            ),
            Hint::NotFound => writeln!(
                out,
                "  {label}Add:{label:#} {code}--no-cache{code:#} if developing your own role"
            ),
        };
    }
    if let Some(pointer) = pointer {
        let _ = writeln!(out, "\n  {label}details:{label:#} {}", escaped(pointer));
    }
    out
}

#[cfg(test)]
mod tests;
