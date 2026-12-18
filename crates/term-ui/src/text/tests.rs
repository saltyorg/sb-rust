#[test]
fn fit_cuts_at_the_width_with_an_ellipsis() {
    assert_eq!(super::fit("roles/a.yml", 20), "roles/a.yml");
    assert_eq!(super::fit("roles/abcdef.yml", 8), "roles/a…");
    assert_eq!(
        console::measure_text_width(&super::fit("日本語のファイル", 7)),
        7
    );
}

use super::{DisplayText, wrap_line};

/// The fast path takes exactly the text the parser leaves as it is:
/// valid UTF-8 with no control character but newline. Each class at
/// its edges: space and `~` in; 0x1F, DEL and C1 (U+0080 to U+009F)
/// out; U+00A0 in.
#[test]
fn only_plain_text_takes_the_fast_path() {
    let plain = [
        "",
        "a",
        " ~",
        "é 日 “quoted” 👍",
        "a\nb",
        "a\n",
        "\n\n",
        "x\u{a0}y",
    ];
    for text in plain {
        assert!(super::plain(text.as_bytes()).is_some(), "{text:?}");
    }
    let loud: [&[u8]; 16] = [
        b"a\x1b[31m",
        b"a\rb",
        b"a\tb",
        b"\x00",
        b"\x1f",
        b"\x7f",
        "\u{80}".as_bytes(),
        "\u{9b}".as_bytes(),
        "\u{9f}".as_bytes(),
        b"\xff",
        b"a\xe2\x80",
        // Overlong forms of ESC and CSI, a surrogate, past U+10FFFF, a
        // lone continuation byte: invalid UTF-8, which std refuses.
        b"\xc0\x9b",
        b"\xe0\x80\x9b",
        b"\xed\xa0\x80",
        b"\xf4\x90\x80\x80",
        b"\x80",
    ];
    for bytes in loud {
        assert!(super::plain(bytes).is_none(), "{bytes:?}");
    }
}

/// The fast path makes exactly what the full parse makes: over random
/// byte strings built from what the parser acts on (escapes, CR, tab,
/// C0, DEL, C1 in both forms, broken UTF-8) and any byte at all, and
/// over plain text, in colour or not, from column 0 or 3. fastrand's
/// seeded generator
/// (<https://docs.rs/fastrand/2.5.0/fastrand/struct.Rng.html#method.with_seed>);
/// why not proptest, it isn't a dependency (adding one goes to the
/// maintainer first). A failure prints its bytes.
#[test]
fn the_fast_path_matches_the_full_parse() {
    let mut rng = fastrand::Rng::with_seed(0x9e37_79b9_7f4a_7c15);
    let loud: &[&[u8]] = &[
        b"a",
        b" ",
        b"\n",
        b"\r",
        b"\t",
        b"\x1b",
        b"[",
        b"31",
        b";",
        b"m",
        b"]",
        b"\x07",
        b"\x7f",
        b"\x00",
        "\u{9b}".as_bytes(),
        b"\xc2",
        b"\x9c",
        "“".as_bytes(),
        "é".as_bytes(),
        "日".as_bytes(),
        b"\xff",
        b"\xe2\x80",
    ];
    let plain: &[&[u8]] = &[
        b"a",
        b"Z",
        b" ",
        b"~",
        b"\n",
        "é".as_bytes(),
        "日".as_bytes(),
        "“".as_bytes(),
        "\u{a0}".as_bytes(),
        "👍".as_bytes(),
        b"0123456789",
    ];
    let mut fast = 0;
    for round in 0..20_000 {
        let is_loud = round % 2 == 0;
        let pieces = if is_loud { loud } else { plain };
        let mut bytes = Vec::new();
        for _ in 0..rng.usize(..48) {
            // In the loud rounds, one choice in a dozen is any byte.
            if is_loud && rng.usize(..12) == 0 {
                bytes.push(rng.u8(..));
            } else {
                bytes.extend_from_slice(pieces[rng.usize(..pieces.len())]);
            }
        }
        fast += usize::from(super::plain(&bytes).is_some());
        for colour in [false, true] {
            for column in [0, 3] {
                assert_eq!(
                    DisplayText::from_bytes_at(&bytes, colour, column),
                    DisplayText::parse_full(&bytes, colour, column, None).0,
                    "{bytes:?}"
                );
            }
        }
    }
    // Both paths ran: the plain rounds, half of them, take the fast one.
    assert!((10_000..20_000).contains(&fast), "{fast}");
}

