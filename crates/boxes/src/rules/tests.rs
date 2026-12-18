use super::*;

fn chars(s: &str) -> Vec<char> {
    s.chars().collect()
}

/// `replace` on `text`, globally unless `once`.
fn sub(pattern: &str, with: &str, text: &str) -> Result<String, String> {
    let budget = Budget::new(MAX_WORK);
    compile(&chars(pattern), &chars(with), true)?
        .replace(text, &budget)
        .map_err(|fail| match fail {
            Fail::Reason(why) => why,
            other => format!("{other:?}"),
        })
}

#[test]
fn classes_are_pcre2s_ascii_ones() {
    assert_eq!(
        translate(&chars(r"\d\D\w\W\s\S")),
        "[0-9][^0-9][0-9A-Za-z_][^0-9A-Za-z_][\\t\\n\\x0B\\x0C\\r ][^\\t\\n\\x0B\\x0C\\r ]"
    );
    assert_eq!(translate(&chars(r"[\d_\w]")), "[0-9_0-9A-Za-z_]");
    assert_eq!(translate(&chars(r"[^\W]")), "[^[^0-9A-Za-z_]]");
    assert_eq!(
        translate(&chars(r"[]\d]")),
        "[]0-9]",
        "a ] first is a literal one"
    );
    assert_eq!(translate(&chars(r"[^]x]\d")), "[^]x][0-9]");
    assert_eq!(translate(&chars(r"\e\a\.")), r"\x1B\x07\.");
    assert_eq!(
        translate(&chars("x\\")),
        "x\\",
        "a trailing backslash stays for the engine"
    );
    assert_eq!(
        sub(r"\d", "#", "a١2").unwrap(),
        "a١#",
        "an Arabic-Indic digit isn't \\d"
    );
    assert_eq!(sub(r"\w+", "w", "été x").unwrap(), "éwé w");
    assert_eq!(sub(r"\h", "_", "a\u{3000}b c").unwrap(), "a_b_c");
    assert_eq!(sub(r"\H", "_", "a b").unwrap(), "_ _");
    assert_eq!(sub(r"\v", "|", "a\u{2028}b").unwrap(), "a|b");
    assert_eq!(sub(r"\V", "-", "a\u{2028}").unwrap(), "-\u{2028}");
}

#[test]
fn word_boundaries_are_ascii() {
    assert_eq!(sub(r"\b", "|", "ab é").unwrap(), "|ab| é");
    assert_eq!(sub(r"\B", "_", "abc").unwrap(), "a_b_c");
}

/// A result of exactly [`MAX_RESULT`] bytes is kept, one byte more
/// fails (boxes spec, "Limits"): the text before the match copied, then
/// written again by `` $` ``.
#[test]
fn a_result_may_reach_max_result_but_not_pass_it() {
    let half = MAX_RESULT / 2;
    let text = format!("{}a", "b".repeat(half));
    assert_eq!(sub("a", "$`", &text).map(|r| r.len()), Ok(MAX_RESULT));
    let text = format!("{}a", "b".repeat(half + 1));
    assert_eq!(sub("a", "$`", &text), Err("TooLarge".to_owned()));
}

#[test]
fn replacements_in_extended_syntax() {
    assert_eq!(
        sub(
            "(a)(b)?",
            "[$1|${2:-none}|${2:+set:unset}|${1:+one}|${2:+two}]",
            "ac"
        )
        .unwrap(),
        "[a|none|unset|one|]c"
    );
    assert_eq!(
        sub("(?<w>[a-z]+)", "$w-${w}-$<w>", "ab").unwrap(),
        "ab-ab-ab"
    );
    assert_eq!(sub("b", "[$&|$`|$'|$_]", "abc").unwrap(), "a[b|a|c|abc]c");
    assert_eq!(
        sub("(a)", r"\1\g<1>\g<0>$*MARK${*MARK}", "a").unwrap(),
        "aaa"
    );
    assert_eq!(
        sub(
            "x",
            r"\x41\x{263a}\x\t\n\r\f\a\e\b\v\$\\\cA\o{101}\101\0",
            "x"
        )
        .unwrap(),
        "A\u{263a}\0\t\n\r\u{c}\u{7}\u{1b}\u{8}\u{b}$\\\u{1}AA\0"
    );
    assert_eq!(
        sub("x", r"\Q$1\E$0\Qa", "xx").unwrap(),
        "$1xa\\Q$1xa",
        "\\Q goes on to the next match"
    );
    assert_eq!(
        sub(
            "(a)(b)(c)(d)(e)(f)(g)(h)(i)(j)(k)",
            r"\11-\10-\12",
            "abcdefghijk"
        )
        .unwrap(),
        "k-j-\n"
    );
}

