use super::*;

/// The pass's rewrite, whether or not saphyr reads the text as it is.
fn text(input: &str) -> String {
    rewrite(input, true)
        .unwrap_or_else(|refusal| panic!("{input:?}: {refusal}"))
        .text
}

fn refused(input: &str) -> String {
    prepare(input).expect_err(input).to_string()
}

/// Lines keep their breaks: `\n`, `\r\n` and a lone `\r` (a line to
/// saphyr), none on a last line without one, nothing for no text.
#[test]
fn lines_keep_their_breaks() {
    let all: Vec<_> = lines("a\nb\r\nc\rd\r\n\r\ne").collect();
    assert_eq!(
        all,
        [
            ("a", "\n"),
            ("b", "\r\n"),
            ("c", "\r"),
            ("d", "\r\n"),
            ("", "\r\n"),
            ("e", "")
        ]
    );
    assert_eq!(lines("x\n").collect::<Vec<_>>(), [("x", "\n")]);
    assert_eq!(lines("\r").collect::<Vec<_>>(), [("", "\r")]);
    assert_eq!(lines("").count(), 0);
}

/// A text saphyr reads as it is isn't rebuilt: the scan alone runs,
/// and still refuses what libyaml refuses.
#[test]
fn the_scan_alone_builds_nothing() {
    let scanned = rewrite("a:\tb\nc: [\n 1]\n", false).expect("scans");
    assert!(scanned.text.is_empty() && scanned.pads.is_empty() && scanned.before.is_empty());
    let built = rewrite("a:\tb\nc: [\n 1]\n", true).expect("builds");
    assert_eq!(built.text, "a: b\nc: [\n    1]\n");
    assert_eq!(built.pads.len(), 3);
    assert_eq!(
        rewrite("a:\n\t- b\n", false).map(|_| ()),
        rewrite("a:\n\t- b\n", true).map(|_| ())
    );
}

/// The layouts saphyr refuses and libyaml accepts (config-H1): each
/// continuation line comes out deeper than the construct's opening.
#[test]
fn continuation_lines_are_padded_past_the_opening() {
    assert_eq!(text("list: [\n]\n"), "list: [\n       ]\n");
    assert_eq!(text("map: {\n}\n"), "map: {\n      }\n");
    assert_eq!(text("t: \"a\nb\"\n"), "t: \"a\n    b\"\n");
    assert_eq!(text("t: 'a\n b'\n"), "t: 'a\n    b'\n");
    // Already deep enough: as it was.
    assert_eq!(text("l: [a,\n      b]\n"), "l: [a,\n      b]\n");
    // Nested: the outermost opening counts.
    assert_eq!(
        text("l: [[a,\nb], {c: \"d\ne\"}]\n"),
        "l: [[a,\n    b], {c: \"d\n    e\"}]\n"
    );
    // Blank lines stay blank; leading tabs become spaces.
    assert_eq!(text("t: 'a\n\n\tb'\n"), "t: 'a\n\n    b'\n");
    assert_eq!(text("l: [a,\n \t\n  \tb]\n"), "l: [a,\n  \n    b]\n");
}

/// Escapes and doubled quotes don't end a quoted scalar early.
#[test]
fn quotes_end_at_their_closing_quote() {
    assert_eq!(
        text("a: \"x\\\"\ny\"\nb: 1\n"),
        "a: \"x\\\"\n    y\"\nb: 1\n"
    );
    assert_eq!(text("a: 'it''s\nx'\nb: 1\n"), "a: 'it''s\n    x'\nb: 1\n");
    assert_eq!(
        text("a: \"x\\\ny\\\\\"\nb: [\n]\n"),
        "a: \"x\\\n    y\\\\\"\nb: [\n    ]\n"
    );
    // A quote inside a plain scalar opens nothing.
    assert_eq!(text("a: it's\nb: [\n]\n"), "a: it's\nb: [\n    ]\n");
}

/// A tab after a key's `:` is separation to libyaml: a space for saphyr.
#[test]
fn a_tab_after_a_key_colon_becomes_a_space() {
    assert_eq!(text("key:\tvalue\n"), "key: value\n");
    assert_eq!(text("a:\n  b:\t\tc\n"), "a:\n  b: \tc\n");
    assert_eq!(text("{a:\tb}\n"), "{a: b}\n");
    // Not inside a scalar or a comment, nor in a plain scalar's `:x`.
    assert_eq!(text("a: 'x:\ty'\n"), "a: 'x:\ty'\n");
    assert_eq!(text("a: b # c:\td\n"), "a: b # c:\td\n");
    assert_eq!(text("a: |\n  k:\tv\n"), "a: |\n  k:\tv\n");
}

/// libyaml's tab refusals (config-L1), at the tab's position.
#[test]
fn tabs_libyaml_refuses_are_refused() {
    let indent = "a tab in the indentation (YAML indents with spaces)";
    let after = "a tab after an indicator here (use a space)";
    assert_eq!(
        refused("a: 1\n\t\nb: 2\n"),
        format!("{indent} at line 2, column 1")
    );
    assert_eq!(refused("\ta: 1\n"), format!("{indent} at line 1, column 1"));
    assert_eq!(
        refused("a: \"1\"\n  \t\nb: 2\n"),
        format!("{indent} at line 2, column 3")
    );
    assert_eq!(
        refused("a: 1\n\t# c\n"),
        format!("{indent} at line 2, column 1")
    );
    assert_eq!(
        refused("list:\n  -\tvalue\n"),
        format!("{after} at line 2, column 4")
    );
    assert_eq!(refused("- \tx\n"), format!("{after} at line 1, column 3"));
    assert_eq!(
        refused("? a\n:\tb\n"),
        format!("{after} at line 2, column 2")
    );
    assert_eq!(refused("? \ta\n"), format!("{after} at line 1, column 3"));
}

/// A plain scalar's continuation may hold a tab from its indentation
/// on (the block indentation plus one), as libyaml allows.
#[test]
fn a_plain_continuation_holds_tabs_past_its_indentation() {
    assert_eq!(text("a: x\n  \tb\n"), "a: x\n  \tb\n");
    assert_eq!(text("a: 1\n \t\nb: 2\n"), "a: 1\n \t\nb: 2\n");
    assert_eq!(text("a: 1\n  \t# c\nb: 2\n"), "a: 1\n  \t# c\nb: 2\n");
    let indent = "a tab in the indentation (YAML indents with spaces)";
    assert_eq!(
        refused("a:\n  b: 1\n  \t\n  c: 2\n"),
        format!("{indent} at line 3, column 3")
    );
    assert_eq!(
        refused("a:\n  b: 1\n\t\n"),
        format!("{indent} at line 3, column 1")
    );
    // In a flow collection too.
    assert_eq!(
        refused("a: [x\n\ty]\n"),
        format!("{indent} at line 2, column 1")
    );
    assert_eq!(text("a: [x\n \ty]\n"), "a: [x\n    y]\n");
    // A comment or a shallower line ends it: a tab there is refused.
    assert_eq!(
        refused("a: x # c\n \tb: 1\n"),
        format!("{indent} at line 2, column 2")
    );
    assert_eq!(
        refused("a:\n  b: x\nc: 1\n\t\n"),
        format!("{indent} at line 4, column 1")
    );
}

/// After a plain scalar ends on its line, the next line starts tokens.
#[test]
fn a_plain_scalar_ending_on_its_line_does_not_go_on() {
    assert_eq!(text("a: x:\n  y\n"), "a: x:\n  y\n");
    assert_eq!(text("[a, b]\n"), "[a, b]\n");
    let indent = "a tab in the indentation (YAML indents with spaces)";
    assert_eq!(
        refused("a: [b]\n \t\n"),
        format!("{indent} at line 2, column 2")
    );
    assert_eq!(
        refused("a: x  # c\n \t\n"),
        format!("{indent} at line 2, column 2")
    );
    assert_eq!(text("a: x\n  y: [\n]\n"), "a: x\n  y: [\n      ]\n");
}

/// Block scalars' contents are left alone, tabs and quotes included,
/// and their indentation is checked as libyaml checks it.
#[test]
fn block_scalars_are_left_alone() {
    let kept = "a: |\n  x: \"\n  \ty:\tz\n\n  [\nb: 1\n";
    assert_eq!(text(kept), kept);
    let folded = "- >-\n  x\n   y\n- [\n]\n";
    assert_eq!(text(folded), "- >-\n  x\n   y\n- [\n   ]\n");
    // An indentation indicator sets the content's indentation.
    let explicit = "a:\n  b: |2\n      \tx\n    y\n  c: [\n]\n";
    assert_eq!(
        text(explicit),
        "a:\n  b: |2\n      \tx\n    y\n  c: [\n      ]\n"
    );
    assert_eq!(text("--- |1\n x\n"), "--- |1\n x\n");
    let message = "a tab in a block scalar's indentation (YAML indents with spaces)";
    assert_eq!(
        refused("a: |\n  x\n \ty\n"),
        format!("{message} at line 3, column 2")
    );
    assert_eq!(
        refused("a: |\n  \tx\n"),
        format!("{message} at line 2, column 3")
    );
    assert_eq!(
        refused("a: |\n\tx\n"),
        format!("{message} at line 2, column 1")
    );
    assert_eq!(
        refused("a: |2\n \tx\n"),
        format!("{message} at line 2, column 2")
    );
    // A shallower line ends it, and is checked as tokens.
    assert_eq!(
        text("a: |\n  x\nb: \"\nc\"\n"),
        "a: |\n  x\nb: \"\n    c\"\n"
    );
    let indent = "a tab in the indentation (YAML indents with spaces)";
    assert_eq!(
        refused("a: |\n  x\nb: 1\n\t\n"),
        format!("{indent} at line 4, column 1")
    );
    // A first line no deeper than the parent ends it at once.
    assert_eq!(
        text("a:\n  b: |\n  c: [\n]\n"),
        "a:\n  b: |\n  c: [\n      ]\n"
    );
    assert_eq!(text("a: >\nb: [\n]\n"), "a: >\nb: [\n    ]\n");
    // Top level: column 0 ends the scalar to libyaml, which then
    // refuses the stream (saphyr reads it as content).
    assert!(refused("|\nx\n[\n").starts_with("a top-level block scalar's content"));
}

