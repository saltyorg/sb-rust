use super::*;
use crate::cancel::Shutdown;
use std::fmt;

/// An error with an optional cause, like a module's typed error.
#[derive(Debug)]
struct Failure {
    message: &'static str,
    cause: Option<Box<dyn std::error::Error + Send + Sync>>,
}

impl fmt::Display for Failure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.message)
    }
}

impl std::error::Error for Failure {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        self.cause
            .as_deref()
            .map(|c| c as &(dyn std::error::Error + 'static))
    }
}

fn failure(message: &'static str) -> Failure {
    Failure {
        message,
        cause: None,
    }
}

fn report_text(err: &(dyn std::error::Error + 'static), log: Option<&str>) -> (String, ExitCode) {
    let mut out = Vec::new();
    let code = report(err, log, &mut out);
    (String::from_utf8(out).expect("utf-8"), code)
}

#[test]
fn an_error_is_one_block_and_exits_1() {
    let (text, code) = report_text(&failure("could not read the config"), None);
    assert_eq!(text, "✗ could not read the config\n");
    assert_eq!(code, ExitCode::from(1));
}

/// A cause holding an OSC, a CR and a newline (san-M1, cli-M3): none
/// reaches the screen raw, and the cause stays on its one line, so the
/// block keeps its shape and no line can be forged. The headline and
/// the pointer are escaped too.
#[test]
fn control_characters_are_escaped_and_the_block_keeps_its_shape() {
    let err = Failure {
        message: "step\x1b[2J failed",
        cause: Some(Box::new(failure(
            "bad\x1b]0;owned\x07 name\rforged\n✗ forged line",
        ))),
    };
    let (text, _) = report_text(&err, Some("/var/log/sb/x\x1b[1A.log (run 1)"));
    assert_eq!(
        text,
        concat!(
            "✗ step\\u{1b}[2J failed\n",
            "  caused by: bad\\u{1b}]0;owned\\u{7} name\\rforged\\n✗ forged line\n",
            "  details: /var/log/sb/x\\u{1b}[1A.log (run 1)\n",
        )
    );
    assert!(
        !text.chars().any(|c| c.is_control() && c != '\n'),
        "{text:?}"
    );
}

/// Quotes, apostrophes, backslashes and text escaped already (sb-config
/// escapes its own messages) show as they are: escaping twice changes
/// nothing.
#[test]
fn quotes_and_escaped_text_show_unchanged() {
    let message = r#"Ubuntu release "jammy" isn't supported: \u{1b}]0;t\u{7} in C:\sb"#;
    let err = Failure {
        message: "could not read the config",
        cause: Some(Box::new(failure(message))),
    };
    let (text, _) = report_text(&err, None);
    assert_eq!(
        text,
        format!("✗ could not read the config\n  caused by: {message}\n")
    );
}

/// A combining mark stays with its base character mid-line: an NFD
/// file name (macOS) and Thai show as they are.
#[test]
fn combining_marks_mid_line_show_unchanged() {
    let message = "can't read Ame\u{301}lie.mkv or ก\u{e49}";
    let err = Failure {
        message: "could not read the media",
        cause: Some(Box::new(failure(message))),
    };
    let (text, _) = report_text(&err, None);
    assert_eq!(
        text,
        format!("✗ could not read the media\n  caused by: {message}\n")
    );
}

/// A mark is escaped where it has no base character to stay with: at
/// the start of a line, after a quote, an apostrophe or a backslash
/// (passed as they are), and after an escaped character, where it
/// would sit on the escape's last letter (plan decision 40).
#[test]
fn a_mark_without_its_base_is_escaped() {
    assert_eq!(escaped("\u{301}x"), "\\u{301}x");
    assert_eq!(escaped("it'\u{301}s"), "it'\\u{301}s");
    assert_eq!(escaped("\"\u{301}\\\u{301}"), "\"\\u{301}\\\\u{301}");
    assert_eq!(escaped("a\n\u{301}"), "a\\n\\u{301}");
    assert_eq!(escaped("\u{1b}\u{e49}"), "\\u{1b}\\u{e49}");
}

/// Marks stacked on one base stay with it (Vietnamese, Thai tone
/// marks over vowels).
#[test]
fn stacked_marks_stay_with_their_base() {
    let text = "e\u{302}\u{301} \u{e01}\u{e34}\u{e48}";
    assert_eq!(escaped(text), text);
}

/// Invisible extenders are escaped even after a base character: a
/// variation selector, the zero-width joiner and non-joiner, the
/// combining grapheme joiner and a tag character.
#[test]
fn invisible_extenders_are_escaped_after_a_base() {
    assert_eq!(
        escaped("a\u{fe0f}b\u{200d}c\u{200c}d\u{34f}e\u{e0041}"),
        "a\\u{fe0f}b\\u{200d}c\\u{200c}d\\u{34f}e\\u{e0041}"
    );
}

#[test]
fn each_cause_gets_its_own_line() {
    let err = Failure {
        message: "could not read the config",
        cause: Some(Box::new(Failure {
            message: "permission denied",
            cause: Some(Box::new(failure("os error 13"))),
        })),
    };
    let (text, _) = report_text(&err, None);
    assert_eq!(
        text,
        "✗ could not read the config\n  caused by: permission denied\n  caused by: os error 13\n"
    );
}

#[test]
fn the_log_pointer_comes_last() {
    let (text, _) = report_text(
        &failure("step failed"),
        Some("/var/log/sb/sb.2026-10-30.log (run 1a2b3c4d)"),
    );
    assert_eq!(
        text,
        "✗ step failed\n  details: /var/log/sb/sb.2026-10-30.log (run 1a2b3c4d)\n"
    );
}

/// The pointer alone, for a command that shows it once after its
/// tree: the block's label and escaping, at the margin.
#[test]
fn the_pointer_line_has_the_blocks_label() {
    let plain = crate::theme::Theme::plain();
    assert_eq!(
        pointer_line("/var/log/sb/x\x1b[1A.log (run 1)", &plain),
        "details: /var/log/sb/x\\u{1b}[1A.log (run 1)\n"
    );
    let theme = crate::theme::Theme::resolve(
        &crate::theme::Palette::default(),
        crate::theme::Profile::Ansi,
    );
    let shown = pointer_line("/x (run 1)", &theme);
    assert_eq!(
        anstream::adapter::strip_str(&shown).to_string(),
        "details: /x (run 1)\n"
    );
    assert!(shown.starts_with('\x1b'), "{shown:?}");
}

/// A cause the user reads on the terminal (an attached playbook run's
/// own output, the maintainer's 2026-11-18 decision): the block names
/// it and its context, as any other, with no log pointer under it.
#[test]
fn a_cause_on_screen_has_no_log_pointer() {
    let err = Failure {
        message: "failed to execute migration 'a'",
        cause: Some(Box::new(no_pointer(failure("tool exited with code 2")))),
    };
    let (text, code) = report_text(&err, Some("/var/log/sb/x.log (run 1)"));
    assert_eq!(
        text,
        "✗ failed to execute migration 'a'\n  caused by: tool exited with code 2\n"
    );
    assert_eq!(code, ExitCode::from(1));
    // The headline itself, too; and a quiet exit under it stays quiet.
    let (text, _) = report_text(&no_pointer(failure("boom")), Some("/x (run 1)"));
    assert_eq!(text, "✗ boom\n");
    let (text, code) = report_text(&no_pointer(Exit(4)), Some("/x (run 1)"));
    assert_eq!((text.as_str(), code), ("", ExitCode::from(4)));
}

/// A requested code (a child's own code, or "already shown") exits
/// with that code and prints nothing more.
#[test]
fn a_requested_exit_is_quiet_and_keeps_its_code() {
    let (text, code) = report_text(&Exit(7), Some("/var/log/sb/x.log (run 1)"));
    assert_eq!(text, "");
    assert_eq!(code, ExitCode::from(7));
}

/// The reader went away (`sb version | head -0`): quiet, and the code a
/// process killed by SIGPIPE gets (128 + 13), as sb-go's.
#[test]
fn a_broken_pipe_is_quiet_with_141() {
    let err = output_error(std::io::Error::from(std::io::ErrorKind::BrokenPipe));
    let (text, code) = report_text(&err, None);
    assert_eq!(text, "");
    assert_eq!(code, ExitCode::from(141));
}

/// A signal ended the run: "interrupted" (and the log pointer), never
/// the command's own error chain, then the signal itself ends sb.
#[test]
fn an_interrupted_run_says_so_and_ends_by_the_signal() {
    let shutdown = Shutdown::new();
    shutdown.signalled(signal_hook::consts::SIGINT);
    let mut out = Vec::new();
    let err = failure("operation cancelled");
    let ending = finish_run(
        &shutdown,
        Some(&err),
        Some("/var/log/sb/x.log (run 1)"),
        &mut out,
    );
    assert_eq!(ending, RunEnd::Signal(signal_hook::consts::SIGINT));
    assert_eq!(
        String::from_utf8(out).expect("utf-8"),
        "✗ interrupted\n  details: /var/log/sb/x.log (run 1)\n"
    );
}

/// Asking to end with 0 ends successfully and quietly.
#[test]
fn a_requested_shutdown_with_0_succeeds() {
    let shutdown = Shutdown::new();
    let _ = shutdown.request(0);
    let mut out = Vec::new();
    let err = failure("cancelled");
    assert_eq!(
        finish_run(&shutdown, Some(&err), None, &mut out),
        RunEnd::Code(ExitCode::from(0))
    );
    assert_eq!(out, [] as [u8; 0]);
}

/// A command asked to end with its own code: quiet, with that code.
#[test]
fn a_requested_shutdown_is_quiet() {
    let shutdown = Shutdown::new();
    let _ = shutdown.request(3);
    let mut out = Vec::new();
    assert_eq!(
        finish_run(&shutdown, None, None, &mut out),
        RunEnd::Code(ExitCode::from(3))
    );
    assert_eq!(out, [] as [u8; 0]);
}

#[test]
fn a_normal_run_ends_as_its_result_says() {
    let shutdown = Shutdown::new();
    let mut out = Vec::new();
    assert_eq!(
        finish_run(&shutdown, None, None, &mut out),
        RunEnd::Code(ExitCode::SUCCESS)
    );
    let err = failure("boom");
    assert_eq!(
        finish_run(&shutdown, Some(&err), None, &mut out),
        RunEnd::Code(ExitCode::from(1))
    );
    assert_eq!(String::from_utf8(out).expect("utf-8"), "✗ boom\n");
}

/// One classification for the screen and the log: a requested code or
/// a broken pipe is a quiet exit, anything else a failure.
#[test]
fn quiet_exits_are_classified_once() {
    assert_eq!(quiet_exit(&Exit(4)), Some(4));
    let pipe = output_error(std::io::Error::from(std::io::ErrorKind::BrokenPipe));
    assert_eq!(quiet_exit(&pipe), Some(141));
    assert_eq!(quiet_exit(&failure("boom")), None);
}

/// A broken pipe elsewhere (a child sb writes to died) is a real
/// failure, not the reader of sb's output going away: sb-go reports it.
#[test]
fn a_broken_pipe_to_a_child_is_a_failure() {
    let err = Failure {
        message: "writing to ansible",
        cause: Some(Box::new(std::io::Error::from(
            std::io::ErrorKind::BrokenPipe,
        ))),
    };
    assert_eq!(quiet_exit(&err), None);
    let (text, code) = report_text(&err, None);
    assert_eq!(code, ExitCode::from(1));
    assert!(text.starts_with("✗ writing to ansible\n"), "{text}");
}

/// Other output errors (a full disk) stay errors.
#[test]
fn other_output_errors_stay_errors() {
    let err = output_error(std::io::Error::from(std::io::ErrorKind::StorageFull));
    assert_eq!(quiet_exit(&err), None);
}

/// SGR parameter lists in `text`, e.g. `[[38, 2, 255, 110, 122]]`. A
/// plain split is enough: the input is anstyle's own rendering.
fn sgr(text: &str) -> Vec<Vec<u16>> {
    text.split("\x1b[")
        .skip(1)
        .filter_map(|rest| rest.split_once('m'))
        .map(|(params, _)| params.split(';').filter_map(|p| p.parse().ok()).collect())
        .collect()
}

fn block_in(profile: crate::theme::Profile) -> String {
    let theme = crate::theme::Theme::resolve(&crate::theme::Palette::default(), profile);
    let err = Failure {
        message: "boom",
        cause: Some(Box::new(failure("why"))),
    };
    error_block(&err, Some("/var/log/sb/sb.2026-10-30.log (run 1)"), &theme)
}

/// Each profile's block uses only its kind of colour code (ADR-002's
/// profile guards), and the text stays the same.
#[test]
fn each_profile_writes_only_its_kind_of_colour() {
    use crate::theme::Profile;
    let colours = |profile| -> Vec<Vec<u16>> {
        sgr(&block_in(profile))
            .into_iter()
            .filter(|c| !c.is_empty() && c.first() != Some(&0))
            .collect()
    };
    let truecolor = colours(Profile::TrueColor);
    assert!(
        !truecolor.is_empty() && truecolor.iter().all(|c| c.starts_with(&[38, 2])),
        "{truecolor:?}"
    );
    let ansi256 = colours(Profile::Ansi256);
    assert!(
        !ansi256.is_empty() && ansi256.iter().all(|c| c.starts_with(&[38, 5])),
        "{ansi256:?}"
    );
    let ansi = colours(Profile::Ansi);
    assert!(
        !ansi.is_empty()
            && ansi
                .iter()
                .all(|c| c.len() == 1 && matches!(c[0], 30..=37 | 90..=97)),
        "{ansi:?}"
    );
    assert!(!block_in(Profile::Ascii).contains('\x1b'));
    let plain = |text: &str| anstream::adapter::strip_str(text).to_string();
    assert_eq!(
        plain(&block_in(Profile::TrueColor)),
        "✗ boom\n  caused by: why\n  details: /var/log/sb/sb.2026-10-30.log (run 1)\n"
    );
    // Every profile writes the same text; only the colour codes differ.
    for profile in [Profile::Ansi256, Profile::Ansi, Profile::Ascii] {
        assert_eq!(
            plain(&block_in(profile)),
            plain(&block_in(Profile::TrueColor)),
            "{profile:?}"
        );
    }
}

/// The mark takes the problem colour.
#[test]
fn the_mark_is_in_the_problem_colour() {
    let block = block_in(crate::theme::Profile::TrueColor);
    assert!(block.starts_with("\x1b[38;2;255;110;122m✗"), "{block:?}");
}

/// A requested exit wrapped in context (as anyhow's `context` does)
/// still wins.
#[test]
fn a_requested_exit_is_found_under_context() {
    let err = Failure {
        message: "running ansible",
        cause: Some(Box::new(Exit(4))),
    };
    let (text, code) = report_text(&err, None);
    assert_eq!(text, "");
    assert_eq!(code, ExitCode::from(4));
}

/// A sensitive error, and everything below it, shows as the
/// placeholder; what is above it shows as usual (term-ui decision 8).
#[test]
fn a_sensitive_cause_is_withheld_on_screen() {
    let secret = std::io::Error::other("secret hunter2-not-real");
    let err = Failure {
        message: "Cloudflare check failed",
        cause: Some(Box::new(crate::log::Sensitive::new(secret))),
    };
    assert_eq!(
        shown_chain(&err),
        ["Cloudflare check failed", crate::log::WITHHELD]
    );
    let block = error_block(&err, None, &Theme::plain());
    assert!(!block.contains("hunter2"), "{block}");
    assert!(block.contains("caused by: [REDACTED]"), "{block}");
    let whole = crate::log::Sensitive::new(std::io::Error::other("hunter2"));
    assert_eq!(shown_chain(&whole), [crate::log::WITHHELD]);
}

/// A transparent wrapper (a common thiserror pattern) forwards Display
/// and causes to what it wraps: the marker itself must say nothing, so
/// the secret can't leak through it, nor through Debug.
#[test]
fn a_wrapped_sensitive_error_still_says_nothing() {
    #[derive(Debug, thiserror::Error)]
    enum Credentials {
        #[error(transparent)]
        Secret(#[from] crate::log::Sensitive),
    }
    let secret = std::io::Error::other("secret hunter2-not-real");
    let err = Credentials::from(crate::log::Sensitive::new(secret));
    assert_eq!(shown_chain(&err), [crate::log::WITHHELD]);
    let block = error_block(&err, None, &Theme::plain());
    assert!(!block.contains("hunter2"), "{block}");
    assert!(!format!("{err:?}").contains("hunter2"), "{err:?}");
    assert!(!err.to_string().contains("hunter2"));
    let marker = crate::log::Sensitive::new(std::io::Error::other("hunter2"));
    assert_eq!(format!("{marker:?}"), "Sensitive([REDACTED])");
}

/// A secret value marked inside a message shows as the placeholder in
/// its place; the rest of the message stays.
#[test]
fn a_secret_value_is_replaced_in_place() {
    let token = crate::log::Secret::new("hunter2-not-real");
    let message = format!("got {token}: expected 40 characters");
    assert_eq!(message, "got [REDACTED]: expected 40 characters");
    assert_eq!(format!("{token:?}"), "[REDACTED]");
    assert_eq!(*token.expose(), "hunter2-not-real");
}
