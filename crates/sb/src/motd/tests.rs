use super::*;
use clap::Parser;

#[derive(Parser)]
struct Wrapper {
    #[command(flatten)]
    args: Args,
}

fn parse(args: &[&str]) -> Result<Args, clap::Error> {
    Wrapper::try_parse_from(std::iter::once("motd").chain(args.iter().copied())).map(|w| w.args)
}

#[test]
fn each_section_flag_selects_its_section() {
    for section in Section::ALL {
        let flag = format!("--{}", section.flag());
        let args = parse(&[&flag]).expect("parses");
        assert_eq!(args.options().sections, [section], "{flag}");
        assert!(!args.options().all);
    }
}

#[test]
fn several_section_flags_and_an_update() {
    let args = parse(&["--kernel", "--distro"]).expect("parses");
    assert_eq!(
        args.options().sections,
        [Section::Distribution, Section::Kernel]
    );
    let mut flags = SectionFlags::default();
    let matches = clap::Command::new("motd")
        .args(
            <SectionFlags as clap::Args>::augment_args_for_update(clap::Command::new("x"))
                .get_arguments()
                .cloned(),
        )
        .get_matches_from(["motd", "--gpu"]);
    clap::FromArgMatches::update_from_arg_matches(&mut flags, &matches).unwrap();
    assert_eq!(flags.0, [Section::Gpu]);
}

#[test]
fn all_and_no_flags() {
    assert!(parse(&["--all"]).unwrap().options().all);
    let none = parse(&[]).unwrap().options();
    assert!(!none.all && none.sections.is_empty(), "{none:?}");
}

/// The banner's defaults are sb-go's (`cmd/motd.go:95-99`).
#[test]
fn banner_defaults_are_sb_gos() {
    let args = parse(&[]).unwrap();
    assert_eq!(args.title, "Saltbox");
    assert_eq!(args.banner_type, "peek");
    assert_eq!(args.font.font, "ivrit");
    assert!(!args.font.given);
    assert_eq!(args.banner_file, "");
    assert_eq!(args.banner_file_toilet, "");
    let args = parse(&[
        "--title",
        "T",
        "--type",
        "none",
        "--font",
        "term",
        "--banner-file",
        "f",
        "--banner-file-toilet",
        "-f x",
        "--share",
        "--generate-config",
    ])
    .unwrap();
    assert_eq!(
        (
            args.title.as_str(),
            args.banner_type.as_str(),
            args.font.font.as_str()
        ),
        ("T", "none", "term")
    );
    assert!(args.font.given);
    assert_eq!(
        (args.banner_file.as_str(), args.banner_file_toilet.as_str()),
        ("f", "-f x")
    );
    assert!(args.share && args.generate_config);
}

/// The banner flags reach the library; a font counts as given when
/// the command line names it, even with the default's value.
#[test]
fn banner_flags_become_the_options() {
    let banner = parse(&[]).unwrap().options().banner;
    assert_eq!(
        banner,
        Banner {
            title: "Saltbox".into(),
            kind: "peek".into(),
            font: "ivrit".into(),
            font_given: false,
            file: String::new(),
            file_toilet: String::new(),
        }
    );
    let banner = parse(&[
        "--font",
        "ivrit",
        "--title",
        "T",
        "--type",
        "none",
        "--banner-file",
        "f",
        "--banner-file-toilet",
        "-f x",
    ])
    .unwrap()
    .options()
    .banner;
    assert!(banner.font_given);
    assert_eq!(
        (
            banner.title.as_str(),
            banner.kind.as_str(),
            banner.file.as_str(),
            banner.file_toilet.as_str()
        ),
        ("T", "none", "f", "-f x")
    );
    let mut font = FontFlag::default();
    let matches = clap::Command::new("motd")
        .args(
            <FontFlag as clap::Args>::augment_args_for_update(clap::Command::new("x"))
                .get_arguments()
                .cloned(),
        )
        .get_matches_from(["motd", "--font", "big"]);
    clap::FromArgMatches::update_from_arg_matches(&mut font, &matches).unwrap();
    assert_eq!(
        font,
        FontFlag {
            font: "big".into(),
            given: true
        }
    );
}

/// pflag takes the next word for a value flag even when it starts
/// with `-`.
#[test]
fn value_flags_take_words_starting_with_a_dash() {
    let args = parse(&[
        "--title",
        "-x-",
        "--type",
        "-t",
        "--font",
        "-f",
        "--banner-file",
        "-b",
        "--banner-file-toilet",
        "-f x",
    ])
    .unwrap();
    assert_eq!(
        [
            args.title.as_str(),
            args.banner_type.as_str(),
            args.font.font.as_str(),
            args.banner_file.as_str(),
            args.banner_file_toilet.as_str()
        ],
        ["-x-", "-t", "-f", "-b", "-f x"]
    );
}

/// `--share` reaches the library's options (M47).
#[test]
fn share_reaches_the_options() {
    assert!(!parse(&["--all"]).unwrap().options().share);
    assert!(parse(&["--all", "--share"]).unwrap().options().share);
}

/// No `-v` in motd's own arguments (motd decision 9): sb's tree adds
/// sb-go's hidden one (`verbose`, the maintainer, 2026-11-18), which
/// motd never sees; and no arguments (`cobra.NoArgs`).
#[test]
fn verbose_and_arguments_are_parse_errors() {
    for args in [&["-v"][..], &["--verbose"], &["extra"]] {
        assert!(parse(args).is_err(), "{args:?}");
    }
}