/// The first document only: the rest is copied as it is.
#[test]
fn only_the_first_document_is_prepared() {
    let rest = "a: 1\n---\n\tb: [\n]\n";
    assert_eq!(text(rest), rest);
    // After an end marker a tab in a line's white space is refused,
    // as in block context; before a second document's `---`.
    assert_eq!(
        refused("a: 1\n...\n\tb\n"),
        "a tab in the indentation (YAML indents with spaces) at line 3, column 1"
    );
    assert_eq!(
        refused("a: x\n...\n  # c\n \t# d\n"),
        "a tab in the indentation (YAML indents with spaces) at line 4, column 2"
    );
    std::assert_matches!(prepare("a: 1\n...\n  # c\n\n"), Ok(_));
    // A leading marker, a directive and comments start the first.
    assert_eq!(
        text("%YAML 1.2\n# c\n---\na: [\n]\n"),
        "%YAML 1.2\n# c\n---\na: [\n    ]\n"
    );
    assert_eq!(text("--- [a,\nb]\n"), "--- [a,\n     b]\n");
    // A marker inside a scalar or flow collection is refused by both
    // parsers: left for saphyr to refuse.
    let inside = "a: \"x\n---\ny\"\n";
    assert_eq!(text(inside), inside);
    let flow = "a: [x,\n...\n]\n";
    assert_eq!(text(flow), flow);
    assert_eq!(text("a: x\n---\n\t\n"), "a: x\n---\n\t\n");
}

/// A directive line in a flow collection isn't padded: both parsers
/// refuse it. In a quoted scalar it is text.
#[test]
fn a_directive_in_a_flow_collection_stays() {
    assert_eq!(text("a: [\n%x\n]\n"), "a: [\n%x\n    ]\n");
    assert_eq!(text("a: \"\n%x\"\n"), "a: \"\n    %x\"\n");
}

/// Block indentation follows keys, dashes and `?` as libyaml's does.
#[test]
fn block_indentation_follows_the_collections() {
    let indent = "a tab in the indentation (YAML indents with spaces)";
    // `- k: 1` nests the mapping at column 2: its plain value's
    // continuation can't hold a tab left of column 3.
    assert_eq!(
        refused("- k: 1\n  \t\n"),
        format!("{indent} at line 2, column 3")
    );
    assert_eq!(text("- k: 1\n   \t\n"), "- k: 1\n   \t\n");
    assert_eq!(
        refused("- x\n\t\n"),
        format!("{indent} at line 2, column 1")
    );
    assert_eq!(text("- x\n \t\n"), "- x\n \t\n");
    assert_eq!(
        refused("? x\n\t\n"),
        format!("{indent} at line 2, column 1")
    );
    // An anchor, a tag or a quoted key starts the key.
    assert_eq!(
        refused("  &a k: 1\n  \t\n"),
        format!("{indent} at line 2, column 3")
    );
    assert_eq!(
        refused("  !t k: 1\n  \t\n"),
        format!("{indent} at line 2, column 3")
    );
    assert_eq!(
        refused("  'k': 1\n  \t\n"),
        format!("{indent} at line 2, column 3")
    );
    assert_eq!(text("  &a k: 1\n   \t\n"), "  &a k: 1\n   \t\n");
    // A comment closes no collection; a key at a shallower column
    // closes the deeper ones.
    assert_eq!(
        refused("a:\n  b:\n# c\n    x\n  \t\n"),
        format!("{indent} at line 5, column 3")
    );
    assert_eq!(
        refused("a:\n    b: 1\nc: 1\n\t\n"),
        format!("{indent} at line 4, column 1")
    );
    // A plain scalar at the top has no indentation to be left of.
    assert_eq!(text("x\n\ty\n"), "x\n\ty\n");
    // An alias's name ends at white space, a flow indicator in flow.
    assert_eq!(text("a: *x\nb: [*y, [\n]]\n"), "a: *x\nb: [*y, [\n    ]]\n");
    // A shallower line closes the deeper collections: here a plain
    // scalar's continuation may hold a tab from column 1 on.
    assert_eq!(
        text("a:\n    b: 1\nc: 1\n \t\n"),
        "a:\n    b: 1\nc: 1\n \t\n"
    );
    // A key in a flow collection rolls nothing: `d`'s indentation is
    // still the top mapping's.
    assert_eq!(text("a: {b: c}\n    d\n  \t\n"), "a: {b: c}\n    d\n  \t\n");
    // A plain scalar in a flow collection runs to a flow indicator
    // (`#` inside it is no comment), so the collection closes.
    assert_eq!(
        text("aaaa: {k: x#y}\nb: [\n]\n"),
        "aaaa: {k: x#y}\nb: [\n    ]\n"
    );
    // Flow collections don't roll the block indentation.
    assert_eq!(
        refused("a: {b: 1}\n\t\n"),
        format!("{indent} at line 2, column 1")
    );
}

/// Positions in the padded text map back into the original.
#[test]
fn positions_map_back_to_the_original() {
    let prepared = prepare("a: [\nb,\n  c]\nd: 1\n").expect("prepares");
    assert_eq!(prepared.text, "a: [\n    b,\n    c]\nd: 1\n");
    let at = |index, line, col| {
        let m = prepared.original(&Marker::new(index, line, col));
        (m.index(), m.line(), m.col())
    };
    // Line 1 isn't padded.
    assert_eq!(at(3, 1, 3), (3, 1, 3));
    // Line 2 has 4 spaces before `b`: column 4 is column 0.
    assert_eq!(at(9, 2, 4), (5, 2, 0));
    assert_eq!(at(10, 2, 5), (6, 2, 1));
    // Inside the padding: the line's start.
    assert_eq!(at(6, 2, 1), (5, 2, 0));
    // Line 3 has 2 spaces of padding, after 4 above.
    assert_eq!(at(16, 3, 4), (10, 3, 2));
    // Lines after are moved by all 6.
    assert_eq!(at(19, 4, 0), (13, 4, 0));
    // The end of the stream, past the last line.
    assert_eq!(at(25, 5, 0), (19, 5, 0));
}

/// A text saphyr reads as it is goes to it as it is: the rewrite is
/// for what saphyr refuses. The tab checks still apply.
#[test]
fn a_text_saphyr_reads_is_left_as_it_is() {
    for input in [
        "a: [x,\n    y]\n",
        "a: 'x\n  y'\nb: 1\n",
        "a: 1\n...\n# [\n",
    ] {
        let prepared = prepare(input).expect("prepares");
        assert_eq!(prepared.text, input);
        let marker = prepared.original(&Marker::new(7, 2, 3));
        assert_eq!((marker.index(), marker.line(), marker.col()), (7, 2, 3));
    }
    // saphyr refuses the first: rewritten. The second has a tab
    // libyaml refuses, which saphyr would read.
    assert_eq!(
        prepare("a: [\n]\n").expect("prepares").text,
        "a: [\n    ]\n"
    );
    std::assert_matches!(prepare("a: 1\n\t\nb: 2\n"), Err(_));
}

/// The one pass over the text as written answers what the two passes
/// it replaced did: whether the first document reads (as
/// `Parser::load` reads it, the old pass written out here), and the
/// whole stream's depth or refusal (`stream` shares the walk: this
/// half checks that the early stop and the position mapping change
/// nothing; the corpus tests check the walk's answers).
/// A refusal inside the first document (a collection key, nesting)
/// still lets a later error in it count.
#[test]
fn one_pass_answers_as_the_two_did() {
    let first_document_parses = |text: &str| {
        Parser::new_from_str(text)
            .take_while(|event| !matches!(event, Ok((Event::DocumentEnd | Event::StreamEnd, _))))
            .all(|event| event.is_ok())
    };
    // Block sequences on one line: past the depth limit, then an
    // error (flow nesting would stop at saphyr's level of 255 first).
    let deep = format!("{}1\nb: [\n", "- ".repeat(MAX_DEPTH + 1));
    let cases = [
        "",
        "a: 1\n",
        "a: [x,\n    y]\nb: &x {c: 1}\nd: *x\n",
        "x: &a [*a]\n",
        "a: [\n]\n",
        "a: 1\n---\nb: 2\n",
        "a: 1\n---\nb: [\n",
        "a: 1\n...\nb: 2\n",
        "[a]: 1\n",
        "[a]: 1\nb: [\n",
        "[a]: 1\n---\nb: [\n",
        "a: 1\n...\n]\n",
        "a: &x [1]\n*x : 2\nc: 'x\n",
        "a: !nope 1\nb: [\n",
        "a: !nope 1\n",
        "- a\nb: c\n",
        deep.as_str(),
    ];
    let as_is = Prepared::identity();
    let one_pass = |text: &str| {
        let (parses, streamed) = read_as_written(text, &as_is, &mut None);
        (parses, streamed.map_err(|stop| stop.refusal(&as_is)))
    };
    for text in cases {
        let written = Prepared {
            text: text.to_string(),
            ..Prepared::identity()
        };
        let shown = &text[..text.len().min(40)];
        assert_eq!(
            one_pass(text),
            (first_document_parses(text), stream(&written)),
            "{shown:?}"
        );
    }
    // The refusals inside the first document, then its error.
    assert!(!one_pass("[a]: 1\nb: [\n").0);
    let (parses, streamed) = one_pass(&deep);
    assert!(!parses);
    assert_eq!(streamed.map_err(|refusal| refusal.message), Err(too_deep()));
}

/// The refused characters found by their bytes are those `str::find`
/// finds over decoded characters, on every short text of characters
/// near the refused ones.
#[test]
fn refused_bytes_are_refused_characters() {
    let refused = |c: char| {
        matches!(c, '\0'..='\u{8}' | '\u{b}' | '\u{c}' | '\u{e}'..='\u{1f}' | '\u{7f}'..='\u{9f}')
            || matches!(
                c,
                '\u{2028}' | '\u{2029}' | '\u{fffe}' | '\u{ffff}' | '\u{feff}'
            )
    };
    let parts = [
        "a",
        "\t",
        "\n",
        "\r",
        "\0",
        "\u{8}",
        "\u{b}",
        "\u{1f}",
        " ",
        "\u{7e}",
        "\u{7f}",
        "\u{80}",
        "\u{9f}",
        "\u{a0}",
        "\u{bf}",
        "é",
        "\u{2027}",
        "\u{2028}",
        "\u{2029}",
        "\u{202a}",
        "\u{fefe}",
        "\u{feff}",
        "\u{fffd}",
        "\u{fffe}",
        "\u{ffff}",
        "\u{10000}",
        "\u{e2bb}",
    ];
    let mut texts = vec![String::new()];
    let mut last = texts.clone();
    for _ in 0..3 {
        last = last
            .iter()
            .flat_map(|text| parts.iter().map(move |part| format!("{text}{part}")))
            .collect();
        texts.extend(last.iter().cloned());
    }
    for text in &texts {
        assert_eq!(refused_at(text.as_bytes()), text.find(refused), "{text:?}");
    }
}

