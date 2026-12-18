use super::*;
use sb_cli_core::theme::Palette;

fn strings(items: &[&str]) -> Vec<String> {
    items.iter().map(ToString::to_string).collect()
}

/// Saltbox-like tags, of mixed lengths, in Ansible's order.
const SALTBOX: [&str; 30] = [
    "always",
    "authelia",
    "autoscan",
    "bazarr",
    "cloudflare",
    "crowdsec",
    "ddclient",
    "docker",
    "emby",
    "glances",
    "jackett",
    "jellyfin",
    "lidarr",
    "mariadb",
    "nzbget",
    "ombi",
    "organizr",
    "overseerr",
    "plex",
    "plex-autoscan",
    "portainer",
    "prowlarr",
    "qbittorrent",
    "radarr",
    "rclone",
    "sabnzbd",
    "sanity-check",
    "sonarr",
    "tautulli",
    "traefik",
];
const SANDBOX: [&str; 8] = [
    "always",
    "autobrr",
    "bazarr4k",
    "plex-meta-manager",
    "plexripper",
    "radarr4k",
    "sonarr4k",
    "tdarr",
];
const MOD: [&str; 2] = ["always", "plexguide"];

fn listing() -> Listing {
    Listing {
        mod_missing: false,
        sections: vec![
            Section {
                repo: Kind::Saltbox,
                tags: strings(&SALTBOX),
                cache: Cache::Cached,
            },
            Section {
                repo: Kind::Sandbox,
                tags: strings(&SANDBOX),
                cache: Cache::Rebuilt,
            },
        ],
        failures: Vec::new(),
    }
}

fn plain() -> Theme {
    Theme::resolve(&Palette::default(), Profile::Ascii)
}

/// A tag as wide as the longest in the canvas's Saltbox listing.
const LONG: &str = "generate-traefik-file-template";

/// Saltbox's tags with [`LONG`], Sandbox's short ones, and with
/// `with_mod` `saltbox_mod`'s.
fn wide(with_mod: bool) -> Listing {
    let mut listing = listing();
    listing.sections[0].tags.push(LONG.into());
    if with_mod {
        listing.sections.push(Section {
            repo: Kind::Mod,
            tags: strings(&MOD),
            cache: Cache::Listed,
        });
    }
    listing
}

fn colour() -> Theme {
    Theme::resolve(&Palette::default(), Profile::TrueColor)
}

/// Escape codes made visible, so a colour snapshot can be read.
fn visible(text: &str) -> String {
    text.replace('\x1b', "␛")
}

/// Columns filled top to bottom, every one `widest` plus 2 wide, as
/// many as the width holds (the last needs no gap), no trailing
/// spaces.
#[test]
fn the_tags_fill_equal_columns_to_the_width() {
    let tags: Vec<String> = SALTBOX.iter().map(|tag| escaped(tag)).collect();
    insta::assert_snapshot!("columns-40", columns(tags.clone(), 13, 40));
    insta::assert_snapshot!("columns-80", columns(tags.clone(), 13, PIPED_WIDTH));
    for width in [40, 80, 120] {
        let text = columns(tags.clone(), 13, width);
        assert!(
            text.lines().all(|line| line.chars().count() <= width),
            "{width}: {text}"
        );
        assert!(text.lines().all(|line| !line.ends_with(' ')), "{text}");
    }
    // Top to bottom: the second line starts with the second tag; the
    // second column starts 15 on, though `always` is 6 wide.
    let text = columns(tags.clone(), 13, 40);
    assert_eq!(text.lines().next(), Some("always         ombi"), "{text}");
    assert!(
        text.lines()
            .nth(1)
            .is_some_and(|l| l.starts_with("authelia"))
    );
    // 2 columns of 19 fit 40 exactly: the last has no gap.
    assert_eq!(
        columns(strings(&["a", "b", "c"]), 19, 40),
        format!("a{}c\nb\n", " ".repeat(20))
    );
    assert_eq!(columns(Vec::new(), 13, 80), "");
    // Wider than the width: one tag a line.
    assert_eq!(
        columns(strings(&["abcdef", "ghijkl"]), 6, 4),
        "abcdef\nghijkl\n"
    );
    // Widths are display widths: a wide character takes two.
    assert_eq!(
        columns(strings(&["日本", "ab", "cd"]), 4, 12),
        "日本  cd\nab\n"
    );
    // Measured per character, as the grid measures (ansi-width): lam
    // and alef count 2 there, though unicode-width's string width
    // takes them as one ligature; padded so, the column stays 3 wide.
    let ligature = "\u{644}\u{627}x";
    assert_eq!(display_width(ligature), 3);
    assert_eq!(unicode_width::UnicodeWidthStr::width(ligature), 2);
    assert_eq!(
        columns(strings(&[ligature, "abc", "def"]), 3, 12),
        format!("{ligature}  def\nabc\n")
    );
}

