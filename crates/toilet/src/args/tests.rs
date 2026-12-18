use super::*;

fn args(list: &[&str]) -> Vec<Vec<u8>> {
    list.iter().map(|a| a.as_bytes().to_vec()).collect()
}

#[test]
fn options_and_words_mix() {
    let p = parse(&args(&["Salt", "-f", "big", "box", "-tS"]));
    assert_eq!(
        p.opts,
        [
            Opt::Font(b"big".to_vec()),
            Opt::TermWidth,
            Opt::Mode("smush")
        ]
    );
    assert_eq!(p.words, args(&["Salt", "box"]));
    assert!(p.error.is_none());
}

#[test]
fn a_double_dash_ends_the_options() {
    let p = parse(&args(&["-fbig", "--", "-x", "y"]));
    assert_eq!(p.opts, [Opt::Font(b"big".to_vec())]);
    assert_eq!(p.words, args(&["-x", "y"]));
    assert_eq!(parse(&args(&["-"])).words, args(&["-"]));
}

#[test]
fn long_options_take_prefixes_and_values() {
    assert_eq!(parse(&args(&["--fo=a"])).opts, [Opt::Font(b"a".to_vec())]);
    assert_eq!(
        parse(&args(&["--font", "a"])).opts,
        [Opt::Font(b"a".to_vec())]
    );
    assert_eq!(parse(&args(&["--met"])).opts, [Opt::Metal]);
    assert_eq!(parse(&args(&["--c"])).opts, [Opt::Center]);
}

#[test]
fn errors_read_as_glibcs() {
    let error = |list: &[&str]| parse(&args(list)).error.unwrap();
    assert_eq!(error(&["-z"]), "toilet: invalid option -- 'z'");
    assert_eq!(error(&["-f"]), "toilet: option requires an argument -- 'f'");
    assert_eq!(error(&["--zz"]), "toilet: unrecognized option '--zz'");
    assert_eq!(
        error(&["--f"]),
        "toilet: option '--f' is ambiguous; possibilities: '--font' '--filter'"
    );
    assert_eq!(
        error(&["--f=x"]),
        "toilet: option '--f=x' is ambiguous; possibilities: '--font' '--filter'"
    );
    assert_eq!(
        error(&["--help=x"]),
        "toilet: option '--help' doesn't allow an argument"
    );
    assert_eq!(
        error(&["--font"]),
        "toilet: option '--font' requires an argument"
    );
    // Options before the error still count.
    assert_eq!(parse(&args(&["-t", "-z"])).opts, [Opt::TermWidth]);
}

#[test]
fn atoi_reads_as_c() {
    assert_eq!(atoi(b" 42x"), 42);
    assert_eq!(atoi(b"-5"), -5);
    assert_eq!(atoi(b"abc"), 0);
    assert_eq!(atoi(b"4294967296"), 0);
    assert_eq!(atoi(b"99999999999999999999"), -1);
}
