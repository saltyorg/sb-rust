use super::*;
use sb_cli_core::theme::Palette;

fn theme(profile: Profile) -> Theme {
    Theme::resolve(&Palette::default(), profile)
}

fn listed() -> Heading {
    Heading::new("Sandbox", Role::Service)
        .hint("  8 tags", Role::Muted)
        .hint("  ·  install as ", Role::Muted)
        .hint("sandbox-<tag>", Role::Accent)
}

/// In colour: the name bold in its role, each hint in its own, the
/// rule a `─` across the width in Muted.
#[test]
fn a_heading_draws_its_roles_and_a_rule_across_the_width() {
    let theme = theme(Profile::TrueColor);
    let text = listed().render(&theme, true, 12);
    let name = theme.style(Role::Service).bold();
    let (muted, accent) = (theme.style(Role::Muted), theme.style(Role::Accent));
    assert_eq!(
        text,
        format!(
            "{name}Sandbox{name:#}{muted}  8 tags{muted:#}{muted}  ·  install as {muted:#}\
             {accent}sandbox-<tag>{accent:#}\n{muted}{}{muted:#}\n",
            "─".repeat(12)
        )
    );
    assert!(text.starts_with("\x1b[1m\x1b[38;2;"), "{text:?}");
}

/// The rule takes the role its caller names.
#[test]
fn the_rule_takes_the_role_it_is_given() {
    let theme = theme(Profile::TrueColor);
    let text = Heading::new("System", Role::Service)
        .rule(Role::Border)
        .render(&theme, true, 3);
    let border = theme.style(Role::Border);
    assert!(
        text.ends_with(&format!("\n{border}───{border:#}\n")),
        "{text:?}"
    );
    assert_ne!(border, theme.style(Role::Muted));
}

/// Colour off, or `ascii`: no codes at all, bold included, the rule in
/// `-`; a heading with no hints is its name alone.
#[test]
fn a_plain_heading_has_no_codes_and_a_dashed_rule() {
    for (profile, colour) in [(Profile::TrueColor, false), (Profile::Ascii, true)] {
        let text = listed().render(&theme(profile), colour, 5);
        assert_eq!(
            text, "Sandbox  8 tags  ·  install as sandbox-<tag>\n-----\n",
            "{profile:?}"
        );
    }
    assert_eq!(
        Heading::new("System", Role::Service).render(&theme(Profile::Ascii), true, 2),
        "System\n--\n"
    );
}

/// A rule alone: in its role with colour, `-` without or under
/// `ascii`.
#[test]
fn a_rule_alone_is_one_line_in_its_role() {
    let colour = theme(Profile::TrueColor);
    let muted = colour.style(Role::Muted);
    assert_eq!(
        rule(&colour, Role::Muted, true, 4),
        format!("{muted}────{muted:#}")
    );
    assert_eq!(rule(&colour, Role::Muted, false, 4), "----");
    assert_eq!(rule(&theme(Profile::Ascii), Role::Muted, true, 2), "--");
}