/// The same, for every byte and every pair of bytes, inside plain text
/// and at its ends: each C0 and C1 byte, each C2 pair and each broken
/// sequence, none left to chance.
#[test]
fn every_byte_and_pair_matches_the_full_parse() {
    let check = |bytes: &[u8]| {
        for colour in [false, true] {
            assert_eq!(
                DisplayText::from_bytes_at(bytes, colour, 3),
                DisplayText::parse_full(bytes, colour, 3, None).0,
                "{bytes:?}"
            );
        }
    };
    for a in 0..=u8::MAX {
        check(&[a]);
        check(&[b'x', a, b'\n', b'y']);
        for b in 0..=u8::MAX {
            check(&[b'x', a, b, b'\n']);
        }
    }
}

/// Wrapping counts display width: colour codes count nothing and stay
/// whole on each piece, a wide character counts two; no piece starts
/// or ends with the space it was broken at (ui-L4).
#[test]
fn wrapped_lines_are_measured_in_display_width() {
    let red = "\x1b[31mred red red red\x1b[0m";
    let pieces = wrap_line(red, 7, true);
    let plain: Vec<String> = pieces
        .iter()
        .map(|p| console::strip_ansi_codes(p).into_owned())
        .collect();
    // tabled carries the break's space to the next piece, so it
    // breaks a column early: "red" alone, then "red".
    assert_eq!(plain, ["red red", "red", "red"], "{pieces:?}");
    assert!(
        pieces.iter().all(|p| p.starts_with("\x1b[31m")),
        "{pieces:?}"
    );
    let wide = "漢字漢字 漢字漢字漢字";
    let pieces = wrap_line(wide, 6, true);
    assert!(
        pieces.iter().all(|p| console::measure_text_width(p) <= 6),
        "{pieces:?}"
    );
    assert_eq!(pieces.concat(), "漢字漢字 漢字漢字漢字", "{pieces:?}");
    assert_eq!(wrap_line("fits", 4, true), ["fits"]);
}

/// A line's own spaces stay: one that fits comes back as it is, blank
/// or indented, and a wrapped one keeps its indent on its first piece;
/// only the spaces at a break go.
#[test]
fn a_lines_own_indent_and_blank_lines_stay() {
    assert_eq!(wrap_line("    ^ here", 40, true), ["    ^ here"]);
    assert_eq!(wrap_line("", 40, true), [""]);
    assert_eq!(wrap_line("   ", 40, true), ["   "]);
    // A blank line wider than the width is still one blank row.
    assert_eq!(wrap_line(&" ".repeat(100), 10, true), [""]);
    assert_eq!(wrap_line(&" ".repeat(100), 10, false), [""]);
    assert_eq!(
        wrap_line("  key: one two three", 10, true),
        ["  key: one", "two three"]
    );
}

/// The lines of `text` sanitized with `colour`.
fn shown(text: &str, colour: bool) -> Vec<String> {
    shown_bytes(text.as_bytes(), colour)
}

fn shown_bytes(bytes: &[u8], colour: bool) -> Vec<String> {
    DisplayText::from_bytes(bytes, colour)
        .lines()
        .map(str::to_owned)
        .collect()
}

/// A kept SGR is the input's own bytes, colon forms included; 8-bit
/// CSI becomes its 7-bit form.
#[test]
fn sgr_is_kept_byte_exact_with_colour() {
    for sgr in [
        "\x1b[38:2::10:20:30m",
        "\x1b[38;5;196m",
        "\x1b[1;4:3m",
        "\x1b[m",
        "\x1b[0m",
        "\x1b[007;;m",
    ] {
        let text = format!("a{sgr}b");
        assert_eq!(shown(&text, true), [text.as_str()], "{sgr:?}");
    }
    assert_eq!(
        shown("a\u{9b}38:2::10:20:30mb\u{9b}0m", true),
        ["a\x1b[38:2::10:20:30mb\x1b[0m"]
    );
}

