use std::path::{Path, PathBuf};

use super::*;

/// A lookup with a global file and one parent that opens.
struct Fake {
    global: Option<&'static str>,
}

impl Files for Fake {
    fn global(&self, msgs: &mut Messages) -> Option<PathBuf> {
        if self.global.is_none() {
            msgs.plain("Can't find config file.");
        }
        self.global.map(PathBuf::from)
    }

    fn can_open(&self, path: &Path) -> bool {
        path.to_str()
            .is_some_and(|p| p == "there.cfg" || p.starts_with('p'))
    }
}

const SHAPES: &str = "shapes { nw (\"+\") n (\"-\") ne (\"+\") e (\"|\") se (\"+\") s (\"-\") sw (\"+\") w (\"|\") }\nelastic (n, e, s, w)\n";

fn design(name: &str, body: &str) -> String {
    format!("BOX {name}\n{body}sample\n  x\nends\n{SHAPES}END {name}\n")
}

fn parse_with(
    src: &str,
    wanted: &str,
    aliases: &[String],
    global: Option<&'static str>,
) -> (Parsed, Vec<String>) {
    let mut msgs = Messages::new("f.cfg".into(), false);
    let parsed = parse(
        src.as_bytes(),
        "f.cfg",
        wanted,
        aliases,
        &Fake { global },
        &mut msgs,
    );
    (parsed, msgs.lines())
}

fn run(src: &str, wanted: &str) -> (Parsed, Vec<String>) {
    parse_with(src, wanted, &[], None)
}

#[test]
fn a_plain_design_is_built() {
    let (p, m) = run(&design("one", ""), "ONE");
    assert_eq!(m, Vec::<String>::new());
    let d = p.design.unwrap();
    assert_eq!(
        (d.name.as_str(), d.minwidth, d.minheight, d.indentmode),
        ("one", 3, 3, 'b')
    );
    assert!(d.shape[2].elastic && !d.shape[0].elastic);
    assert_eq!(d.file, "f.cfg");
}

#[test]
fn speed_mode_skips_other_designs_silently_and_stops_at_the_one_asked_for() {
    let src = format!(
        "{}{}{}",
        design("a", "author \"x\"\n"),
        design("b", ""),
        "BOX c\nthis is junk\n"
    );
    let (p, m) = run(&src, "b");
    assert_eq!(p.design.unwrap().name, "b");
    assert_eq!(m, Vec::<String>::new());
    let (p, m) = run(&src, "c");
    assert!(p.design.is_none());
    // `this` is a free word, `is` not the string it needs.
    assert_eq!(
        m,
        vec![
            "boxes: f.cfg: line 17: syntax error",
            "boxes: f.cfg: line 17: skipping to next design"
        ]
    );
}

#[test]
fn aliases_find_a_design_unless_an_earlier_file_has_them() {
    let src =
        "BOX main, other, Third\nsample\n x\nends\nshapes { n (\"-\") }\nelastic (n)\nEND main\n";
    assert_eq!(
        run(src, "THIRD").0.design.unwrap().aliases,
        vec!["other", "Third"]
    );
    let (p, _) = parse_with(src, "other", &["OTHER".into()], None);
    assert!(
        p.design.is_none(),
        "the alias belongs to an earlier file's design"
    );
}

#[test]
fn syntax_errors_recover_at_the_next_design() {
    let src = format!("BOX x\nshapes {{ nw \"+\" }}\nEND x\n{}", design("x", ""));
    let (p, m) = run(&src, "x");
    assert_eq!(
        m,
        vec![
            "boxes: f.cfg: line 2: syntax error",
            "boxes: f.cfg: line 2: skipping to next design"
        ]
    );
    assert!(p.design.is_some());
}

#[test]
fn no_syntax_error_within_three_tokens_of_the_last() {
    // After a skipped design, BOX and the name shift two tokens: a fault
    // in the third is a quiet one.
    let src = format!("{}BOX q }}\nEND q\n", design("skipped", ""));
    let (_, m) = run(&src, "q");
    assert_eq!(m, vec!["boxes: f.cfg: line 8: skipping to next design"]);
}

