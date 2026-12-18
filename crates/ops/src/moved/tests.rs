use sb_cli_core::theme::{Palette, Profile};

use super::*;

fn tags(names: &[&str]) -> Vec<String> {
    names.iter().map(ToString::to_string).collect()
}

fn moved(checkout: Checkout, old: &str, new: &str, tags: Option<TagDiff>) -> Moved {
    Moved {
        checkout,
        old: old.repeat(40),
        new: Some(new.repeat(40)),
        tags,
        left: None,
        uncompared: None,
    }
}

/// A checkout left as it is (ops decisions 40 and 41): its HEAD,
/// branch and changes, and no hint, whether or not the other moved.
#[test]
fn a_checkout_left_as_is_names_its_head_branch_and_changes() {
    let plain = Theme::plain();
    let left = |checkout, branch: &str, changes| Moved {
        left: Some(Left {
            branch: branch.to_owned(),
            changes,
        }),
        ..moved(checkout, "e", "e", None)
    };
    assert_eq!(
        render(
            &[
                left(Checkout::Saltbox, "dev-x", 3),
                left(Checkout::Sandbox, "master", 1)
            ],
            true,
            &plain
        ),
        "\nSaltbox  left as is (eeeeeee, dev-x, 3 local changes)\n\
         Sandbox  left as is (eeeeeee, master, 1 local change)\n"
    );
    let block = render(
        &[
            left(Checkout::Saltbox, "HEAD", 0),
            moved(Checkout::Sandbox, "0", "c", None),
        ],
        true,
        &plain,
    );
    assert!(
        block.starts_with(
            "\nSaltbox  left as is (eeeeeee, detached HEAD, no local changes)\n\
             Sandbox  0000000 → ccccccc\n"
        ),
        "{block}"
    );
    // Only Sandbox moved: Sandbox's hint, never Saltbox's.
    assert!(block.contains("Sandbox's files are updated"), "{block}");
    assert!(!block.contains("Saltbox's files"), "{block}");
}

fn diff(added: &[&str], removed: &[&str]) -> TagDiff {
    TagDiff {
        added: tags(added),
        removed: tags(removed),
    }
}

/// The tags each side lacks, each in its own listing's order,
/// Sandbox's with `sandbox-`.
#[test]
fn a_diff_is_the_tags_each_listing_lacks_as_typed() {
    let before = tags(&["always", "hoarder", "plex", "sonarr"]);
    let after = tags(&["tracearr", "always", "karakeep", "plex"]);
    assert_eq!(
        TagDiff::between(Checkout::Sandbox, &before, &after),
        diff(
            &["sandbox-tracearr", "sandbox-karakeep"],
            &["sandbox-hoarder", "sandbox-sonarr"]
        )
    );
    assert_eq!(
        TagDiff::between(Checkout::Saltbox, &before, &after),
        diff(&["tracearr", "karakeep"], &["hoarder", "sonarr"])
    );
    assert!(TagDiff::between(Checkout::Saltbox, &before, &before).is_empty());
}

/// Each line kind of the plain block (the spec's examples), Saltbox
/// first, and the hint only for a finished run.
#[test]
fn each_line_reads_as_the_spec_shows_it() {
    let plain = Theme::plain();
    assert_eq!(render(&[], true, &plain), "");
    let block = [
        moved(Checkout::Saltbox, "a", "e", None),
        moved(
            Checkout::Sandbox,
            "0",
            "c",
            Some(diff(
                &["sandbox-karakeep", "sandbox-tracearr"],
                &["sandbox-hoarder"],
            )),
        ),
    ];
    assert_eq!(
        render(&block, false, &plain),
        "\nSaltbox  aaaaaaa → eeeeeee\nSandbox  0000000 → ccccccc\n  \
         New tags:      sandbox-karakeep, sandbox-tracearr\n  \
         Removed tags:  sandbox-hoarder\n"
    );
    let block = [
        moved(Checkout::Saltbox, "e", "e", None),
        moved(Checkout::Sandbox, "c", "d", Some(TagDiff::default())),
    ];
    assert_eq!(
        render(&block, false, &plain),
        "\nSaltbox  already up to date (eeeeeee)\nSandbox  ccccccc → ddddddd, no tag changes\n"
    );
    // Only removed tags: no New tags line.
    let block = [moved(Checkout::Saltbox, "a", "b", Some(diff(&[], &["x"])))];
    assert_eq!(
        render(&block, false, &plain),
        "\nSaltbox  aaaaaaa → bbbbbbb\n  Removed tags:  x\n"
    );
}

