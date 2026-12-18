use super::*;

fn strings(items: &[&str]) -> Vec<String> {
    items.iter().map(ToString::to_string).collect()
}

fn known(saltbox: &[&str], sandbox: &[&str]) -> Known {
    Known {
        saltbox: strings(saltbox),
        sandbox: strings(sandbox),
    }
}

fn suggestions(tags: &[&str], known: &Known) -> Vec<(String, Hint)> {
    validate(&Routed::route(&strings(tags)), known)
        .into_iter()
        .map(|s| (s.typed, s.hint))
        .collect()
}

fn one(typed: &str, hint: Hint) -> (String, Hint) {
    (typed.to_string(), hint)
}

const SALTBOX: [&str; 6] = ["plex", "sonarr", "radarr", "traefik", "jellyfin", "emby"];
const SANDBOX: [&str; 4] = ["tautulli", "bazarr", "autobrr", "plex-sandbox"];

/// A tag its repository has needs nothing; mod tags are never
/// checked.
#[test]
fn present_tags_and_mod_tags_need_nothing() {
    let known = known(&SALTBOX, &SANDBOX);
    assert_eq!(
        suggestions(&["plex", "sandbox-tautulli", "mod-anything"], &known),
        []
    );
}

/// Typed as the other repository has it: `Try:` with the other's
/// prefix, both ways.
#[test]
fn a_tag_of_the_other_repo_suggests_its_prefix() {
    let known = known(&SALTBOX, &SANDBOX);
    assert_eq!(
        suggestions(&["tautulli", "sandbox-sonarr"], &known),
        [
            one("tautulli", Hint::Elsewhere("sandbox-tautulli".into())),
            one("sandbox-sonarr", Hint::Elsewhere("sonarr".into())),
        ]
    );
}

/// Up to two edits from a tag of its own repository; three is too
/// many; the other repository's exact match wins over its own typo.
#[test]
fn a_typo_suggests_its_own_repos_tag() {
    let known = known(&SALTBOX, &SANDBOX);
    assert_eq!(
        suggestions(&["plx", "sonar", "sandbox-tautuli", "traefikkk"], &known),
        [
            one("plx", Hint::Typo("plex".into())),
            one("sonar", Hint::Typo("sonarr".into())),
            one("traefikkk", Hint::Typo("traefik".into())),
            one("sandbox-tautuli", Hint::Typo("sandbox-tautulli".into())),
        ]
    );
    assert_eq!(
        suggestions(&["traefikxyz"], &known),
        [one("traefikxyz", Hint::NotFound)]
    );
    // Sandbox has `bazarr` as typed and Saltbox has `bazar`, one edit
    // away: the exact match in the other repository wins.
    let both = Known {
        saltbox: strings(&["plex", "bazar"]),
        sandbox: strings(&["bazarr"]),
    };
    assert_eq!(
        suggestions(&["bazarr"], &both),
        [one("bazarr", Hint::Elsewhere("sandbox-bazarr".into()))]
    );
}

/// A typo of the other repository's tag, when its own has none close.
#[test]
fn a_typo_of_the_other_repos_tag_suggests_it() {
    let known = known(&SALTBOX, &SANDBOX);
    assert_eq!(
        suggestions(&["autobr", "sandbox-sonar"], &known),
        [
            one("autobr", Hint::TypoElsewhere("sandbox-autobrr".into())),
            one("sandbox-sonar", Hint::TypoElsewhere("sonarr".into())),
        ]
    );
}

/// Nothing close anywhere.
#[test]
fn a_tag_close_to_nothing_is_not_found() {
    let known = known(&SALTBOX, &SANDBOX);
    assert_eq!(
        suggestions(&["kubernetes", "sandbox-zzz"], &known),
        [
            one("kubernetes", Hint::NotFound),
            one("sandbox-zzz", Hint::NotFound),
        ]
    );
}

/// A tie goes to the first lowest in cache order; a later tag wins
/// only when strictly closer.
#[test]
fn ties_go_to_the_first_in_cache_order() {
    let tags = strings(&["abcd", "abce", "abc"]);
    // "abcx": one edit from each of the first two, one from "abc".
    assert_eq!(closest("abcx", &tags), Some("abcd"));
    let tags = strings(&["axxd", "abce", "abcf"]);
    // Two edits from the first, one from the second and third.
    assert_eq!(closest("abcd", &tags), Some("abce"));
    assert_eq!(closest("abcd", &strings(&["wxyz"])), None);
    // Exactly two edits is close enough.
    assert_eq!(closest("ab", &strings(&["abcd"])), Some("abcd"));
    assert_eq!(closest("a", &strings(&["abcd"])), None);
    assert_eq!(closest("x", &[]), None);
}

/// Edits count Unicode scalars, as sb-go's runes: `é` for `e` is one.
#[test]
fn edits_count_unicode_scalars() {
    assert_eq!(closest("plé", &strings(&["plex"])), Some("plex"));
    assert_eq!(closest("名前xy", &strings(&["名前"])), Some("名前"));
    assert_eq!(closest("名前xyz", &strings(&["名前"])), None);
}