/// The listing at 80 and 180 columns, plain and coloured: a blank
/// line, each repository's heading, rule and columns, the footer.
#[test]
fn the_listing_has_the_refined_columns() {
    for width in [80, 180] {
        insta::assert_snapshot!(
            format!("list-plain-{width}"),
            render_list(&wide(false), &plain(), true, width)
        );
        insta::assert_snapshot!(
            format!("list-colour-{width}"),
            visible(&render_list(&wide(false), &colour(), true, width))
        );
    }
    insta::assert_snapshot!(
        "list-mod-plain-80",
        render_list(&wide(true), &plain(), true, 80)
    );
}

/// One column width across every repository: Saltbox's long tag
/// widens Sandbox's and `saltbox_mod`'s columns too.
#[test]
fn every_repository_shares_the_widest_tag() {
    let text = render_list(&wide(true), &plain(), false, 80);
    let gap = " ".repeat(LONG.len() + 2 - "always".len());
    assert!(text.contains(&format!("\nalways{gap}organizr\n")), "{text}");
    assert!(
        text.contains(&format!("\nalways{gap}plexripper\n")),
        "{text}"
    );
    assert!(
        text.contains(&format!("\nalways{gap}plexguide\n")),
        "{text}"
    );
    // Without it, the widest is `plex-meta-manager`, for all three.
    let text = render_list(&listing(), &plain(), false, 80);
    let gap = " ".repeat("plex-meta-manager".len() + 2 - "always".len());
    assert!(text.contains(&format!("\nalways{gap}")), "{text}");
    assert!(!text.contains(LONG), "{text}");
}

/// The headings: the name, the count (`1 tag`), and Sandbox's and
/// `saltbox_mod`'s install prefix.
#[test]
fn the_headings_name_the_count_and_the_prefix() {
    let mut one = wide(true);
    one.sections[2].tags.truncate(1);
    let text = render_list(&one, &plain(), false, 80);
    let headings: Vec<&str> = text
        .lines()
        .filter(|line| line.starts_with("Salt") || line.starts_with("Sand"))
        .collect();
    assert_eq!(
        headings,
        [
            "Saltbox  31 tags",
            "Sandbox  8 tags  ·  install as sandbox-<tag>",
            "Saltbox-mod  1 tag  ·  install as mod-<tag>",
        ]
    );
    // A repository with no tags is its heading and rule alone.
    let mut empty = listing();
    empty.sections[1].tags.clear();
    let text = render_list(&empty, &plain(), false, 80);
    let rule = "-".repeat(80);
    assert!(
        text.contains(&format!(
            "Sandbox  0 tags  ·  install as sandbox-<tag>\n{rule}\n\nsb list"
        )),
        "{text}"
    );
}