/// H2 when Saltbox moved, with or without Sandbox; Sandbox's own when
/// only Sandbox did; none when nothing moved or the run failed.
#[test]
fn the_hint_follows_what_moved() {
    let plain = Theme::plain();
    let h2 = "\nSaltbox's files are updated; your server and apps are not yet. To apply it:\n  \
              sb install saltbox       your main tag (or mediabox, feederbox, core)\n  \
              sb install core,<apps>   the minimum: core plus the apps you run\n";
    let sandbox = "\nSandbox's files are updated; your Sandbox apps are not yet. To apply it:\n  \
                   sb install sandbox-<app>   each Sandbox app you run\n  \
                   sb install sandbox-roles   the apps you list in sandbox_roles\n";
    let saltbox_moved = moved(Checkout::Saltbox, "a", "b", None);
    let saltbox_still = moved(Checkout::Saltbox, "a", "a", None);
    let sandbox_moved = moved(Checkout::Sandbox, "c", "d", None);
    let sandbox_still = moved(Checkout::Sandbox, "c", "c", None);
    for block in [
        [saltbox_moved.clone(), sandbox_moved.clone()],
        [saltbox_moved.clone(), sandbox_still.clone()],
    ] {
        assert!(render(&block, true, &plain).ends_with(h2));
        assert!(!render(&block, false, &plain).contains("To apply"));
    }
    let only_sandbox = [saltbox_still.clone(), sandbox_moved];
    assert!(render(&only_sandbox, true, &plain).ends_with(sandbox));
    let still = [saltbox_still, sandbox_still];
    assert!(!render(&still, true, &plain).contains("To apply"));
    // Within each hint both descriptions start at one column, three
    // spaces after the longer command, and every line fits 80 columns.
    for (hint, column) in [(h2, 27), (sandbox, 29)] {
        for line in hint.lines() {
            assert!(line.chars().count() <= WIDTH, "{line:?}");
            if line.starts_with("  sb install") {
                assert_eq!(&line[column - 1..column], " ", "{line:?}");
                assert_ne!(&line[column..=column], " ", "{line:?}");
            }
        }
    }
}

/// A list wraps at words under its label, every line within 80
/// columns; one that needs more than two lines keeps as many tags as
/// fit two, then `and <n> more (sb list)`.
#[test]
fn a_long_list_wraps_under_its_label_and_stops_at_two_lines() {
    let plain = Theme::plain();
    let names: Vec<String> = (b'a'..=b'q')
        .map(|letter| format!("sandbox-{}", char::from(letter)))
        .collect();
    let text = list("New tags:", &names, Role::Ok, &plain);
    assert_eq!(
        text,
        "  New tags:      sandbox-a, sandbox-b, sandbox-c, sandbox-d, sandbox-e,\n                 \
         sandbox-f, sandbox-g, sandbox-h, sandbox-i and 8 more (sb list)\n"
    );
    for line in text.lines() {
        assert!(line.chars().count() <= WIDTH, "{line:?}");
    }
    // Ten fit two lines whole: no `more`.
    let text = list("New tags:", &names[..10], Role::Ok, &plain);
    assert_eq!(text.lines().count(), 2, "{text}");
    assert!(!text.contains("more"), "{text}");
    // One that fits one line.
    assert_eq!(
        list("Removed tags:", &names[..1], Role::Warn, &plain),
        "  Removed tags:  sandbox-a\n"
    );
    // A tag wider than the room (none is, in practice) breaks
    // anywhere: the first tag stays, every line within 80 columns.
    let wide = ["x".repeat(200), "y".to_owned()];
    let text = list("New tags:", &wide, Role::Ok, &plain);
    assert!(text.ends_with(" and 1 more (sb list)\n"), "{text}");
    // One such tag alone is shown whole, over as many lines as it needs.
    let text = list("New tags:", &wide[..1], Role::Ok, &plain);
    assert_eq!(text.lines().count(), 4, "{text}");
    for line in text.lines() {
        assert!(line.chars().count() <= WIDTH, "{line:?}");
    }
    assert!(
        text.starts_with(&format!("  New tags:      {}\n", "x".repeat(63))),
        "{text}"
    );
}

/// Escaped tags: a control character in Ansible's output can't reach
/// the terminal.
#[test]
fn a_tag_is_escaped() {
    let text = list(
        "New tags:",
        &tags(&["pl\u{1b}[2Jex"]),
        Role::Ok,
        &Theme::plain(),
    );
    assert!(!text.contains('\u{1b}'), "{text:?}");
}

/// The roles: ids and arrow Muted, new tags Ok, removed Warn, `sb
/// list` and the hint's commands Code.
#[test]
fn the_block_takes_the_themes_roles() {
    let theme = Theme::resolve(&Palette::default(), Profile::TrueColor);
    let style = |role| theme.style(role);
    let (muted, ok, warn, code) = (
        style(Role::Muted),
        style(Role::Ok),
        style(Role::Warn),
        style(Role::Code),
    );
    let block = [
        moved(Checkout::Saltbox, "e", "e", None),
        moved(
            Checkout::Sandbox,
            "a",
            "b",
            Some(diff(&["sandbox-x"], &["sandbox-y"])),
        ),
    ];
    let text = render(&block, true, &theme);
    assert!(
        text.contains(&format!("already up to date ({muted}eeeeeee{muted:#})")),
        "{text:?}"
    );
    assert!(
        text.contains(&format!("Sandbox  {muted}aaaaaaa → bbbbbbb{muted:#}\n")),
        "{text:?}"
    );
    assert!(text.contains(&format!("{ok}sandbox-x{ok:#}")), "{text:?}");
    assert!(
        text.contains(&format!("{warn}sandbox-y{warn:#}")),
        "{text:?}"
    );
    assert!(
        text.contains(&format!(
            "  {code}sb install sandbox-roles{code:#}   the apps"
        )),
        "{text:?}"
    );
    let names: Vec<String> = (0..40).map(|at| format!("tag-{at}")).collect();
    let text = list("New tags:", &names, Role::Ok, &theme);
    // Wrapped by tabled, which closes a colour with its own reset.
    assert!(
        text.contains(&format!("({}sb list", code.render())),
        "{text:?}"
    );
}
