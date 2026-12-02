//! sb-boxes against boxes 2.3.2 on invented inputs: the goldens
//! `capture.sh` wrote from the real program (boxes spec, Testing
//! Strategy). Each case's stdout, stderr and exit code must match byte for
//! byte; nothing is ever accepted from sb's own output.
//!
//! `SB_BOXES_GOLDEN` names another capture's directory (the matrix: every
//! design of a release's file, `capture.sh RELEASE OUT --all-designs`); by
//! default the committed fixtures are read.

use std::path::{Path, PathBuf};

use sb_boxes::{Draw, Error, Lookup, draw};

/// printf's `%b` escapes, as the capture wrote the designs.
fn unescape(field: &str) -> Vec<u8> {
    let bytes = field.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] != b'\\' || i + 1 == bytes.len() {
            out.push(bytes[i]);
            i += 1;
            continue;
        }
        i += 2;
        match bytes[i - 1] {
            b'\\' => out.push(b'\\'),
            b'x' => {
                let hex: String = field[i..]
                    .chars()
                    .take(2)
                    .take_while(char::is_ascii_hexdigit)
                    .collect();
                i += hex.len();
                out.push(u8::from_str_radix(&hex, 16).expect("a hex escape"));
            }
            other => panic!(
                "an escape the capture doesn't write: \\{}",
                char::from(other)
            ),
        }
    }
    out
}

/// One line of `cases.txt`.
struct Case {
    name: String,
    design: String,
    stdin: String,
    colour: bool,
    boxes: Option<PathBuf>,
    home: Option<PathBuf>,
    xdg: Option<PathBuf>,
    global: String,
}

/// `-` unset, `~` set and empty, else a path relative to crates/boxes.
fn var(field: &str) -> Option<PathBuf> {
    match field {
        "-" => None,
        "~" => Some(PathBuf::new()),
        path => Some(PathBuf::from(path)),
    }
}

fn cases(root: &Path) -> Vec<Case> {
    let text = std::fs::read_to_string(root.join("cases.txt")).expect("cases.txt");
    text.lines()
        .map(|line| {
            let f: Vec<&str> = line.split('|').collect();
            assert_eq!(f.len(), 8, "a case of eight fields: {line}");
            Case {
                name: f[0].to_owned(),
                design: String::from_utf8(unescape(f[1])).expect("a UTF-8 design name"),
                stdin: f[2].to_owned(),
                colour: f[3] == "c",
                boxes: var(f[4]),
                home: var(f[5]),
                xdg: var(f[6]),
                global: f[7].to_owned(),
            }
        })
        .collect()
}

/// The global locations a case names: none, a set under
/// fixtures/global/, or the release's own file in a matrix capture.
fn globals(root: &Path, set: &str) -> (PathBuf, Vec<PathBuf>) {
    let base = match set {
        "@release" => return (root.join("release/boxes-config"), Vec::new()),
        "-" => PathBuf::from("tests/fixtures/global/none"),
        set => Path::new("tests/fixtures/global").join(set),
    };
    (
        base.join("boxes-config"),
        ["xdg", "local", "share"]
            .iter()
            .map(|d| base.join(d))
            .collect(),
    )
}

fn root() -> PathBuf {
    // The matrix points the test at a capture outside the repository
    // (capture.sh's --all-designs); the gate reads the committed fixtures.
    std::env::var_os("SB_BOXES_GOLDEN").map_or_else(
        || Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures"),
        PathBuf::from,
    )
}

/// What sb-boxes gives for a case, in the capture's form.
fn run(root: &Path, case: &Case) -> (Vec<u8>, Vec<u8>) {
    let text = if case.stdin == "-" {
        Vec::new()
    } else {
        std::fs::read(root.join("stdin").join(&case.stdin)).expect("a stdin file")
    };
    let (global_file, global_dirs) = globals(root, &case.global);
    let lookup = Lookup {
        boxes: case.boxes.clone(),
        home: case.home.clone(),
        xdg_config_home: case.xdg.clone(),
        global_file,
        global_dirs,
    };
    let how = Draw {
        padding: 8,
        colour: case.colour,
    };
    match draw(&case.design, &text, how, &lookup) {
        Ok(drawn) => {
            let err = drawn.notes.iter().fold(b"code 0\n".to_vec(), |mut e, n| {
                e.extend_from_slice(n.as_bytes());
                e.push(b'\n');
                e
            });
            (drawn.text.into_bytes(), err)
        }
        Err(Error::NoConfig) => (
            Vec::new(),
            b"code 1\nboxes: Can't find config file.\n".to_vec(),
        ),
        Err(Error::Failed { code, stderr, .. }) => {
            (Vec::new(), format!("code {code}\n{stderr}").into_bytes())
        }
    }
}

/// Every case `pick` takes, compared with boxes 2.3.2's output.
fn check(pick: fn(&str) -> bool) {
    // The cases name their files relative to crates/boxes, where cargo
    // runs the tests, as capture.sh ran boxes.
    assert_eq!(
        std::env::current_dir().expect("the working directory"),
        Path::new(env!("CARGO_MANIFEST_DIR")),
        "the golden test runs in crates/boxes"
    );
    let root = root();
    let all: Vec<Case> = cases(&root).into_iter().filter(|c| pick(&c.name)).collect();
    assert!(!all.is_empty(), "no cases in {}", root.display());
    let decided = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/decided");
    let mut failures = Vec::new();
    for case in &all {
        // sb's decided differences (fixtures/decided/README.md) replace
        // boxes' output for their cases.
        let source = if decided.join(format!("{}.err", case.name)).exists() {
            decided.clone()
        } else {
            root.join("expected")
        };
        let expected_out =
            std::fs::read(source.join(format!("{}.out", case.name))).expect("an expected stdout");
        let expected_err =
            std::fs::read(source.join(format!("{}.err", case.name))).expect("an expected stderr");
        let (out, err) = run(&root, case);
        if out != expected_out || err != expected_err {
            failures.push(format!(
                "{}: -d {}\n--- expected\n{}{}--- sb\n{}{}",
                case.name,
                case.design,
                String::from_utf8_lossy(&expected_err),
                String::from_utf8_lossy(&expected_out),
                String::from_utf8_lossy(&err),
                String::from_utf8_lossy(&out),
            ));
        }
    }
    assert!(
        failures.is_empty(),
        "{} of {} cases differ:\n{}",
        failures.len(),
        all.len(),
        failures.join("\n")
    );
    eprintln!("{} cases identical to boxes 2.3.2", all.len());
}

/// A design file's own designs: sb-go's in 24.04's and 26.04's files,
/// and in a matrix capture every design of the release's.
fn release_designs(name: &str) -> bool {
    ["d24-", "d26-", "all-"].iter().any(|p| name.starts_with(p))
}

#[test]
fn the_release_files_designs_match_boxes_232() {
    check(release_designs);
}

#[test]
fn the_grammar_lookup_and_messages_match_boxes_232() {
    check(|name| !release_designs(name));
}

#[test]
fn the_unescaping_reads_printfs_forms() {
    assert_eq!(unescape(r"a\\b\x7c"), b"a\\b|");
    assert_eq!(unescape(r"w\xc3\xb6"), "wö".as_bytes());
}