#[test]
fn an_empty_file_is_a_syntax_error() {
    let (p, m) = run("", "x");
    assert!(p.design.is_none());
    assert_eq!(
        m,
        vec![
            "boxes: f.cfg: line 1: syntax error",
            "boxes: f.cfg: line 1: skipping to next design"
        ]
    );
}

#[test]
fn design_names_and_ends() {
    let (_, m) = run("BOX grün\nEND grün\n", "x");
    assert_eq!(
        m[0],
        "boxes: f.cfg: line 1: box design name must consist of printable standard ASCII characters."
    );
    let (_, m) = run(&design("a", "").replace("END a", "END b"), "a");
    assert_eq!(
        m[0],
        "boxes: f.cfg: line 7: box design name differs at BOX and END"
    );
    let (_, m) = run("BOX a\nsample\n x\nends\nEND a\n", "a");
    assert_eq!(
        m[0],
        "boxes: f.cfg: line 5: entries SAMPLE, SHAPES, and ELASTIC are mandatory"
    );
}

#[test]
fn keywords_and_indent() {
    let (p, _) = run(&design("a", "indent \"TEXT\"\n"), "a");
    assert_eq!(p.design.unwrap().indentmode, 'T');
    let (_, m) = run(&design("a", "indent \"up\"\n"), "a");
    assert_eq!(
        m[0],
        "boxes: f.cfg: line 2: indent keyword must be followed by \"text\", \"box\", or \"none\""
    );
    let (_, m) = run(&design("a", "author \"a\rb\"\n"), "a");
    assert_eq!(
        m[0],
        "boxes: f.cfg: line 2: invalid character in string value at position 1"
    );
    let (_, m) = run(&design("a", "author \"\u{85}\"\n"), "a");
    assert_eq!(
        m[1],
        "boxes: f.cfg: line 2: invalid character in string value at position 0"
    );
}

#[test]
fn padding_areas_by_prefix() {
    let (p, m) = run(
        &design("a", "padding { a 1 h 2 v 3 t 4 r 5 l 6 b 7 }\n"),
        "a",
    );
    assert_eq!(m, Vec::<String>::new());
    assert_eq!(p.design.unwrap().padding, [4, 5, 7, 6]);
    let (p, m) = run(
        &design("a", "padding { horizontal 2 vertical 1 x 3 bottom -1 }\n"),
        "a",
    );
    assert_eq!(
        m,
        vec![
            "boxes: f.cfg: line 2: invalid padding area x (ignored)",
            "boxes: f.cfg: line 2: padding must be a positive integer (bottom -1) (ignored)"
        ]
    );
    assert_eq!(p.design.unwrap().padding, [1, 2, 1, 2]);
}

#[test]
fn tags_are_checked_and_tolerated() {
    let (p, m) = run(
        &design(
            "a",
            "tags \"ok, Bad, ok, none-x, a--b, x-, \"\ntags (\"two\", \"\x1b[1mx\")\n",
        ),
        "a",
    );
    assert!(p.design.is_some());
    assert_eq!(
        m,
        vec![
            "boxes: f.cfg: line 2: invalid tag -- Bad",
            "boxes: f.cfg: line 2: duplicate tag -- ok",
            "boxes: f.cfg: line 2: invalid tag -- none-x",
            "boxes: f.cfg: line 2: invalid tag -- a--b",
            "boxes: f.cfg: line 2: invalid tag -- x-",
            "boxes: f.cfg: line 2: invalid tag -- ",
            "boxes: f.cfg: line 3: invalid tag",
        ]
    );
}

#[test]
fn samples() {
    let (_, m) = run(&design("a", "sample\n  y\nends\n"), "a");
    assert_eq!(m[0], "boxes: f.cfg: line 7: duplicate SAMPLE block");
    let (_, m) = run(&design("a", "").replace("  x\n", "  \u{3000}\n"), "a");
    assert_eq!(m[0], "boxes: f.cfg: line 4: SAMPLE block must not be empty");
}

