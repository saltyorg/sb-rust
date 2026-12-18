use super::*;

/// A theme knows the profile it was resolved for; the plain one is
/// `ascii`.
#[test]
fn a_theme_keeps_its_profile() {
    for profile in [
        Profile::TrueColor,
        Profile::Ansi256,
        Profile::Ansi,
        Profile::Ascii,
    ] {
        assert_eq!(
            Theme::resolve(&Palette::default(), profile).profile(),
            profile
        );
    }
    assert_eq!(Theme::plain().profile(), Profile::Ascii);
}

#[test]
fn profiles_follow_sb_go_names() {
    assert_eq!(Profile::parse(None), (Profile::TrueColor, None));
    // sb-go reads an empty value as unset.
    assert_eq!(Profile::parse(Some("")), (Profile::TrueColor, None));
    assert_eq!(
        Profile::parse(Some("truecolor")),
        (Profile::TrueColor, None)
    );
    assert_eq!(Profile::parse(Some("ansi256")), (Profile::Ansi256, None));
    assert_eq!(Profile::parse(Some("ansi")), (Profile::Ansi, None));
    assert_eq!(Profile::parse(Some("ascii")), (Profile::Ascii, None));
}

/// An unknown value means truecolor, as in sb-go, and (unlike sb-go,
/// which is silent) warns.
#[test]
fn an_unknown_profile_warns_and_means_truecolor() {
    let (profile, warning) = Profile::parse(Some("16bit"));
    assert_eq!(profile, Profile::TrueColor);
    assert_eq!(
        warning.as_deref(),
        Some(
            "unknown SB_COLOR_PROFILE \"16bit\" (truecolor, ansi256, ansi, ascii); using truecolor"
        )
    );
}

/// With no file profile, the choice is the environment's alone.
#[test]
fn without_a_file_profile_the_environment_decides() {
    for env in [None, Some(""), Some("ansi"), Some("16bit")] {
        assert_eq!(Profile::choose(env, None), Profile::parse(env));
    }
}

/// The environment beats the theme file (ADR-002); unset, empty or
/// unknown, the file's profile counts.
#[test]
fn the_environment_beats_the_file_unless_it_is_unusable() {
    let file = Some(Profile::Ascii);
    assert_eq!(Profile::choose(Some("ansi"), file), (Profile::Ansi, None));
    assert_eq!(Profile::choose(None, file), (Profile::Ascii, None));
    assert_eq!(Profile::choose(Some(""), file), (Profile::Ascii, None));
    let (profile, warning) = Profile::choose(Some("16bit"), file);
    assert_eq!(profile, Profile::Ascii);
    assert_eq!(
        warning.as_deref(),
        Some(
            "unknown SB_COLOR_PROFILE \"16bit\" (truecolor, ansi256, ansi, ascii); using the theme file's profile"
        )
    );
}

#[test]
fn each_profile_resolves_the_palette_its_own_way() {
    let rgb = anstyle::RgbColor(0xFF, 0x6E, 0x7A);
    assert_eq!(
        Profile::TrueColor.resolve(rgb),
        Some(anstyle::Color::Rgb(rgb))
    );
    assert_eq!(
        Profile::Ansi256.resolve(rgb),
        Some(anstyle::Color::Ansi256(anstyle_lossy::rgb_to_xterm(rgb)))
    );
    assert_eq!(
        Profile::Ansi.resolve(rgb),
        Some(anstyle::Color::Ansi(anstyle_lossy::rgb_to_ansi(
            rgb,
            anstyle_lossy::palette::VGA
        )))
    );
    assert_eq!(Profile::Ascii.resolve(rgb), None);
}

/// The built-in palette is the role-named one the prototypes were
/// reviewed with (proto-theme).
#[test]
fn the_built_in_palette_keeps_the_reviewed_values() {
    let palette = Palette::default();
    assert_eq!(
        palette.get(Role::Problem),
        anstyle::RgbColor(0xFF, 0x6E, 0x7A)
    );
    assert_eq!(palette.get(Role::Ok), anstyle::RgbColor(0x6F, 0xD3, 0x9A));
    assert_eq!(
        palette.get(Role::Muted),
        anstyle::RgbColor(0x8B, 0x95, 0xA7)
    );
}

