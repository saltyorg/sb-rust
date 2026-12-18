use super::*;

fn bx(s: &str) -> BxStr {
    BxStr::new(s.chars().collect()).unwrap()
}

#[test]
fn plain_text_counts_columns_indent_and_trailing_blanks() {
    let s = bx("  ab  ");
    assert_eq!(
        (s.num_columns, s.indent, s.trailing, s.num_visible()),
        (6, 2, 2, 6)
    );
    assert_eq!(s.ascii, "  ab  ");
    assert_eq!(bx("   ").trailing, 0, "an all-blank string has no trailing");
}

#[test]
fn wide_and_zero_width_characters() {
    assert_eq!(bx("日本").num_columns, 4);
    assert_eq!(bx("日本").ascii, "xxxx");
    assert_eq!(bx("e\u{301}").num_columns, 1, "a combining mark is 0");
    assert_eq!(bx("a\rb").num_columns, 2, "CR counts 0");
    assert_eq!(bx("\t").num_columns, 1, "a tab counts 1");
    assert_eq!(bx("\t").ascii, " ");
}

#[test]
fn every_emoji_property_has_its_table() {
    for property in [
        "Emoji",
        "Emoji_Presentation",
        "Extended_Pictographic",
        "Emoji_Modifier_Base",
        "Emoji_Modifier",
    ] {
        assert!(!ranges(property).is_empty(), "{property}");
    }
    let t = emoji();
    assert!(has(&t.emoji, '#') && has(&t.presentation, '\u{1f600}'));
    assert!(has(&t.pictographic, '\u{2764}') && has(&t.modifier, '\u{1f3fb}'));
    assert!(has(&t.modifier_base, '\u{1f44d}'));
}

#[test]
#[should_panic(expected = "isn't a Unicode class")]
fn an_unknown_property_is_a_mistake_here() {
    let _ = ranges("No_Such_Property");
}

#[test]
fn emoji_sequences_follow_boxes_232() {
    // A variation selector after a text-default emoji: 2 columns.
    assert_eq!(bx("\u{2764}\u{fe0f}").num_columns, 2);
    assert_eq!(bx("\u{2764}").num_columns, 1);
    // A ZWJ before what isn't an emoji ends the sequence.
    assert_eq!(bx("\u{1f468}\u{200d}x").num_columns, 3);
    // A ZWJ sequence: 2 in all.
    assert_eq!(
        bx("\u{1f468}\u{200d}\u{1f469}\u{200d}\u{1f467}").num_columns,
        2
    );
    // A modifier sequence: 2.
    assert_eq!(bx("\u{1f44d}\u{1f3fd}").num_columns, 2);
    // A keycap: its base's width.
    assert_eq!(bx("1\u{fe0f}\u{20e3}").num_columns, 1);
    assert_eq!(bx("#\u{20e3}").num_columns, 1);
    // A keycap base with a lone VS16 isn't a valid VS16 base.
    assert_eq!(bx("1\u{fe0f}").num_columns, 1);
    // An emoji-presentation character keeps its own width.
    assert_eq!(bx("\u{1f600}\u{fe0f}").num_columns, 2);
    // A modifier base with VS16 and a modifier.
    assert_eq!(bx("\u{270c}\u{fe0f}\u{1f3fb}").num_columns, 2);
    assert_eq!(bx("x\u{1f3fb}").num_columns, 3, "a modifier alone is wide");
}

#[test]
fn a_tab_doesnt_count_down_an_emoji_sequence() {
    // boxes asks for no width at a TAB, so the sequence's remaining
    // count carries over it.
    let s = bx("\u{1f44d}\u{1f3fd}\tz");
    assert_eq!(s.num_columns, 4);
}

#[test]
fn escape_sequences_are_invisible() {
    let s = bx("\x1b[31mred\x1b[0m");
    assert_eq!((s.num_columns, s.num_visible(), s.num_invisible), (3, 3, 9));
    assert_eq!(s.to_output(false), "red");
    assert_eq!(s.to_output(true), "\x1b[31mred\x1b[0m");
    assert_eq!(s.first[0], 0, "a colour belongs to the character after it");
    let reset = bx("\x1b[0mx");
    assert_eq!(reset.first[0], 4, "a reset doesn't");
}

#[test]
fn two_character_and_odd_escapes() {
    let s = bx("a\x1bMb");
    assert_eq!((s.num_columns, s.num_invisible), (2, 2));
    // ESC followed by a lower-case letter: boxes steps over both but
    // counts one, so its counter falls behind.
    let odd = bx("\x1bxa");
    assert_eq!((odd.num_visible(), odd.num_invisible), (1, 1));
    assert_eq!((odd.visible.clone(), odd.end), (vec![1], 2));
}