#[test]
fn sgr_is_dropped_without_colour() {
    assert_eq!(shown("a\x1b[38:2::10:20:30mb\x1b[0m", false), ["ab"]);
    assert_eq!(shown("a\u{9b}31mb\u{9b}m", false), ["ab"]);
}

/// OSC (title, OSC 8 link, OSC 52 clipboard) goes with its payload,
/// ended by BEL or ST, colour on or off.
#[test]
fn osc_is_dropped_with_its_payload() {
    for colour in [true, false] {
        assert_eq!(shown("a\x1b]0;title\x07b", colour), ["ab"]);
        assert_eq!(
            shown(
                "a\x1b]8;;https://example.test\x1b\\link\x1b]8;;\x1b\\b",
                colour
            ),
            ["alinkb"]
        );
        assert_eq!(shown("a\x1b]52;c;ZGF0YQ==\x07b", colour), ["ab"]);
        assert_eq!(shown("a\u{9d}0;title\x07b", colour), ["ab"]);
        assert_eq!(shown("a\u{9d}52;c;ZGF0YQ==\x1b\\b", colour), ["ab"]);
    }
}

#[test]
fn dcs_is_dropped_with_its_payload() {
    for colour in [true, false] {
        assert_eq!(shown("a\x1bP1$qm\x1b\\b", colour), ["ab"]);
        assert_eq!(shown("a\x1bPq#0;2;0;0;0#0~~@@\x1b\\b", colour), ["ab"]);
        assert_eq!(shown("a\u{90}1$qm\x1b\\b", colour), ["ab"]);
    }
}

/// APC, PM and SOS: the parser's string state ignores all up to ST.
#[test]
fn apc_pm_and_sos_are_dropped_with_their_payloads() {
    for colour in [true, false] {
        for intro in ["\x1b_", "\x1b^", "\x1bX", "\u{9f}", "\u{9e}", "\u{98}"] {
            let text = format!("a{intro}Gf=24,payload\x1b\\b");
            assert_eq!(shown(&text, colour), ["ab"], "{intro:?}");
        }
    }
}

/// Cursor moves, erases, modes and queries go, 7-bit and 8-bit.
#[test]
fn cursor_and_mode_csis_are_dropped() {
    for code in [
        "[2J", "[1A", "[10;5H", "[K", "[?25l", "[?1049h", "[6n", "[>c", "[c", "[4h", "[1 q",
        "[2\"q", "[1;31x",
    ] {
        let seven = format!("a\x1b{code}b");
        let eight = format!("a\u{9b}{}b", &code[1..]);
        assert_eq!(shown(&seven, true), ["ab"], "{seven:?}");
        assert_eq!(shown(&eight, true), ["ab"], "{eight:?}");
    }
}

/// Other escapes (`ESC 7`, `ESC c`, charset designations) go too.
#[test]
fn plain_escapes_are_dropped() {
    for code in [
        "\x1b7", "\x1b8", "\x1bc", "\x1b(0", "\x1b#8", "\x1bM", "\x1b=",
    ] {
        let text = format!("a{code}b");
        assert_eq!(shown(&text, true), ["ab"], "{code:?}");
    }
}

/// The parser keeps 32 parameters; past that it flags the CSI
/// ignored, and an ignored SGR is dropped.
#[test]
fn a_csi_past_the_parameter_limit_is_dropped() {
    let at_limit = format!("\x1b[{}m", vec!["1"; 32].join(";"));
    let past = format!("\x1b[{}m", vec!["1"; 33].join(";"));
    assert_eq!(
        shown(&format!("a{at_limit}b"), true),
        [format!("a{at_limit}b")]
    );
    assert_eq!(shown(&format!("a{past}b"), true), ["ab"]);
    let past_eight = format!("\u{9b}{}m", vec!["1"; 33].join(";"));
    assert_eq!(shown(&format!("a{past_eight}b"), true), ["ab"]);
}

/// Only `ESC [ [0-9;:]* m` is SGR: a private marker or an
/// intermediate makes it something else.
#[test]
fn only_plain_parameters_make_an_sgr() {
    for code in ["[?1m", "[>1m", "[=1m", "[<1m", "[1 m", "[1$m", "[1\"m"] {
        let seven = format!("a\x1b{code}b");
        let eight = format!("a\u{9b}{}b", &code[1..]);
        assert_eq!(shown(&seven, true), ["ab"], "{seven:?}");
        assert_eq!(shown(&eight, true), ["ab"], "{eight:?}");
    }
}