#[test]
fn shape_faults() {
    let shapes =
        |s: &str| format!("BOX a\nsample\n x\nends\nshapes {{ {s} }}\nelastic (n)\nEND a\n");
    let first = |s: &str| {
        run(&shapes(s), "a")
            .1
            .into_iter()
            .next()
            .unwrap_or_default()
    };
    assert_eq!(
        first("n (\"-\") n (\"=\")"),
        "boxes: f.cfg: line 5: duplicate specification for N shape"
    );
    assert_eq!(
        first("n (\"ab\", \"c\")"),
        "boxes: f.cfg: line 5: all elements of a shape spec must be of equal length"
    );
    assert_eq!(
        first("n (\"\")"),
        "boxes: f.cfg: line 5: invalid character in shape line at position 0"
    );
    assert_eq!(
        first("n (\"a\rb\")"),
        "boxes: f.cfg: line 5: invalid character in shape line at position 1"
    );
    assert_eq!(
        first("n () s (\" \")"),
        "boxes: f.cfg: line 5: must specify at least one non-empty shape per design"
    );
    assert_eq!(
        first("n (\"\u{301}\")"),
        "boxes: f.cfg: line 5: minimum shape dimension is 1x1 - clearing"
    );
    assert_eq!(
        first("nw (\"+\", \"+\") n (\"-\")"),
        "boxes: f.cfg: line 5: All shapes on horizontal sides must be of equal height (NW: 2, N: 1)\n"
    );
    assert_eq!(
        first("e (\"||\") ne (\"+\")"),
        "boxes: f.cfg: line 5: All shapes on vertical sides must be of equal width (NE: 1, E: 2)\n"
    );
    let wide = format!("n (\"{}\")", "x".repeat(1025));
    assert!(first(&wide).contains("shape too large"));
    let tall = format!("w ({})", vec!["\"x\""; 257].join(", "));
    assert!(first(&tall).contains("shape too large"));
}

#[test]
fn elastic_faults() {
    let el = |e: &str| {
        let src = format!(
            "BOX a\nsample\n x\nends\nshapes {{ nw (\"+\") nnw (\"-\") n (\"-\") ne (\"+\") e (\"|\") se (\"+\") s (\"-\") sw (\"+\") w (\"|\") }}\nelastic ({e})\nEND a\n"
        );
        run(&src, "a").1.into_iter().next().unwrap_or_default()
    };
    assert_eq!(
        el("n, nne, e, s, w"),
        "boxes: f.cfg: line 6: Shape NNE has been specified as elastic but doesn't exist"
    );
    assert_eq!(
        el("nw, n, e, s, w"),
        "boxes: f.cfg: line 6: Corners may not be elastic (NW)"
    );
    assert_eq!(
        el("n, e, s"),
        "boxes: f.cfg: line 6: There must be exactly one or two elastic shapes per side"
    );
    assert_eq!(
        el("nnw, n, e, s, w"),
        "boxes: f.cfg: line 6: Two adjoining shapes may not be elastic"
    );
    assert_eq!(el("n, e, s, w"), "");
}

#[test]
fn generated_corners_and_sides() {
    let (p, _) = run(
        "BOX a\nsample\n x\nends\nshapes { n (\"~~\") w (\"(\") }\nelastic (n, w)\nEND a\n",
        "a",
    );
    let d = p.design.unwrap();
    for c in [NW, NE, SE, SW] {
        assert_eq!(
            d.shape[c].lines,
            vec![BxStr::spaces(d.shape[c].width)],
            "corner {c}"
        );
    }
    assert_eq!((d.shape[NW].width, d.shape[NW].height), (1, 1));
    assert!(
        d.shape[6].elastic && d.shape[10].elastic,
        "generated E and S are elastic"
    );
    assert_eq!((d.minwidth, d.minheight), (4, 3));
}

