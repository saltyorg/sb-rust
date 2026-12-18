use super::*;

fn tokens(src: &str) -> (Vec<Tok>, Vec<String>) {
    let mut msgs = Messages::new("f.cfg".into(), false);
    let mut lx = Lexer::new(src.as_bytes());
    let mut out = Vec::new();
    loop {
        match lx.next(&mut msgs) {
            Ok(Tok::Eof) | Err(_) => break,
            Ok(t) => out.push(t),
        }
    }
    (out, msgs.lines())
}

fn s(text: &str) -> Tok {
    Tok::Str(BxStr::new(text.chars().collect()).ok())
}

#[test]
fn keywords_win_ties_and_lose_to_longer_words() {
    let (t, _) = tokens("BOX boxes\nend endx\n");
    assert_eq!(
        t,
        vec![
            Tok::Box,
            Tok::AsciiId("boxes".into()),
            Tok::End,
            Tok::AsciiId("endx".into())
        ]
    );
    let (t, _) = tokens("box a\ndelim ?\" Delimiter x\" Delimit ");
    assert_eq!(t[2], Tok::ChgDel);
    assert_eq!(t[3], Tok::DelimSpec);
    assert_eq!(t[4], Tok::ChgDel);
    assert_eq!(t[5], Tok::DelimSpec, "x\" is one");
    assert_eq!(t[6], Tok::AsciiId("Delimit".into()));
}

#[test]
fn strings_and_escapes() {
    let (t, m) = tokens("box a\nx \"a\\\"b\" \"c\\\\\" \"d\n");
    assert_eq!(t[3], s("a\"b"));
    assert_eq!(t[4], s("c\\"));
    assert_eq!(t[5], Tok::Unrec);
    assert_eq!(m, vec!["boxes: f.cfg: line 2: Unterminated String -- \"d"]);
    let (t, _) = tokens("box a\nx \"no newline\"");
    assert_eq!(t[3], Tok::Unrec, "a string needs a newline after its line");
    let (t, _) = tokens("box a\ndelim ?' 'x?'y'\n");
    assert_eq!(t[4], s("x'y"));
}

#[test]
fn a_nul_ends_a_string() {
    let (t, m) = tokens("box a\nx \"a\0b\"\n");
    assert_eq!(t[3], Tok::Unrec);
    assert_eq!(m, vec!["boxes: f.cfg: line 2: Unterminated String -- \"a"]);
}

#[test]
fn delimiter_errors() {
    let (_, m) = tokens("box a\ndelim abc\ndelim aa\ndelim ab\n");
    assert_eq!(
        m,
        vec![
            "boxes: f.cfg: line 2: invalid string delimiter specification -- abc",
            "boxes: f.cfg: line 3: string delimiter and escape char may not be the same",
            "boxes: f.cfg: line 4: invalid string delimiter -- b (try one of \"~'!|)",
        ]
    );
}

#[test]
fn samples() {
    let (t, _) = tokens("box a\nsample\n\n  x\n\n  y  \n  ends\nshapes");
    assert_eq!(t[2], Tok::Sample);
    assert_eq!(t[3], s("  x\n\n  y\n"));
    assert_eq!(t[4], Tok::EndSample);
    assert_eq!(t[5], Tok::Shapes);
    let (t, m) = tokens("box a\nsample\nends\n");
    assert_eq!(t[3..], [Tok::Unrec, Tok::EndSample]);
    assert_eq!(
        m,
        vec!["boxes: f.cfg: line 3: SAMPLE block must not be empty"]
    );
    let (t, _) = tokens("box a\nsample x ends\n");
    assert_eq!(t[3], Tok::EndSample, "a mid-line ends ends the sample");
    let (t, _) = tokens("box a\nsample x ENDS\n");
    assert_eq!(t[3], Tok::EndSample, "a mid-line ENDS ends the sample");
    let (t, _) = tokens("box a\nsample\n x\nENDS \r\n");
    assert_eq!(t[3], s(" x\n"));
    let (t, _) = tokens("box a\nsample\n x\nends");
    assert_eq!(t.len(), 3, "no newline after ends: the file ends first");
}

/// A string or sample read for a token the parser drops isn't built,
/// and a character `bxs_from_unicode` refuses in it is reported as
/// when it is built.
#[test]
fn a_dropped_string_reports_what_a_built_one_does() {
    let read = |dropping: bool| {
        let src = "box a\nx \"a\u{85}\" \"ok\"\nsample\n b\u{85}\nends\nsample\n c\nends\n";
        let mut msgs = Messages::new("f.cfg".into(), false);
        let mut lx = Lexer::new(src.as_bytes());
        lx.dropping = dropping;
        let mut built = Vec::new();
        loop {
            match lx.next(&mut msgs) {
                Ok(Tok::Eof) | Err(_) => break,
                Ok(Tok::Str(s)) => built.push(s.is_some()),
                Ok(_) => {}
            }
        }
        (built, msgs.lines())
    };
    let (built, messages) = read(false);
    // A sample with a refused character is built empty.
    assert_eq!(built, [false, true, true, true]);
    assert_eq!(messages.len(), 2, "{messages:?}");
    assert_eq!(read(true), (vec![false; 4], messages));
}

#[test]
fn counted_messages_stop_at_five_per_design() {
    let src = "box a\n\"\n\"\n\"\n\"\n\"\n\"\nend a\nbox b\n\"\n";
    let (_, m) = tokens(src);
    assert_eq!(m.len(), 6);
    assert!(m[5].contains("line 10"));
}