/// The footer hints at the query only, with or without `-m` (`-m` is
/// help's to explain; the maintainer, 2026-11-16).
#[test]
fn the_footer_hints_at_the_query_only() {
    for listed in [listing(), wide(true)] {
        let text = render_list(&listed, &plain(), false, 80);
        assert!(text.ends_with("\n\nsb list <query> search\n"), "{text}");
        assert!(!text.contains("include Saltbox-mod"), "{text}");
    }
    // Coloured: the command in its slot's role, the word in the
    // hint's.
    let theme = colour();
    let text = render_list(&listing(), &theme, true, 80);
    let (code, hint) = (theme.style(COLOURS.command), theme.style(COLOURS.hint));
    assert!(
        text.ends_with(&format!(
            "\n\n{code}sb list <query>{code:#}{hint} search{hint:#}\n"
        )),
        "{text:?}"
    );
}

/// Plain output (colour off, or `ascii` on a terminal) has no escape
/// codes and a `-` rule; coloured, each slot is in its role from
/// [`COLOURS`]: the rule a `─` across the width, the name bold.
#[test]
fn plain_output_has_no_styling_and_a_dash_rule() {
    for (theme, colour_on) in [(colour(), false), (plain(), true), (plain(), false)] {
        let text = render_list(&wide(false), &theme, colour_on, 80);
        assert!(!text.contains('\x1b'), "{text:?}");
        assert!(text.contains(&format!("\n{}\n", "-".repeat(80))), "{text}");
        assert!(!text.contains('─'), "{text}");
    }
    let theme = colour();
    let text = render_list(&wide(false), &theme, true, 120);
    let heading = theme.style(COLOURS.heading).bold();
    let (count, rule) = (theme.style(COLOURS.count), theme.style(COLOURS.rule));
    assert!(
        text.starts_with(&format!(
            "\n{heading}Saltbox{heading:#}{count}  31 tags{count:#}\n\
             {rule}{}{rule:#}\n",
            "─".repeat(120)
        )),
        "{text:?}"
    );
    let (code, hint) = (theme.style(COLOURS.command), theme.style(COLOURS.hint));
    assert!(
        text.contains(&format!(
            "{heading}Sandbox{heading:#}{count}  8 tags{count:#}\
             {hint}  ·  install as {hint:#}{code}sandbox-<tag>{code:#}\n"
        )),
        "{text:?}"
    );
    // The tags themselves are never styled.
    assert!(text.contains("\nalways  "), "{text:?}");
}

/// The missing `saltbox_mod` notice comes first, before the blank
/// line; with no repository listed there is nothing else, nor a
/// footer.
#[test]
fn the_notice_comes_first() {
    let mut missing = listing();
    missing.mod_missing = true;
    let text = render_list(&missing, &plain(), false, 80);
    assert!(
        text.starts_with(
            "Saltbox-mod directory not found, skipping.  Ensure Saltbox-mod is installed.\n\
             \nSaltbox  30 tags\n"
        ),
        "{text}"
    );
    missing.sections.clear();
    assert_eq!(
        render_list(&missing, &plain(), false, 80),
        "Saltbox-mod directory not found, skipping.  Ensure Saltbox-mod is installed.\n"
    );
    assert_eq!(render_list(&Listing::default(), &plain(), false, 80), "");
    // A tag is escaped, and measured as shown.
    let mut forged = listing();
    forged.sections[1].tags = strings(&["a\x1b[2Jb", "c"]);
    let text = render_list(&forged, &plain(), false, 80);
    assert!(text.contains("a\\u{1b}[2Jb"), "{text}");
    assert!(!text.contains('\x1b'), "{text:?}");
}

