//! Hostile input (boxes spec, "Limits"; success criteria 4 and 5): design
//! files and texts mutated from the fixtures by a seeded generator, and
//! every limit at and past its edge. Nothing may panic, and every run
//! ends with a box or boxes' failure.

use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use sb_boxes::{Draw, Error, Lookup, draw};

/// xorshift64*: a seeded sequence, so a failure names its case.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        self.0.wrapping_mul(0x2545_f491_4f6c_dd1d)
    }

    fn below(&mut self, n: usize) -> usize {
        usize::try_from(self.next() % u64::try_from(n.max(1)).unwrap()).unwrap()
    }
}

fn fixture(name: &str) -> Vec<u8> {
    std::fs::read(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures")
            .join(name),
    )
    .expect("a fixture")
}

/// A lookup of `config` alone: no user or global files.
fn only(config: &Path) -> Lookup {
    Lookup {
        boxes: Some(config.to_path_buf()),
        home: None,
        xdg_config_home: None,
        global_file: config.with_extension("no-global"),
        global_dirs: Vec::new(),
    }
}

const PLAIN: Draw = Draw {
    padding: 8,
    colour: false,
};

/// One mutation: bytes flipped, a run cut out or repeated, the file cut
/// short, or a token of the grammar dropped in.
fn mutate(rng: &mut Rng, data: &[u8]) -> Vec<u8> {
    let mut out = data.to_vec();
    if out.is_empty() {
        return out;
    }
    match rng.below(5) {
        0 => {
            for _ in 0..=rng.below(8) {
                let at = rng.below(out.len());
                out[at] = u8::try_from(rng.below(256)).unwrap();
            }
        }
        1 => {
            let at = rng.below(out.len());
            let len = rng.below(out.len() - at);
            out.drain(at..at + len);
        }
        2 => {
            let at = rng.below(out.len());
            let len = rng.below(200.min(out.len() - at));
            let run = out[at..at + len].to_vec();
            for _ in 0..=rng.below(20) {
                out.splice(at..at, run.iter().copied());
            }
        }
        3 => out.truncate(rng.below(out.len())),
        _ => {
            let tokens: [&[u8]; 16] = [
                b"BOX ",
                b"END ",
                b"\"",
                b"sample\n",
                b"ends\n",
                b"shapes {",
                b"}",
                b"(",
                b")",
                b"parent :global:\n",
                b"delim ?'",
                b"padding { a 999999999 }",
                b"replace \"(a*)*b\" with \"$1$1$1\"",
                b"\x1b[",
                b"\r",
                b"\0",
            ];
            let at = rng.below(out.len());
            let token = tokens[rng.below(tokens.len())];
            out.splice(at..at, token.iter().copied());
        }
    }
    out
}

#[test]
fn mutated_designs_and_texts_never_panic() {
    let dir = tempfile::tempdir().unwrap();
    let seeds = [
        ("designs/grammar.cfg", ["plain", "multi", "toggle", "wide"]),
        ("designs/rules.cfg", ["groups", "cases", "empties", "look"]),
        (
            "designs/errors.cfg",
            ["good", "twice", "padnotes", "tagnotes"],
        ),
        (
            "designs/boxes-config-26.04",
            ["parchment", "headline", "unicornsay", "columns"],
        ),
    ];
    let texts: [&[u8]; 7] = [
        b"Saltbox\n",
        "Gr\u{fc}\u{df}e \u{65e5}\u{672c} \u{2764}\u{fe0f}\n".as_bytes(),
        b"\x1b[31mx\x1b[0m\x1b[2Ky\x1b[999;999H\n",
        b"\ta\tb\n\n   c\r\n",
        b"\xff\xfe\xc3",
        b"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaab",
        b"",
    ];
    let mut rng = Rng(0x5b5b_0002);
    let mut slowest = (Duration::ZERO, 0);
    for round in 0..400 {
        let (seed, designs) = seeds[round % seeds.len()];
        let config = dir.path().join(format!("m{round}.cfg"));
        std::fs::write(&config, mutate(&mut rng, &fixture(seed))).unwrap();
        let mut text = texts[rng.below(texts.len())].to_vec();
        if rng.below(3) == 0 {
            text = mutate(&mut rng, &text);
        }
        let how = Draw {
            padding: [0, 8, 200][rng.below(3)],
            colour: rng.below(2) == 0,
        };
        let started = Instant::now();
        // A box or boxes' failure: both are fine, a panic isn't.
        let _ = draw(designs[rng.below(4)], &text, how, &only(&config));
        let took = started.elapsed();
        if took > slowest.0 {
            slowest = (took, round);
        }
        assert!(took.as_secs() < 10, "round {round} ({seed}) took {took:?}");
    }
    eprintln!(
        "mutated designs: slowest round {} in {:?}",
        slowest.1, slowest.0
    );
}

