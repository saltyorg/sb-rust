//! Hostile input (toilet spec, "Limits"; success criteria 5 and 6): font
//! files and titles mutated from the fixtures by a seeded generator, and
//! the limits at and past their edges. Nothing may panic, and every run
//! ends with output or toilet's failure.

use std::path::Path;
use std::time::Instant;

use sb_toilet::{FontPaths, run};

/// A seeded sequence (fastrand's, as sb-journal's fuzz harness), so a
/// failure names its case.
struct Rng(fastrand::Rng);

impl Rng {
    fn below(&mut self, n: usize) -> usize {
        self.0.usize(..n.max(1))
    }
}

fn fixture(name: &str) -> Vec<u8> {
    std::fs::read(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/fonts")
            .join(name),
    )
    .expect("a fixture font")
}

/// One mutation: bytes flipped, a run cut out or repeated, the file cut
/// short, or a header number replaced.
fn mutate(rng: &mut Rng, data: &[u8]) -> Vec<u8> {
    let mut out = data.to_vec();
    match rng.below(5) {
        0 => {
            for _ in 0..=rng.below(8) {
                let at = rng.below(out.len());
                out[at] = rng.0.u8(..);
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
            let numbers = [
                "0",
                "-1",
                "1",
                "255",
                "256",
                "2147483647",
                "4294967295",
                "99999999999",
                "0x7f",
                "-2",
            ];
            let line_end = out.iter().position(|&b| b == b'\n').unwrap_or(out.len());
            let mut fields: Vec<Vec<u8>> = out[..line_end]
                .split(|&b| b == b' ')
                .map(<[u8]>::to_vec)
                .collect();
            let at = 1 + rng.below(fields.len().saturating_sub(1).max(1));
            if at < fields.len() {
                fields[at] = numbers[rng.below(numbers.len())].as_bytes().to_vec();
            }
            let mut header = fields.join(&b' ');
            header.extend_from_slice(&out[line_end..]);
            out = header;
        }
    }
    out
}

#[test]
fn mutated_fonts_and_titles_never_panic() {
    let dir = tempfile::tempdir().unwrap();
    let fonts = FontPaths {
        dir: dir.path().to_path_buf(),
        cwd: dir.path().to_path_buf(),
    };
    let seeds = [
        "standard.flf",
        "ivrit.flf",
        "mono9.tlf",
        "smblock.tlf",
        "bubble.flf",
    ];
    let titles: [&[u8]; 6] = [
        b"Saltbox",
        "Gr\u{fc}\u{df}e \u{65e5}\u{672c}".as_bytes(),
        b"\x1b[31mx\x1b[2Ky\x1b[999;999H",
        b"a\tb\x0c\nc",
        b"\xff\xfe\xc3",
        b"|/\\[]{}()<>_",
    ];
    let mut rng = Rng(fastrand::Rng::with_seed(0x5b5b_0001));
    for round in 0..300 {
        let seed = seeds[round % seeds.len()];
        let data = mutate(&mut rng, &fixture(seed));
        let name = format!("m{round}");
        std::fs::write(dir.path().join(format!("{name}.flf")), &data).unwrap();
        let title = titles[rng.below(titles.len())];
        let mode = ["-s", "-S", "-k", "-W", "-o"][rng.below(5)];
        let width = ["80", "0", "3", "-5", "1000"][rng.below(5)];
        let args: Vec<std::ffi::OsString> = vec![
            "-f".into(),
            name.clone().into(),
            mode.into(),
            "-w".into(),
            width.into(),
            "-F".into(),
            ["crop", "border", "left:right", "gay:flip", "center"][rng.below(5)].into(),
            <std::ffi::OsStr as std::os::unix::ffi::OsStrExt>::from_bytes(title).into(),
        ];
        let started = Instant::now();
        // Output or toilet's failure: both are fine, a panic isn't.
        let _ = run(&args, b"", &fonts);
        assert!(
            started.elapsed().as_secs() < 10,
            "round {round} ({seed}) took {:?}",
            started.elapsed()
        );
    }
}

#[test]
fn a_canvas_past_the_cell_limit_fails_as_too_large() {
    let dir = tempfile::tempdir().unwrap();
    let fonts = FontPaths {
        dir: dir.path().to_path_buf(),
        cwd: dir.path().to_path_buf(),
    };
    let wide: Vec<u8> = [b"\x1b[5000000C".as_slice(), b"x"].concat();
    let err = run(
        &[
            std::ffi::OsStr::new("-fterm"),
            std::os::unix::ffi::OsStrExt::from_bytes(&wide[..]),
        ],
        b"",
        &fonts,
    )
    .unwrap_err();
    assert_eq!(
        (err.code(), err.stderr()),
        (255, "error: banner too large\n")
    );
}

#[test]
fn output_past_a_mebibyte_stops_with_what_was_drawn() {
    let dir = tempfile::tempdir().unwrap();
    let fonts = FontPaths {
        dir: dir.path().join("fonts"),
        cwd: dir.path().to_path_buf(),
    };
    std::fs::create_dir(&fonts.dir).unwrap();
    std::fs::write(fonts.dir.join("big.tlf"), fixture("bigmono12.tlf")).unwrap();
    // A mebibyte of input in the tallest fixture font, with no wrapping:
    // each line is hundreds of thousands of cells, so the output passes
    // the cap within a few lines. The time is printed for the records
    // (success criterion 6 is measured on the release profile).
    let stdin = vec![b'W'; 1024 * 1024];
    let started = Instant::now();
    let err = run(&["-f", "big", "-w", "1000000"], &stdin, &fonts).unwrap_err();
    eprintln!("1 MiB in bigmono12 at -w 1000000: {:?}", started.elapsed());
    assert_eq!(err.stderr(), "error: banner too large\n");
    assert!(err.stdout().len() <= 1024 * 1024);
    assert_ne!(err.stdout(), b"");
}

#[test]
fn saltboxs_default_title_is_quick() {
    let fonts = FontPaths {
        dir: Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/fonts"),
        cwd: Path::new(env!("CARGO_MANIFEST_DIR")).to_path_buf(),
    };
    let started = Instant::now();
    let out = run(&["-f", "ivrit", "Saltbox"], b"", &fonts).unwrap();
    eprintln!("ivrit Saltbox, font load included: {:?}", started.elapsed());
    assert_ne!(out, b"");
}

/// Fonts and inputs that once cost minutes or more: each must end, with
/// output or toilet's failure, well inside a login's time.
mod bounded {
    use std::ffi::OsStr;
    use std::os::unix::ffi::OsStrExt as _;
    use std::time::{Duration, Instant};

    use super::{FontPaths, fixture, run};

    /// The bound in CI's coverage run, the slowest build (sb-toilet at
    /// `opt-level` 1, Cargo.toml); a release build takes well under a
    /// second.
    const BOUND: Duration = Duration::from_secs(10);

    fn paths(dir: &std::path::Path) -> FontPaths {
        FontPaths {
            dir: dir.to_path_buf(),
            cwd: dir.to_path_buf(),
        }
    }

    fn timed<T>(what: &str, f: impl FnOnce() -> T) -> T {
        let started = Instant::now();
        let out = f();
        assert!(
            started.elapsed() < BOUND,
            "{what} took {:?}",
            started.elapsed()
        );
        out
    }

    #[test]
    fn a_font_line_hundreds_of_thousands_of_cells_wide() {
        let dir = tempfile::tempdir().unwrap();
        let mut font = b"flf2a$ 1 1 4 -1 0\n".to_vec();
        font.extend(std::iter::repeat_n(b'x', 400_000));
        std::fs::write(dir.path().join("ll.flf"), font).unwrap();
        let _ = timed("a long line", || {
            run(&["-f", "ll", "A"], b"", &paths(dir.path()))
        });
    }

    #[test]
    fn a_font_of_blank_lines_past_the_glyph_limit() {
        let dir = tempfile::tempdir().unwrap();
        let mut font = b"flf2a$ 2 1 4 -1 0\n".to_vec();
        for _ in 0..102 {
            font.extend_from_slice(b"x@\nx@@\n");
        }
        font.extend(std::iter::repeat_n(b'\n', 200_000));
        std::fs::write(dir.path().join("blank.flf"), font).unwrap();
        let err = timed("blank lines", || {
            run(&["-f", "blank", "x"], b"", &paths(dir.path()))
        })
        .unwrap_err();
        assert_eq!(err.stderr(), "error: could not load font blank\n");
        assert!(err.detail().contains("glyphs"), "{}", err.detail());
    }

    #[test]
    fn many_glyphs_looked_up_for_every_input_character() {
        let dir = tempfile::tempdir().unwrap();
        let mut font = b"flf2a$ 1 1 4 -1 0\n".to_vec();
        for code in 0..65_000u32 {
            let glyph = if code < 102 {
                "x@\n".to_owned()
            } else {
                format!("{}\nx@\n", code + 300)
            };
            font.extend_from_slice(glyph.as_bytes());
        }
        std::fs::write(dir.path().join("many.flf"), font).unwrap();
        let stdin = vec![0x7f; 64 * 1024];
        let _ = timed("lookups", || {
            run(
                &["-f", "many", "-w", "100000000"],
                &stdin,
                &paths(dir.path()),
            )
        });
    }

    #[test]
    fn erases_on_a_canvas_grown_by_a_cursor_move() {
        let dir = tempfile::tempdir().unwrap();
        let mut line = b"\x1b[2097150Bxx".to_vec();
        for _ in 0..250 {
            line.extend_from_slice(b"\x1b[2J");
        }
        line.push(b'\n');
        let stdin = line.repeat(40);
        let err = timed("erases", || {
            run(&["-f", "term"], &stdin, &paths(dir.path()))
        })
        .unwrap_err();
        assert_eq!(err.stderr(), "error: banner too large\n");
    }

    #[test]
    fn a_tall_font_at_width_zero_with_a_long_title() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("big.tlf"), fixture("bigmono12.tlf")).unwrap();
        let title = "W".repeat(100_000);
        let err = timed("width zero", || {
            run(&["-f", "big", "-w", "0", &title], b"", &paths(dir.path()))
        })
        .unwrap_err();
        assert_eq!(err.stderr(), "error: banner too large\n");
        assert!(err.stdout().len() <= 1024 * 1024 + 64 * 1024);
    }

    #[test]
    fn filters_after_centring_at_an_extreme_width_dont_panic() {
        let dir = tempfile::tempdir().unwrap();
        for width in ["2147483647", "2147483646", "4194305"] {
            for filters in [
                "center:border",
                "center:left",
                "center:right",
                "center:crop:border",
            ] {
                for (args, stdin) in [
                    (vec!["-f", "term", "-w", width, "-F", filters, ""], &b""[..]),
                    (vec!["-f", "term", "-w", width, "-F", filters], &b"\n"[..]),
                ] {
                    let _ = run(&args, stdin, &paths(dir.path()));
                }
            }
        }
    }

    #[test]
    fn cursor_moves_at_the_edge_of_i32_dont_panic() {
        let dir = tempfile::tempdir().unwrap();
        for title in [
            &b"\x1b[2147483647B\nx"[..],
            b"\x1b[2147483647B\x1b[J",
            b"\x1b[2147483647;2147483647Hx",
        ] {
            let _ = run(
                &[OsStr::new("-fterm"), OsStr::from_bytes(title)],
                b"",
                &paths(dir.path()),
            );
        }
    }

    #[test]
    fn a_link_to_a_fifo_is_refused_without_opening_it() {
        let dir = tempfile::tempdir().unwrap();
        let fifo = dir.path().join("pipe");
        rustix::fs::mknodat(
            rustix::fs::CWD,
            &fifo,
            rustix::fs::FileType::Fifo,
            rustix::fs::Mode::from_raw_mode(0o600),
            0,
        )
        .unwrap();
        std::os::unix::fs::symlink(&fifo, dir.path().join("fifo.flf")).unwrap();
        let err = timed("a fifo", || {
            run(&["-f", "fifo", "x"], b"", &paths(dir.path()))
        })
        .unwrap_err();
        assert!(
            err.detail().contains("not a regular file"),
            "{}",
            err.detail()
        );
    }
}