#[test]
fn the_refused_characters_are_cc_but_four() {
    let refused: Vec<char> = (0..=0x10_ffff)
        .filter_map(char::from_u32)
        .filter(|&c| !is_allowed_anywhere(c))
        .collect();
    let cc: Vec<char> = ('\0'..='\u{1f}')
        .chain('\u{7f}'..='\u{9f}')
        .filter(|&c| !matches!(c, '\t' | '\r' | '\n' | ESC))
        .collect();
    assert_eq!(refused, cc);
}

#[test]
fn control_characters_are_refused() {
    assert_eq!(BxStr::new(vec!['a', '\u{1}']), Err('\u{1}'));
    assert_eq!(BxStr::new(vec!['\u{85}']), Err('\u{85}'));
    assert!(BxStr::new(vec!['\t', '\r', '\n', ESC]).is_ok());
}

#[test]
fn csi_resets() {
    let reset = |s: &str| is_csi_reset(&s.chars().collect::<Vec<_>>());
    assert!(reset("\x1b[0m"));
    assert!(reset("\x1b[m"));
    assert!(reset("\x1b[39m"));
    assert!(reset("\x1b[49m"));
    assert!(reset("\x1b[59m"));
    assert!(reset("\x1b[10m"));
    assert!(reset("\x1b[75m"));
    assert!(reset("\x1b(0m"));
    assert!(!reset("\x1b[1m"));
    assert!(!reset("\x1b[00m"));
    assert!(!reset("x[0m"));
    assert!(!reset("\x1bx0m"));
    assert!(!reset("\x1b[0"));
}

#[test]
fn cutting_and_trimming_keep_colours() {
    let s = bx("  \x1b[1mab  ");
    assert_eq!(s.cut_front(2).mem.iter().collect::<String>(), "\x1b[1mab  ");
    assert_eq!(s.cut_front(0), s);
    assert_eq!(s.cut_front(9).mem, Vec::<char>::new());
    assert_eq!(s.rtrim().mem.iter().collect::<String>(), "  \x1b[1mab");
    assert_eq!(s.trim().mem.iter().collect::<String>(), "\x1b[1mab");
    assert_eq!(bx("ab").rtrim(), bx("ab"));
    assert_eq!(bx("ab").trim(), bx("ab"));
    assert_eq!(bx("   ").trim().mem, Vec::<char>::new());
}

#[test]
fn lookups() {
    let s = bx("a, b ,c");
    assert_eq!(s.find_visible(',', 0), Some(1));
    assert_eq!(s.find_visible(',', 2), Some(5));
    assert_eq!(s.find_visible(',', 6), None);
    assert_eq!(s.trimdup(2, 5).mem.iter().collect::<String>(), "b");
    assert_eq!(s.trimdup(6, 7).mem.iter().collect::<String>(), "c");
}

#[test]
fn shown_length_leaves_out_escapes_and_trailing_blanks() {
    assert_eq!(bx("\x1b[1m\u{e9}x\x1b[0m  ").shown_len(), 3);
    assert_eq!(
        bx("   ").shown_len(),
        3,
        "an all-blank string has no trailing"
    );
    assert_eq!(bx("").shown_len(), 0);
}

#[test]
fn spaces_are_a_plain_string() {
    // bxs_from_ascii counts all-blank trailing, bxs_from_unicode doesn't.
    assert_eq!(BxStr::spaces(3).trailing, 3);
    assert_eq!(BxStr::spaces(3).mem, bx("   ").mem);
    assert_eq!(BxStr::empty(), bx(""));
}

#[test]
fn trailing_white_space_is_cut_but_one_escape_kept() {
    let len = |s: &str| btrim_len(&s.chars().collect::<Vec<_>>());
    assert_eq!(len("ab \t\n"), 2);
    assert_eq!(len("ab\x1b[0m  "), 6);
    assert_eq!(len("ab\x1b[0m\x1b[1m "), 6);
    assert_eq!(len("  \n"), 0);
    assert_eq!(len("a\u{3000}\u{a0}"), 1);
}

#[test]
fn tabs_expand_to_eight() {
    let exp = |s: &str| {
        expand_tabs(&s.chars().collect::<Vec<_>>())
            .into_iter()
            .collect::<String>()
    };
    assert_eq!(exp("a\tb"), "a       b");
    assert_eq!(exp("12345678\tx"), "12345678        x");
    let long = vec!['x'; 20_000];
    assert_eq!(expand_tabs(&long).len(), 16_370);
}

