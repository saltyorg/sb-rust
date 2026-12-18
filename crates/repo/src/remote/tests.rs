use super::*;

const ASKED: &str = "Cloning into 'x'...\n\
    fatal: could not read Username for 'https://github.com': terminal prompts disabled\n";

#[test]
fn all_three_phrases_ask_for_credentials() {
    assert!(asks_credentials(ASKED));
}

#[test]
fn each_phrase_missing_is_another_failure() {
    for missing in [
        "could not read ",
        "for 'https://github.com",
        "terminal prompts disabled",
    ] {
        let text = ASKED.replace(missing, "");
        assert!(!asks_credentials(&text), "{missing:?}");
    }
    assert!(!asks_credentials(""));
}

#[test]
fn another_case_is_another_failure() {
    assert!(!asks_credentials(&ASKED.to_uppercase()));
    assert!(!asks_credentials(
        &ASKED.replace("github.com", "GitHub.com")
    ));
}

#[test]
fn only_a_failed_exit_with_the_phrases_is_retried() {
    use sb_exec::Ending;
    assert!(needs_retry(Ending::Exited(128), ASKED));
    assert!(needs_retry(Ending::Exited(1), ASKED));
    for ending in [
        Ending::Exited(0),
        Ending::Interrupted,
        Ending::TimedOut,
        Ending::Signalled(15),
    ] {
        assert!(!needs_retry(ending, ASKED), "{ending:?}");
    }
    assert!(!needs_retry(Ending::Exited(128), "fatal: other"));
}

#[test]
fn the_operation_is_sb_gos() {
    assert_eq!(operation(&["fetch", "--progress"]), "fetch");
    assert_eq!(operation(&["clone", "--depth", "1"]), "clone");
    assert_eq!(
        operation(&["submodule", "update", "--init"]),
        "submodule update"
    );
    assert_eq!(operation(&["submodule"]), "submodule");
    assert_eq!(operation(&[]), "operation");
}

#[test]
fn details_are_the_last_lines_sanitized() {
    let many = (1..=12)
        .map(|n| format!("line {n}"))
        .collect::<Vec<_>>()
        .join("\n");
    assert_eq!(
        details(&many),
        (3..=12)
            .map(|n| format!("line {n}"))
            .collect::<Vec<_>>()
            .join("\n")
    );
    assert_eq!(details("a\x1b]0;title\x07b\x1b[31mc\n"), "abc");
}

#[test]
fn the_public_repo_error_is_sb_gos_text() {
    let error = PublicRepoError {
        repo: "Saltbox".into(),
        details: "fatal: x".into(),
    };
    assert_eq!(
        error.to_string(),
        "GitHub unexpectedly requested authentication for the public Saltbox repository.\n\n\
         The public Saltbox repository does not require credentials. sb stopped instead of \
         prompting for a username. A retry using HTTP/1.1 also failed. This is likely a \
         temporary GitHub-specific problem; try again in a few minutes.\n\n\
         Git details:\nfatal: x"
    );
}
