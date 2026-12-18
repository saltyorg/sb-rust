use super::sgr::{colour_codes, of_kind};
use std::fmt::Write as _;

use super::*;
use sb_cli_core::theme::{Palette, Profile, Role, Theme};

/// Everything the adapters write for every role under `profile`.
fn written(profile: Profile) -> String {
    let theme = Theme::resolve(&Palette::default(), profile);
    Role::ALL.into_iter().fold(String::new(), |mut out, role| {
        let table = table_colour(&theme, role, true)
            .map_or_default(|c| format!("{}x{}", c.get_prefix(), c.get_suffix()));
        let _ = write!(out, "{}{table}", paint(&theme, role, true, "x"));
        out
    })
}

/// bubbles' rounding: half away from zero, clamped to the width.
#[test]
fn bar_fills_round_width_times_ratio_cells() {
    let cells = |ratio: f64, width| filled_cells(ratio, width);
    assert_eq!(cells(0.0, 50), 0);
    assert_eq!(cells(1.0, 50), 50);
    assert_eq!(cells(0.5, 50), 25);
    // 50 × 0.01 is 0.5 in f64, which rounds up, as Go's math.Round.
    assert_eq!(cells(f64::from(1_u8) / 100.0, 50), 1);
    assert_eq!(cells(f64::from(3_u8) / 100.0, 50), 2); // 1.5
    assert_eq!(cells(0.029, 50), 1); // 1.45
    assert_eq!(cells(0.99, 50), 50); // 49.5
    assert_eq!(cells(0.98, 50), 49);
    assert_eq!(cells(1.5, 10), 10);
    assert_eq!(cells(-0.5, 10), 0);
    assert_eq!(cells(f64::NAN, 10), 0);
    assert_eq!(cells(0.5, 0), 0);
}

#[test]
fn bar_draws_filled_cells_in_the_role_and_the_rest_in_faint() {
    let theme = Theme::resolve(&Palette::default(), Profile::TrueColor);
    assert_eq!(
        bar(&theme, Role::Ok, true, 0.4, 10),
        format!(
            "{}{}",
            paint(&theme, Role::Ok, true, "████"),
            paint(&theme, Role::Faint, true, "░░░░░░")
        )
    );
    assert_ne!(
        paint(&theme, Role::Ok, true, "█"),
        paint(&theme, Role::Faint, true, "█")
    );
    assert_eq!(bar(&theme, Role::Problem, false, 0.25, 4), "█░░░");
    assert_eq!(bar(&Theme::plain(), Role::Ok, true, 1.0, 3), "███");
}

/// A colour of the caller's own paints as a role's does; none, or
/// colour off, leaves the text as it is.
#[test]
fn a_resolved_colour_paints_as_a_roles_does() {
    let theme = Theme::resolve(&Palette::default(), Profile::TrueColor);
    let pink = Some(Color::Rgb(anstyle::RgbColor(0xFF, 0x79, 0xD0)));
    assert_eq!(
        paint_colour(pink, true, "k"),
        "\x1b[38;2;255;121;208mk\x1b[0m"
    );
    assert_eq!(
        paint_colour(theme.color(Role::Ok), true, "k"),
        paint(&theme, Role::Ok, true, "k")
    );
    assert_eq!(paint_colour(pink, false, "k"), "k");
    assert_eq!(paint_colour(None, true, "k"), "k");
    assert_eq!(
        bar_colour(&theme, pink, true, 0.5, 4),
        format!(
            "{}{}",
            paint_colour(pink, true, "██"),
            paint(&theme, Role::Faint, true, "░░")
        )
    );
    assert_eq!(bar_colour(&theme, pink, false, 0.5, 4), "██░░");
}

#[test]
fn every_colour_code_is_of_the_profiles_kind() {
    for profile in [Profile::TrueColor, Profile::Ansi256, Profile::Ansi] {
        let codes = colour_codes(&written(profile));
        assert!(!codes.is_empty(), "{profile:?} wrote no colour");
        for params in codes {
            assert!(of_kind(&params, profile), "{profile:?} wrote {params:?}");
        }
    }
}

#[test]
fn every_coloured_role_has_a_table_colour() {
    let theme = Theme::resolve(&Palette::default(), Profile::Ansi256);
    for role in Role::ALL {
        let colour = table_colour(&theme, role, true).expect("a table colour");
        assert!(colour.get_prefix().starts_with("\x1b["), "{role:?}");
    }
}

#[test]
fn ascii_writes_no_escape_codes() {
    assert!(!written(Profile::Ascii).contains('\x1b'));
}

#[test]
fn colour_off_writes_no_escape_codes() {
    let theme = Theme::resolve(&Palette::default(), Profile::TrueColor);
    for role in Role::ALL {
        assert_eq!(paint(&theme, role, false, "x"), "x");
        std::assert_matches!(table_colour(&theme, role, false), None);
    }
}

#[test]
fn ansi_profile_exercises_bright_colours() {
    // console would write these as 38;5;8-15 (why anstyle paints).
    let theme = Theme::resolve(&Palette::default(), Profile::Ansi);
    let bright = Role::ALL
        .into_iter()
        .flat_map(|role| colour_codes(&paint(&theme, role, true, "x")))
        .filter(|params| params.starts_with('9') || params.starts_with("10"))
        .count();
    assert!(
        bright > 0,
        "the default palette has bright colours under ansi"
    );
}
