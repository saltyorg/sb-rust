//! `sb list [query]` (ansible spec, `sb list`; module build M34): the
//! tags of Saltbox and Sandbox through the cache, and of `saltbox_mod`
//! with `-m`, listed fresh; in columns, or searched and shown as one
//! table (sb-go cmd/list.go). A repository that fails doesn't hide the
//! others: its error is collected and reported after the output.

use std::fmt::Write as _;

use sb_cli_core::exit::escaped;
use sb_cli_core::theme::{Profile, Role, Theme};
use sb_term_ui::{Heading, Runner, Table};
use term_grid::{Direction, Filling, Grid, GridOptions};
use unicode_width::UnicodeWidthChar;

use crate::cache::{CacheError, LazyRunner, Listed, StartedListing, TagCache};
use crate::{Ansible, Kind, Repo, Repos};

/// The width the columns fill when stdout isn't a terminal (sb-go's
/// default).
pub const PIPED_WIDTH: usize = 80;

/// The most edits a tag may be from the query (sb-go's, as install's).
const MOST_EDITS: usize = 2;

// `sb list`'s arguments, sb-go's names and help texts.
// Not a doc comment: clap's derive would take it as the command's
// description, over the variant's (sb's `Command` defers it).
#[derive(clap::Args, Clone, Debug, Default, PartialEq, Eq)]
pub struct ListArgs {
    /// A tag, or part of one, to search for
    #[arg(value_name = "query")]
    pub query: Option<String>,
    /// Include Saltbox-mod tags
    #[arg(short = 'm', long)]
    pub include_mod: bool,
    /// Print the tags as JSON
    // New in sb (spec, `--json`; decision 20).
    #[arg(long)]
    pub json: bool,
    /// Rebuild the Saltbox and Sandbox tag caches before listing
    // New in sb (spec, `--refresh`; decision 21).
    #[arg(long)]
    pub refresh: bool,
}

/// One repository's tags.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Section {
    /// Which repository.
    pub repo: Kind,
    /// Its tags, in Ansible's order.
    pub tags: Vec<String>,
    /// Where they came from (`--json`'s `cache`; the run log's `cached`).
    pub cache: Cache,
}

/// Where a repository's tags came from (spec, `--json`), its word there
/// serde's `lowercase` of the name
/// (<https://serde.rs/container-attrs.html#rename_all>).
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Cache {
    /// Read from cache.json.
    Cached,
    /// Listed now and recorded (the file written when it changed).
    Rebuilt,
    /// `saltbox_mod`'s, listed fresh and never cached.
    Listed,
    /// `-m`'s `saltbox_mod` isn't there (`--json` only).
    Missing,
}

/// What `sb list` found.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Listing {
    /// `-m` was given and `saltbox_mod`'s directory isn't there.
    pub mod_missing: bool,
    /// Each repository's tags, Saltbox, Sandbox, then `saltbox_mod`.
    pub sections: Vec<Section>,
    /// Each repository that failed, as one line (sb-go's texts).
    pub failures: Vec<String>,
}

