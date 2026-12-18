use super::*;

/// Literals and shown values show; only a secret is masked (spec,
/// decision 14).
#[test]
fn only_secrets_are_masked() {
    let cmd = Cmd::new("git")
        .arg("-C")
        .shown_value("some/repo")
        .arg("fetch")
        .secret("hunter2-not-real");
    assert_eq!(cmd.shown(), "git -C some/repo fetch [REDACTED]");
    assert_eq!(cmd.masked(), 1);
    assert_eq!(Cmd::new("true").shown(), "true");
    assert_eq!(Cmd::new("true").masked(), 0);
}

/// A shown value is in the rendering as given and isn't counted as
/// masked; it's in no secret mask, and the child gets it as it is.
#[test]
fn a_shown_value_is_shown_as_given() {
    let cmd = Cmd::new("ansible-playbook")
        .arg("--tags")
        .shown_value("plex,sonarr")
        .shown_value(r#"--extra-vars={"a": 1}"#)
        .shown_value("some/path");
    assert_eq!(
        cmd.shown(),
        r#"ansible-playbook --tags plex,sonarr --extra-vars={"a": 1} some/path"#
    );
    assert_eq!(cmd.masked(), 0);
    let argv: Vec<&str> = cmd.args.iter().map(Arg::text).collect();
    assert_eq!(
        argv,
        [
            "--tags",
            "plex,sonarr",
            r#"--extra-vars={"a": 1}"#,
            "some/path"
        ]
    );
    assert_eq!(cmd.mask().longest(), 0);
}

/// Every git variable that points at another repository, or traces,
/// is removed for the child; git's settings from the environment and
/// the ceiling directories stay as inherited.
#[test]
fn git_overrides_are_removed() {
    let cmd = Cmd::new("git")
        .env("GIT_DIR", "/elsewhere")
        .without_git_overrides();
    let env = cmd.environment_for(Way::Capture, Profile::Ascii);
    for name in GIT_OVERRIDES {
        assert!(env.vars.contains(&(*name, None)), "{name}");
    }
    for name in [
        "GIT_DIR",
        "GIT_WORK_TREE",
        "GIT_INDEX_FILE",
        "GIT_COMMON_DIR",
        "GIT_OBJECT_DIRECTORY",
        "GIT_ALTERNATE_OBJECT_DIRECTORIES",
        "GIT_TRACE",
        "GIT_TRACE2_EVENT",
        "GIT_TRACE_PACKET",
    ] {
        assert!(GIT_OVERRIDES.contains(&name), "{name}");
    }
    for name in [
        "GIT_CONFIG_COUNT",
        "GIT_CONFIG_PARAMETERS",
        "GIT_CONFIG_GLOBAL",
        "GIT_CEILING_DIRECTORIES",
    ] {
        assert!(!env.vars.iter().any(|(k, _)| *k == name), "{name}");
    }
    // Explicit env set after without_git_overrides wins over the strip flag
    // without emitting a duplicate key; Debug includes overrides sorted and
    // deduplicated; env_clear resets the flag.
    let kept = Cmd::new("git")
        .without_git_overrides()
        .env("GIT_DIR", "/explicit")
        .env("AAA_FIRST", "1")
        .env("ZZZ_LAST", "2");
    let kept_env = kept.environment_for(Way::Capture, Profile::Ascii);
    assert!(kept_env.vars.contains(&("GIT_DIR", Some("/explicit"))));
    assert!(!kept_env.vars.contains(&("GIT_DIR", None)));
    assert_eq!(
        kept_env
            .vars
            .iter()
            .filter(|(k, _)| *k == "GIT_DIR")
            .count(),
        1
    );
    assert!(kept_env.vars.contains(&("GIT_WORK_TREE", None)));
    let debug = format!("{kept:?}");
    assert!(
        debug.contains(r#""AAA_FIRST", "GIT_ALTERNATE_OBJECT_DIRECTORIES""#),
        "{debug}"
    );
    assert!(debug.contains(r#""GIT_WORK_TREE", "ZZZ_LAST""#), "{debug}");
    assert_eq!(debug.matches(r#""GIT_DIR""#).count(), 1, "{debug}");
    let cleared = Cmd::new("git").without_git_overrides().env_clear();
    let cleared_env = cleared.environment_for(Way::Capture, Profile::Ascii);
    assert!(cleared_env.clear);
    assert!(!cleared_env.vars.iter().any(|(k, _)| *k == "GIT_DIR"));
}

#[test]
fn durations_are_logged_in_whole_milliseconds() {
    assert_eq!(millis(Duration::from_micros(1_500_900)), 1500);
    assert_eq!(millis(Duration::MAX), u64::MAX);
}

#[test]
fn the_grace_is_5_s_unless_given() {
    assert_eq!(Cmd::new("x").grace, Duration::from_secs(5));
    let cmd = Cmd::new("x").grace(Duration::from_millis(50));
    assert_eq!(cmd.grace, Duration::from_millis(50));
    assert_eq!(Cmd::new("x").timeout, None);
}

#[test]
fn a_reason_is_how_it_ended_short() {
    assert_eq!(Ending::Exited(3).reason(), "exit 3");
    assert_eq!(Ending::Signalled(15).reason(), "SIGTERM");
    assert_eq!(Ending::Signalled(200).reason(), "signal 200");
    assert_eq!(Ending::Interrupted.reason(), "interrupted");
    assert_eq!(Ending::TimedOut.reason(), "timed out");
}

#[test]
fn a_signal_without_a_name_shows_its_number() {
    assert_eq!(Ending::Signalled(15).to_string(), "was killed by SIGTERM");
    assert_eq!(
        Ending::Signalled(200).to_string(),
        "was killed by signal 200"
    );
}

/// Debug shows what the log shows: a `?cmd` in a tracing field or a
/// `dbg!` must not print a secret, a variable's value or stdin; a
/// shown value is in it, as in the log.
#[test]
fn debug_shows_no_secret() {
    let cmd = Cmd::new("x")
        .arg("literal")
        .secret("arg-secret-zz")
        .shown_value("shown-zz")
        .env("PLAIN", "plain-zz")
        .secret_env("T", "env-secret-zz")
        .env_remove("GONE")
        .stdin("stdin-secret-zz");
    let shown = format!("{cmd:?}");
    for hidden in [
        "arg-secret-zz",
        "plain-zz",
        "env-secret-zz",
        "stdin-secret-zz",
    ] {
        assert!(!shown.contains(hidden), "{hidden}: {shown}");
    }
    assert_eq!(
        shown,
        r#"Cmd { command: "x literal [REDACTED] shown-zz", env_cleared: false, env: ["GONE", "PLAIN", "T"], cwd: None, stdin: Some(15), timeout: None, grace: 5s, .. }"#
    );
}

#[test]
fn a_path_program_shows_in_full() {
    let cmd = Cmd::new("/srv/ansible/venv/bin/python").arg("-V");
    assert_eq!(cmd.shown(), "/srv/ansible/venv/bin/python -V");
}

#[test]
fn children_not_attached_get_no_terminal_prompt_from_git() {
    let cmd = Cmd::new("uv").env("A", "1");
    assert_eq!(
        cmd.environment(Way::Capture),
        Environment {
            clear: false,
            vars: vec![
                ("A", Some("1")),
                ("GIT_TERMINAL_PROMPT", Some("0")),
                ("SSH_ASKPASS", Some("/bin/false")),
                ("SSH_ASKPASS_REQUIRE", Some("force")),
            ],
        }
    );
}

/// The rule wins over the caller: a child without a terminal must not
/// wait on git's prompt.
#[test]
fn the_rule_wins_over_the_callers_own_value() {
    for cmd in [
        Cmd::new("git").env("GIT_TERMINAL_PROMPT", "1"),
        Cmd::new("git").env_remove("GIT_TERMINAL_PROMPT"),
    ] {
        assert_eq!(
            cmd.environment(Way::Capture).vars,
            [
                ("GIT_TERMINAL_PROMPT", Some("0")),
                ("SSH_ASKPASS", Some("/bin/false")),
                ("SSH_ASKPASS_REQUIRE", Some("force")),
            ]
        );
    }
}

#[test]
fn changes_are_kept_by_name_the_last_one_winning() {
    let cmd = Cmd::new("x")
        .env("B", "1")
        .secret_env("A", "s")
        .env_remove("C")
        .env("B", "2");
    assert_eq!(
        cmd.environment(Way::Capture).vars,
        [
            ("A", Some("s")),
            ("B", Some("2")),
            ("C", None),
            ("GIT_TERMINAL_PROMPT", Some("0")),
            ("SSH_ASKPASS", Some("/bin/false")),
            ("SSH_ASKPASS_REQUIRE", Some("force")),
        ]
    );
}

/// As std's `Command::env_clear`: earlier changes go, later ones stay.
#[test]
fn clearing_drops_earlier_changes_only() {
    let cmd = Cmd::new("x").env("A", "1").env_clear().env("B", "2");
    assert_eq!(
        cmd.environment(Way::Capture),
        Environment {
            clear: true,
            vars: vec![
                ("B", Some("2")),
                ("GIT_TERMINAL_PROMPT", Some("0")),
                ("SSH_ASKPASS", Some("/bin/false")),
                ("SSH_ASKPASS_REQUIRE", Some("force")),
            ],
        }
    );
}

#[test]
fn secrets_come_from_secret_arguments_and_variables_only() {
    let cmd = Cmd::new("x")
        .arg("literal")
        .shown_value("value")
        .secret("arg-secret")
        .env("PLAIN", "plain")
        .secret_env("TOKEN", "env-secret");
    let mask = cmd.mask();
    assert_eq!(
        mask.text("literal value arg-secret plain env-secret"),
        "literal value [REDACTED] plain [REDACTED]"
    );
}

#[test]
fn the_way_is_named_in_the_log() {
    assert_eq!(Way::Capture.name(), "capture");
    assert_eq!(Way::Stream.name(), "stream");
}

/// An attached child gets COLORTERM from the profile, over an
/// inherited or given one; the other ways leave it alone.
#[test]
fn colorterm_follows_the_profile_for_attached_children() {
    let cmd = Cmd::new("x").env("COLORTERM", "given");
    let colorterm = |way, profile| {
        cmd.environment_for(way, profile)
            .vars
            .into_iter()
            .find(|(name, _)| *name == "COLORTERM")
    };
    assert_eq!(
        colorterm(Way::Attached, Profile::TrueColor),
        Some(("COLORTERM", Some("truecolor")))
    );
    assert_eq!(
        colorterm(Way::Attached, Profile::Ansi256),
        Some(("COLORTERM", Some("256color")))
    );
    assert_eq!(
        colorterm(Way::Attached, Profile::Ansi),
        Some(("COLORTERM", None))
    );
    assert_eq!(
        colorterm(Way::Attached, Profile::Ascii),
        Some(("COLORTERM", None))
    );
    assert_eq!(
        colorterm(Way::Stream, Profile::TrueColor),
        Some(("COLORTERM", Some("given")))
    );
    assert_eq!(
        colorterm(Way::Capture, Profile::Ansi256),
        Some(("COLORTERM", Some("given")))
    );
}

/// An attached child gets COLORTERM, as above, and git may
/// ask on sb's terminal: no `GIT_TERMINAL_PROMPT=0`, a given one kept.
#[test]
fn an_attached_child_gets_colorterm_and_may_prompt() {
    let cmd = Cmd::new("git").env("GIT_TERMINAL_PROMPT", "1");
    assert_eq!(
        cmd.environment_for(Way::Attached, Profile::TrueColor).vars,
        [
            ("COLORTERM", Some("truecolor")),
            ("GIT_TERMINAL_PROMPT", Some("1"))
        ]
    );
    assert_eq!(
        cmd.environment_for(Way::Attached, Profile::Ascii).vars,
        [("COLORTERM", None), ("GIT_TERMINAL_PROMPT", Some("1"))]
    );
    assert_eq!(Way::Attached.name(), "attached");
}

/// The pass-through's code: the child's own, 128 plus a signal's
/// number, 1 for a timeout; exit 0 is `Ok`; an interrupted run is a
/// quiet 1 with no line.
#[test]
fn the_pass_through_code_follows_the_ending() {
    let ran = |ending| Ran {
        outcome: Outcome {
            ending,
            elapsed: std::time::Duration::ZERO,
        },
        command: "tool".into(),
    };
    let code = |ending| {
        let mut out = Vec::new();
        let code = ran(ending).pass_through(&mut out).err().map(|exit| exit.0);
        (code, String::from_utf8_lossy(&out).into_owned())
    };
    assert_eq!(code(Ending::Exited(0)), (None, String::new()));
    // Interrupted: an error (the caller stops), quietly, no line: sb
    // ends by the signal.
    assert_eq!(code(Ending::Interrupted), (Some(1), String::new()));
    let (four, line) = code(Ending::Exited(4));
    assert_eq!(four, Some(4));
    assert_eq!(line, "✗ tool exited with code 4\n");
    assert_eq!(code(Ending::Signalled(9)).0, Some(137));
    assert_eq!(code(Ending::TimedOut).0, Some(1));
}

/// ssh, run by git or by any child not attached, asks no terminal:
/// its prompts go to a failing askpass (exec-M1), whatever the
/// caller set; an attached child keeps the caller's own.
#[test]
fn ssh_asks_no_terminal_unless_attached() {
    let cmd = Cmd::new("git")
        .env("SSH_ASKPASS", "/usr/bin/given")
        .env_remove("SSH_ASKPASS_REQUIRE");
    for way in [Way::Capture, Way::Stream] {
        let vars = cmd.environment_for(way, Profile::Ascii).vars;
        assert!(
            vars.contains(&("SSH_ASKPASS", Some("/bin/false"))),
            "{way:?}: {vars:?}"
        );
        assert!(
            vars.contains(&("SSH_ASKPASS_REQUIRE", Some("force"))),
            "{way:?}: {vars:?}"
        );
        assert_eq!(
            vars.iter().filter(|(n, _)| n.starts_with("SSH_")).count(),
            2
        );
    }
    let attached = cmd.environment_for(Way::Attached, Profile::Ascii).vars;
    assert!(
        attached.contains(&("SSH_ASKPASS", Some("/usr/bin/given"))),
        "{attached:?}"
    );
    assert!(
        attached.contains(&("SSH_ASKPASS_REQUIRE", None)),
        "{attached:?}"
    );
    let plain = Cmd::new("git");
    let plain = plain.environment_for(Way::Attached, Profile::Ascii).vars;
    assert!(
        !plain.iter().any(|(n, _)| n.starts_with("SSH_")),
        "{plain:?}"
    );
}

#[test]
fn a_streamed_child_gets_no_terminal_prompt_from_git() {
    assert_eq!(
        Cmd::new("git").environment(Way::Stream).vars,
        [
            ("GIT_TERMINAL_PROMPT", Some("0")),
            ("SSH_ASKPASS", Some("/bin/false")),
            ("SSH_ASKPASS_REQUIRE", Some("force")),
        ]
    );
}