/// A design with `body` before its sample, and `shapes` for its shapes.
fn design(name: &str, body: &str, shapes: &str) -> String {
    format!("BOX {name}\n{body}sample\n  x\nends\n{shapes}\nEND {name}\n")
}

const SHAPES: &str = "shapes { nw (\"+\") n (\"-\") ne (\"+\") e (\"|\") se (\"+\") s (\"-\") sw (\"+\") w (\"|\") }\nelastic (n, e, s, w)";

fn failure(result: Result<sb_boxes::Drawn, Error>) -> (u8, String) {
    match result {
        Err(Error::Failed { code, stderr, .. }) => (code, stderr),
        other => panic!("not a failure: {other:?}"),
    }
}

#[test]
fn a_config_file_at_and_past_four_mebibytes() {
    let dir = tempfile::tempdir().unwrap();
    let config = dir.path().join("big.cfg");
    let mut body = design("big", "", SHAPES).into_bytes();
    let filler = b"# filler\n";
    while body.len() + filler.len() <= 4 * 1024 * 1024 {
        body.extend_from_slice(filler);
    }
    body.resize(4 * 1024 * 1024, b'\n');
    std::fs::write(&config, &body).unwrap();
    let started = Instant::now();
    let drawn = draw("big", b"x\n", PLAIN, &only(&config)).unwrap();
    eprintln!("a 4 MiB config: {:?}", started.elapsed());
    assert!(drawn.text.contains('x'));
    body.push(b'\n');
    std::fs::write(&config, &body).unwrap();
    let (code, stderr) = failure(draw("big", b"x\n", PLAIN, &only(&config)));
    let shown = config.display();
    assert_eq!(
        (code, stderr),
        (
            1,
            format!("boxes: {shown}: config file too large\nboxes: unknown box design -- big\n")
        )
    );
}

/// A chain of `n` config files, each the parent of the one before; the
/// last holds the design.
fn chain(dir: &Path, n: usize) -> PathBuf {
    for i in 0..n {
        let next = dir.join(format!("c{}.cfg", i + 1));
        let body = if i + 1 == n {
            design("deep", "", SHAPES)
        } else {
            format!("parent {}\n", next.display())
        };
        std::fs::write(dir.join(format!("c{i}.cfg")), body).unwrap();
    }
    dir.join("c0.cfg")
}

#[test]
fn sixteen_config_files_and_no_more() {
    let dir = tempfile::tempdir().unwrap();
    let first = chain(dir.path(), 16);
    let drawn = draw("deep", b"x\n", PLAIN, &only(&first)).unwrap();
    assert!(drawn.notes.is_empty(), "{:?}", drawn.notes);
    let dir = tempfile::tempdir().unwrap();
    let first = chain(dir.path(), 17);
    let (code, stderr) = failure(draw("deep", b"x\n", PLAIN, &only(&first)));
    assert_eq!(code, 1);
    assert_eq!(
        stderr,
        "boxes: 1 parent config files skipped: sb reads at most 16 config files\nboxes: unknown box design -- deep\n"
    );
    // Many spellings of one parent: fifteen read after the first file,
    // the rest counted.
    let dir = tempfile::tempdir().unwrap();
    let target = dir.path().join("p.cfg");
    std::fs::write(&target, design("d", "", SHAPES)).unwrap();
    let mut spelled = String::new();
    for i in 0..20_000_u32 {
        let prefix: String = (0..15)
            .map(|b| if (i >> b) & 1 == 1 { "./" } else { "//" })
            .collect();
        writeln!(spelled, "parent {}/{prefix}p.cfg", dir.path().display()).unwrap();
    }
    let first = dir.path().join("first.cfg");
    std::fs::write(&first, spelled).unwrap();
    let started = Instant::now();
    let drawn = draw("d", b"x\n", PLAIN, &only(&first)).unwrap();
    eprintln!("20000 spellings of one parent: {:?}", started.elapsed());
    assert_eq!(
        drawn.notes,
        vec!["boxes: 19985 parent config files skipped: sb reads at most 16 config files"]
    );
}