/// Tab and newline are kept, CR follows its rule; every other C0
/// control, and DEL, is dropped.
#[test]
fn other_c0_controls_and_del_are_dropped() {
    for byte in (0x00..0x20u8).chain([0x7f]) {
        if matches!(byte, b'\t' | b'\n' | b'\r' | 0x1b) {
            continue;
        }
        let bytes = [b'a', byte, b'b'];
        assert_eq!(shown_bytes(&bytes, true), ["ab"], "{byte:#04x}");
    }
}

/// The C1 code points other than the six that start a sequence go
/// (NEL, IND, ST among them); raw 0x80 to 0x9F bytes are invalid
/// UTF-8 and show as U+FFFD.
#[test]
fn c1_controls_are_dropped() {
    for code in 0x80..0xa0u32 {
        if matches!(code, 0x90 | 0x98 | 0x9b | 0x9d | 0x9e | 0x9f) {
            continue;
        }
        let c = char::from_u32(code).expect("a C1 code point");
        assert_eq!(shown(&format!("a{c}b"), true), ["ab"], "{code:#x}");
    }
    for byte in 0x80..0xa0u8 {
        let bytes = [b'a', byte, b'b'];
        assert_eq!(shown_bytes(&bytes, true), ["a\u{fffd}b"], "{byte:#04x}");
    }
}

/// A non-ASCII character inside a string sequence is payload, even
/// when its UTF-8 holds a byte the parser's string states read as the
/// 8-bit ST (0x9C: “, Ü, ✓, М). Every two-byte character, and three-
/// and four-byte samples, after every string introducer, terminated
/// and not.
#[test]
fn non_ascii_text_never_ends_a_string() {
    let chars = ('\u{a0}'..='\u{7ff}')
        .chain('\u{2000}'..='\u{20ff}')
        .chain('\u{2700}'..='\u{27ff}')
        .chain('\u{7700}'..='\u{77ff}')
        .chain(['\u{1f642}', '\u{1009c}']);
    let intros = [
        "\x1b]0;", "\x1bP1$q", "\x1b_", "\x1b^", "\x1bX", "\u{9d}0;", "\u{90}", "\u{9f}", "\u{9e}",
        "\u{98}",
    ];
    for c in chars {
        for intro in intros {
            for colour in [true, false] {
                let ended = format!("a{intro}x{c}LEAK\x1b\\b");
                assert_eq!(shown(&ended, colour), ["ab"], "{ended:?}");
                let open = format!("a{intro}x{c}LEAK\nnext");
                assert_eq!(shown(&open, colour), ["a"], "{open:?}");
            }
        }
    }
}

/// Non-ASCII text inside a CSI makes it no SGR; outside sequences it is
/// printed as itself.
#[test]
fn non_ascii_text_in_a_csi_drops_it() {
    assert_eq!(shown("a\x1b[3✓1mb", true), ["ab"]);
    assert_eq!(shown("a\x1b[3Ü1mb", true), ["ab"]);
    assert_eq!(shown("“✓Üм\u{1009c}”", true), ["“✓Üм\u{1009c}”"]);
}

/// CAN and SUB end a sequence, as in the DEC model.
#[test]
fn can_and_sub_end_a_sequence() {
    assert_eq!(shown("a\x1b]0;title\x18b", true), ["ab"]);
    assert_eq!(shown("a\x1b_payload\x1ab", true), ["ab"]);
}

/// An unterminated string sequence takes the rest of the text, newlines
/// included: its payload is never shown.
#[test]
fn an_unterminated_string_takes_the_rest() {
    assert_eq!(shown("a\x1b]52;c;payload\nsecond", true), ["a"]);
    assert_eq!(shown("a\x1b_payload\nsecond", true), ["a"]);
    assert_eq!(shown("a\x1b[31", true), ["a"]);
}