/// Padding stops at its budget: a crafted file can't grow without
/// bound (security audit of Task 43).
#[test]
fn padding_is_capped() {
    let input = format!("{}[\n{}]\n", " ".repeat(5000), "1,\n".repeat(1000));
    let prepared = rewrite(&input, true).expect("prepares");
    assert!(prepared.total <= PAD_BUDGET, "{}", prepared.total);
    assert!(prepared.total > PAD_BUDGET - 5002, "{}", prepared.total);
    assert_eq!(prepared.text.len(), input.len() + prepared.total);
    // The prepared text is then saphyr's to refuse.
    std::assert_matches!(prepare(&input), Ok(_));
}

/// The debug form shows no config text (it may hold secrets).
#[test]
fn the_debug_form_shows_sizes_only() {
    let prepared = prepare("password: hunter2\n").expect("prepares");
    assert_eq!(
        format!("{prepared:?}"),
        "Prepared { bytes: 18, padding: 0, depth: 1, .. }"
    );
}

/// A `:` starting a token in a flow collection is a value indicator,
/// so the quoted value after it is scanned as one.
#[test]
fn a_colon_after_a_quoted_flow_key_is_an_indicator() {
    let json = "x: {\"q\":\"a #b\", \"k\":'c:\td', 'e':\"[\"}\ny: [\n]\n";
    assert_eq!(
        text(json),
        "x: {\"q\":\"a #b\", \"k\":'c:\td', 'e':\"[\"}\ny: [\n    ]\n"
    );
    assert_eq!(text("x: [\"a\":\"b,\n]\"]\n"), "x: [\"a\":\"b,\n    ]\"]\n");
    // A tab after it is separation, after an explicit key too.
    assert_eq!(text("{\"a\":\tb}\n"), "{\"a\": b}\n");
    assert_eq!(text("{? a\n :\tb}\n"), "{? a\n : b}\n");
}

/// A flow collection can be a key: the `:` after it rolls the block
/// indentation, and a tab after it is separation.
#[test]
fn a_flow_collection_key_keeps_its_place() {
    assert_eq!(text("{i: j}:\tv\n"), "{i: j}: v\n");
    assert_eq!(text("- [a, {b: c}]: \tv\n"), "- [a, {b: c}]: \tv\n");
    let indent = "a tab in the indentation (YAML indents with spaces)";
    assert_eq!(
        refused("  {i: j}: v\n  \t\n"),
        format!("{indent} at line 2, column 3")
    );
}

/// An anchor's or alias's name ends where libyaml's does; a tag's at
/// white space.
#[test]
fn anchor_names_end_as_libyaml_ends_them() {
    let indent = "a tab in the indentation (YAML indents with spaces)";
    // libyaml reads `&a` then the plain `:b`, saphyr the anchor `a:b`:
    // refused where the names part.
    let name = "an anchor or alias name is letters, digits, `_` and `-`, ending at a space";
    assert_eq!(
        refused("- &a:b\n \tc\n"),
        format!("{name} at line 1, column 5")
    );
    assert_eq!(
        refused("a: &b:\tc\n"),
        format!("{name} at line 1, column 6")
    );
    // At a flow indicator both end it.
    assert_eq!(text("a: [&b, *b]\n"), "a: [&b, *b]\n");
    assert_eq!(text("a: !t:x\tc\n"), "a: !t:x\tc\n");
    assert_eq!(
        refused("- *a_-1\n\t\n"),
        format!("{indent} at line 2, column 1")
    );
}

/// Line breaks are kept as they were, `\r\n` and `\r` too, and a byte
/// order mark isn't a column.
#[test]
fn breaks_and_a_byte_order_mark_are_kept() {
    assert_eq!(text("a: [\r\n]\r\n"), "a: [\r\n    ]\r\n");
    assert_eq!(text("a: [\r]\r"), "a: [\r    ]\r");
    assert_eq!(text("\u{feff}a: [\n]"), "\u{feff}a: [\n    ]");
    assert_eq!(
        refused("\u{feff}\ta: 1\n"),
        "a tab in the indentation (YAML indents with spaces) at line 1, column 1"
    );
    assert_eq!(text(""), "");
}

/// Untrusted text never panics the pass: every string of up to four
/// characters from YAML's indicators, white space and breaks, and a
/// prepared text maps every position back inside the original.
#[test]
fn no_short_input_panics() {
    let alphabet: Vec<char> = " \t\n\r-:?[]{},\"'#|>&*!%.\\a\u{feff}".chars().collect();
    let mut input = String::new();
    for len in 0..=4 {
        let mut counter = [0usize; 4];
        loop {
            input.clear();
            input.extend(counter[..len].iter().map(|&i| alphabet[i]));
            if let Ok(prepared) = prepare(&input) {
                let chars = prepared.text.chars().count();
                let original = prepared.original(&Marker::new(chars, 9, 99));
                assert!(original.index() <= input.chars().count(), "{input:?}");
            }
            let Some(digit) = counter[..len].iter().rposition(|&i| i + 1 < alphabet.len()) else {
                break;
            };
            counter[digit] += 1;
            counter[digit + 1..len].fill(0);
        }
    }
}

/// The events a receiver is fed, as text.
#[derive(Default)]
struct Seen(Vec<String>);

impl<'input> SpannedEventReceiver<'input> for Seen {
    fn on_event(&mut self, event: Event<'input>, span: Span) {
        // The end of the stream is no part of the document: `Parser::load`
        // stops before it.
        if event != Event::StreamEnd {
            self.0.push(format!("{event:?} {span:?}"));
        }
    }
}

/// What [`prepare_into`] gives `text`'s receiver, checked: none, or the
/// events the prepared text gives when it is loaded.
fn fed_whole(text: &str) -> bool {
    let (prepared, seen) = prepare_into(text, Seen::default()).expect("prepared");
    let alone = prepare(text).expect("prepared");
    assert_eq!(prepared.text(), alone.text());
    assert_eq!(prepared.depth(), alone.depth());
    assert_eq!(prepared.self_alias(), alone.self_alias());
    let Some(seen) = seen else {
        return false;
    };
    let mut raw = Seen::default();
    prepared.load_raw(&mut raw).expect("loads");
    assert_eq!(seen.0, raw.0, "{text:?}");
    let mut libyaml = Seen::default();
    prepared.load(&mut libyaml).expect("loads");
    assert_eq!(
        seen.0, libyaml.0,
        "{text:?}: a scalar libyaml reads otherwise"
    );
    true
}

#[test]
fn a_text_read_as_written_is_fed_whole() {
    for text in [
        "",
        "# a comment\n",
        "a: 1\nb: [x, {c: 'd'}]\n",
        "--- |\n  x\n...\n",
        "\u{feff}a: &x 1\nb: *x\n",
        "a: |\n  kept\n",
        "a: |-\n  stripped",
    ] {
        assert!(fed_whole(text), "{text:?}");
    }
}

/// A padded line, where saphyr refuses the text as written, and a
/// top-level block scalar a comment ended, where saphyr reads on.
#[test]
fn a_rewritten_text_is_not_fed() {
    for text in ["a: [1,\n2]\n", "b: 1\na: 'x\ny'\n", "|\n# a comment\n"] {
        let (prepared, _) = prepare_into(text, Seen::default()).expect("prepared");
        assert_ne!(prepared.text(), text);
        assert!(!fed_whole(text), "{text:?}");
    }
}

/// The scalar libyaml ends with no line break, where saphyr adds one.
#[test]
fn a_text_ending_in_a_trimmed_block_scalar_is_not_fed() {
    for text in ["a: |\n  x", "a: >+\n  x"] {
        assert!(!fed_whole(text), "{text:?}");
    }
}

#[test]
fn a_text_nested_past_shallow_is_not_fed() {
    let block_seq = |depth: usize| format!("{}x\n", "- ".repeat(depth));
    assert!(fed_whole(&block_seq(SHALLOW)));
    let (deep, seen) = prepare_into(&block_seq(SHALLOW + 1), Seen::default()).expect("prepared");
    assert_eq!(deep.depth(), SHALLOW + 1);
    assert!(seen.is_none());
    // An alias counts as what it copies: the receiver is dropped before it
    // is fed one that would go past.
    let anchor_seq = |depth: usize| {
        use std::fmt::Write as _;
        let mut s = String::from("a: &a\n");
        for i in 0..depth {
            let _ = writeln!(s, "{}-", " ".repeat(2 + i * 2));
        }
        s
    };
    assert!(fed_whole(&format!(
        "{}b:\n  c: *a\n",
        anchor_seq(SHALLOW - 2)
    )));
    let past = format!("{}b:\n  c: *a\n", anchor_seq(SHALLOW - 1));
    let (_, seen) = prepare_into(&past, Seen::default()).expect("prepared");
    assert!(seen.is_none());
}

/// What the pass refuses comes first, whatever the receiver has seen.
#[test]
fn a_refused_text_gives_prepares_refusal() {
    for text in [
        "a: 1\na: 2\n--- b\n",
        "a: 1\na: 2\n\tb: 3\n",
        "a: !!int x\nb: [\n",
    ] {
        assert_eq!(
            prepare_into(text, Seen::default()).map(|_| ()),
            prepare(text).map(|_| ()),
            "{text:?}"
        );
        assert!(prepare(text).is_err(), "{text:?}");
    }
}