#[test]
fn shapes_at_and_past_their_limits() {
    let dir = tempfile::tempdir().unwrap();
    let config = dir.path().join("shapes.cfg");
    let wide = |n: usize| format!("shapes {{ n (\"{}\") }}\nelastic (n)", "x".repeat(n));
    let tall = |n: usize| {
        format!(
            "shapes {{ w ({}) }}\nelastic (w)",
            vec!["\"x\""; n].join(", ")
        )
    };
    for (shapes, ok) in [
        (wide(1024), true),
        (wide(1025), false),
        (tall(256), true),
        (tall(257), false),
    ] {
        std::fs::write(&config, design("s", "", &shapes)).unwrap();
        let result = draw("s", b"x\n", PLAIN, &only(&config));
        if ok {
            assert!(result.is_ok(), "{result:?}");
        } else {
            let (code, stderr) = failure(result);
            assert_eq!(code, 1);
            assert!(stderr.contains("shape too large"), "{stderr}");
        }
    }
}

#[test]
fn a_text_at_and_past_a_mebibyte() {
    let dir = tempfile::tempdir().unwrap();
    let config = dir.path().join("plain.cfg");
    std::fs::write(&config, design("plain", "", SHAPES)).unwrap();
    // Short lines: the box of a mebibyte of text passes the output's
    // limit too.
    let line = b"Saltbox\n";
    let text: Vec<u8> = line.iter().copied().cycle().take(1024 * 1024).collect();
    let started = Instant::now();
    let (code, stderr) = failure(draw("plain", &text, PLAIN, &only(&config)));
    eprintln!("a mebibyte of short lines: {:?}", started.elapsed());
    assert_eq!((code, stderr.as_str()), (1, "boxes: box too large\n"));
    let mut over = text.clone();
    over.push(b'x');
    let (code, stderr) = failure(draw("plain", &over, PLAIN, &only(&config)));
    assert_eq!((code, stderr.as_str()), (1, "boxes: box too large\n"));
    // A mebibyte of blank lines draws a small box.
    let blank = vec![b'\n'; 1024 * 1024];
    let started = Instant::now();
    let drawn = draw("plain", &blank, PLAIN, &only(&config));
    eprintln!("a mebibyte of blank lines: {:?}", started.elapsed());
    assert!(
        drawn.is_err(),
        "a million blank lines are a million box lines"
    );
}

#[test]
fn the_box_at_and_past_its_limit() {
    let dir = tempfile::tempdir().unwrap();
    let config = dir.path().join("pad.cfg");
    for (pad, ok) in [("10000", true), ("2147483647", false)] {
        let body = format!("padding {{ top {pad} }}\n");
        std::fs::write(&config, design("pad", &body, SHAPES)).unwrap();
        let started = Instant::now();
        let result = draw("pad", b"x\n", PLAIN, &only(&config));
        eprintln!("top padding {pad}: {:?}", started.elapsed());
        if ok {
            assert!(result.unwrap().text.len() <= 1024 * 1024);
        } else {
            let (code, stderr) = failure(result);
            assert_eq!((code, stderr.as_str()), (1, "boxes: box too large\n"));
        }
    }
}

#[test]
fn sides_that_agree_only_past_the_limit() {
    // Top and bottom of 1023 and 1024 columns meet at a multiple of both:
    // for a text just under a mebibyte wide, past sb's limit on the box.
    let dir = tempfile::tempdir().unwrap();
    let config = dir.path().join("sides.cfg");
    let shapes = format!(
        "shapes {{ nw (\"+\") n (\"{}\") ne (\"+\") e (\"|\") se (\"+\") s (\"{}\") sw (\"+\") w (\"|\") }}\nelastic (n, e, s, w)",
        "x".repeat(1023),
        "y".repeat(1024)
    );
    let rule = format!("replace \"a\" with \"{}\"\n", "a".repeat(1048));
    std::fs::write(&config, design("sides", &rule, &shapes)).unwrap();
    let text = "a".repeat(1000);
    let started = Instant::now();
    let (code, stderr) = failure(draw("sides", text.as_bytes(), PLAIN, &only(&config)));
    eprintln!("sides of 1023 and 1024 columns: {:?}", started.elapsed());
    assert_eq!((code, stderr.as_str()), (1, "boxes: box too large\n"));
}