/// CR: trailing ones are ignored, then the text after the last one is
/// kept (progress output); a dropped sequence after it counts as text.
#[test]
fn carriage_return_keeps_what_follows_the_last_one() {
    assert_eq!(shown("10%\r50%\r100%", true), ["100%"]);
    assert_eq!(shown("10%\r50%\r", true), ["50%"]);
    assert_eq!(shown("10%\r50%\r\r", true), ["50%"]);
    assert_eq!(shown("a\r\nb\r\n", true), ["a", "b"]);
    assert_eq!(shown("abc\r\x1b[K", true), [""]);
    assert_eq!(shown("abc\r\x07", true), [""]);
    assert_eq!(shown("abc\r\x1b[32mok", true), ["\x1b[32mok"]);
    assert_eq!(shown("abc\r\tx", true), ["        x"]);
    // A CR inside a string's payload is payload.
    assert_eq!(shown("abc\x1b]0;t\rx\x07d", true), ["abcd"]);
}

#[test]
fn invalid_utf8_is_decoded_lossily() {
    assert_eq!(shown_bytes(b"a\xffb", true), ["a\u{fffd}b"]);
    assert_eq!(shown_bytes(b"a\xe2\x82", true), ["a\u{fffd}"]);
    assert_eq!(shown("é漢🙂", true), ["é漢🙂"]);
}

/// Bidi and zero-width characters pass unmarked (journal decision 2).
#[test]
fn bidi_and_zero_width_pass() {
    assert_eq!(shown("a\u{202e}b\u{200b}c", true), ["a\u{202e}b\u{200b}c"]);
}

/// Newline splits lines, a final one adds none, and empty text is one
/// empty line; `as_str` holds the lines joined by newlines.
#[test]
fn newlines_split_lines() {
    let text = DisplayText::from_bytes(b"a\n\nb\n", true);
    assert_eq!(text.lines().collect::<Vec<_>>(), ["a", "", "b"]);
    assert_eq!(text.as_str(), "a\n\nb");
    assert_eq!(shown("", true), [""]);
    assert_eq!(shown("\n", true), [""]);
    assert_eq!(shown("a", true), ["a"]);
    // A line after the last newline exists when anything follows it,
    // even if all of it is dropped (as `str::lines` splits).
    assert_eq!(shown("a\n\x07", true), ["a", ""]);
    assert_eq!(shown("a\n\x1b[K", true), ["a", ""]);
    assert_eq!(shown("a\n\r", true), ["a", ""]);
    assert_eq!(DisplayText::from_bytes(b"", true).as_str(), "");
    let coloured = DisplayText::from_bytes(b"\x1b[31ma\nb\x1b[0m", true);
    assert_eq!(coloured.as_str(), "\x1b[31ma\nb\x1b[0m");
    assert_eq!(coloured.lines().len(), 2);
}

/// `Display` writes `as_str`.
#[test]
fn display_writes_the_text() {
    let text = DisplayText::from_bytes(b"a\x1b]0;t\x07\nb", false);
    assert_eq!(text.to_string(), "a\nb");
    assert_eq!(text.to_string(), text.as_str());
}

/// Tabs go to the next 8-column stop, by display width; a kept SGR
/// takes no column.
#[test]
fn tabs_expand_to_the_next_stop() {
    assert_eq!(shown("ab\tc", true), ["ab      c"]);
    assert_eq!(shown("a\tb\tc", true), ["a       b       c"]);
    assert_eq!(
        shown("\x1b[31mab\x1b[0m\tc", true),
        ["\x1b[31mab\x1b[0m      c"]
    );
    assert_eq!(shown("漢\tx", true), ["漢      x"]);
    assert_eq!(shown("a\nb\tc", true), ["a", "b       c"]);
    assert_eq!(shown("12345678\tx", true), ["12345678        x"]);
}

/// Every input over a small alphabet of sequence starts, ends and
/// controls, up to four symbols long: no line holds a control
/// character, and with colour on every ESC left starts a plain SGR.
#[test]
fn no_short_input_gets_a_control_through() {
    const SYMBOLS: [&str; 19] = [
        "\x1b", "[", "]", "P", "_", "X", "\\", "\x07", "1", ";", "?", "m", "a", "\n", "\r",
        "\u{9b}", "\u{9d}", "✓", "Ü",
    ];
    let count = SYMBOLS.len();
    let mut checked = 0;
    for length in 1..=4u32 {
        for mut index in 0..count.pow(length) {
            let mut input = String::new();
            for _ in 0..length {
                input.push_str(SYMBOLS[index % count]);
                index /= count;
            }
            for colour in [true, false] {
                for line in shown(&input, colour) {
                    check_line(&line, colour, &input);
                }
            }
            checked += 1;
        }
    }
    assert_eq!(checked, 19 + 19 * 19 + 19usize.pow(3) + 19usize.pow(4));
}