/// Every role against the reviewed proto-theme value, by name, so two
/// swapped table entries can't pass.
#[test]
fn every_role_keeps_its_reviewed_value() {
    let reviewed: [(Role, u32); Role::ALL.len()] = [
        (Role::Text, 0x00DC_E3EC),
        (Role::Muted, 0x008B_95A7),
        (Role::Faint, 0x0058_6174),
        (Role::Border, 0x003A_4558),
        (Role::Accent, 0x005C_CFE6),
        (Role::OnAccent, 0x000B_1A24),
        (Role::Ok, 0x006F_D39A),
        (Role::Problem, 0x00FF_6E7A),
        (Role::Warn, 0x00F5_B55B),
        (Role::Idle, 0x0084_A9C0),
        (Role::Service, 0x007E_A6FF),
        (Role::ServiceRule, 0x0034_466E),
        (Role::Container, 0x00C4_9BFF),
        (Role::ContainerRule, 0x004F_3D6E),
        (Role::AttentionRule, 0x006A_2E36),
        (Role::Highlight, 0x00E8_C77A),
        (Role::Link, 0x007E_A6FF),
        (Role::Code, 0x00E8_C77A),
        (Role::CodeBg, 0x001C_2430),
        (Role::Accent2, 0x00C4_9BFF),
        (Role::ButtonBg, 0x002A_3446),
        (Role::ButtonDisabledBg, 0x001A_2029),
        (Role::SearchHit, 0x004A_3F12),
        (Role::SelectedFg, 0x00FF_FFFF),
        (Role::SelectedBg, 0x0024_405E),
    ];
    let palette = Palette::default();
    for (role, hex) in reviewed {
        let [_, r, g, b] = hex.to_be_bytes();
        assert_eq!(
            palette.get(role),
            anstyle::RgbColor(r, g, b),
            "{}",
            role.name()
        );
    }
}

/// The table is indexed by role, so the two orders must agree.
#[test]
fn roles_index_their_own_place() {
    assert!(
        Role::ALL
            .iter()
            .enumerate()
            .all(|(i, role)| role.index() == i)
    );
}

/// A pinned 16-colour result, so an anstyle-lossy upgrade that changes
/// the mapping is noticed: the problem red is bright red (SGR 91).
#[test]
fn problem_red_is_bright_red_in_sixteen_colours() {
    assert_eq!(
        Profile::Ansi.resolve(anstyle::RgbColor(0xFF, 0x6E, 0x7A)),
        Some(anstyle::Color::Ansi(anstyle::AnsiColor::BrightRed))
    );
}

/// Under 16 colours the built-in palette takes the reviewed pick for
/// each role, by name (term-ui Task 12; ADR-006): nearest-colour
/// matching put OK, idle, container and `accent_2` on muted text's grey.
/// Each pick is tied to the nearest match of the colour it was chosen
/// for, so changing a built-in colour fails here until its pick is
/// reviewed too.
#[test]
fn sixteen_colours_use_the_reviewed_pick_per_role() {
    use anstyle::AnsiColor::*;
    // (role, nearest VGA match of its built-in colour, pick)
    let reviewed: [(Role, anstyle::AnsiColor, anstyle::AnsiColor); Role::ALL.len()] = [
        (Role::Text, BrightWhite, BrightWhite),
        (Role::Muted, White, White),
        (Role::Faint, BrightBlack, BrightBlack),
        (Role::Border, BrightBlack, BrightBlack),
        (Role::Accent, BrightCyan, BrightCyan),
        (Role::OnAccent, Black, Black),
        (Role::Ok, White, BrightGreen),
        (Role::Problem, BrightRed, BrightRed),
        (Role::Warn, BrightYellow, BrightYellow),
        (Role::Idle, White, Cyan),
        (Role::Service, BrightBlue, BrightBlue),
        (Role::ServiceRule, BrightBlack, Blue),
        (Role::Container, White, BrightMagenta),
        (Role::ContainerRule, BrightBlack, Magenta),
        (Role::AttentionRule, BrightBlack, Red),
        (Role::Highlight, BrightYellow, BrightYellow),
        (Role::Link, BrightBlue, BrightBlue),
        (Role::Code, BrightYellow, BrightYellow),
        (Role::CodeBg, Black, Black),
        (Role::Accent2, White, BrightMagenta),
        (Role::ButtonBg, BrightBlack, BrightBlack),
        (Role::ButtonDisabledBg, Black, Black),
        (Role::SearchHit, BrightBlack, Yellow),
        (Role::SelectedFg, BrightWhite, BrightWhite),
        (Role::SelectedBg, BrightBlack, Blue),
    ];
    let roles: Vec<_> = reviewed.iter().map(|(role, _, _)| *role).collect();
    assert_eq!(roles, Role::ALL, "every role once, in order");
    let palette = Palette::default();
    let theme = Theme::resolve(&palette, Profile::Ansi);
    for (role, nearest, pick) in reviewed {
        assert_eq!(
            Profile::Ansi.resolve(palette.get(role)),
            Some(anstyle::Color::Ansi(nearest)),
            "{}: built-in colour changed; review its pick",
            role.name()
        );
        assert_eq!(
            theme.color(role),
            Some(anstyle::Color::Ansi(pick)),
            "{}",
            role.name()
        );
    }
}