#[test]
fn case_forcing_as_pcre2_10_46() {
    assert_eq!(
        sub("ab", r"\u$0 \U$0\E \l\U$0 \Lx\Ey", "ab").unwrap(),
        "Ab AB aB xy"
    );
    assert_eq!(
        sub("(\\w+) (\\w+)", r"\U\l$1\E \u\L$2 \L\u$1", "aB cD").unwrap(),
        "aB Cd AB"
    );
    assert_eq!(
        sub("ab", r"\u", "ab").unwrap(),
        "",
        "forcing with nothing after it"
    );
    assert_eq!(
        sub("ab", r"\l\U", "ab").unwrap(),
        "",
        "\\l\\U at the end isn't one"
    );
    assert_eq!(
        sub("é", r"\U$0", "é").unwrap(),
        "é",
        "case forcing is ASCII"
    );
    assert_eq!(sub("a", "$$", "a").unwrap(), "$");
}

#[test]
fn replacement_faults_are_pcre2s() {
    let fault = |with: &str| sub("(a)", with, "a").unwrap_err();
    assert_eq!(fault("$2"), UNKNOWN);
    assert_eq!(fault("$12"), UNKNOWN);
    assert_eq!(fault("${x}"), UNKNOWN);
    assert_eq!(fault("$<1>"), UNKNOWN);
    assert_eq!(fault(r"\g<x>"), UNKNOWN);
    assert_eq!(fault("$"), BAD_REPLACEMENT);
    assert_eq!(fault("${}"), BAD_REPLACEMENT);
    assert_eq!(fault("$<"), BAD_REPLACEMENT);
    assert_eq!(fault("$<w"), BAD_REPLACEMENT);
    assert_eq!(fault("${*X}"), BAD_REPLACEMENT);
    assert_eq!(fault("${*MARK"), UNCLOSED);
    assert_eq!(fault("${1"), UNCLOSED);
    assert_eq!(fault("${1:x}"), BAD_SUBSTITUTION);
    assert_eq!(fault("${1:-x"), UNCLOSED);
    assert_eq!(fault("${1:+a:b"), UNCLOSED);
    assert_eq!(fault("\\"), BAD_ESCAPE);
    assert_eq!(fault(r"\k"), BAD_ESCAPE);
    assert_eq!(fault(r"\d"), BAD_ESCAPE);
    assert_eq!(fault(r"\c"), BAD_ESCAPE);
    assert_eq!(fault(r"\g1"), BAD_ESCAPE);
    assert_eq!(fault(r"\g<>"), BAD_ESCAPE);
    assert_eq!(fault(r"\g<1x>"), BAD_ESCAPE);
    assert_eq!(
        fault(r"${1:+\g<x>:y}"),
        UNKNOWN,
        "a name is looked up where it's used"
    );
    assert_eq!(fault(r"\x{41"), BAD_ESCAPE);
    assert_eq!(fault(r"\x{zz}"), BAD_ESCAPE);
    assert_eq!(fault(r"\o{9}"), BAD_ESCAPE);
    assert_eq!(
        fault(r"${1:+\k:x}"),
        BAD_ESCAPE,
        "an escape in a text is checked where it ends"
    );
    assert_eq!(sub("(x)?a", "$1", "a").unwrap_err(), UNSET);
    assert_eq!(sub("(x)?a", r"\1", "a").unwrap_err(), UNSET);
    // A replacement's fault shows only when something matches.
    assert_eq!(sub("z", r"\k", "a").unwrap(), "a");
    let deep = format!("{}x{}", "${1:+".repeat(12), "}".repeat(12));
    assert_eq!(fault(&deep), BAD_REPLACEMENT, "ten nested texts at most");
}

#[test]
fn empty_matches_step_on_as_pcre2_does() {
    assert_eq!(sub("x*", "-", "abc").unwrap(), "-a-b-c-");
    assert_eq!(sub("x*", "-", "xab").unwrap(), "--a-b-");
    assert_eq!(sub("a??", "<$0>", "ab").unwrap(), "<><a><>b<>");
    assert_eq!(
        sub("^", ">", "ab").unwrap(),
        ">ab",
        "an anchor can't match again"
    );
    assert_eq!(sub("", "-", "é").unwrap(), "-é-");
}

#[test]
fn once_replaces_the_first_match() {
    let rule = compile(&chars("o"), &chars("0"), false).unwrap();
    assert_eq!(rule.replace("foo", &Budget::new(MAX_WORK)).unwrap(), "f0o");
}

#[test]
fn engine_faults() {
    assert!(
        compile(&chars("(a"), &chars(""), true)
            .unwrap_err()
            .contains("Opening parenthesis")
    );
    let slow = sub(r"^(a|a)+\1b", "x", &"a".repeat(40)).unwrap_err();
    assert!(slow.contains("backtracking"), "{slow}");
}