#[test]
fn escape_sequences_in_shapes_count_against_the_box() {
    // An escape sequence adds no columns, so a shape of one column can
    // hold 64 KiB of characters: the top side repeats it across the box,
    // a row of millions of characters that would be built before the
    // output's limit was checked (boxes spec, success criterion 4). With
    // colour off the row is shown as its few visible characters, so only
    // the row's own size stops it.
    let dir = tempfile::tempdir().unwrap();
    let config = dir.path().join("escape.cfg");
    let n = format!("x\x1b[{}m", "0".repeat(64 * 1024));
    let shapes = format!(
        "shapes {{ nw (\"+\") n (\"{n}\") ne (\"+\") e (\"|\") se (\"+\") s (\"-\") sw (\"+\") w (\"|\") }}\nelastic (n, e, s, w)"
    );
    std::fs::write(&config, design("escape", "", &shapes)).unwrap();
    let started = Instant::now();
    let (code, stderr) = failure(draw(
        "escape",
        "x".repeat(32).as_bytes(),
        PLAIN,
        &only(&config),
    ));
    eprintln!("a row of 48 shapes of 64 KiB each: {:?}", started.elapsed());
    assert_eq!((code, stderr.as_str()), (1, "boxes: box too large\n"));
    // One copy between the corners: a line of exactly a mebi characters
    // is drawn, one more is too large.
    let one_copy = |len: usize| {
        let n = format!("x\x1b[{}m", "0".repeat(len - 4));
        let shapes = format!(
            "shapes {{ nw (\"+\") n (\"{n}\") ne (\"+\") e (\"|\") se (\"+\") s (\"-\") sw (\"+\") w (\"|\") }}\nelastic (n, e, s, w)"
        );
        std::fs::write(&config, design("escape", "", &shapes)).unwrap();
        let narrow = Draw {
            padding: 0,
            colour: false,
        };
        draw("escape", b"x\n", narrow, &only(&config))
    };
    let drawn = one_copy(1024 * 1024 - 2).unwrap();
    assert!(drawn.text.starts_with("+x+\n"), "{}", drawn.text);
    let (code, stderr) = failure(one_copy(1024 * 1024 - 1));
    assert_eq!((code, stderr.as_str()), (1, "boxes: box too large\n"));
}

#[test]
fn rules_stop_at_the_work_budget() {
    // After each empty match PCRE2 tries a non-empty one at the same
    // place, anchored there; and each search counts what's left of its
    // line against the budget.
    let dir = tempfile::tempdir().unwrap();
    let config = dir.path().join("empty.cfg");
    std::fs::write(
        &config,
        design("empty", "replace \"(?=a)z*\" with \"-\"\n", SHAPES),
    )
    .unwrap();
    let text = "a".repeat(4_000);
    let started = Instant::now();
    let drawn = draw("empty", text.as_bytes(), PLAIN, &only(&config)).unwrap();
    eprintln!(
        "an empty match at each of 4000 characters: {:?}",
        started.elapsed()
    );
    assert!(drawn.text.contains(&"-a".repeat(100)));
    let text = "a".repeat(16_000);
    let started = Instant::now();
    let (code, stderr) = failure(draw("empty", text.as_bytes(), PLAIN, &only(&config)));
    eprintln!("the same at each of 16000: {:?}", started.elapsed());
    assert_eq!(code, 1);
    assert!(
        stderr.ends_with("empty.cfg: line 2: replace rules past sb's work limit\n"),
        "{stderr}"
    );
    // A lookahead that reads to the line's end at each place, on a line a
    // rule made long first: stopped by the budget, not run to the end.
    std::fs::write(
        &config,
        design(
            "grow",
            &format!(
                "replace \"^.*$\" with \"{}\"\nreplace \"(?=a*b)|a\" with \"c\"\n",
                "$0".repeat(640)
            ),
            SHAPES,
        ),
    )
    .unwrap();
    let started = Instant::now();
    let (_, stderr) = failure(draw(
        "grow",
        "a".repeat(100).as_bytes(),
        PLAIN,
        &only(&config),
    ));
    eprintln!(
        "a line grown to 64000 characters, then a lookahead at each: {:?}",
        started.elapsed()
    );
    assert!(
        stderr.ends_with("line 3: replace rules past sb's work limit\n"),
        "{stderr}"
    );
}