/// The roles a status or a list tells apart never share a colour under
/// 16 colours.
#[test]
fn status_roles_stay_apart_in_sixteen_colours() {
    let theme = Theme::resolve(&Palette::default(), Profile::Ansi);
    let roles = [
        Role::Muted,
        Role::Ok,
        Role::Problem,
        Role::Warn,
        Role::Idle,
        Role::Service,
        Role::Container,
    ];
    let colours: std::collections::HashSet<_> = roles.iter().map(|&r| theme.color(r)).collect();
    assert_eq!(colours.len(), roles.len(), "{colours:?}");
}

/// A role a theme file sets to another colour keeps the nearest match:
/// the pick belongs to the role on its built-in colour.
#[test]
fn an_overridden_role_keeps_the_nearest_match() {
    let mut palette = Palette::default();
    let red = anstyle::RgbColor(0xFF, 0x6E, 0x7A);
    palette.set(Role::Ok, red);
    let theme = Theme::resolve(&palette, Profile::Ansi);
    assert_eq!(theme.color(Role::Ok), Profile::Ansi.resolve(red));
    assert_eq!(
        theme.color(Role::Ok),
        Some(anstyle::Color::Ansi(anstyle::AnsiColor::BrightRed))
    );
}

/// Under `ansi256` a role a theme file sets to another colour is
/// converted at run time, not given the built-in colour's pick.
#[test]
fn an_overridden_role_is_converted_in_256_colours() {
    let mut palette = Palette::default();
    let red = anstyle::RgbColor(0xFF, 0x6E, 0x7A);
    palette.set(Role::Ok, red);
    let theme = Theme::resolve(&palette, Profile::Ansi256);
    assert_eq!(theme.color(Role::Ok), Profile::Ansi256.resolve(red));
    assert_ne!(
        theme.color(Role::Ok),
        Some(anstyle::Color::Ansi256(XTERM[Role::Ok.index()]))
    );
}

/// The other profiles never use the 16-colour picks: every role
/// resolves as its colour does on its own (ansi256's picks, made at
/// compile time, are that same conversion).
#[test]
fn other_profiles_resolve_every_role_directly() {
    let palette = Palette::default();
    for profile in [Profile::TrueColor, Profile::Ansi256, Profile::Ascii] {
        let theme = Theme::resolve(&palette, profile);
        for role in Role::ALL {
            assert_eq!(
                theme.color(role),
                profile.resolve(palette.get(role)),
                "{profile:?} {}",
                role.name()
            );
        }
    }
}

/// Every role has a unique config name (the theme file uses them).
#[test]
fn role_names_are_unique() {
    let mut names: Vec<_> = Role::ALL.iter().map(|r| r.name()).collect();
    names.sort_unstable();
    names.dedup();
    assert_eq!(names.len(), Role::ALL.len());
}

/// Background roles resolve too (`color`, not only foreground `style`).
#[test]
fn colour_gives_any_role_including_backgrounds() {
    let theme = Theme::resolve(&Palette::default(), Profile::TrueColor);
    assert_eq!(
        theme.color(Role::SelectedBg),
        Some(anstyle::Color::Rgb(anstyle::RgbColor(0x24, 0x40, 0x5E)))
    );
    assert_eq!(Theme::plain().color(Role::SelectedBg), None);
}

#[test]
fn a_plain_theme_has_no_colour() {
    assert_eq!(Theme::plain().style(Role::Problem), anstyle::Style::new());
}