/// Where line `line` of `text` is `visible` bytes in, kept SGRs left
/// out: past the SGRs there, which come before the character.
fn text_at(text: &DisplayText, line: usize, visible: usize) -> &str {
    let whole = text.lines().nth(line).expect("the resume's line");
    let mut seen = 0;
    let mut at = 0;
    loop {
        if let Some(rest) = whole[at..].strip_prefix("\x1b[") {
            at = whole.len() - rest.len() + rest.find('m').expect("an SGR's end") + 1;
            continue;
        }
        if seen == visible {
            return &whole[at..];
        }
        let c = whole[at..].chars().next().expect("a character");
        seen += c.len_utf8();
        at += c.len_utf8();
    }
}

/// A parse resumed at any resume makes the rest of the text from the
/// resume's character on, the rest of its line and every line after,
/// colour on and off; resumes are next to printable ASCII, about every
/// so many columns, and none are left where the bytes changed before
/// parsing or on a line a carriage return took back.
#[test]
fn a_resumed_parse_makes_the_rest_of_the_text() {
    const SYMBOLS: [&str; 12] = [
        "\x1b", "[", "]", "\x07", "1", ";", "m", "a", "\n", "\r", "\t", "日",
    ];
    let colours = (0..60)
        .map(|i| format!("\x1b[3{}mword{i}\x1b[0m ", i % 8))
        .collect::<Vec<_>>()
        .concat();
    let inputs: Vec<Vec<u8>> = vec![
        colours.into_bytes(),
        "lorem ipsum ".repeat(30).into_bytes(),
        "a\tbb\tccc\t".repeat(20).into_bytes(),
        "日本語のログ ".repeat(30).into_bytes(),
        "e\u{301}x".repeat(40).into_bytes(),
        b"osc \x1b]0;a\x07 after\x1b[1;31m bold red\x1b[22m red \x1b[?25l gone".to_vec(),
        b"one\ntwo \x1b[3\n1m split\nthree".to_vec(),
        b"progress 10%\rprogress 20%\r\rdone and more text".to_vec(),
        b"before \xff invalid after".to_vec(),
        "before \u{9b}31m c1 after".into(),
        "split at the end \u{65e5}".as_bytes()[..19].to_vec(),
    ];
    for bytes in &inputs {
        for colour in [true, false] {
            let whole = DisplayText::from_bytes(bytes, colour);
            let (text, resumes) = DisplayText::resumable(bytes, colour, 0, 3);
            assert_eq!(text, whole);
            for r in &resumes {
                let rest = DisplayText::from_bytes_at(&bytes[r.byte..], colour, r.column);
                let mut lines = rest.lines();
                assert_eq!(
                    lines.next(),
                    Some(text_at(&whole, r.line, r.visible)),
                    "{r:?} of {:?}",
                    String::from_utf8_lossy(bytes)
                );
                assert!(lines.eq(whole.lines().skip(r.line + 1)), "{r:?}");
                let next = &bytes[r.byte..];
                let after = text.lines().nth(r.line).map(|l| l.chars().count());
                assert!(after.is_some(), "{r:?}");
                assert!(
                    next.first()
                        .is_some_and(|b| b.is_ascii_graphic() || *b == b' ')
                        || bytes[..r.byte].last().is_some_and(|b| {
                            b.is_ascii_graphic() || *b == b' ' || *b == b'\t' || *b == b'm'
                        }),
                    "{r:?} of {:?}",
                    String::from_utf8_lossy(bytes)
                );
            }
            let pairs = resumes.windows(2).filter(|w| w[0].line == w[1].line);
            assert!(
                pairs.clone().all(|w| w[1].column >= w[0].column + 3),
                "{resumes:?}"
            );
            // Lines of 120 columns and more have a resume every few.
            if bytes.len() > 300 && !bytes.contains(&b'\n') {
                assert!(resumes.len() > 20, "{resumes:?}");
            }
        }
    }
    let progress = DisplayText::resumable(&inputs[7], true, 0, 3).1;
    assert_eq!(progress.first().map(|r| r.byte), Some(27), "{progress:?}");
    // Up to the first change: a resume at an invalid byte (decoded as
    // U+FFFD from the whole bytes too) is kept, none at a character
    // the end splits.
    for (input, change) in [(8, 7), (9, 6), (10, 16)] {
        let resumes = DisplayText::resumable(&inputs[input], true, 0, 1).1;
        assert_eq!(resumes.last().map(|r| r.byte), Some(change), "{input}");
    }
    // A resumed parse's tab stops count from its column.
    let tabbed = DisplayText::from_bytes_at(b"x\ty", false, 5);
    assert_eq!(tabbed.as_str(), "x  y");
    // Each line has resumes of its own, from its first column.
    let lines = DisplayText::resumable(b"abcdef\nghijkl", false, 0, 4).1;
    let firsts: Vec<_> = lines.iter().map(|r| (r.line, r.column, r.byte)).collect();
    assert_eq!(firsts, [(0, 0, 0), (0, 4, 4), (1, 0, 7), (1, 4, 11)]);
    // A short input over the sequences' alphabet: every resume is good.
    let count = SYMBOLS.len();
    for length in 1..=4u32 {
        for mut index in 0..count.pow(length) {
            let mut input = String::from("a");
            for _ in 0..length {
                input.push_str(SYMBOLS[index % count]);
                index /= count;
            }
            input.push('z');
            for colour in [true, false] {
                let whole = DisplayText::from_bytes(input.as_bytes(), colour);
                let (_, resumes) = DisplayText::resumable(input.as_bytes(), colour, 0, 1);
                for r in resumes {
                    let rest =
                        DisplayText::from_bytes_at(&input.as_bytes()[r.byte..], colour, r.column);
                    let mut lines = rest.lines();
                    assert_eq!(
                        lines.next(),
                        Some(text_at(&whole, r.line, r.visible)),
                        "{input:?} {r:?}"
                    );
                    assert!(lines.eq(whole.lines().skip(r.line + 1)), "{input:?} {r:?}");
                }
            }
        }
    }
}