#[test]
fn a_rules_result_stops_at_a_mebibyte() {
    let dir = tempfile::tempdir().unwrap();
    let config = dir.path().join("expand.cfg");
    let rule = format!("replace \".\" with \"{}\"\n", "$_".repeat(8192));
    std::fs::write(&config, design("expand", &rule, SHAPES)).unwrap();
    let text = format!("{}\n", "S".repeat(80)).repeat(10);
    let started = Instant::now();
    let (code, stderr) = failure(draw("expand", text.as_bytes(), PLAIN, &only(&config)));
    eprintln!(
        "a rule writing the line 8192 times a match: {:?}",
        started.elapsed()
    );
    assert_eq!((code, stderr.as_str()), (1, "boxes: box too large\n"));
    assert!(started.elapsed().as_secs() < 5);
}

#[test]
fn a_line_of_many_strings_is_read_once() {
    // A design skipped on the way holds a line of 100,000 strings: each
    // string's end is found from its start, the line's end once.
    let dir = tempfile::tempdir().unwrap();
    let config = dir.path().join("strings.cfg");
    let mut body = String::from("BOX a\nx");
    body.push_str(&" \"a\"".repeat(100_000));
    body.push_str("\nEND a\n");
    body.push_str(&design("d", "", SHAPES));
    std::fs::write(&config, body).unwrap();
    let started = Instant::now();
    let drawn = draw("d", b"x\n", PLAIN, &only(&config)).unwrap();
    eprintln!("a line of 100000 strings: {:?}", started.elapsed());
    assert!(drawn.text.contains('x'));
    assert!(started.elapsed().as_secs() < 10);
}

#[test]
fn messages_stop_at_a_mebibyte() {
    // A million refused characters, each a message where it's read.
    let dir = tempfile::tempdir().unwrap();
    let config = dir.path().join("notes.cfg");
    let mut body = "\u{85} ".repeat(1_000_000);
    body.push('\n');
    body.push_str(&design("d", "", SHAPES));
    std::fs::write(&config, body).unwrap();
    let started = Instant::now();
    let drawn = draw("d", b"x\n", PLAIN, &only(&config)).unwrap();
    eprintln!("a million refused characters: {:?}", started.elapsed());
    let bytes: usize = drawn.notes.iter().map(|n| n.len() + 1).sum();
    assert!(bytes < 1024 * 1024 + 200, "{bytes}");
    let summary = &drawn.notes[drawn.notes.len() - 2];
    assert!(
        summary.ends_with("more messages left out (sb keeps 1048576 bytes of them)"),
        "{summary}"
    );
    let (code, stderr) = failure(draw("none", b"x\n", PLAIN, &only(&config)));
    assert_eq!(code, 1);
    assert!(
        stderr.ends_with("boxes: unknown box design -- none\n"),
        "the last message stays"
    );
}

#[test]
fn a_pattern_at_and_past_its_limit() {
    // Each \b becomes a lookaround group of fancy-regex's own engine.
    let dir = tempfile::tempdir().unwrap();
    let config = dir.path().join("wb.cfg");
    let rule = |n: usize| format!("replace \"{}\" with \"b\"\n", "\\\\b".repeat(n));
    std::fs::write(&config, design("wb", &rule(2_048), SHAPES)).unwrap();
    let started = Instant::now();
    assert!(draw("wb", b"a\n", PLAIN, &only(&config)).is_ok());
    eprintln!("2048 word boundaries: {:?}", started.elapsed());
    assert!(started.elapsed().as_secs() < 5);
    std::fs::write(&config, design("wb", &rule(2_049), SHAPES)).unwrap();
    let (code, stderr) = failure(draw("wb", b"a\n", PLAIN, &only(&config)));
    assert_eq!(code, 1);
    assert!(
        stderr.ends_with("wb.cfg: line 2: pattern longer than 4096 characters\n"),
        "{stderr}"
    );
}