#[test]
fn parents() {
    let (p, m) = run(
        "parent there.cfg\nparent  there.cfg \nparent none.cfg\nparent\nparent :global:\n",
        "x",
    );
    assert_eq!(p.parents, vec![PathBuf::from("there.cfg")]);
    assert_eq!(
        m,
        vec![
            "boxes: f.cfg: line 3: parent config file not found: none.cfg",
            "boxes: Can't find config file.",
            "boxes: f.cfg: line 5: parent reference to global config which cannot be found",
        ]
    );
    let (p, _) = parse_with("parent :Global:\n", "x", &[], Some("/g/boxes-config"));
    assert_eq!(p.parents, vec![PathBuf::from("/g/boxes-config")]);
    let (_, m) = run("parent    \n", "x");
    assert_eq!(m, vec!["boxes: f.cfg: line 1: parent reference is empty"]);
    let (_, m) = run("parent \x1b[1mx\n", "x");
    assert_eq!(
        m,
        vec![
            "boxes: f.cfg: line 1: parent reference contains invalid characters: x",
            "boxes: f.cfg: line 1: skipping to next design"
        ]
    );
}

#[test]
fn a_jammed_scanner_and_crashes_end_the_parse() {
    assert!(run("parent\rx\n", "x").0.jammed);
    assert!(run(&design("a", "tags \"\u{85}\"\n"), "a").0.crashed);
    let (p, m) = run(&design("a", "replace \"\u{85}\" with \"x\"\n"), "a");
    assert!(p.design.is_none() && !p.crashed);
    assert_eq!(m[1], "boxes: Success", "boxes' perror with errno 0");
    let src = "BOX a\nsample\n x\nends\nshapes { n (\"\u{85}\") }\nEND a\n";
    assert!(run(src, "a").0.crashed);
}

#[test]
fn rules_are_kept_with_their_line() {
    let (p, _) = run(
        &design(
            "a",
            "replace once \"a\" with \"b\"\nreverse \"b\" to \"a\"\nreplace \"c\"\n  with \"d\"\n",
        ),
        "a",
    );
    let rules = p.design.unwrap().reprules;
    assert_eq!(rules.len(), 2);
    assert_eq!((rules[0].global, rules[0].line), (false, 2));
    assert_eq!((rules[1].global, rules[1].line), (true, 5));
}

#[test]
fn deep_empty_shapes() {
    let blank = Shape {
        lines: vec![BxStr::new(vec![' ', '\t']).unwrap()],
        width: 2,
        height: 1,
        elastic: false,
    };
    assert!(blank.is_deep_empty());
    assert!(Shape::default().is_deep_empty());
    let coloured = Shape {
        lines: vec![BxStr::new("\x1b[1m \x1b[0m".chars().collect()).unwrap()],
        width: 1,
        height: 1,
        elastic: false,
    };
    assert!(coloured.is_deep_empty(), "escapes don't count");
}

#[test]
fn parents_past_the_files_limit_are_counted_not_opened() {
    let mut src = String::new();
    for i in 0..40 {
        let name = format!("parent p{}\n", i % 20);
        src.push_str(&name);
        src.push_str(&name);
    }
    let (p, m) = run(&src, "x");
    assert_eq!(p.parents.len(), crate::MAX_FILES);
    assert_eq!(p.more_parents, 4, "p16 to p19, each once");
    assert_eq!(m, Vec::<String>::new());
    // The global file counts as a parent too.
    let mut src = String::new();
    for i in 0..16 {
        src.push_str("parent p");
        src.push_str(&i.to_string());
        src.push('\n');
    }
    src.push_str("parent :global:\n");
    let (p, _) = parse_with(&src, "x", &[], Some("/g"));
    assert_eq!((p.parents.len(), p.more_parents), (16, 1));
}

#[test]
fn many_tags_are_checked_in_one_pass() {
    let tags: Vec<String> = (0..20_000).map(|i| format!("t{i}")).collect();
    let body = format!("tags \"{},T7\"\n", tags.join(","));
    let started = std::time::Instant::now();
    let (p, m) = run(&design("a", &body), "a");
    assert!(p.design.is_some());
    assert_eq!(m, vec!["boxes: f.cfg: line 2: invalid tag -- T7"]);
    let (_, m) = run(&design("a", "tags \"t7, x, t7\"\n"), "a");
    assert_eq!(m, vec!["boxes: f.cfg: line 2: duplicate tag -- t7"]);
    assert!(started.elapsed().as_secs() < 10);
}