/// A line holds no control character other than the ESC of a plain
/// SGR, and that only with colour on.
fn check_line(line: &str, colour: bool, input: &str) {
    let mut rest = line;
    while let Some(at) = rest.find('\x1b') {
        assert!(colour, "{input:?} gave {line:?}");
        let after = &rest[at + 1..];
        let body = after
            .strip_prefix('[')
            .unwrap_or_else(|| panic!("{input:?} gave {line:?}"));
        let end = body
            .find('m')
            .unwrap_or_else(|| panic!("{input:?} gave {line:?}"));
        assert!(
            body[..end]
                .bytes()
                .all(|b| b.is_ascii_digit() || b == b';' || b == b':'),
            "{input:?} gave {line:?}"
        );
        assert!(
            !rest[..at].chars().any(char::is_control),
            "{input:?} gave {line:?}"
        );
        rest = &body[end + 1..];
    }
    assert!(
        !rest.chars().any(char::is_control),
        "{input:?} gave {line:?}"
    );
}

#[test]
fn plain_slice_matches_from_bytes_lines_for_plain_and_rejects_controls() {
    for bytes in [
        b"".as_slice(),
        b"hello",
        b"hello\n",
        b"a\nb\n",
        b"a\n\n",
        b"\n",
        "café\nnaïve".as_bytes(),
    ] {
        let slice = DisplayText::plain_slice(bytes).expect("plain");
        let full = DisplayText::parse_full(bytes, false, 0, None).0;
        assert_eq!(
            slice.split('\n').collect::<Vec<_>>(),
            full.lines().collect::<Vec<_>>(),
            "{bytes:?}"
        );
    }
    for rejected in [
        b"\x1b[31mred\x1b[0m".as_slice(),
        b"a\rb",
        b"a\tb",
        b"a\x7fb",
        b"\xc2\x9b31m",
        b"\xff",
    ] {
        assert_eq!(DisplayText::plain_slice(rejected), None, "{rejected:?}");
    }
}