#[test]
fn parent_lines() {
    let (t, _) = tokens("parent\r\nparent  /x/y  \nparent\nparent \r\n");
    assert_eq!(t[0], Tok::Parent, "a CRLF right after parent ends it");
    let t = t[1..].to_vec();
    assert_eq!(t[0], Tok::Parent);
    assert_eq!(
        t[1],
        Tok::Filename(BxStr::new("/x/y".chars().collect()).ok())
    );
    assert_eq!(t[2], Tok::Parent);
    assert_eq!(t[3], Tok::Parent);
    assert_eq!(t[4], Tok::Filename(Some(BxStr::empty())));
    let mut msgs = Messages::new("f".into(), false);
    let mut lx = Lexer::new(b"parent\rx\n");
    assert_eq!(lx.next(&mut msgs), Ok(Tok::Parent));
    assert_eq!(lx.next(&mut msgs), Err(Jammed));
}

#[test]
fn shapes_elastic_and_symbols() {
    let (t, _) = tokens("box a\nshapes { NNW (\"x\") }\nelastic (n, wsw)\npadding { a -2 }\n");
    assert_eq!(
        t[2..],
        [
            Tok::Shapes,
            Tok::Sym(b'{'),
            Tok::Shape(1),
            Tok::Sym(b'('),
            s("x"),
            Tok::Sym(b')'),
            Tok::Sym(b'}'),
            Tok::Elastic,
            Tok::Sym(b'('),
            Tok::Shape(2),
            Tok::Sym(b','),
            Tok::Shape(13),
            Tok::Sym(b')'),
            Tok::Padding,
            Tok::Sym(b'{'),
            Tok::AsciiId("a".into()),
            Tok::Number(-2),
            Tok::Sym(b'}'),
        ]
    );
}

#[test]
fn words_comments_and_marks() {
    let (t, _) =
        tokens("\u{feff} box gr\u{fc}n # c\nglobal once replace reverse to with tags author\n#x");
    assert_eq!(t[0], Tok::Box);
    assert_eq!(t[1], Tok::BxWord);
    assert_eq!(
        t[2..10],
        [
            Tok::RxpFlag(true),
            Tok::RxpFlag(false),
            Tok::Replace,
            Tok::Reverse,
            Tok::To,
            Tok::With,
            Tok::Tags,
            Tok::Keyword("author".into())
        ]
    );
    assert_eq!(t[10], Tok::Unrec, "a comment needs a newline");
    let (t, _) = tokens("\u{feff}box");
    assert_eq!(
        t,
        vec![Tok::BxWord],
        "a mark joined to a word is part of it"
    );
    let (t, _) = tokens("\u{feff} box");
    assert_eq!(t, vec![Tok::Box]);
}

#[test]
fn numbers_as_atoi_reads_them() {
    assert_eq!(atoi(b"42"), 42);
    assert_eq!(atoi(b"-7"), -7);
    assert_eq!(atoi(b"+3"), 3);
    assert_eq!(atoi(b"99999999999"), 1_215_752_191);
    assert_eq!(atoi(b"99999999999999999999"), -1);
    assert_eq!(atoi(b"-99999999999999999999"), 0);
}

#[test]
fn utf8_sequences() {
    assert_eq!(utf8_len("é".as_bytes()), 2);
    assert_eq!(utf8_len("日".as_bytes()), 3);
    assert_eq!(utf8_len("😀".as_bytes()), 4);
    assert_eq!(utf8_len(b"\xed\xa0\x80"), 0);
    assert_eq!(utf8_len(b"\xe0\x80\x80"), 0);
    assert_eq!(utf8_len(b"\xf4\x90\x80\x80"), 0);
    assert_eq!(utf8_len(b"\xc3"), 0);
    assert_eq!(decode(b"a\xffb\xe2\x82x\0z"), vec!['a', '?', 'b', '?', 'x']);
}

/// The Unicode Standard's well-formed sequences (Table 3-7) at each
/// lead byte's edges, and each continuation byte missing in turn.
#[test]
fn utf8_sequences_at_their_edges() {
    let well_formed: [&[u8]; 14] = [
        b"\xc2\x80",
        b"\xdf\xbf",
        b"\xe0\xa0\x80",
        b"\xe0\xbf\xbf",
        b"\xe1\x80\x80",
        b"\xec\xbf\xbf",
        b"\xed\x80\x80",
        b"\xed\x9f\xbf",
        b"\xee\x80\x80",
        b"\xef\xbf\xbf",
        b"\xf0\x90\x80\x80",
        b"\xf1\x80\x80\x80",
        b"\xf3\xbf\xbf\xbf",
        b"\xf4\x8f\xbf\xbf",
    ];
    for s in well_formed {
        assert_eq!(utf8_len(s), s.len(), "{s:x?}");
    }
    let ill_formed: [&[u8]; 16] = [
        b"\xc1\xbf",
        b"\xc2A",
        b"\xe0\x9f\x80",
        b"\xe0\xa0A",
        b"\xe1A\x80",
        b"\xe1\x80A",
        b"\xed\xa0\x80",
        b"\xed\x80A",
        b"\xf0\x8f\x80\x80",
        b"\xf0\x90A\x80",
        b"\xf0\x90\x80A",
        b"\xf1A\x80\x80",
        b"\xf1\x80A\x80",
        b"\xf1\x80\x80A",
        b"\xf4\x80\x80A",
        b"\xf5\x80\x80\x80",
    ];
    for s in ill_formed {
        assert_eq!(utf8_len(s), 0, "{s:x?}");
    }
}

#[test]
fn a_refused_character_is_reported_where_it_is_read() {
    let (t, m) = tokens("box a\nx \"a\u{85}\"\n");
    assert_eq!(t[3], Tok::Str(None));
    assert_eq!(
        m,
        vec!["boxes: illegal character '\u{85}' (0x00000085) encountered in string"]
    );
}