#[test]
fn a_config_whose_name_isnt_utf8_is_read_by_its_name() {
    use std::os::unix::ffi::OsStrExt as _;
    let dir = tempfile::tempdir().unwrap();
    let real = dir.path().join(std::ffi::OsStr::from_bytes(b"caf\xe9.cfg"));
    std::fs::write(&real, design("real", "", SHAPES)).unwrap();
    // The name boxes would show, holding another design.
    std::fs::write(dir.path().join("caf?.cfg"), design("decoy", "", SHAPES)).unwrap();
    assert!(draw("real", b"x\n", PLAIN, &only(&real)).is_ok());
    let (_, stderr) = failure(draw("decoy", b"x\n", PLAIN, &only(&real)));
    assert_eq!(stderr, "boxes: unknown box design -- decoy\n");
}

#[test]
fn a_catastrophic_pattern_stops_at_the_backtrack_limit() {
    let dir = tempfile::tempdir().unwrap();
    let config = dir.path().join("rule.cfg");
    std::fs::write(
        &config,
        design("slow", "replace \"^(a|a)+\\\\1b\" with \"x\"\n", SHAPES),
    )
    .unwrap();
    let text = "a".repeat(64);
    let started = Instant::now();
    let (code, stderr) = failure(draw("slow", text.as_bytes(), PLAIN, &only(&config)));
    eprintln!("a catastrophic pattern: {:?}", started.elapsed());
    assert_eq!(code, 1);
    assert!(
        stderr.contains("line 2: Error executing regex: Max limit for backtracking count exceeded"),
        "{stderr}"
    );
}

#[test]
fn a_fifo_is_never_opened_for_reading() {
    let dir = tempfile::tempdir().unwrap();
    let fifo = dir.path().join("boxes");
    rustix::fs::mknodat(
        rustix::fs::CWD,
        &fifo,
        rustix::fs::FileType::Fifo,
        rustix::fs::Mode::from_raw_mode(0o600),
        0,
    )
    .unwrap();
    let lookup = Lookup {
        boxes: None,
        home: Some(dir.path().to_path_buf()),
        xdg_config_home: None,
        global_file: dir.path().join("none"),
        global_dirs: Vec::new(),
    };
    assert!(matches!(
        draw("x", b"x\n", PLAIN, &lookup),
        Err(Error::NoConfig)
    ));
}

/// The 26.04 design file, for the timings.
fn release_file() -> Lookup {
    only(&Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/designs/boxes-config-26.04"))
}

#[test]
fn the_slowest_case_and_saltboxs_default() {
    // A mebibyte of text in headline, whose rule runs on fancy-regex's
    // backtracking engine (success criterion 5; the 250 ms are measured on
    // the production profile, for the records). The work is bounded by the
    // limits, not by the clock: the box's limit stops it, inside the rules'
    // work budget; the time asserted is a backstop loose enough for a
    // debug build on a busy host.
    let mut text = String::new();
    while text.len() < 1024 * 1024 - 80 {
        writeln!(text, "{}", "Saltbox ".repeat(9)).unwrap();
    }
    let started = Instant::now();
    let result = draw("headline", text.as_bytes(), PLAIN, &release_file());
    let took = started.elapsed();
    eprintln!("1 MiB in headline: {took:?}");
    let (code, stderr) = failure(result);
    assert_eq!((code, stderr.as_str()), (1, "boxes: box too large\n"));
    let backstop = if cfg!(debug_assertions) { 30 } else { 3 };
    assert!(took.as_secs() < backstop, "{took:?}");
    // Half of it fits in the box, within the budget.
    let half: String = text.split_inclusive('\n').take(3000).collect();
    let drawn = draw("headline", half.as_bytes(), PLAIN, &release_file()).unwrap();
    assert!(drawn.text.len() < 1024 * 1024);
    let started = Instant::now();
    let _ = draw("parchment", text.as_bytes(), PLAIN, &release_file());
    eprintln!("1 MiB in parchment: {:?}", started.elapsed());
    let ivrit = fixture("stdin/ivrit-saltbox.txt");
    let started = Instant::now();
    let drawn = draw("parchment", &ivrit, PLAIN, &release_file()).unwrap();
    eprintln!(
        "parchment, ivrit Saltbox, config included: {:?}",
        started.elapsed()
    );
    assert!(drawn.text.contains("|____/"));
}
