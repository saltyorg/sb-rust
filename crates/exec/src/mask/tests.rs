use super::*;

impl Mask {
    /// `text` whole, secrets taken out.
    pub(crate) fn text(&self, text: &str) -> String {
        String::from_utf8_lossy(&self.bytes(text.as_bytes(), 0..text.len())).into_owned()
    }
}

#[test]
fn a_secret_is_replaced_wherever_it_appears() {
    let mask = Mask::new(["hunter2"]);
    assert_eq!(
        mask.text("token hunter2, again hunter2."),
        "token [REDACTED], again [REDACTED]."
    );
}

#[test]
fn text_without_secrets_is_unchanged() {
    assert_eq!(Mask::new(["hunter2"]).text("nothing here"), "nothing here");
    assert_eq!(Mask::new([]).text("nothing here"), "nothing here");
}

/// An empty secret would match between every two characters.
#[test]
fn empty_secrets_are_ignored() {
    let mask = Mask::new(["", "abc"]);
    assert_eq!(mask.text("xabcx"), "x[REDACTED]x");
    assert_eq!(mask.longest(), 3);
    assert_eq!(Mask::new([""]).longest(), 0);
}

/// One secret inside another: no part of the longer one is left.
#[test]
fn a_secret_inside_another_leaves_nothing_of_either() {
    let mask = Mask::new(["abc", "abcdef"]);
    assert_eq!(mask.text("-abcdef-"), "-[REDACTED]-");
    let mask = Mask::new(["abcdef", "cd"]);
    assert_eq!(mask.text("-abcdef-cd-"), "-[REDACTED]-[REDACTED]-");
}

/// Two secrets overlapping in the text: the whole stretch goes, so
/// neither's end is left showing.
#[test]
fn overlapping_secrets_are_taken_out_together() {
    let mask = Mask::new(["xy", "yz"]);
    assert_eq!(mask.text("axyzb"), "a[REDACTED]b");
    // Next to each other, not overlapping: one placeholder each.
    assert_eq!(mask.text("xyyz"), "[REDACTED][REDACTED]");
}

#[test]
fn multi_byte_text_around_a_secret_is_kept() {
    let mask = Mask::new(["sécret"]);
    assert_eq!(mask.text("✓ sécret ✗"), "✓ [REDACTED] ✗");
}

/// Only the kept part of a window is rendered; a secret crossing an
/// edge of it becomes the placeholder, so no part of it shows.
#[test]
fn a_cut_window_shows_only_what_is_kept() {
    let mask = Mask::new(["secret"]);
    // Kept: the first 6 bytes of "ab secret cd"; the secret crosses
    // the cut, after "ab " and before "cret cd".
    assert_eq!(mask.bytes(b"ab secret cd", 0..6), b"ab [REDACTED]");
    // Kept: the last 6; the secret crosses the start.
    assert_eq!(mask.bytes(b"ab secret cd", 6..12), b"[REDACTED] cd");
    // A secret wholly outside the kept part isn't rendered at all.
    assert_eq!(mask.bytes(b"ab cd secret", 0..5), b"ab cd");
    assert_eq!(mask.bytes(b"secret ab cd", 7..12), b"ab cd");
    // Placeholders shorter than their secrets never pull in bytes from
    // past the kept part.
    let long = Mask::new(["a-very-long-secret-value"]);
    assert_eq!(
        long.bytes(b"a-very-long-secret-value tail", 0..25),
        b"[REDACTED] "
    );
}

#[test]
fn without_secrets_a_window_is_cut_as_kept() {
    assert_eq!(Mask::new([]).bytes(b"abcdef", 2..4), b"cd");
}

/// A secret with a newline in it (a credential read from a file, a
/// multi-line key) is masked line by line: output split at newlines,
/// or printed without the trailing one, still hides every piece.
#[test]
fn a_secret_with_newlines_is_masked_piece_by_piece() {
    let mask = Mask::new(["tok-secret\n"]);
    assert_eq!(mask.text("tok-secret"), "[REDACTED]");
    assert_eq!(mask.text("a tok-secret\n"), "a [REDACTED]\n");
    let mask = Mask::new(["first-part\r\nsecond-part"]);
    assert_eq!(mask.text("first-part"), "[REDACTED]");
    assert_eq!(mask.text("second-part"), "[REDACTED]");
    // A secret of newlines only is empty once split: ignored.
    assert_eq!(Mask::new(["\n\n"]).text("text"), "text");
    // Short lines of a multi-line secret (JSON's braces) aren't masked
    // on their own, or they would corrupt every brace in the output;
    // the whole secret, and its longer lines, still are.
    let json = Mask::new(["{\n  \"key\": \"s3cr3t-not-real\"\n}\n"]);
    assert_eq!(json.text("{\"a\": 1}"), "{\"a\": 1}");
    assert_eq!(json.text("\"key\": \"s3cr3t-not-real\""), "[REDACTED]");
    // A secret without newlines is masked whatever its length.
    assert_eq!(Mask::new(["ab"]).text("xaby"), "x[REDACTED]y");
    assert_eq!(Mask::new(["tok-secret\n"]).longest(), "tok-secret".len());
}

#[test]
fn the_placeholder_is_cli_cores() {
    assert_eq!(Mask::new(["a"]).text("a"), WITHHELD);
}