/// Saltbox's and Sandbox's tags through the cache, each rebuilt as a
/// top-level step of `runner` when stale, or with `args.refresh` whatever
/// the cache holds (spec, decision 21); with `args.include_mod`,
/// `saltbox_mod`'s listed fresh, never cached, when its directory is
/// there (sb-go list.go:119-128). A repository that fails is a line in
/// [`Listing::failures`] and the others go on.
pub async fn gather<F: FnOnce() -> Runner>(
    cache: &mut TagCache,
    ansible: &Ansible,
    repos: &Repos,
    args: &ListArgs,
    runner: &mut LazyRunner<F>,
) -> Listing {
    let mut listing = Listing::default();
    // After a Ctrl-C, no repository starts a child it hasn't started yet
    // (sb-go stops at the first interruption): the HEADs below start
    // together, and a Ctrl-C during them stops both (their shared token).
    if runner.token().is_cancelled() {
        return listing;
    }
    let [saltbox, sandbox] = [(&repos.saltbox, "Saltbox"), (&repos.sandbox, "Sandbox")];
    // Both HEADs asked at once: each `git rev-parse` is nearly all its own
    // start, so the second no longer waits for the first. They are used
    // in the order below, as before, so the output and the failures'
    // order are the same. A run that isn't interrupted read both before;
    // one interrupted during Saltbox's turn has now read Sandbox's HEAD
    // too, before the interruption (tokio's `join!`,
    // <https://docs.rs/tokio/1.54.1/tokio/macro.join.html>).
    let token = runner.token();
    let heads = tokio::join!(head_of(saltbox, &token), head_of(sandbox, &token));
    // Both rebuilds due (both stale, or `--refresh`) on 2 or more physical
    // cores: Sandbox's listing starts with Saltbox's and runs alongside
    // its step; Sandbox's step then waits for what is left of it, so the
    // steps and the failures keep their order (spec, "Both at once").
    let mut started = match (&heads.0, &heads.1) {
        (Ok(Ok(saltbox_head)), Ok(Ok(sandbox_head)))
            if (args.refresh
                || (cache.fresh(saltbox.0, saltbox_head).is_none()
                    && cache.fresh(sandbox.0, sandbox_head).is_none()))
                && ansible.listings_at_once() =>
        {
            Some(StartedListing::start(
                ansible,
                sandbox.0,
                sandbox_head.clone(),
                &token,
            ))
        }
        _ => None,
    };
    for ((repo, name), head) in [(saltbox, heads.0), (sandbox, heads.1)] {
        if runner.token().is_cancelled() {
            // Stopped and waited for: sb may exit right after.
            if let Some(started) = started {
                started.stop().await;
            }
            return listing;
        }
        let rebuilt = |tags| Listed {
            tags,
            cached: false,
        };
        let listed = match (head, started.take_if(|_| repo.kind() == Kind::Sandbox)) {
            (_, Some(started)) => cache
                .rebuild_started_on(started, runner)
                .await
                .map(rebuilt)
                .map_err(anyhow::Error::from),
            (Ok(Ok(head)), None) if args.refresh => cache
                .refresh_at(ansible, repo, head, runner, started.as_mut())
                .await
                .map(rebuilt)
                .map_err(anyhow::Error::from),
            (Ok(Ok(head)), None) => cache
                .tags_at(ansible, repo, head, runner, started.as_mut())
                .await
                .map_err(anyhow::Error::from),
            // As the cache's own read of the HEAD fails.
            (Ok(Err(err)), None) => Err(CacheError::from(err).into()),
            (Err(err), None) => Err(err.into()),
        };
        match listed {
            Ok(listed) => {
                // The listing shows no cache state; the run log has it
                // (spec, decision 19). A rebuild is also its step's records.
                tracing::info!(
                    repo = name,
                    tags = listed.tags.len(),
                    cached = listed.cached,
                    "tags listed"
                );
                listing.sections.push(Section {
                    repo: repo.kind(),
                    tags: listed.tags,
                    cache: if listed.cached {
                        Cache::Cached
                    } else {
                        Cache::Rebuilt
                    },
                });
            }
            Err(err) => listing.failures.push(format!(
                "error running and caching ansible tags for {}: {err:#}",
                repo.dir().display()
            )),
        }
    }
    if args.include_mod && !runner.token().is_cancelled() {
        let repo = &repos.saltbox_mod;
        // std's existence check: missing is `Ok(false)`, any other stat
        // error an error (<https://doc.rust-lang.org/std/path/struct.Path.html#method.try_exists>).
        match repo.dir().try_exists() {
            Ok(false) => listing.mod_missing = true,
            Err(err) => listing
                .failures
                .push(format!("inspect Saltbox-mod directory: {err}")),
            Ok(true) => match list_mod(ansible, repo, runner).await {
                Ok(tags) => listing.sections.push(Section {
                    repo: Kind::Mod,
                    tags,
                    cache: Cache::Listed,
                }),
                Err(err) => listing.failures.push(format!(
                    "error running ansible list tags for {}: {err:#}",
                    repo.dir().display()
                )),
            },
        }
    }
    listing
}

/// The HEAD of `repo`'s checkout, named `name` (sb-repo's `head()`), or
/// why the checkout didn't open.
pub(crate) async fn head_of(
    (repo, name): (&Repo, &str),
    token: &tokio_util::sync::CancellationToken,
) -> Result<Result<String, sb_repo::RepoError>, sb_repo::RepoError> {
    Ok(sb_repo::Repo::open(name, repo.dir())?.head(token).await)
}