/// The scan's tracking, edge by edge: each case reads differently if
/// one rule slips (found by mutation testing).
#[test]
fn the_tracking_holds_at_its_edges() {
    let indent = "a tab in the indentation (YAML indents with spaces)";
    let block = "a tab in a block scalar's indentation (YAML indents with spaces)";
    // A plain continuation may hold a tab at its indentation exactly,
    // after spaces too.
    assert_eq!(text("a: x\n \tb\n"), "a: x\n \tb\n");
    assert_eq!(text("a:\n  b: 1\n   \t\n"), "a:\n  b: 1\n   \t\n");
    // A token at a collection's own column keeps it open.
    assert_eq!(
        refused("a:\n  b:\n  x\n  \t\n"),
        format!("{indent} at line 4, column 3")
    );
    // A plain scalar goes on at its indentation (a `[` there is
    // text) and ends left of it (a `- [` there is tokens).
    assert_eq!(text("a: x\n [\nb\n"), "a: x\n [\nb\n");
    assert_eq!(text("a: x\n- [\n]\n"), "a: x\n- [\n   ]\n");
    // A second `---` ends the first document after any value.
    assert_eq!(
        text("a: \"1\"\n---\n\tb: [\n]\n"),
        "a: \"1\"\n---\n\tb: [\n]\n"
    );
    // `-x` and `?x` are plain scalars, not indicators.
    assert_eq!(text("  -x\n  \t\n"), "  -x\n  \t\n");
    assert_eq!(text("  ?x\n  \t\n"), "  ?x\n  \t\n");
    // `%` starts a directive only before the document.
    assert_eq!(text("a: 1\n%x: [\n]\n"), "a: 1\n%x: [\n     ]\n");
    // In a block plain scalar a flow indicator is text.
    assert_eq!(text("a: x{y\nb: [\n]\n"), "a: x{y\nb: [\n    ]\n");
    assert_eq!(text("a: x y:z w\nb: [\n]\n"), "a: x y:z w\nb: [\n    ]\n");
    // In a flow collection `>` and `|` start no block scalar (nor a
    // plain one, to libyaml).
    assert_eq!(
        refused("a: [>, b,\n  c]\nd: 1\n"),
        "a `|` or `>` can't start a value in a flow collection (quote the value) \
         at line 1, column 5"
    );
    // Anchors, aliases and tags before a flow collection.
    assert_eq!(text("a: &x [\nb]\n"), "a: &x [\n       b]\n");
    assert_eq!(text("a: &x_y-9 [\nb]\n"), "a: &x_y-9 [\n           b]\n");
    assert_eq!(text("a: !t [\nb]\n"), "a: !t [\n       b]\n");
    assert_eq!(text("a: [!t, [\nb]]\n"), "a: [!t, [\n    b]]\n");
    assert_eq!(text("a: [*x, [\nb]]\n"), "a: [*x, [\n    b]]\n");
    // Quotes: a backslash escapes only in double quotes, and each
    // style closes at its own quote.
    assert_eq!(text("a: 'x\\'\nb: [\n]\n"), "a: 'x\\'\nb: [\n    ]\n");
    assert_eq!(text("a: 'x\"y'\nb: [\n]\n"), "a: 'x\"y'\nb: [\n    ]\n");
    assert_eq!(text("a: \"x'y\"\nb: [\n]\n"), "a: \"x'y\"\nb: [\n    ]\n");
    assert_eq!(
        text("a: \"x\\\"y\"\nb: [\n]\n"),
        "a: \"x\\\"y\"\nb: [\n    ]\n"
    );
    // A block scalar's indentation indicator is in its header, not
    // in a comment after it.
    assert_eq!(
        refused("a: | # 2\n    x\n  \tb\n"),
        format!("{block} at line 3, column 3")
    );
    assert_eq!(text("a: |2 # c\n  x\n"), "a: |2 # c\n  x\n");
}

/// A `:` with no key before it on its line, which libyaml refuses
/// (saphyr reads an empty key), refused at the `:` as libyaml says.
#[test]
fn a_colon_with_no_key_is_refused() {
    let no_key = "a `:` with no key before it (a key must be on the `:`'s line)";
    for (input, at) in [
        (": x\n", "line 1, column 1"),
        ("a: 1\n: x\n", "line 2, column 1"),
        ("a: 1\n:\n", "line 2, column 1"),
        ("a:\n  : x\n", "line 2, column 3"),
        ("- : x\n", "line 1, column 3"),
        ("a: |\n  x\n: b\n", "line 3, column 1"),
        ("a:\n  - b\n  : c\n", "line 3, column 3"),
        // An explicit key takes one value, in its own collection.
        ("? a\n: b\n: c\n", "line 3, column 1"),
        ("? a\n:\n:\n", "line 3, column 1"),
        ("- ? a\n- : b\n", "line 2, column 3"),
        ("? a\nb: c\n: d\n", "line 3, column 1"),
        // In a flow collection, and after a key on an earlier line.
        ("x: {a: 1, : 2}\n", "line 1, column 11"),
        ("[a, : b]\n", "line 1, column 5"),
        ("{: x}\n", "line 1, column 2"),
        ("{\"k\n\": 1}\n", "line 2, column 2"),
        ("a: {\"k\n  x\": 1}\n", "line 2, column 5"),
        ("x: {a\n  : 1}\n", "line 2, column 3"),
        ("{\"a\"\n: 1}\n", "line 2, column 1"),
        ("{? a : b, : c}\n", "line 1, column 11"),
    ] {
        assert_eq!(refused(input), format!("{no_key} at {at}"), "{input:?}");
    }
    // libyaml accepts these: an explicit key's value, keys before
    // their `:` on the line, an anchor as the key.
    for input in [
        "? a\n: b\n",
        "?\n:\n",
        "- ? a\n  : b\n",
        "? a\n? b\n: c\n",
        "? |\n  x\n: b\n",
        "{? a : b}\n",
        "[? a : b]\n",
        "{? a\n: b}\n",
        "&x : 1\n",
        "\"a\": 1\n",
        "{\"a\":1}\n",
        "a: [b, c]\n",
        "a: x:y\n",
    ] {
        assert!(prepare(input).is_ok(), "{input:?}");
    }
}

/// A file holds one document, as Ansible's loader wants: a second one,
/// explicit or after the first one's end, is refused at its start.
#[test]
fn a_second_document_is_refused() {
    let second = "a second document (Ansible reads one document per file)";
    // saphyr-parser's error, in libyaml's words.
    let after = "did not find expected <document start>";
    assert_eq!(
        refused("a: 1\n---\nb: 2\n"),
        format!("{second} at line 2, column 1")
    );
    assert_eq!(
        refused("a: 1\n---\n"),
        format!("{second} at line 2, column 1")
    );
    assert_eq!(
        refused("a: 1\n...\n---\nb: 1\n"),
        format!("{second} at line 3, column 1")
    );
    // A broken second document is the second document.
    assert_eq!(
        refused("a: 1\n---\n[unclosed\n"),
        format!("{second} at line 2, column 1")
    );
    assert_eq!(
        refused("  a: 1\nb: 2\n"),
        format!("{after} at line 2, column 1")
    );
    assert_eq!(
        refused("a: 1\n...\nb: 2\n"),
        "content after the document's end marker (`...`) at line 3, column 1"
    );
    // An end marker and comments after the document are no document.
    for input in [
        "a: 1\n...\n",
        "a: 1\n...\n# c\n",
        "a: 1\n... # c\n",
        "---\n...\n",
        "a: 1\n...\n...\n",
    ] {
        assert!(prepare(input).is_ok(), "{input:?}");
    }
}

/// Anchors as libyaml's scanner and `PyYAML`'s composer take them: a
/// name of letters, digits, `_` and `-` ending at white space or an
/// indicator, defined once.
#[test]
fn anchors_are_named_and_defined_once() {
    let name = "an anchor or alias name is letters, digits, `_` and `-`, ending at a space";
    assert_eq!(
        refused("a: &x.y 1\n"),
        format!("{name} at line 1, column 6")
    );
    assert_eq!(refused("a: *x.y\n"), format!("{name} at line 1, column 6"));
    assert_eq!(refused("a: & 1\n"), format!("{name} at line 1, column 5"));
    assert_eq!(
        refused("a: &x:y 1\n"),
        format!("{name} at line 1, column 6")
    );
    assert_eq!(
        refused("- &a x\n- [&a y]\n"),
        "an anchor defined again (first at line 1, column 3) at line 2, column 4"
    );
    for input in [
        "a: &x_y-9 1\nb: *x_y-9\n",
        "a: [&x 1, *x]\n",
        "{&x a: 1}\n",
        "a: &x\n  b: 1\n",
        "&a : 1\n",
    ] {
        assert!(prepare(input).is_ok(), "{input:?}");
    }
}

/// In a flow collection a plain value's `:` right before a flow
/// indicator or `?` is refused, as libyaml refuses it; other `:`s in
/// it are text.
#[test]
fn a_colon_before_a_flow_indicator_is_refused_in_plain() {
    let colon = "a `:` right before `,`, `?` or a bracket in a flow collection's plain \
                 value (quote the value)";
    assert_eq!(
        refused("x: {key:}\n"),
        format!("{colon} at line 1, column 8")
    );
    assert_eq!(
        refused("x: [a:?]\n"),
        format!("{colon} at line 1, column 6")
    );
    assert_eq!(
        refused("x: [a:b:]\n"),
        format!("{colon} at line 1, column 8")
    );
    assert_eq!(
        refused("x: [a,\n  b:,c]\n"),
        format!("{colon} at line 2, column 4")
    );
    for input in [
        "{a:b}\n",
        "x: [a:b]\n",
        "{\"a\":}\n",
        "a: x:]\n",
        "x: [a: b]\n",
    ] {
        assert!(prepare(input).is_ok(), "{input:?}");
    }
}

/// A collection as a mapping key, which Ansible's loader refuses
/// ("found unhashable key"), is refused where it starts: nested, its
/// hashing would cost the depth squared.
#[test]
fn a_collection_key_is_refused() {
    let key = "a mapping key must be a scalar, not a collection";
    assert_eq!(
        refused("? [a]\n: 1\n"),
        format!("{key} at line 1, column 3")
    );
    assert_eq!(refused("[a]: 1\n"), format!("{key} at line 1, column 1"));
    assert_eq!(
        refused("x: {[a]: 1}\n"),
        format!("{key} at line 1, column 5")
    );
    assert_eq!(
        refused("a: 1\n? ? b\n"),
        format!("{key} at line 2, column 3")
    );
    assert_eq!(
        refused("a: &x [1]\nb:\n  *x : 1\n"),
        format!("{key} at line 3, column 3")
    );
    let nested = format!("{}v\n: 1\n", "? ".repeat(MAX_DEPTH - 1));
    assert_eq!(refused(&nested), format!("{key} at line 1, column 3"));
    // Values may be collections; an alias to a scalar may be a key.
    for input in [
        "a: [1]\nb: {c: [2]}\n",
        "a: &x 1\n*x : 2\n",
        "? a\n: [1]\n",
        "- [a]\n- {b: 1}\n",
        "? \n: x\n",
    ] {
        assert!(prepare(input).is_ok(), "{input:?}");
    }
}