/// A substring is distance 0; within two edits of the whole tag
/// counts; case is ignored; sorted by distance, repository, tag.
#[test]
fn a_search_matches_substrings_and_near_tags() {
    let mut all = listing();
    all.sections.push(Section {
        repo: Kind::Mod,
        tags: strings(&MOD),
        cache: Cache::Listed,
    });
    let found: Vec<(Kind, String, usize)> = search(&all, "PLEX")
        .into_iter()
        .map(|m| (m.repo, m.tag, m.distance))
        .collect();
    assert_eq!(
        found,
        [
            (Kind::Saltbox, "plex".into(), 0),
            (Kind::Saltbox, "plex-autoscan".into(), 0),
            (Kind::Sandbox, "plex-meta-manager".into(), 0),
            (Kind::Sandbox, "plexripper".into(), 0),
            (Kind::Mod, "plexguide".into(), 0),
        ]
    );
    let found: Vec<(Kind, String, usize)> = search(&all, "Emba")
        .into_iter()
        .map(|m| (m.repo, m.tag, m.distance))
        .collect();
    assert_eq!(
        found,
        [
            (Kind::Saltbox, "emby".into(), 1),
            (Kind::Saltbox, "ombi".into(), 2)
        ]
    );
    assert_eq!(search(&all, "zzzzzz"), []);
}

/// The search table: the first repository the heading, later ones
/// spanning rows; no match says so, unless a repository failed.
#[test]
fn a_search_prints_one_table() {
    let text = render_search(&listing(), "plex", &plain(), false, None).expect("output");
    insta::assert_snapshot!("search-plex", text);
    let text = render_search(&listing(), "radar", &plain(), false, Some(40)).expect("output");
    insta::assert_snapshot!("search-radar-40", text);
    assert_eq!(
        render_search(&listing(), "nothing", &plain(), false, None).as_deref(),
        Some("No tags found matching 'nothing'\n")
    );
    let mut failed = listing();
    failed.failures.push("error".into());
    assert_eq!(
        render_search(&failed, "nothing", &plain(), false, None),
        None
    );
    // Each repository is one section, though its matches sort apart:
    // Sandbox's substring first, Saltbox's typo after it.
    let apart = Listing {
        sections: vec![
            Section {
                repo: Kind::Saltbox,
                tags: strings(&["abd"]),
                cache: Cache::Cached,
            },
            Section {
                repo: Kind::Sandbox,
                tags: strings(&["abc1"]),
                cache: Cache::Rebuilt,
            },
        ],
        ..Listing::default()
    };
    assert_eq!(search(&apart, "abc")[0].repo, Kind::Sandbox);
    let text = render_search(&apart, "abc", &plain(), false, None).expect("output");
    insta::assert_snapshot!("search-grouped", text);
    // At 80 and 120 columns the table keeps its natural width.
    let piped = render_search(&listing(), "plex", &plain(), false, None);
    for width in [80, 120] {
        assert_eq!(
            render_search(&listing(), "plex", &plain(), false, Some(width)),
            piped
        );
    }
    // The missing `saltbox_mod` notice comes first, in every outcome.
    let mut missing = listing();
    missing.mod_missing = true;
    let notice = "Saltbox-mod directory not found, skipping.  Ensure Saltbox-mod is installed.\n";
    for (query, then) in [("plex", "Found"), ("nothing", "No tags")] {
        let text = render_search(&missing, query, &plain(), false, None).expect("output");
        assert!(text.starts_with(&format!("{notice}{then}")), "{text}");
    }
    missing.failures.push("error".into());
    assert_eq!(
        render_search(&missing, "nothing", &plain(), false, None).as_deref(),
        Some(notice)
    );
    // The query is escaped, as any text sb echoes.
    assert_eq!(
        render_search(&listing(), "a\x1b[2J", &plain(), false, None).as_deref(),
        Some("No tags found matching 'a\\u{1b}[2J'\n")
    );
}

/// Failures: sb-go's headline, then each repository's line, in order.
#[test]
fn failures_are_one_error() {
    assert!(failures_error(&listing(), false).is_none());
    let mut failed = listing();
    failed.failures = strings(&["first", "second"]);
    let err = failures_error(&failed, false).expect("an error");
    let chain: Vec<String> = err.chain().map(ToString::to_string).collect();
    assert_eq!(
        chain,
        ["errors occurred while listing tags", "first", "second"]
    );
    let err = failures_error(&failed, true).expect("an error");
    assert_eq!(err.to_string(), "errors occurred while searching tags");
}