/// `sb list --json`'s document (spec, `--json`; decision 20): schema 1,
/// each repository with its install prefix, cache state and tags (with a
/// query, its matches in the search's order), and the failures' lines.
/// Fields are only ever added (scripts read them); serde keeps the fields'
/// order.
#[must_use]
pub fn render_json(listing: &Listing, query: Option<&str>) -> String {
    #[derive(serde::Serialize)]
    struct Document<'a> {
        schema: u32,
        query: Option<&'a str>,
        repositories: Vec<Entry<'a>>,
        errors: &'a [String],
    }
    #[derive(serde::Serialize)]
    struct Entry<'a> {
        repository: &'static str,
        prefix: &'static str,
        cache: Cache,
        tags: Vec<&'a str>,
    }
    let found = query.map(|query| search(listing, query));
    let mut repositories: Vec<Entry<'_>> = listing
        .sections
        .iter()
        .map(|section| Entry {
            repository: json_name(section.repo),
            prefix: json_prefix(section.repo),
            cache: section.cache,
            tags: match &found {
                None => section.tags.iter().map(String::as_str).collect(),
                Some(found) => found
                    .iter()
                    .filter(|m| m.repo == section.repo)
                    .map(|m| m.tag.as_str())
                    .collect(),
            },
        })
        .collect();
    if listing.mod_missing {
        repositories.push(Entry {
            repository: json_name(Kind::Mod),
            prefix: json_prefix(Kind::Mod),
            cache: Cache::Missing,
            tags: Vec::new(),
        });
    }
    sb_cli_core::json::line(&Document {
        schema: 1,
        query,
        repositories,
        errors: &listing.failures,
    })
}

/// A repository's `--json` name.
fn json_name(repo: Kind) -> &'static str {
    match repo {
        Kind::Saltbox => "saltbox",
        Kind::Sandbox => "sandbox",
        Kind::Mod => "saltbox_mod",
    }
}

/// What `sb install` takes before a repository's tags (its routing): the
/// prefix the listing's headings show.
fn json_prefix(repo: Kind) -> &'static str {
    named(repo).1
}

/// The step `saltbox_mod`'s listing shows in while it runs (the
/// maintainer's text, 2026-11-14).
const MOD_STEP: &str = "Listing Saltbox_mod tags";

/// `saltbox_mod`'s tags, listed fresh in a top-level step of `runner`,
/// transient when its steps are (`sb list`'s: ansible spec, decision
/// 18): shown while the listing runs; gone at the end when every step
/// succeeded, kept with the whole tree when one failed.
async fn list_mod<F: FnOnce() -> Runner>(
    ansible: &Ansible,
    repo: &Repo,
    runner: &mut LazyRunner<F>,
) -> anyhow::Result<Vec<String>> {
    let labels = runner.labels(MOD_STEP, "Saltbox_mod tags listed");
    runner
        .runner()
        .step(labels, async |step| {
            ansible.list_tags(repo, &step.token()).await
        })
        .await
        // The step has shown why; its `Exit` says only that it ended.
        .map_err(|_| anyhow::anyhow!("listing the tags failed"))
}

/// The listing without a query, the maintainer's "refined columns"
/// (spec, `sb list`, decision 19): sb-go's notice for a missing
/// `saltbox_mod`, if any; a blank line; each repository's heading, a rule
/// across `width` and its tags in [`columns`], a blank line between
/// repositories; then a blank line and the footer hint at the query
/// (`-m` is help's to explain). Every column is as wide as the widest tag
/// of any repository, so the columns line up between them. Styled in
/// `theme`'s roles when `colour` is on and the profile isn't `ascii`;
/// plain otherwise, the rule then in `-`. Nothing but the notice when no
/// repository was listed.
#[must_use]
pub fn render_list(listing: &Listing, theme: &Theme, colour: bool, width: usize) -> String {
    let mut out = String::new();
    if listing.mod_missing {
        out.push_str(MOD_MISSING);
        out.push('\n');
    }
    if listing.sections.is_empty() {
        return out;
    }
    // Each slot in its role from [`COLOURS`], the heading bold (term-ui's
    // `Heading`). With colour off or under `ascii`, no styling at all,
    // bold included (as help's).
    let styled = colour && theme.profile() != Profile::Ascii;
    let plain = Theme::plain();
    let painted = if styled { theme } else { &plain };
    let (command, hint) = (painted.style(COLOURS.command), painted.style(COLOURS.hint));
    // Each tag escaped (cli-core's `escaped`: a tag is Ansible's output)
    // and measured as shown.
    let shown: Vec<Vec<String>> = listing
        .sections
        .iter()
        .map(|section| section.tags.iter().map(|tag| escaped(tag)).collect())
        .collect();
    let widest = shown
        .iter()
        .flatten()
        .map(|tag| display_width(tag))
        .max()
        .unwrap_or(0);
    for (section, cells) in listing.sections.iter().zip(shown) {
        let (name, prefix) = named(section.repo);
        let count = section.tags.len();
        let noun = if count == 1 { "tag" } else { "tags" };
        let mut heading = Heading::new(name, COLOURS.heading)
            .hint(format!("  {count} {noun}"), COLOURS.count)
            .rule(COLOURS.rule);
        if !prefix.is_empty() {
            heading = heading
                .hint("  ·  install as ", COLOURS.hint)
                .hint(format!("{prefix}<tag>"), COLOURS.command);
        }
        out.push('\n');
        out.push_str(&heading.render(theme, colour, width));
        out.push_str(&columns(cells, widest, width));
    }
    let _ = writeln!(
        out,
        "\n{command}sb list <query>{command:#}{hint} search{hint:#}"
    );
    out
}