/// An alias inside its own anchor stands for a collection still being
/// built: as a key it is a collection key, which Ansible's loader refuses
/// ("found unhashable key") as any other.
#[test]
fn a_self_alias_key_is_refused() {
    let key = "a mapping key must be a scalar, not a collection";
    assert_eq!(
        refused("x: &k {? *k : v}\n"),
        format!("{key} at line 1, column 10")
    );
    assert_eq!(
        refused("x: &k\n  *k : v\n"),
        format!("{key} at line 2, column 3")
    );
}

/// The first alias inside its own anchor, as a value, is where the file
/// writes it; an alias to a finished anchor isn't one. Only the
/// announcements reader refuses it: Ansible's loader builds a structure
/// that holds itself, so the other files keep it.
#[test]
fn a_self_alias_value_is_noted() {
    let at = |input: &str| prepare(input).expect(input).self_alias();
    assert_eq!(at("x: &a [*a]\n"), Some((1, 8)));
    assert_eq!(
        at("a: 1\nx: &e\n  any:\n    - *e\n    - *e\n"),
        Some((4, 7))
    );
    assert_eq!(at("x: &a [1]\ny: [*a]\n"), None);
    assert_eq!(at("x: &a [&b [*b], *a]\n"), Some((1, 12)));
    assert_eq!(at("x: &a {b: 1, <<: *a}\n"), Some((1, 18)));
    // Read from the rewritten text, placed in the text as written.
    assert_eq!(at("x: &a [\n*a]\n"), Some((2, 1)));
    assert_eq!(at("y: [\n]\nx: &a [\n *a, 2]\n"), Some((4, 2)));
}

/// Characters libyaml's reader refuses are refused at the first, by
/// code point only.
#[test]
fn control_characters_are_refused() {
    assert_eq!(
        refused("a: 1\nb: \"\u{1b}[0m\"\n"),
        "U+001B, a control character Ansible's YAML parser refuses (in a \
         double-quoted string, write it as \\u001b) at line 2, column 5"
    );
    for input in [
        "a: x\u{1}y\n",
        "# \u{7}\n",
        "a: x\u{7f}y\n",
        "a: x\u{80}y\n",
        "a: x\u{fffe}\n",
        "\0",
    ] {
        assert!(refused(input).starts_with("U+"), "{input:?}");
    }
    for input in [
        "a:\tb\n",
        "a: 1\r\nb: 2\r\n",
        "a: x\u{a0}y\n",
        "\u{feff}a: 1\n",
        "a: \u{1f600}\n",
        "a: \u{fffd}\n",
    ] {
        assert!(prepare(input).is_ok(), "{input:?}");
    }
}

/// Directives as libyaml reads them: `%YAML` 1.1 or 1.2, and `%TAG`.
#[test]
fn directives_are_read_as_libyaml_reads_them() {
    let version = "a %YAML directive for a version Ansible's parser doesn't read (1.1 or 1.2)";
    let unknown = "an unknown directive (Ansible's parser reads %YAML and %TAG)";
    for input in [
        "%YAML 1.0\n---\na: 1\n",
        "%YAML 1.3\n---\na: 1\n",
        "%YAML 2.0\n---\n",
        "%YAML\n---\n",
    ] {
        assert_eq!(
            refused(input),
            format!("{version} at line 1, column 1"),
            "{input:?}"
        );
    }
    assert_eq!(
        refused("# c\n%FOO bar\n---\n"),
        format!("{unknown} at line 2, column 1")
    );
    for input in [
        "%YAML 1.1\n---\na: 1\n",
        "%YAML  1.2 # c\n---\na: 1\n",
        "%TAG !e! tag:yaml.org,2002:\n---\na: !e!str 1\n",
    ] {
        assert!(prepare(input).is_ok(), "{input:?}");
    }
}

/// A tag ends where libyaml's does, at white space or a flow `,`.
#[test]
fn a_tag_is_followed_by_a_space() {
    let end = "a tag must be followed by a space";
    assert_eq!(refused("a: [!t]\n"), format!("{end} at line 1, column 7"));
    assert_eq!(
        refused("a: {b: !!str}\n"),
        format!("{end} at line 1, column 13")
    );
    assert_eq!(refused("a: !t# c\n"), format!("{end} at line 1, column 6"));
    assert_eq!(
        refused("a: [!t[x]]\n"),
        format!("{end} at line 1, column 7")
    );
    for input in [
        "a: [!unsafe, 1]\n",
        "a: !unsafe #c\n",
        "a: !<tag:yaml.org,2002:str> 1\n",
        "a: !!str x\n",
        "a: !\n",
        "a: ! x\n",
    ] {
        assert!(prepare(input).is_ok(), "{input:?}");
    }
}

/// In a flow collection libyaml reads `?` as a key's indicator whatever
/// follows it: one without a space after it is refused.
#[test]
fn a_flow_question_mark_needs_a_space() {
    let question = "a `?` in a flow collection must be followed by a space (quote a \
                    value that starts with `?`)";
    assert_eq!(
        refused("x: [?]\n"),
        format!("{question} at line 1, column 5")
    );
    assert_eq!(
        refused("x: {?x: 1}\n"),
        format!("{question} at line 1, column 5")
    );
    for input in ["x: [? a]\n", "x: ?a\n", "x: [\"?a\"]\n", "x: [a?b]\n"] {
        assert!(prepare(input).is_ok(), "{input:?}");
    }
}

/// A top-level block scalar's content at column 0 is refused: libyaml
/// ends the scalar there and finds no document start.
#[test]
fn a_top_level_block_scalar_is_indented() {
    let top = "a top-level block scalar's content must be indented (Ansible's \
               parser ends it here)";
    assert_eq!(refused("|\nfoo\n"), format!("{top} at line 2, column 1"));
    assert_eq!(
        refused("--- >\n\nfoo\n"),
        format!("{top} at line 3, column 1")
    );
    for input in ["--- |\n foo\n", "|\n# c\n", "|\n---\n", "a: |\n  x\nb: 1\n"] {
        let prepared = prepare(input);
        assert!(
            !prepared.as_ref().is_err_and(|r| r.message == top),
            "{input:?}: {prepared:?}"
        );
    }
}

/// A possible key lasts one line in every flow level, not only the
/// innermost: a flow collection closed on a later line is no key.
#[test]
fn a_flow_key_lasts_one_line() {
    let no_key = "a `:` with no key before it (a key must be on the `:`'s line)";
    assert_eq!(
        refused("x: {[a\n]: c}\n"),
        format!("{no_key} at line 2, column 2")
    );
    assert_eq!(
        refused("x: {{a: 1\n}: c}\n"),
        format!("{no_key} at line 2, column 2")
    );
}

/// An end marker with no document before it: libyaml finds no node.
#[test]
fn an_end_marker_with_no_document_is_refused() {
    let lone = "a document end marker (`...`) with no document before it";
    assert_eq!(refused("...\n"), format!("{lone} at line 1, column 1"));
    assert_eq!(refused("# c\n...\n"), format!("{lone} at line 2, column 1"));
    std::assert_matches!(prepare(""), Ok(_));
    std::assert_matches!(prepare("# c\n"), Ok(_));
}

/// NEL, LS and PS are line breaks to libyaml and not to saphyr: a file
/// holding one would read differently, so it is refused at the first.
#[test]
fn unicode_line_breaks_are_refused() {
    assert_eq!(
        refused("a: x\u{85}- y\n"),
        "U+0085 (NEL) is a line break to Ansible's YAML parser and not to sb's \
         (in a double-quoted string, write it as \\u0085) at line 1, column 5"
    );
    assert_eq!(
        refused("a: 1\r\nb: \"x\u{2028}y\"\n"),
        "U+2028 (LS) is a line break to Ansible's YAML parser and not to sb's \
         (in a double-quoted string, write it as \\u2028) at line 2, column 6"
    );
    assert!(refused("# \u{2029}\n").ends_with("at line 1, column 3"));
    assert!(refused("a\rb\u{2029}\n").ends_with("at line 2, column 2"));
    // Escaped, it is text.
    std::assert_matches!(prepare("a: \"x\\u2028y\"\n"), Ok(_));
}

/// A byte order mark past the stream's first character is refused
/// (decision 38): libyaml skips one at a line's start but counts it
/// as a column, and reads one elsewhere as text, where saphyr reads
/// it otherwise. The stream's own mark is no column.
#[test]
fn a_byte_order_mark_past_the_start_is_refused() {
    let bom = "U+FEFF, a byte order mark, is allowed only as the file's first \
               character (remove it, or in a double-quoted string write it as \\ufeff)";
    assert_eq!(
        refused("\u{feff}\u{feff}a: 1\nb: 2\n"),
        format!("{bom} at line 1, column 1")
    );
    assert_eq!(
        refused("a: 1\n\u{feff}b: 2\n"),
        format!("{bom} at line 2, column 1")
    );
    assert_eq!(
        refused("a: \"x\u{feff}y\"\n"),
        format!("{bom} at line 1, column 6")
    );
    assert_eq!(
        refused("\u{feff}a: x\u{feff}\n"),
        format!("{bom} at line 1, column 5")
    );
    // The stream's own mark isn't a column for other refusals either.
    assert!(refused("\u{feff}a: \u{1}\n").ends_with("at line 1, column 4"));
    std::assert_matches!(prepare("\u{feff}a: 1\n"), Ok(_));
    std::assert_matches!(prepare("a: \"x\\ufeffy\"\n"), Ok(_));
}

