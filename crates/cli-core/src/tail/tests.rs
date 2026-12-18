use super::*;

fn tail(text: &str) -> Tail {
    Tail::default().after(text.as_bytes())
}

/// One blank line before the prompt, never two.
#[test]
fn the_ending_makes_one_blank_line() {
    let ending = |text: &str| tail(text).ending(false);
    assert_eq!(ending(""), "");
    assert_eq!(ending("sb 1.0.0\n"), "\n");
    assert_eq!(ending("error\n\n"), "");
    assert_eq!(ending("? Continue [y/N] "), "\n\n");
    // Only whitespace, or a return, is still blank.
    assert_eq!(ending("text\n   \n"), "");
    assert_eq!(ending("text\n\r\n"), "");
    assert_eq!(ending("text\n\t\n"), "");
    assert_eq!(ending("text\n\x0c\n"), "");
    // Text after a blank line counts again.
    assert_eq!(ending("\n\nmore\n"), "\n");
    // Spaces alone wrote nothing visible.
    assert_eq!(ending("   "), "");
}

/// Ended by SIGINT, the shell's own newline is one of them: one
/// newline fewer, never a negative.
#[test]
fn by_sigint_the_shells_newline_counts() {
    let ending = |text: &str| tail(text).ending(true);
    assert_eq!(ending(""), "");
    assert_eq!(ending("✗ interrupted\n"), "");
    assert_eq!(ending("halfway"), "\n");
    assert_eq!(ending("done\n\n"), "");
}

/// Escape sequences don't count: a line of colour codes is blank, a
/// coloured line isn't, and a code split across writes is still left
/// out (anstream's stripper keeps its state).
#[test]
fn escape_sequences_are_left_out() {
    let mut stripper = StripBytes::new();
    let mut tail = Tail::default();
    for chunk in [&b"\x1b[3"[..], b"1mred\x1b[0m\n", b"\x1b[0m\n"] {
        for text in stripper.strip_next(chunk) {
            tail = tail.after(text);
        }
    }
    assert_eq!(
        tail,
        Tail {
            wrote: true,
            line: Line::Ended { blank: true }
        }
    );
    assert_eq!(tail.ending(false), "");
}

/// What a child wrote is a line that ended, not blank. (The value
/// [`other`] sets; the process-wide tail isn't touched here.)
#[test]
fn output_sb_doesnt_see_is_an_ended_line() {
    assert_eq!(Tail::OTHER.ending(false), "\n");
    assert_eq!(Tail::OTHER.after(b"next\n").ending(false), "\n");
}

/// The tracked writer passes every byte through as it is.
#[test]
fn a_tracked_writer_passes_its_bytes_through() {
    let mut out = Tracked::stdout(Vec::new());
    out.write_all(b"one\x1b[0m\n").expect("write");
    out.flush().expect("flush");
    assert_eq!(out.inner, b"one\x1b[0m\n");
    let mut err = Tracked::stderr(Vec::new());
    writeln!(err, "two").expect("write");
    assert_eq!(err.inner, b"two\n");
}