/// `--json`'s document (spec): `schema`, the query, each repository
/// with its install prefix, cache state and tags, the failures.
#[test]
fn json_lists_each_repository_with_its_prefix_and_cache() {
    let mut listing = listing();
    listing.sections[0].tags = strings(&["plex", "sonarr"]);
    listing.sections[1].tags = strings(&["komga"]);
    assert_eq!(
        render_json(&listing, None),
        concat!(
            r#"{"schema":1,"query":null,"repositories":["#,
            r#"{"repository":"saltbox","prefix":"","cache":"cached","tags":["plex","sonarr"]},"#,
            r#"{"repository":"sandbox","prefix":"sandbox-","cache":"rebuilt","tags":["komga"]}],"#,
            r#""errors":[]}"#,
            "\n"
        )
    );
    listing.sections.push(Section {
        repo: Kind::Mod,
        tags: strings(&["custom"]),
        cache: Cache::Listed,
    });
    let text = render_json(&listing, None);
    assert!(
        text.contains(
            r#"{"repository":"saltbox_mod","prefix":"mod-","cache":"listed","tags":["custom"]}"#
        ),
        "{text}"
    );
}

/// `-m` with no `saltbox_mod` directory is a `missing` repository with no
/// tags; a failed repository has no object, its line is under
/// `errors`; a tag's control characters are escaped.
#[test]
fn json_shows_a_missing_mod_and_the_failures() {
    let listing = Listing {
        mod_missing: true,
        sections: vec![Section {
            repo: Kind::Saltbox,
            tags: strings(&["pl\u{1b}[31mex"]),
            cache: Cache::Rebuilt,
        }],
        failures: strings(&["error running and caching ansible tags for /opt/sandbox: boom"]),
    };
    assert_eq!(
        render_json(&listing, None),
        concat!(
            r#"{"schema":1,"query":null,"repositories":["#,
            r#"{"repository":"saltbox","prefix":"","cache":"rebuilt","tags":["pl\u001b[31mex"]},"#,
            r#"{"repository":"saltbox_mod","prefix":"mod-","cache":"missing","tags":[]}],"#,
            r#""errors":["error running and caching ansible tags for /opt/sandbox: boom"]}"#,
            "\n"
        )
    );
}

/// A query keeps each repository's matches, in the search's order (by
/// distance, then tag), and records the query as given.
#[test]
fn json_with_a_query_keeps_the_matches() {
    let text = render_json(&listing(), Some("Sonar"));
    assert!(
        text.starts_with(r#"{"schema":1,"query":"Sonar","repositories":["#),
        "{text}"
    );
    assert!(
        text.contains(r#"{"repository":"saltbox","prefix":"","cache":"cached","tags":["sonarr"]}"#),
        "{text}"
    );
    assert!(
        text.contains(
            r#"{"repository":"sandbox","prefix":"sandbox-","cache":"rebuilt","tags":["sonarr4k"]}"#
        ),
        "{text}"
    );
    let none = render_json(&listing(), Some("zzzzzz"));
    assert!(none.contains(r#""tags":[]"#), "{none}");
}

/// Schema 1's keys, frozen: a field may be added (append it here), never
/// renamed or removed, as scripts read them (spec, `--json`).
#[test]
fn json_schema_1_keeps_its_keys() {
    let mut listing = listing();
    listing.failures.push("x".into());
    let value: serde_json::Value =
        serde_json::from_str(&render_json(&listing, Some("plex"))).expect("JSON");
    // serde_json's map keeps the document's order (`preserve_order`,
    // ADR-034): the keys and their order.
    let keys = |value: &serde_json::Value| -> Vec<String> {
        value.as_object().expect("object").keys().cloned().collect()
    };
    assert_eq!(keys(&value), ["schema", "query", "repositories", "errors"]);
    assert_eq!(value["schema"], 1);
    assert_eq!(
        keys(&value["repositories"][0]),
        ["repository", "prefix", "cache", "tags"]
    );
}