/// Nesting is limited, never length: `MAX_DEPTH` collections are read,
/// one more is refused where it starts, and an alias counts as the
/// collections it copies.
#[test]
fn nesting_is_limited_by_depth() {
    let deep = |n: usize| format!("a:\n  {}x\n", "- ".repeat(n));
    assert_eq!(
        prepare(&deep(MAX_DEPTH - 1)).expect("at the limit").depth(),
        MAX_DEPTH
    );
    let message = format!("nested deeper than {MAX_DEPTH} levels");
    assert_eq!(
        refused(&deep(MAX_DEPTH)),
        format!("{message} at line 2, column {}", 3 + 2 * (MAX_DEPTH - 1))
    );
    // Flow nesting stops at saphyr-parser's own limit, with its error.
    let flow = format!("a: {}x{}\n", "[".repeat(256), "]".repeat(256));
    assert!(
        refused(&flow).starts_with("recursion limit exceeded"),
        "{}",
        refused(&flow)
    );
    // An alias copies its anchor's height.
    let tall = format!("a: &x\n  {}x\n", "- ".repeat(MAX_DEPTH - 2));
    assert_eq!(
        prepare(&format!("{tall}b: *x\n")).expect("as deep").depth(),
        MAX_DEPTH - 1
    );
    assert_eq!(
        prepare(&format!("{tall}b:\n  - *x\n"))
            .expect("at it")
            .depth(),
        MAX_DEPTH
    );
    assert_eq!(
        refused(&format!("{tall}b: [[*x]]\n")),
        format!("{message} at line 3, column 6")
    );
    // Depth is the deepest branch, not the count of collections; the
    // text's length isn't limited.
    assert_eq!(
        prepare("a:\n  b: [1]\nc: [[1]]\n").expect("wide").depth(),
        3
    );
    assert_eq!(prepare("a: 1\n").expect("flat").depth(), 1);
    assert_eq!(prepare("").expect("empty").depth(), 0);
}

/// A tree past `SHALLOW` levels is handled on the deep stack, and one
/// as deep as `MAX_DEPTH` fits it; a panic there comes back.
#[test]
fn deep_trees_get_the_deep_stack() {
    assert_eq!(
        with_stack(SHALLOW, || std::thread::current()
            .name()
            .map(str::to_string))
        .expect("runs"),
        std::thread::current().name().map(str::to_string)
    );
    assert_eq!(
        with_stack(SHALLOW + 1, || std::thread::current()
            .name()
            .map(str::to_string))
        .expect("runs"),
        Some("sb-yaml".to_string())
    );
    let text = format!("a:\n  {}x\n", "- ".repeat(MAX_DEPTH - 1));
    let prepared = prepare(&text).expect("at the limit");
    let loaded = with_stack(prepared.depth(), || {
        let mut loader = saphyr::YamlLoader::<saphyr::YamlOwned>::default();
        Parser::new_from_str(prepared.text())
            .load(&mut loader, false)
            .expect("loads");
        loader.into_documents().len()
    });
    assert_eq!(loaded.expect("runs"), 1);
    let caught = std::panic::catch_unwind(|| with_stack(SHALLOW + 1, || panic!("inside")));
    std::assert_matches!(caught, Err(_));
}

/// Padding up to the budget exactly is allowed; one space more isn't.
#[test]
fn the_budget_is_inclusive() {
    // 1024 continuation lines padded by 1024 fill it exactly; the
    // closing line's padding is over it.
    let input = format!("{}[\n{}]\n", " ".repeat(1023), "1,\n".repeat(1024));
    let prepared = rewrite(&input, true).expect("prepares");
    assert_eq!(prepared.total, PAD_BUDGET);
    assert!(prepared.text.ends_with("\n]\n"));
}

/// A tag Ansible's loader has no constructor for is refused at its
/// node, as `PyYAML`'s constructor refuses it ("could not determine a
/// constructor for the tag"), checked with ansible-core 2.22.0's
/// `AnsibleLoader` on `PyYAML` 6.0.3 and libyaml 0.2.5 (the platform
/// note): a custom tag on a scalar, a collection, a key or the root,
/// a core tag `SafeConstructor` lacks, and `%TAG` handles that
/// resolve to one. The first in the file is named.
#[test]
fn a_tag_ansible_cannot_construct_is_refused() {
    for (input, line, column) in [
        ("a: !custom x\n", 1, 4),
        ("a: !custom {b: 1}\n", 1, 4),
        ("a: !custom [1]\n", 1, 4),
        ("!custom k: 1\n", 1, 1),
        ("!custom\na: 1\n", 1, 1),
        ("a: !!merge x\n", 1, 4),
        ("a: !!value x\n", 1, 4),
        ("a: !!python/str x\n", 1, 4),
        ("a: !!foo x\n", 1, 4),
        ("a: !<tag:x,2000:y> x\n", 1, 4),
        ("%TAG !e! tag:x,2000:\n---\na: !e!y 1\n", 3, 4),
        ("%TAG ! tag:yaml.org,2002:\n---\na: !unsafe x\n", 3, 4),
        ("%TAG !! tag:x,2000:\n---\na: !!str x\n", 3, 4),
        ("a: &x !custom 1\nb: *x\n", 1, 4),
        ("a: !unsafe {b: !custom 1}\n", 1, 16),
        ("a: !one 1\nb: !two 2\n", 1, 4),
        // Where Ansible's constructor builds the node, as anywhere but a
        // merge value, its list's items and an ordered-map item; inside
        // those too, and where an alias reuses one.
        ("a: [!custom {a: 1}]\n", 1, 5),
        ("<<: {a: !custom {b: 1}}\n", 1, 9),
        ("<<: !custom {a: !custom x}\n", 1, 17),
        ("a: !!omap [!custom {a: !custom x}]\n", 1, 24),
        ("m: &m !custom {a: 1}\n<<: *m\n", 1, 4),
    ] {
        let refusal = prepare(input).expect_err(input);
        assert_eq!(
            (refusal.line, refusal.column, refusal.message.as_str()),
            (line, column, NO_CONSTRUCTOR),
            "{input:?}"
        );
    }
    // A syntax error later in the file is named first, as libyaml's
    // parser stops before Ansible's constructor runs.
    let refusal = prepare("a: !custom x\nb: [\n").expect_err("unclosed");
    assert_ne!(refusal.message, NO_CONSTRUCTOR);
}

/// The tags Ansible's loader constructs pass: the non-specific `!`,
/// `SafeConstructor`'s core tags, ansible-core's `python/dict` and
/// `python/unicode`, and its own `!unsafe`, `!vault` and
/// `!vault-encrypted`, however they are written.
#[test]
fn the_tags_ansible_constructs_pass() {
    for input in [
        "a: ! 12\n",
        "a: ! {b: 1}\n",
        "a: !<!> x\n",
        "a: !!str 12\n",
        "a: !!int 12\n",
        "a: !!float 1\n",
        "a: !!bool true\n",
        "a: !!null ''\n",
        "a: !!binary aGk=\n",
        "a: !!timestamp 2001-01-01\n",
        "a: !!map {b: 1}\n",
        "a: !!seq [1]\n",
        "a: !!omap [b: 1]\n",
        "a: !!pairs [b: 1]\n",
        "a: !!set {b}\n",
        "a: !!python/dict {b: 1}\n",
        "a: !!python/unicode x\n",
        "a: !unsafe x\n",
        "a: !unsafe {b: 1}\n",
        "a: !vault x\n",
        "a: !vault-encrypted x\n",
        "a: !<tag:yaml.org,2002:str> x\n",
        "a: !<tag:yaml.org,2002:%73tr> x\n",
        "a: !<!unsafe> x\n",
        "a: !%75nsafe x\n",
        "%TAG !e! tag:yaml.org,2002:\n---\na: !e!str x\n",
        "%TAG ! tag:yaml.org,2002:\n---\na: !str x\n",
        "%TAG ! !\n---\na: !unsafe x\n",
    ] {
        assert!(prepare(input).is_ok(), "{input:?}: {:?}", prepare(input));
    }
}

/// A plain `=` or `<<` value is YAML 1.1's value or merge tag, which
/// Ansible's loader has no constructor for (ansible-core 2.22.0's
/// `AnsibleLoader`: "could not determine a constructor"), also tagged
/// `!`, `!unsafe` or `!vault` in any style (quoted, a block scalar),
/// which resolve the text as if plain. As a key of a mapping
/// `construct_mapping` builds, an untagged plain or `!`-tagged `=` is
/// text and `<<` a merge key; `!unsafe` and `!vault` refuse them there
/// too. Quoted and untagged, `!!str` or longer, either is a string.
/// The first refusal of Ansible's constructor in the file is named,
/// whatever its kind.
#[test]
fn a_plain_value_or_merge_value_is_refused() {
    for (input, line, column, name) in [
        ("a: =\n", 1, 4, "="),
        ("a:\n  - <<\n", 2, 5, "<<"),
        ("a: [=]\n", 1, 5, "="),
        ("a: {b: <<}\n", 1, 8, "<<"),
        ("? =\n: <<\n", 2, 3, "<<"),
        ("a: ! =\n", 1, 4, "="),
        ("a: !unsafe <<\n", 1, 4, "<<"),
        ("a: !vault =\n", 1, 4, "="),
        ("a: ! '='\n", 1, 4, "="),
        ("a: ! \"<<\"\n", 1, 4, "<<"),
        ("a: !unsafe '='\n", 1, 4, "="),
        ("a: !unsafe \"<<\"\n", 1, 4, "<<"),
        ("a: !vault '='\n", 1, 4, "="),
        ("a: !vault-encrypted '<<'\n", 1, 4, "<<"),
        ("a: !<!unsafe> '='\n", 1, 4, "="),
        ("a: !unsafe |\n  =\n", 1, 4, "="),
        ("a: !unsafe >\n  =\n", 1, 4, "="),
        ("a: ! |\n  =\n", 1, 4, "="),
        ("!unsafe =: 1\n", 1, 1, "="),
        ("!unsafe <<: {b: 1}\n", 1, 1, "<<"),
        ("a: !unsafe [=]\n", 1, 13, "="),
        ("a: !!omap [=: 1]\n", 1, 12, "="),
        ("a: !!pairs [<<: {b: 1}]\n", 1, 13, "<<"),
        ("a: !!omap [! =: 1]\n", 1, 12, "="),
        ("=\n", 1, 1, "="),
        ("a: =\nb: !custom x\n", 1, 4, "="),
    ] {
        let refusal = prepare(input).expect_err(input);
        let tag = if name == "=" { "value" } else { "merge" };
        assert_eq!(
            (refusal.line, refusal.column, refusal.kind),
            (line, column, Refused::Syntax),
            "{input:?}"
        );
        assert_eq!(
            refusal.message,
            format!(
                "a `{name}` value is YAML 1.1's {tag} tag, which Ansible's YAML loader \
                 has no constructor for (quote it, untagged or tagged `!!str`)"
            ),
            "{input:?}"
        );
    }
    assert_eq!(
        prepare("a: !custom x\nb: =\n").expect_err("custom").message,
        NO_CONSTRUCTOR
    );
    for input in [
        "=: 1\n",
        "? =\n",
        "{=: 1}\n",
        "<<: {b: 1}\n",
        "<<: [{b: 1}]\n",
        "a: '='\n",
        "a: \"<<\"\n",
        "a: !!str =\n",
        "a: ==\n",
        "a: <<<\n",
        "a: |\n  =\n",
        "! =: 1\n",
        "! <<: {b: 1}\n",
        "a: !unsafe =x\n",
        "a: !unsafe ['=']\n",
        "a: !unsafe {=: 1}\n",
        "a: !!set {=}\n",
        "a: !!python/dict {=: 1}\n",
    ] {
        assert!(prepare(input).is_ok(), "{input:?}: {:?}", prepare(input));
    }
}