/// Saltbox's suggestions first, then Sandbox's, each sorted by the
/// typed tag; duplicates kept.
#[test]
fn suggestions_sort_by_typed_tag_within_each_repo() {
    let known = known(&SALTBOX, &SANDBOX);
    let typed: Vec<String> = suggestions(
        &["zzz", "sandbox-b1", "aaa", "sandbox-a1", "mmm", "aaa"],
        &known,
    )
    .into_iter()
    .map(|(typed, _)| typed)
    .collect();
    assert_eq!(
        typed,
        strings(&["aaa", "aaa", "mmm", "zzz", "sandbox-a1", "sandbox-b1"])
    );
}

/// With no Sandbox tags (they couldn't be had), a Sandbox tag that
/// Saltbox has is suggested from Saltbox, and Saltbox tags still get
/// their own typos.
#[test]
fn no_sandbox_tags_still_validates() {
    let known = known(&SALTBOX, &[]);
    assert_eq!(
        suggestions(&["sandbox-plex", "sandbox-sonar", "plx"], &known),
        [
            one("plx", Hint::Typo("plex".into())),
            one("sandbox-plex", Hint::Elsewhere("plex".into())),
            one("sandbox-sonar", Hint::TypoElsewhere("sonarr".into())),
        ]
    );
}

/// A typo of its own repository's tag wins over a closer one of the
/// other's (sb-go checks its own first); case counts, as sb-go's
/// `TestLevenshteinDistance` has it (`Plex` is one edit from `plex`).
#[test]
fn its_own_typo_wins_and_case_counts() {
    let close_to_both = Known {
        saltbox: strings(&["abcdef"]),
        sandbox: strings(&["abcdxy"]),
    };
    // Two edits from Saltbox's, one from Sandbox's.
    assert_eq!(
        suggestions(&["abcdxz"], &close_to_both),
        [one("abcdxz", Hint::Typo("abcdef".into()))]
    );
    let known = known(&SALTBOX, &SANDBOX);
    assert_eq!(
        suggestions(&["Plex"], &known),
        [one("Plex", Hint::Typo("plex".into()))]
    );
}

/// sb-go's layout and texts, plainly: the heading, then each
/// suggestion's two lines after a blank line.
#[test]
fn the_layout_is_sb_gos_in_sbs_block() {
    let known = known(&SALTBOX, &SANDBOX);
    let all = validate(
        &Routed::route(&strings(&[
            "plx",
            "tautulli",
            "autobr",
            "nothing-here",
            "sandbox-plex",
        ])),
        &known,
    );
    assert_eq!(
        render(&all, &Theme::plain(), None),
        "✗ Tag validation found some issues:\n\
         \n  Tag: autobr not present in Saltbox\
         \n  Did you mean: sandbox-autobrr (from Sandbox)\n\
         \n  Tag: nothing-here not present in Saltbox or Sandbox\
         \n  Add: --no-cache if developing your own role\n\
         \n  Tag: plx not present in Saltbox\
         \n  Did you mean: plex\n\
         \n  Tag: tautulli not present in Saltbox\
         \n  Try: sandbox-tautulli (from Sandbox)\n\
         \n  Tag: sandbox-plex not present in Sandbox\
         \n  Try: plex (from Saltbox)\n"
    );
}

/// Colour from the palette's roles, bold only with colour; a typed
/// tag's control characters escaped, so it can't forge a line.
#[test]
fn the_layout_is_coloured_by_role_and_escaped() {
    let theme = Theme::resolve(
        &sb_cli_core::theme::Palette::default(),
        sb_cli_core::theme::Profile::Ansi,
    );
    let all = [
        Suggestion {
            typed: "pl\x1b[2Jx\n✗ forged".into(),
            repo: Side::Saltbox,
            hint: Hint::Typo("plex".into()),
        },
        Suggestion {
            typed: "zzz".into(),
            repo: Side::Sandbox,
            hint: Hint::NotFound,
        },
    ];
    let text = render(&all, &theme, Some("/var/log/sb/sb.log (run 7)"));
    let style = |role| theme.style(role);
    let bold = |role: Role| theme.style(role).bold();
    let (problem, warn, muted) = (style(Role::Problem), style(Role::Warn), style(Role::Muted));
    let (typed, ok, code) = (bold(Role::Problem), bold(Role::Ok), style(Role::Code));
    assert!(text.starts_with(&format!(
        "{problem}✗{problem:#} {warn}Tag validation found some issues:{warn:#}\n"
    )));
    assert!(text.contains(&format!(
        "  {muted}Tag:{muted:#} {typed}pl\\u{{1b}}[2Jx\\n✗ forged{typed:#} not present in Saltbox\n"
    )), "{text:?}");
    assert!(text.contains(&format!("  {muted}Did you mean:{muted:#} {ok}plex{ok:#}\n")));
    assert!(text.contains(&format!(
        "  {muted}Add:{muted:#} {code}--no-cache{code:#} if developing your own role\n"
    )));
    assert!(
        text.ends_with(&format!(
            "\n\n  {muted}details:{muted:#} /var/log/sb/sb.log (run 7)\n"
        )),
        "{text:?}"
    );
    assert_eq!(text.lines().count(), 9, "{text:?}");
}
