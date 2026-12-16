//! sb-toilet against the newest toilet and libcaca on invented inputs: the
//! goldens `capture.sh` wrote from the real programs (toilet spec,
//! Testing Strategy). Each case's stdout, stderr and exit code must match
//! byte for byte; nothing is ever accepted from sb's own output.
//!
//! `SB_TOILET_GOLDEN` names another capture's directory (the matrix: every
//! font file of a release, `capture.sh RELEASE OUT --all-fonts`); by
//! default the committed fixtures are read.

use std::path::{Path, PathBuf};

use sb_toilet::{FontPaths, run};

/// printf's `%b` escapes, as the capture wrote the arguments.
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
            b'a' => out.push(0x07),
            b'b' => out.push(0x08),
            b'e' => out.push(0x1b),
            b'f' => out.push(0x0c),
            b'n' => out.push(b'\n'),
            b'r' => out.push(b'\r'),
            b't' => out.push(b'\t'),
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

struct Case {
    name: String,
    cwd: String,
    stdin: String,
    args: Vec<std::ffi::OsString>,
}

fn cases(root: &Path) -> Vec<Case> {
    use std::os::unix::ffi::OsStringExt as _;
    let text = std::fs::read_to_string(root.join("cases.txt")).expect("cases.txt");
    text.lines()
        .map(|line| {
            let fields: Vec<&str> = line.split('|').collect();
            Case {
                name: fields[0].to_owned(),
                cwd: fields[1].to_owned(),
                stdin: fields[2].to_owned(),
                args: fields[3..]
                    .iter()
                    .map(|f| std::ffi::OsString::from_vec(unescape(f)))
                    .collect(),
            }
        })
        .collect()
}

fn root() -> PathBuf {
    // The matrix points the test at a capture outside the repository
    // (capture.sh's --all-fonts); the gate reads the committed fixtures.
    std::env::var_os("SB_TOILET_GOLDEN").map_or_else(
        || Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures"),
        PathBuf::from,
    )
}

#[test]
fn every_case_matches_the_real_toilet() {
    let root = root();
    let empty = tempfile::tempdir().expect("a temporary directory");
    let mut failures = Vec::new();
    let all = cases(&root);
    assert!(!all.is_empty(), "no cases in {}", root.display());
    for case in &all {
        let cwd = if case.cwd == "-" {
            empty.path().to_path_buf()
        } else {
            root.join(&case.cwd)
        };
        let stdin = if case.stdin == "-" {
            Vec::new()
        } else {
            std::fs::read(root.join("stdin").join(&case.stdin)).expect("a stdin file")
        };
        let fonts = FontPaths {
            dir: root.join("fonts"),
            cwd,
        };
        // sb's decided differences (fixtures/decided/README.md) replace
        // toilet's output for their cases.
        let decided = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/decided");
        let source = if decided.join(format!("{}.out", case.name)).exists() {
            decided
        } else {
            root.join("expected")
        };
        let expected_out =
            std::fs::read(source.join(format!("{}.out", case.name))).expect("an expected stdout");
        let expected_err =
            std::fs::read(source.join(format!("{}.err", case.name))).expect("an expected stderr");
        let (out, err) = match run(&case.args, &stdin, &fonts) {
            Ok(out) => (out, b"code 0\n".to_vec()),
            Err(failure) => (
                failure.stdout().to_vec(),
                format!("code {}\n{}", failure.code(), failure.stderr()).into_bytes(),
            ),
        };
        if out != expected_out || err != expected_err {
            failures.push(format!(
                "{}: {:?}\n--- expected\n{}{}--- sb\n{}{}",
                case.name,
                case.args,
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
}

#[test]
fn the_unescaping_reads_printfs_forms() {
    assert_eq!(unescape(r"a\tb\\c\x7c\e[0m\ab"), b"a\tb\\c|\x1b[0m\x07b");
    assert_eq!(unescape(r"\xc2\xa0"), [0xc2, 0xa0]);
}