/// The listing's colours, the one place they are chosen (spec, decision
/// 19, the maintainer 2026-11-16: the canvas's colours): each of the
/// listing's slots names the theme role it is drawn in, so a change is
/// one line here, and nothing else in this file names a role. Roles, not
/// colours: what a role looks like is the theme's (a role's colour can
/// be overridden in sb's config file, `[theme.colors]`; cli-core spec,
/// startup step 6); motd's slots, unlike these, have built-in colours of
/// their own (crates/motd/src/config.rs, `Slot::built_in`). A struct of
/// fields rather than a `match`, so that two slots in one role stay two
/// lines (clippy's pedantic `match_same_arms` would merge them).
const COLOURS: Colours = Colours {
    heading: Role::Service,
    count: Role::Muted,
    rule: Role::Muted,
    command: Role::Accent,
    hint: Role::Muted,
};

/// The theme role of each of the listing's slots ([`COLOURS`]).
struct Colours {
    /// A repository's name (drawn bold too).
    heading: Role,
    /// `  N tags` after it.
    count: Role,
    /// The rule under each heading.
    rule: Role,
    /// A command: `sandbox-<tag>`, `mod-<tag>`, `sb list <query>`.
    command: Role,
    /// The words around them: `  ·  install as `, ` search`.
    hint: Role,
}

/// sb-go's notice when `-m` finds no `saltbox_mod` (its two spaces kept).
const MOD_MISSING: &str =
    "Saltbox-mod directory not found, skipping.  Ensure Saltbox-mod is installed.";

/// The space between two columns: the grid's default
/// (<https://docs.rs/uutils_term_grid/0.8.1/term_grid/constant.DEFAULT_SEPARATOR_SIZE.html>).
const GAP: usize = term_grid::DEFAULT_SEPARATOR_SIZE;

/// `text`'s width in terminal columns as the grid measures a cell:
/// ansi-width's sum of each character's width (`UnicodeWidthChar`; no
/// escape codes here: the text is escaped). unicode-width's string
/// width can differ, on ligatures such as lam-alef, and padding by it
/// would leave such a column one wider than the rest.
fn display_width(text: &str) -> usize {
    text.chars().filter_map(UnicodeWidthChar::width).sum()
}

/// `cells` (escaped tags) in as many columns as fit `width`, filled top to
/// bottom, every column `widest` plus [`GAP`] wide, through uutils' grid
/// (<https://docs.rs/uutils_term_grid/0.8.1/term_grid/struct.Grid.html>).
/// Why each cell is padded first: the grid sizes each column by its own
/// widest cell and has no fixed column width (`GridOptions` has only
/// `direction`, `filling` and `width`:
/// <https://docs.rs/uutils_term_grid/0.8.1/term_grid/struct.GridOptions.html>),
/// so cells of one width give columns of one width, the same in every
/// repository (spec, decision 19). The grid then fits as many as
/// `(width + 2) / (widest + 2)`. A row's last cell keeps its padding, so
/// each line's trailing spaces are dropped (a tag is trimmed: it never
/// ends in one). Widths are measured as the grid measures
/// ([`display_width`]). One line per row; nothing for no cells.
fn columns(cells: Vec<String>, widest: usize, width: usize) -> String {
    let padded: Vec<String> = cells
        .into_iter()
        .map(|mut cell| {
            // The spaces pushed onto the cell itself: `format!`'s padding
            // wrote them one at a time into a new string (performance
            // round 5: 8% of `sb list`).
            let pad = widest.saturating_sub(display_width(&cell));
            cell.extend(std::iter::repeat_n(' ', pad));
            cell
        })
        .collect();
    let options = GridOptions {
        direction: Direction::TopToBottom,
        filling: Filling::Spaces(GAP),
        width,
    };
    let grid = Grid::new(padded, options).to_string();
    let mut out = String::with_capacity(grid.len());
    for line in grid.lines() {
        out.push_str(line.trim_end_matches(' '));
        out.push('\n');
    }
    out
}

/// One search result.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Match {
    /// The repository it is in.
    pub repo: Kind,
    /// The tag.
    pub tag: String,
    /// 0 for a substring match, else its edits from the query.
    pub distance: usize,
}