/// After a top-level block scalar a comment ended, the first document
/// holds only that scalar, its lines blank: any other node, or a
/// second block scalar, isn't; a document's or the stream's own events
/// are.
#[test]
fn only_the_top_scalar_follows_its_comment() {
    let mut count = 0;
    for event in [
        Event::MappingStart(0, None),
        Event::SequenceStart(0, None),
        Event::Alias(1),
        Event::Scalar("\n".into(), ScalarStyle::Plain, 0, None),
    ] {
        assert!(!only_top_scalar(&event, &mut count), "{event:?}");
    }
    assert_eq!(count, 0, "only block scalars count");
    assert!(only_top_scalar(&Event::DocumentEnd, &mut count));
    let block = Event::Scalar("\n \n".into(), ScalarStyle::Literal, 0, None);
    assert!(only_top_scalar(&block, &mut count), "the first, blank");
    assert!(!only_top_scalar(&block, &mut count), "a second");
    let mut fresh = 0;
    let text = Event::Scalar("x\n".into(), ScalarStyle::Folded, 0, None);
    assert!(!only_top_scalar(&text, &mut fresh), "not blank");
}

/// A plain value YAML 1.1 reads as a type whose constructor refuses
/// it is refused as a tag mismatch, as ansible-core 2.22.0's
/// `AnsibleLoader` refuses it: an impossible date or timestamp, `0b_`
/// or `0x_` (`int('', 2)`); a key too, and under `!`, `!unsafe` or
/// `!vault` in any style. A valid one, or one quoted and untagged,
/// passes.
#[test]
fn a_plain_value_its_yaml_1_1_type_refuses_is_refused() {
    for (input, line, column) in [
        ("a: 2027-02-30\n", 1, 4),
        ("a: 2027-13-01\n", 1, 4),
        ("a: 0000-01-01\n", 1, 4),
        ("a: 2027-01-01 24:00:00\n", 1, 4),
        ("a: 2027-01-01 23:59:60\n", 1, 4),
        ("a: 2027-01-01T01:02:03+23:60\n", 1, 4),
        ("a: 2027-2-30 1:02:03\n", 1, 4),
        ("2027-02-30: x\n", 1, 1),
        ("a: [2027-02-30]\n", 1, 5),
        ("a: ! '2027-02-30'\n", 1, 4),
        ("a: !unsafe '2027-02-30'\n", 1, 4),
        ("a: !unsafe |\n  2027-02-30\n", 1, 4),
        ("a: 0b_\n", 1, 4),
        ("a: +0x__\n", 1, 4),
        ("0b_: 1\n", 1, 1),
        ("a: ! '0b_'\n", 1, 4),
    ] {
        let refusal = prepare(input).expect_err(input);
        assert_eq!(
            (refusal.line, refusal.column, refusal.kind),
            (line, column, Refused::TagMismatch),
            "{input:?}"
        );
    }
    for input in [
        "a: 2028-02-29\n",
        "a: 2027-01-01T01:02:03+23:59\n",
        "a: 2027-1-1\n",
        "a: 2027-1-1 1:02:03\n",
        "a: '2027-02-30'\n",
        "a: !!str 2027-02-30\n",
        "a: |\n  2027-02-30\n",
        "a: 0_\n",
        "a: 0b1_\n",
        "a: 1._\n",
        "a: 08\n",
        "a: 1:60\n",
        "a: !unsafe '5'\n",
        "a: ! 'yes'\n",
    ] {
        assert!(prepare(input).is_ok(), "{input:?}: {:?}", prepare(input));
    }
}

/// `!vault` takes only a text YAML 1.1 reads as a string, in any
/// style (ansible-core's "the '!vault' tag requires a string value").
#[test]
fn a_vault_value_must_be_a_string() {
    for input in [
        "a: !vault 5\n",
        "a: !vault '5'\n",
        "a: !vault ''\n",
        "a: !vault\n",
        "a: !vault yes\n",
        "a: !vault '2027-01-01'\n",
        "a: !vault |\n  5\n",
        "a: !vault-encrypted 5\n",
        "a: !vault ~\n",
    ] {
        let refusal = prepare(input).expect_err(input);
        assert_eq!(
            (refusal.line, refusal.column, refusal.kind),
            (1, 4, Refused::TagMismatch),
            "{input:?}"
        );
    }
    for input in [
        "a: !vault x\n",
        "a: !vault 'x'\n",
        "a: !vault |\n  $ANSIBLE_VAULT;1.1;AES256\n  6162\n",
    ] {
        assert!(prepare(input).is_ok(), "{input:?}: {:?}", prepare(input));
    }
}

/// A merge key's value is a mapping or a list of mappings, an alias
/// as its anchor's node; an `!!omap` or `!!pairs` item a mapping of
/// one key (`SafeConstructor`'s `flatten_mapping`,
/// `construct_yaml_omap` and `construct_yaml_pairs`, ansible-core
/// 2.22.0). `!!set` takes any mapping.
#[test]
fn merge_values_and_ordered_map_items_are_checked() {
    for (input, line, column) in [
        ("<<: x\n", 1, 5),
        ("<<: [x]\n", 1, 6),
        ("<<: [{a: 1}, x]\n", 1, 14),
        ("s: &s x\n<<: *s\n", 2, 5),
        ("<<: ~\n", 1, 5),
        ("<<:\n", 1, 3),
        ("a: {<<: 5}\n", 1, 9),
        ("? <<\n: x\n", 2, 3),
        ("<<: [[1]]\n", 1, 6),
        ("<<: {<<: x}\n", 1, 10),
        ("q: &q [x]\n<<: *q\n", 2, 5),
        ("<<: !unsafe x\n", 1, 5),
        ("a: !!set {<<}\n", 1, 13),
        ("a: !unsafe {<<: x}\n", 1, 17),
        ("a: !!omap [{a: 1, b: 2}]\n", 1, 12),
        ("a: !!omap [x]\n", 1, 12),
        ("a: !!omap [{}]\n", 1, 12),
        ("a: !!omap [[1]]\n", 1, 12),
        ("a: !!pairs [{a: 1, b: 2}]\n", 1, 13),
        ("a: !!pairs [x]\n", 1, 13),
        ("s: &s x\na: !!omap [*s]\n", 2, 12),
        ("m: &m {a: 1, b: 2}\na: !!omap [*m]\n", 2, 12),
        // What such a node holds is constructed.
        ("<<: !!str {a: !!int x}\n", 1, 15),
        ("a: !!omap [!!str {a: !!int x}]\n", 1, 22),
    ] {
        let refusal = prepare(input).expect_err(input);
        assert_eq!(
            (refusal.line, refusal.column, refusal.kind),
            (line, column, Refused::TagMismatch),
            "{input:?}: {}",
            refusal.message
        );
    }
    assert_eq!(
        prepare("<<: x\n").expect_err("scalar").message,
        "a merge key (`<<`) takes a mapping or a list of mappings, not a scalar (Ansible's \
         YAML loader refuses it)"
    );
    assert_eq!(
        prepare("a: !!omap [{a: 1, b: 2}]\n")
            .expect_err("two")
            .message,
        "an item of `!!omap` is a mapping of one key, not 2 keys (Ansible's YAML loader \
         refuses it)"
    );
    for input in [
        "m: &m {a: 1}\n<<: *m\n",
        "m: &m {a: 1}\n<<: [*m]\n",
        "<<: []\n",
        "<<: {}\n",
        "<<: !!map {}\n",
        "! <<: {b: 1}\n",
        "\"<<\": x\n",
        "<<: !!omap [a: 1]\n",
        "q: &q [{a: 1}]\n<<: *q\n",
        "<<: !unsafe {a: 1}\n",
        "<<: !!set {a}\n",
        "<<: [!!set {a}]\n",
        "a: !unsafe {<<: {b: 1}}\n",
        "a: !!set {<<: {b: 1}}\n",
        "a: !!omap [a: 1]\n",
        "a: !!omap []\n",
        "a: !!pairs [a: 1]\n",
        "a: !!set {a: [1]}\n",
        "a: !!omap [a: 1, a: 2]\n",
        "m: &m {a: 1}\na: !!omap [*m]\n",
        "a: !!omap [{a: {b: 1, c: 2}}]\n",
        // A merge value's, a merge list item's and an ordered-map
        // item's own tag is never constructed (`flatten_mapping`,
        // `construct_yaml_omap`): only what they hold.
        "<<: !vault {a: 1}\n",
        "<<: !!str {}\n",
        "<<: [!!str {}]\n",
        "<<: !!int [{a: 1}]\n",
        "<<: !vault [{a: 1}]\n",
        "<<: !!seq {a: 1}\n",
        "a: !!omap [!vault {a: 1}]\n",
        "a: !!omap [!!str {a: 1}]\n",
        "a: !!pairs [!!int {a: 1}]\n",
        // A tag with no constructor too: none is looked for there.
        "<<: !custom {a: 1}\n",
        "<<: !!merge {a: 1}\n",
        "<<: !!value {a: 1}\n",
        "<<: [!custom {a: 1}]\n",
        "<<: !custom [{a: 1}]\n",
        "a: !!omap [!custom {a: 1}]\n",
        "a: !!pairs [!custom {a: 1}]\n",
    ] {
        assert!(prepare(input).is_ok(), "{input:?}: {:?}", prepare(input));
    }
}