#[test]
fn advance_steps() {
    let s: Vec<char> = "\x1b[1;2mZ\x1b".chars().collect();
    assert_eq!(advance_next(&s, 0), (6, 6));
    assert_eq!(advance_next(&s, 6), (7, 0));
    assert_eq!(advance_next(&s, 7), (8, 1));
    assert_eq!(advance_next(&s, 8), (8, 0));
}

#[test]
fn blank_classes() {
    assert!(uc_is_blank('\u{2003}'));
    assert!(!uc_is_blank('\u{a0}'));
    assert!(!uc_is_blank('\u{2007}'));
    assert!(is_allowed_in_shape('\t'));
    assert!(!is_allowed_in_shape('\n'));
    assert!(!is_allowed_in_value(ESC));
    assert!(is_allowed_in_value('é'));
}

/// Strings at the refusal's and the escape sequences' edges.
const EDGES: [&str; 12] = [
    "plain",
    "a\u{1}b",
    "\u{85}",
    "x\x1b[\u{1}31m y",
    "\x1b\u{1}",
    "ok\x1b(\u{85}B\u{2}",
    "\t\r\n\x1b",
    "  ab \x1b[0m  ",
    "\x1b[31mred  \x1b[0m\t ",
    "日本 \u{3000}",
    "   ",
    "a\u{2003}\x1b[1m\u{2003}",
];

/// The unmeasured trim writes what `bxs_from_unicode`, `bxs_rtrim` and
/// `bxs_to_output` write, measured.
#[test]
fn a_line_trimmed_unmeasured_is_written_as_measured() {
    for s in EDGES {
        for colour in [false, true] {
            let chars: Vec<char> = s.chars().collect();
            let measured = BxStr::new(chars.clone())
                .unwrap_or_default()
                .rtrim()
                .to_output(colour);
            let mut unmeasured = String::new();
            BxStr::output_trimmed(chars, colour, &mut unmeasured);
            assert_eq!(unmeasured, measured, "{s:?}, colour {colour}");
        }
    }
}

#[test]
fn refused_finds_the_character_new_refuses() {
    for s in EDGES {
        let chars: Vec<char> = s.chars().collect();
        assert_eq!(BxStr::refused(&chars), BxStr::new(chars).err(), "{s:?}");
    }
}

/// The ASCII path's premise, on the tables in use: no ASCII character
/// is `Extended_Pictographic` or an `Emoji_Modifier_Base`, so none starts a
/// ZWJ or modifier sequence, and only a keycap's base before U+FE0F or
/// U+20E3 starts a keycap. Every ASCII character, before each kind of
/// sequence character, takes the width and leaves the rest the
/// sequence rules give it.
#[test]
fn ascii_characters_skip_the_emoji_tables_as_the_rules_allow() {
    let t = emoji();
    let after: [&[char]; 9] = [
        &[],
        &['x'],
        &[VS16],
        &[KEYCAP],
        &[VS16, KEYCAP],
        &[ZWJ],
        &[ZWJ, '\u{1f600}'],
        &['\u{1f3fb}'],
        &[VS16, '\u{1f3fb}'],
    ];
    for c in (0u8..0x80).map(char::from) {
        assert!(!has(&t.pictographic, c), "{c:?}");
        assert!(!has(&t.modifier_base, c), "{c:?}");
        for rest in after {
            let s: Vec<char> = std::iter::once(c).chain(rest.iter().copied()).collect();
            let (mut fast, mut rules) = (0, 0);
            let width = width_with_emoji(&s, &mut fast);
            assert_eq!(
                (width, fast),
                (sequence_width(&s, &mut rules), rules),
                "{s:?}"
            );
        }
    }
}

#[test]
fn box_drawing_and_block_elements_skip_the_emoji_tables_safely() {
    let t = emoji();
    let after: [&[char]; 5] = [&[], &[VS16], &[KEYCAP], &[ZWJ, '\u{1f600}'], &['\u{1f3fb}']];
    for c in '\u{2500}'..='\u{259f}' {
        assert!(!has(&t.emoji, c), "{c:?}");
        assert!(!has(&t.presentation, c), "{c:?}");
        assert!(!has(&t.pictographic, c), "{c:?}");
        assert!(!has(&t.modifier_base, c), "{c:?}");
        assert!(!has(&t.modifier, c), "{c:?}");
        for rest in after {
            let s: Vec<char> = std::iter::once(c).chain(rest.iter().copied()).collect();
            let (mut fast, mut rules) = (0, 0);
            let width = width_with_emoji(&s, &mut fast);
            assert_eq!(
                (width, fast),
                (sequence_width(&s, &mut rules), rules),
                "{s:?}"
            );
        }
    }
}