/// The tags matching `query`, ignoring case: as a substring (distance 0)
/// or within [`MOST_EDITS`] of the whole tag (`strsim`'s levenshtein,
/// per Unicode scalar, as install's suggestions); sorted by distance, then
/// repository (Saltbox, Sandbox, `saltbox_mod`), then tag (sb-go
/// list.go:230-300).
#[must_use]
pub fn search(listing: &Listing, query: &str) -> Vec<Match> {
    let query = query.to_lowercase();
    let mut matches: Vec<Match> = listing
        .sections
        .iter()
        .flat_map(|section| section.tags.iter().map(move |tag| (section.repo, tag)))
        .filter_map(|(repo, tag)| {
            let lower = tag.to_lowercase();
            let distance = if lower.contains(&query) {
                0
            } else {
                strsim::levenshtein(&query, &lower)
            };
            (distance <= MOST_EDITS).then(|| Match {
                repo,
                tag: tag.clone(),
                distance,
            })
        })
        .collect();
    matches.sort_by(|a, b| {
        (a.distance, order(a.repo), &a.tag).cmp(&(b.distance, order(b.repo), &b.tag))
    });
    matches
}

/// A repository's place in the results.
fn order(repo: Kind) -> u8 {
    match repo {
        Kind::Saltbox => 0,
        Kind::Sandbox => 1,
        Kind::Mod => 2,
    }
}

/// The repository's name and prefix, in the search table (sb-go's) and
/// the listing's headings.
fn named(repo: Kind) -> (&'static str, &'static str) {
    match repo {
        Kind::Saltbox => ("Saltbox", ""),
        Kind::Sandbox => ("Sandbox", "sandbox-"),
        Kind::Mod => ("Saltbox-mod", "mod-"),
    }
}

/// The search's output: `Found N matching tag(s) for 'q':`, a blank line,
/// then one term-ui table, grouped by repository, the first with results
/// as its heading across both columns and each later one a bold row across them
/// (spec, amendment 2), each tag beside the `sb install` that runs it,
/// then a blank line; or `No tags found matching 'q'` (sb-go's texts);
/// either after the missing `saltbox_mod` notice. `None` when nothing
/// matched, a repository failed and there is no notice: the error says
/// enough. The table in `theme`'s colours when `colour` is on, fitted to
/// `width` when given (term-ui's `Table::render`).
#[must_use]
pub fn render_search(
    listing: &Listing,
    query: &str,
    theme: &Theme,
    colour: bool,
    width: Option<usize>,
) -> Option<String> {
    let matches = search(listing, query);
    let shown = escaped(query);
    // sb-go prints the missing `saltbox_mod` notice in both modes.
    let notice = if listing.mod_missing {
        format!("{MOD_MISSING}\n")
    } else {
        String::new()
    };
    // Grouped by repository in sb-go's order, each group in the sorted
    // order (sb-go's `resultsByRepo`): a repository is one section even
    // when its matches sort apart.
    let mut groups = [Kind::Saltbox, Kind::Sandbox, Kind::Mod]
        .into_iter()
        .filter(|repo| matches.iter().any(|m| m.repo == *repo));
    let Some(first) = groups.next() else {
        let none = listing
            .failures
            .is_empty()
            .then(|| format!("No tags found matching '{shown}'\n"));
        return match none {
            Some(none) => Some(format!("{notice}{none}")),
            None => (!notice.is_empty()).then_some(notice),
        };
    };
    let mut table = Table::spanning(named(first).0);
    for repo in std::iter::once(first).chain(groups) {
        let (name, prefix) = named(repo);
        if repo != first {
            table.spanning_row(name);
        }
        for found in matches.iter().filter(|m| m.repo == repo) {
            table.row([
                found.tag.clone(),
                format!("sb install {prefix}{}", found.tag),
            ]);
        }
    }
    Some(format!(
        "{notice}Found {} matching tag(s) for '{shown}':\n\n{}\n\n",
        matches.len(),
        table.render(theme, colour, width)
    ))
}

/// The repositories that failed as one error, sb-go's headline then a
/// line for each, each a cause in cli-core's error block (a chain of
/// contexts, as sb-docker's `failures_error`: the block models one chain).
/// `None` when none failed.
#[must_use]
pub fn failures_error(listing: &Listing, searched: bool) -> Option<anyhow::Error> {
    let mut lines = listing.failures.iter().rev();
    let last = anyhow::Error::msg(lines.next()?.clone());
    let chain = lines.cloned().fold(last, anyhow::Error::context);
    let doing = if searched { "searching" } else { "listing" };
    Some(chain.context(format!("errors occurred while {doing} tags")))
}

#[cfg(test)]
mod tests;