/// A tagged node its tag's constructor refuses is refused at the node
/// as a tag mismatch, after any syntax error in the file, the value
/// never quoted (`construct`'s tests hold the cases).
#[test]
fn a_tagged_node_its_constructor_refuses_is_a_tag_mismatch() {
    for (input, line, column) in [
        ("a: !!int s3cret\n", 1, 4),
        ("a:\n  - !!bool maybe\n", 2, 5),
        ("a: !!str [1]\n", 1, 4),
        ("!!int k: 1\n", 1, 1),
        ("a: !!seq x\nb: !!int x\n", 1, 4),
        ("a: !!timestamp 2027-02-30\n", 1, 4),
        ("a: !vault {b: 1}\n", 1, 4),
    ] {
        let refusal = prepare(input).expect_err(input);
        assert_eq!(
            (refusal.line, refusal.column, refusal.kind),
            (line, column, Refused::TagMismatch),
            "{input:?}"
        );
        assert!(!refusal.message.contains("s3cret"), "{}", refusal.message);
    }
    let refusal = prepare("a: !!int x\nb: [\n").expect_err("unclosed");
    assert_eq!(refusal.kind, Refused::Syntax);
    for input in [
        "a: !!int 1:30\n",
        "a: !!bool yes\n",
        "a: !!null x\n",
        "a: !unsafe [1]\n",
    ] {
        assert!(prepare(input).is_ok(), "{input:?}: {:?}", prepare(input));
    }
}

/// Every scalar's text as [`Prepared::load`] hands it on.
fn loaded(input: &str) -> Vec<String> {
    struct Texts(Vec<String>);
    impl<'input> saphyr_parser::SpannedEventReceiver<'input> for Texts {
        fn on_event(&mut self, event: Event<'input>, _: saphyr_parser::Span) {
            if let Event::Scalar(text, ..) = event {
                self.0.push(text.into_owned());
            }
        }
    }
    let prepared = prepare(input).unwrap_or_else(|refusal| panic!("{input:?}: {refusal}"));
    let mut texts = Texts(Vec::new());
    prepared.load(&mut texts).expect("loads");
    texts.0
}

/// A comment at column 0 under a top-level block scalar with no
/// content yet ends the scalar, as libyaml ends it, where saphyr reads
/// it as content: the scalar holds the blank lines above (kept only by
/// `+`), the comments after it stay comments, and content after it is
/// refused where libyaml refuses it. Each value and position is
/// libyaml 0.2.5's through `PyYAML` 6.0.3; an indented comment stays
/// content in both.
#[test]
fn a_comment_at_column_0_ends_a_top_level_block_scalar() {
    for (input, value) in [
        ("--- >\n\n# c\n", ""),
        ("--- |+\n\n# c\n", "\n"),
        ("--- |+\n\n\n# c\n\n", "\n\n"),
        ("--- >\n   \n# c\n", ""),
        ("|+\n\n# c\n", "\n"),
        (">\n# c\n", ""),
        ("|+\n\n# c\n\n\n", "\n"),
        ("|+\n# c", ""),
        ("--- |-\n\n# c\n# d\n", ""),
        ("--- |+\n\n# c\n...\n", "\n"),
        ("--- |-\n\n# c\n# d\n...\n", ""),
        (">+\n\n # c\n", "\n# c\n"),
    ] {
        assert_eq!(loaded(input), [value], "{input:?}");
    }
    let after = "content after the top-level block scalar that the comment above \
                 ended (Ansible's parser reads one node per document)";
    assert_eq!(
        refused(">\n# c\nfoo\n"),
        format!("{after} at line 3, column 1")
    );
    assert_eq!(
        refused("|\n# c\n  x\n"),
        format!("{after} at line 3, column 3")
    );
    // A `---` under it, or under the comment, is a second document
    // (saphyr read it as content).
    let second = "a second document (Ansible reads one document per file)";
    assert_eq!(
        refused("|\n---\nb\n"),
        format!("{second} at line 2, column 1")
    );
    assert_eq!(
        refused("|\n\n---\n"),
        format!("{second} at line 3, column 1")
    );
    assert_eq!(
        refused("|\n# c\n---\nb\n"),
        format!("{second} at line 3, column 1")
    );
    assert_eq!(loaded("|\n...\n"), [""]);
    // A tab in a line's leading white space after it is refused, as
    // libyaml refuses it in block context, at the tab.
    for (input, line, column) in [
        ("|\n# c\n\t# d\n", 3, 1),
        ("|\n# c\n\t\n", 3, 1),
        ("|\n# c\n \n\t\n", 4, 1),
        ("|\n# c\n \tfoo\n", 3, 2),
    ] {
        assert_eq!(
            refused(input),
            format!("{TAB_INDENT} at line {line}, column {column}"),
            "{input:?}"
        );
    }
    // Positions after the emptied lines are the file's, a lone `\r`
    // before one included.
    assert_eq!(
        refused("|\n# c\n...\n---\nb\n"),
        refused("|\n\n...\n---\nb\n")
    );
    assert_eq!(
        refused("|\r# c\n...\n---\nb\n"),
        format!("{second} at line 4, column 1")
    );
    // An end marker ends the scalar there: what follows it is between
    // documents, where libyaml takes no tab.
    assert_eq!(
        refused("|\n...\n\t\n"),
        format!("{TAB_INDENT} at line 3, column 1")
    );
    assert_eq!(loaded("|\n...\n# c\n"), [""]);
    // Where the scan and saphyr read such a text apart (here saphyr
    // reads the indented `>` lines as the scalar's and the next `>` as
    // more content; found by a fuzz), libyaml's value doesn't stand in:
    // refused.
    let read_apart = "|\n  >\n\r\n>\n\n# c\n";
    assert!(
        refused(read_apart).starts_with(AFTER_TOP_SCALAR),
        "{:?}",
        prepare(read_apart)
    );
    // The fuzz's first such text held a second byte order mark, which
    // the character check now refuses before the scan.
    let apart = "\u{feff}\u{feff}&a \n\n>\r\r\n>##&a :\n>\n#\u{feff}%#:";
    assert!(prepare(apart).is_err(), "{:?}", prepare(apart));
    // The comment lines are emptied, what they held counted.
    let prepared = prepare("|\n# c\n  # d\n").expect("reads");
    assert_eq!(prepared.text(), "|\n\n\n");
    let end = prepared.original(&Marker::new(4, 4, 0));
    assert_eq!((end.index(), end.line(), end.col()), (12, 4, 0));
    let mid = prepared.original(&Marker::new(3, 3, 0));
    assert_eq!(mid.index(), 6);
}

/// A block scalar at the end of a file without a final line break
/// ends without one, as in libyaml and yaml.v3 (go.yaml.in/yaml/v3
/// v3.0.5, `yaml_parser_scan_block_scalar`: only a line break it read
/// is kept); saphyr-parser 0.4.1 adds one. Each expected value is
/// libyaml 0.2.5's through `PyYAML` 6.0.3, and yaml.v3's where the
/// platform note shows it.
#[test]
fn a_block_scalar_at_the_end_keeps_no_break_it_lacks() {
    for (input, value) in [
        ("a: |\n  x", "x"),
        ("a: |+\n  x", "x"),
        ("a: |-\n  x", "x"),
        ("a: >\n  x", "x"),
        ("a: >\n  x\n\n  y", "x\ny"),
        ("a: |2\n   x", " x"),
        ("a: |\n\n  x", "\nx"),
        ("- |\n x", "x"),
        ("|\n x", "x"),
        // A last line of spaces only: content past the indentation,
        // a blank line at it, nothing left of it.
        ("a: |\n  x\n    ", "x\n  "),
        ("a: |-\n  x\n    ", "x\n  "),
        ("a: |\n  x\n  ", "x\n"),
        ("a: |+\n  x\n  ", "x\n"),
        ("a: |\n  x\n ", "x\n"),
        ("a: |+\n  x\n ", "x\n"),
        ("a:\n  b: |\n    x\n  ", "x\n"),
        ("a: |\n  x\r\n  ", "x\n"),
        // No content line.
        ("a: |+\n  ", ""),
        ("a: |\n  ", ""),
        ("a: |+\n\n  ", "\n"),
        ("a: |+\n", ""),
        ("a: |+", ""),
        // A tag or an anchor before the header.
        ("k: !vault |\n  x", "x"),
        ("k: !vault |\n  x\n  ", "x\n"),
        ("a: &x |\n  x\n ", "x\n"),
        ("a: &x |1\n  ", " "),
        ("a: !!str >\n     - z\n\n\n   ", "- z\n"),
        ("a: !unsafe |+\n  ", ""),
        ("a: |2\n    x\n  ", "  x\n"),
        ("a:\n  - |1\n    x\n   ", " x\n"),
        ("a: |+\n\n\n\n   ", "\n\n\n"),
        // An indentation indicator and no content line.
        ("- a: |+1\n  ", ""),
        ("- a: >+1 #c\n  ", ""),
        ("a: !!str >+1  \n\n ", "\n"),
        ("- - >+1\n\n\n\n   ", "\n\n\n"),
        // With a final line break, as saphyr reads it.
        ("a: |\n  x\n", "x\n"),
        ("a: |\n  x\n\n", "x\n"),
        ("a: |+\n  x\n\n", "x\n\n"),
    ] {
        assert_eq!(
            loaded(input).last().map(String::as_str),
            Some(value),
            "{input:?}"
        );
    }
    // Not at the end: as saphyr reads it, a tagged one and one with no
    // content line included; only the last scalar loses its break.
    assert_eq!(loaded("a: |\n  x\nb: 1"), ["a", "x\n", "b", "1"]);
    assert_eq!(
        loaded(
            "a: !vault |\n          $ANSIBLE_VAULT;1.1;AES256\n          6162\n     # note\nb: 1\n"
        ),
        ["a", "$ANSIBLE_VAULT;1.1;AES256\n6162\n", "b", "1"]
    );
    assert_eq!(
        loaded("a:\n  b: |+\n\n\n  c: 1\n"),
        ["a", "b", "\n\n", "c", "1"]
    );
    assert_eq!(loaded("a: |\n  x\nb: |\n  y"), ["a", "x\n", "b", "y"]);
    // Padding before it doesn't move the end.
    assert_eq!(
        loaded("a: [1,\n2]\nb: |\n  x").last().map(String::as_str),
        Some("x")
    );
    // A byte order mark doesn't either.
    assert_eq!(
        loaded("\u{feff}a: |\n  x").last().map(String::as_str),
        Some("x")
    );
}
