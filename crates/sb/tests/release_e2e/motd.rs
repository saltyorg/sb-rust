//! `sb motd` through the built binary (motd spec, Testing strategy, "End
//! to end"; module build M36, M37): the layout of the system sections,
//! colour under Saltbox's `CLICOLOR_FORCE=1` with stdout piped, the
//! selection error, an argument's parse error and `-v`'s notice; the
//! banner through sb's toilet and boxes ports, on an invented font in the
//! working directory and a boxes config named by `BOXES` (M46; motd
//! decision 30). Root runs (`SB_TEST_ROOT=1`),
//! each with its own log directory; a run as another user would relaunch
//! through sudo. The system sections read the host's os-release, /proc
//! and `uname(2)`, read-only; nothing here contacts a service.

use crate::common;
use crate::root_gate;

use std::path::Path;
use std::process::Output;

/// `sb motd <args>` as root, stdout piped, logging to `logs`, with `env`.
/// No banner unless `args` give a title or a banner file: an empty
/// `--title` otherwise, so the host's fonts and boxes config are never
/// read.
fn motd(args: &[&str], logs: &Path, env: &[(&str, &str)]) -> Output {
    let mut cmd = common::sb();
    cmd.arg("motd");
    if !args.contains(&"--title") {
        cmd.args(["--title", ""]);
    }
    cmd.args(args).env("SB_LOG_DIR", logs);
    for (name, value) in env {
        cmd.env(name, value);
    }
    cmd.output().expect("run sb")
}

fn temp() -> tempfile::TempDir {
    tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).expect("temp dir")
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

#[test]
fn distro_and_kernel_show_in_sb_gos_layout() {
    if !root_gate::requested() {
        return;
    }
    let logs = temp();
    let out = motd(&["--kernel", "--distro"], logs.path(), &[]);
    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
    let stdout = text(&out.stdout);
    let lines: Vec<&str> = stdout.split('\n').collect();
    assert_eq!(
        lines.len(),
        4,
        "two lines, the blank line, the end: {stdout:?}"
    );
    assert!(lines[0].starts_with("Distribution:  "), "{stdout:?}");
    assert!(lines[0].len() > "Distribution:  ".len(), "{stdout:?}");
    let release = rustix::system::uname();
    let kernel = String::from_utf8_lossy(release.release().to_bytes()).into_owned();
    assert_eq!(lines[1], format!("Kernel:        {kernel}"));
    assert_eq!(&lines[2..], ["", ""]);
    assert!(!out.stdout.contains(&0x1b), "piped output is plain");
    assert_eq!(text(&out.stderr), "");
}

/// Saltbox's 01-motd exports `CLICOLOR_FORCE=1`, and `pam_motd` pipes
/// stdout: the keys are coloured (criterion 8). `--color=never` wins.
#[test]
fn clicolor_force_colours_piped_output_and_never_wins() {
    if !root_gate::requested() {
        return;
    }
    let logs = temp();
    let forced = motd(&["--kernel"], logs.path(), &[("CLICOLOR_FORCE", "1")]);
    assert_eq!(forced.status.code(), Some(0), "{}", text(&forced.stderr));
    // Without motd.yml the key takes motd's built-in label colour,
    // #58A6FF (decision 5, amended 2026-11-19).
    assert!(
        text(&forced.stdout).starts_with("\x1b[38;2;88;166;255mKernel:"),
        "{:?}",
        text(&forced.stdout)
    );
    let never = motd(
        &["--kernel", "--color=never"],
        logs.path(),
        &[("CLICOLOR_FORCE", "1")],
    );
    assert_eq!(never.status.code(), Some(0), "{}", text(&never.stderr));
    assert!(!never.stdout.contains(&0x1b), "{:?}", text(&never.stdout));
}

/// Five of the /proc sections, in sb-go's order and padding, plain when
/// piped; with `CLICOLOR_FORCE=1` their values are coloured too
/// (criterion 8).
#[test]
fn system_sections_show_in_order_plain_unless_forced() {
    if !root_gate::requested() {
        return;
    }
    let logs = temp();
    let flags = ["--memory", "--cpu-info", "--processes", "--cpu", "--uptime"];
    let out = motd(&flags, logs.path(), &[]);
    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
    let stdout = text(&out.stdout);
    assert!(
        !out.stdout.contains(&0x1b),
        "piped output is plain: {stdout:?}"
    );
    let keys: Vec<&str> = stdout
        .lines()
        .filter(|line| !line.is_empty() && !line.starts_with(' '))
        .map(|line| line.get(..16).unwrap_or(line))
        .collect();
    assert_eq!(
        keys,
        [
            "Uptime:         ",
            "Load Averages:  ",
            "Processes:      ",
            "CPU:            ",
            "Memory Usage:   ",
        ],
        "{stdout:?}"
    );
    assert!(stdout.contains(" running processes\n"), "{stdout:?}");
    assert!(stdout.contains("1 min: "), "{stdout:?}");
    assert!(stdout.ends_with("\n\n"), "{stdout:?}");

    let forced = motd(&flags, logs.path(), &[("CLICOLOR_FORCE", "1")]);
    assert_eq!(forced.status.code(), Some(0), "{}", text(&forced.stderr));
    let forced = text(&forced.stdout);
    let processes = forced
        .lines()
        .find(|line| line.contains("running processes"))
        .expect("a Processes line");
    // The key and the count are each painted.
    assert!(processes.matches("\x1b[").count() >= 4, "{processes:?}");
}

/// Disk Usage, plain when piped: the section's frame. Its rows read the
/// mounts of wherever the test runs, so their layout (a line per file
/// system and its bar, or sb-go's text for none) is pinned on invented
/// rows by sb-motd's own test (`each_row_is_sb_gos_line_and_its_bar`).
#[test]
fn disk_usage_shows_in_sb_gos_layout() {
    if !root_gate::requested() {
        return;
    }
    let logs = temp();
    let out = motd(&["--disk"], logs.path(), &[]);
    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
    let stdout = text(&out.stdout);
    assert!(stdout.starts_with("Disk Usage:  "), "{stdout:?}");
    assert!(!out.stdout.contains(&0x1b), "{stdout:?}");
    assert!(stdout.ends_with("\n\n"), "{stdout:?}");
}

/// With no section chosen, sb-go's text and exit 1; nothing on stdout.
#[test]
fn nothing_selected_is_sb_gos_error() {
    if !root_gate::requested() {
        return;
    }
    let logs = temp();
    let out = motd(&["--title", "x"], logs.path(), &[]);
    assert_eq!(out.status.code(), Some(1), "{}", text(&out.stderr));
    assert_eq!(text(&out.stdout), "");
    assert!(
        text(&out.stderr)
            .contains("no information selected to display (use --all or specific flags)"),
        "{}",
        text(&out.stderr)
    );
}

/// `--share` masks Last login's source and every address in the
/// values (criterion 7); without it the source shows as given. wtmp is
/// an invented file at `SB_MOTD_WTMP`: a login and its logout, so the
/// line needs no look at this host's processes; the zone is UTC
/// (`apply_sb_env`'s `SB_MOTD_LOCALTIME` names no file).
#[test]
fn share_masks_the_last_login_source() {
    use sb_motd::logins::testing::{login, logout};
    if !root_gate::requested() {
        return;
    }
    let logs = temp();
    let files = temp();
    let wtmp = files.path().join("wtmp");
    // Sat Nov 14 2026 23:10:00 UTC, and 42 minutes later.
    let at = 1_794_697_800;
    std::fs::write(
        &wtmp,
        [
            login(1201, "pts/0", "sbuser", "192.0.2.9", at),
            logout(1201, "pts/0", at + 42 * 60),
        ]
        .concat(),
    )
    .expect("wtmp");
    let wtmp = wtmp.display().to_string();
    let out = motd(
        &["--login", "--share"],
        logs.path(),
        &[("SB_MOTD_WTMP", &wtmp)],
    );
    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
    assert_eq!(
        text(&out.stdout),
        "Last login:  sbuser at Sat Nov 14 23:10 until 23:52 (00:42) from xxx.xxx.xxx.xxx\n\n"
    );
    let out = motd(&["--login"], logs.path(), &[("SB_MOTD_WTMP", &wtmp)]);
    assert!(
        text(&out.stdout).ends_with("from 192.0.2.9\n\n"),
        "{}",
        text(&out.stdout)
    );
}

/// An argument is clap's parse error, exit 2 (`cobra.NoArgs`). sb-go's
/// `-v` is accepted (the maintainer, 2026-11-18; motd decision 9's
/// amendment): the same output, and one notice on stderr; without it, as
/// the login runs motd, no notice.
#[test]
fn arguments_are_parse_errors_and_verbose_a_notice() {
    if !root_gate::requested() {
        return;
    }
    let logs = temp();
    let out = motd(&["--all", "extra"], logs.path(), &[]);
    assert_eq!(out.status.code(), Some(2), "{}", text(&out.stderr));
    assert_eq!(text(&out.stdout), "");
    let login = motd(&["--kernel"], logs.path(), &[]);
    assert_eq!(login.status.code(), Some(0), "{}", text(&login.stderr));
    assert!(
        !text(&login.stderr).contains("isn't needed"),
        "{}",
        text(&login.stderr)
    );
    for flag in ["-v", "-vv", "--verbose"] {
        let asked = motd(&["--kernel", flag], logs.path(), &[]);
        assert_eq!(
            asked.status.code(),
            Some(0),
            "{flag}: {}",
            text(&asked.stderr)
        );
        assert_eq!(text(&asked.stdout), text(&login.stdout), "{flag}");
        let stderr = text(&asked.stderr);
        assert_eq!(
            stderr
                .matches("! -v isn't needed: sb logs full detail to ")
                .count(),
            1,
            "{flag}: {stderr}"
        );
    }
}

/// The run log names the command and records each section (criterion 12).
#[test]
fn the_run_log_records_the_sections() {
    if !root_gate::requested() {
        return;
    }
    let logs = temp();
    let out = motd(&["--distro", "--kernel"], logs.path(), &[]);
    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
    let mut log = String::new();
    for entry in std::fs::read_dir(logs.path()).expect("log dir") {
        log.push_str(&std::fs::read_to_string(entry.expect("entry").path()).expect("log"));
    }
    assert!(log.contains("command=\"motd\""), "{log}");
    assert!(log.contains("sections=\"distro,kernel\""), "{log}");
    assert!(log.contains("section=\"distro\""), "{log}");
    assert!(log.contains("section=\"kernel\""), "{log}");
}

/// A Saltbox root holding the pinned motd schema and, if given, motd.yml.
fn saltbox(motd: Option<&str>) -> tempfile::TempDir {
    let root = temp();
    std::fs::create_dir(root.path().join("schema")).expect("schema dir");
    std::fs::copy(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../config/tests/fixtures/saltbox-schemas/motd.schema.yml"),
        root.path().join("schema/motd.schema.yml"),
    )
    .expect("schema");
    if let Some(motd) = motd {
        std::fs::write(root.path().join("motd.yml"), motd).expect("motd.yml");
    }
    root
}

fn root_env(root: &tempfile::TempDir) -> (&'static str, &str) {
    ("SB_SALTBOX_DIR", root.path().to_str().expect("UTF-8 path"))
}

/// `--generate-config` prints sb-go's example from the root's schema,
/// byte for byte but for motd's built-in colours (Difference 36),
/// whatever else is given (criterion 5).
#[test]
fn generate_config_prints_the_example() {
    if !root_gate::requested() {
        return;
    }
    let logs = temp();
    let root = saltbox(None);
    let golden = std::fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../motd/tests/fixtures/generate-config.golden"),
    )
    .expect("golden");
    for args in [
        &["--generate-config"][..],
        &["--generate-config", "--all", "--share"],
    ] {
        let out = motd(args, logs.path(), &[root_env(&root)]);
        assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
        assert_eq!(text(&out.stdout), golden, "{args:?}");
        assert_eq!(text(&out.stderr), "");
    }
}

/// A schema that won't load is sb-go's error with the file and the
/// cause, exit 1.
#[test]
fn generate_config_without_a_schema_fails() {
    if !root_gate::requested() {
        return;
    }
    let logs = temp();
    let out = motd(&["--generate-config"], logs.path(), &[]);
    assert_eq!(out.status.code(), Some(1), "{}", text(&out.stderr));
    assert_eq!(text(&out.stdout), "");
    let stderr = text(&out.stderr);
    assert!(
        stderr.contains("failed to generate example config: failed to load schema: schema "),
        "{stderr}"
    );
    assert!(stderr.contains("motd.schema.yml doesn't exist"), "{stderr}");
}

/// motd.yml's label colour paints the keys as truecolor under
/// `CLICOLOR_FORCE=1` (criterion 8), and no `Config:` line shows.
#[test]
fn motd_yml_colours_paint_the_keys() {
    if !root_gate::requested() {
        return;
    }
    let logs = temp();
    let root = saltbox(Some("colors:\n  text:\n    label: '#f7c'\n"));
    let out = motd(
        &["--kernel"],
        logs.path(),
        &[root_env(&root), ("CLICOLOR_FORCE", "1")],
    );
    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
    let stdout = text(&out.stdout);
    assert!(
        stdout.starts_with("\x1b[38;2;255;119;204mKernel:"),
        "{stdout:?}"
    );
    assert!(!stdout.contains("Config:"), "{stdout:?}");
    // The whole run opened motd.yml once (criterion 5), read without its
    // schema (decision 29).
    let mut log = String::new();
    for entry in std::fs::read_dir(logs.path()).expect("log dir") {
        log.push_str(&std::fs::read_to_string(entry.expect("entry").path()).expect("log"));
    }
    assert_eq!(
        log.matches("config file read without its schema").count(),
        1,
        "{log}"
    );
    assert_eq!(log.matches("config file checked").count(), 0, "{log}");
    // Under ansi256 the file's colour is converted (criterion 8).
    let out = motd(
        &["--kernel"],
        logs.path(),
        &[
            root_env(&root),
            ("CLICOLOR_FORCE", "1"),
            ("SB_COLOR_PROFILE", "ansi256"),
        ],
    );
    assert!(
        text(&out.stdout).starts_with("\x1b[38;5;"),
        "{:?}",
        text(&out.stdout)
    );
}

/// A theme file's role colours don't reach motd's keys: the theme file
/// has no motd entry (decision 5, amended 2026-11-19), so the label keeps
/// motd's built-in #58A6FF; its `color_profile` still applies.
#[test]
fn a_theme_file_leaves_motds_colours() {
    if !root_gate::requested() {
        return;
    }
    let logs = temp();
    let config = logs.path().join("config.toml");
    std::fs::write(
        &config,
        "[theme.colors]\naccent = \"#102030\"\nok = \"#102030\"\n",
    )
    .expect("write config");
    let config = config.to_str().expect("utf-8 path");
    let out = motd(
        &["--kernel"],
        logs.path(),
        &[("SB_CONFIG", config), ("CLICOLOR_FORCE", "1")],
    );
    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
    let stdout = text(&out.stdout);
    assert!(
        stdout.starts_with("\x1b[38;2;88;166;255mKernel:"),
        "{stdout:?}"
    );
    assert!(!stdout.contains("16;32;48"), "{stdout:?}");
    std::fs::write(
        logs.path().join("config.toml"),
        "[theme]\ncolor_profile = \"ansi\"\n",
    )
    .expect("write config");
    let out = motd(
        &["--kernel"],
        logs.path(),
        &[("SB_CONFIG", config), ("CLICOLOR_FORCE", "1")],
    );
    // Bright blue, the nearest VGA colour.
    assert!(
        text(&out.stdout).starts_with("\x1b[94mKernel:"),
        "{:?}",
        text(&out.stdout)
    );
}

/// A motd.yml that doesn't parse shows the one `Config:` line first,
/// and the system sections still show (criterion 5); the schema isn't
/// checked or even loaded at login (decision 17, amended 2026-11-21), so
/// a file only validate-config faults, or an unloadable schema, shows
/// none; without motd.yml there is none.
#[test]
fn an_invalid_motd_yml_shows_the_config_line() {
    if !root_gate::requested() {
        return;
    }
    let logs = temp();
    let broken = saltbox(Some("plex: {}\nplex: {}\ncolors: {}\ncolors: {}\n"));
    let out = motd(&["--kernel"], logs.path(), &[root_env(&broken)]);
    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
    let stdout = text(&out.stdout);
    let lines: Vec<&str> = stdout.lines().collect();
    assert_eq!(
        lines[0], "Config:  motd.yml has 2 issues; run sb validate-config",
        "{stdout:?}"
    );
    assert!(lines[1].starts_with("Kernel:  "), "{stdout:?}");

    let bare = saltbox(Some(
        "plex:\n  - name: Plex\n    url: http://plex:32400\n    token: t\ncolors:\n  text:\n    label: pink\n",
    ));
    std::fs::write(
        bare.path().join("schema/motd.schema.yml"),
        "colors:\n  kind: object\n",
    )
    .expect("schema");
    let out = motd(&["--kernel"], logs.path(), &[root_env(&bare)]);
    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
    assert!(
        text(&out.stdout).starts_with("Kernel:  "),
        "{:?}",
        text(&out.stdout)
    );

    let none = saltbox(None);
    let out = motd(&["--kernel"], logs.path(), &[root_env(&none)]);
    assert!(
        text(&out.stdout).starts_with("Kernel:  "),
        "{:?}",
        text(&out.stdout)
    );
}

/// A directory with an invented one-row font, `inv.flf` (each glyph its
/// own character), found as toilet's `./inv`, and a boxes config with an
/// invented `peek`, named by `BOXES`; nothing of the host's is read.
fn banner_dir() -> tempfile::TempDir {
    let dir = temp();
    let mut font = String::from("flf2a$ 1 1 3 -1 0\n");
    for code in 32u8..127 {
        match code {
            b' ' => font.push_str("$@\n"),
            b'@' => font.push_str("@#\n"),
            _ => {
                font.push(char::from(code));
                font.push_str("@\n");
            }
        }
    }
    font.push_str(&"?@\n".repeat(7));
    std::fs::write(dir.path().join("inv.flf"), font).expect("font");
    std::fs::write(
        dir.path().join("boxes-config"),
        "BOX peek\nsample\n  x\nends\nshapes {\n  nw (\"+\") n (\"-\") ne (\"+\")\n  \
         e (\"|\") se (\"+\") s (\"-\") sw (\"+\") w (\"|\")\n}\nelastic (n, e, s, w)\nEND peek\n",
    )
    .expect("boxes config");
    dir
}

/// `sb motd` as [`motd`], from `dir` with `BOXES` naming its config.
fn motd_in(args: &[&str], logs: &Path, dir: &Path, boxes: &Path) -> Output {
    let mut cmd = common::sb();
    cmd.arg("motd")
        .args(args)
        .current_dir(dir)
        .env("SB_LOG_DIR", logs)
        .env("BOXES", boxes);
    cmd.output().expect("run sb")
}

const BOXED: &str =
    "+-----------------------+\n|        Saltbox        |\n+-----------------------+\n";

/// The title through toilet's and boxes' ports, then a blank line
/// (sb-go's `fmt.Println`), then the sections (motd spec, Command flow
/// step 5).
#[test]
fn the_banner_comes_first_through_toilet_and_boxes() {
    if !root_gate::requested() {
        return;
    }
    let logs = temp();
    let dir = banner_dir();
    let config = dir.path().join("boxes-config");
    let out = motd_in(
        &["--title", "Saltbox", "--font", "inv", "--kernel"],
        logs.path(),
        dir.path(),
        &config,
    );
    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
    let stdout = text(&out.stdout);
    assert!(
        stdout.starts_with(&format!("{BOXED}\nKernel:  ")),
        "{stdout:?}"
    );
    assert_eq!(text(&out.stderr), "");
    let out = motd_in(
        &[
            "--title", "Saltbox", "--type", "none", "--font", "term", "--kernel",
        ],
        logs.path(),
        dir.path(),
        &config,
    );
    assert!(
        text(&out.stdout).starts_with("Saltbox\n\nKernel:  "),
        "{:?}",
        text(&out.stdout)
    );
}

/// A boxes config that isn't where `BOXES` says: boxes' own message, and
/// sb-go's fallback; fonts that aren't there: the file's text and a
/// warning naming the directory (Command flow step 5; Difference 44).
#[test]
fn missing_files_fall_back_with_a_warning() {
    if !root_gate::requested() {
        return;
    }
    let logs = temp();
    let dir = banner_dir();
    let nowhere = dir.path().join("nowhere");
    let out = motd_in(
        &["--title", "Saltbox", "--font", "inv", "--kernel"],
        logs.path(),
        dir.path(),
        &nowhere,
    );
    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
    assert!(
        text(&out.stdout).starts_with("--- Saltbox ---\n\nKernel:  "),
        "{:?}",
        text(&out.stdout)
    );
    assert_eq!(
        text(&out.stderr),
        format!(
            "warning: Error running boxes: boxes -d peek -a hc -p h8 exited with code 1\n\
             warning: Boxes stderr: boxes: Couldn't find config file at '{}' from BOXES \
             environment variable\\n\n",
            nowhere.display()
        )
    );
    let file = dir.path().join("banner.txt");
    std::fs::write(&file, "Welcome\n").expect("banner");
    let no_fonts = dir.path().join("no-fonts");
    let args = format!("-d {} -f x", no_fonts.display());
    let out = motd_in(
        &[
            "--banner-file",
            &file.display().to_string(),
            "--banner-file-toilet",
            &args,
            "--kernel",
        ],
        logs.path(),
        dir.path(),
        &dir.path().join("boxes-config"),
    );
    assert!(
        text(&out.stdout).starts_with("Welcome\n\nKernel:  "),
        "{:?}",
        text(&out.stdout)
    );
    assert_eq!(
        text(&out.stderr),
        format!(
            "warning: no fonts in {}, cannot process banner file\n",
            no_fonts.display()
        )
    );
}

/// A banner file is printed raw, or drawn through toilet's port with its
/// arguments; an unreadable one is sb-go's error, exit 1.
#[test]
fn a_banner_file_is_printed_or_drawn() {
    if !root_gate::requested() {
        return;
    }
    let logs = temp();
    let dir = banner_dir();
    let config = dir.path().join("boxes-config");
    let file = dir.path().join("banner.txt");
    std::fs::write(&file, "Welcome\n").expect("banner");
    let file = file.display().to_string();
    let out = motd_in(
        &["--banner-file", &file, "--kernel"],
        logs.path(),
        dir.path(),
        &config,
    );
    assert!(
        text(&out.stdout).starts_with("Welcome\n\nKernel:  "),
        "{:?}",
        text(&out.stdout)
    );
    let out = motd_in(
        &[
            "--banner-file",
            &file,
            "--banner-file-toilet",
            "-f term -F crop:border",
            "--kernel",
        ],
        logs.path(),
        dir.path(),
        &config,
    );
    assert!(
        text(&out.stdout).starts_with(
            "\u{250c}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{2510}\n\u{2502}Welcome\u{2502}\n"
        ),
        "{:?}",
        text(&out.stdout)
    );
    let missing = dir.path().join("missing").display().to_string();
    let out = motd(&["--banner-file", &missing, "--kernel"], logs.path(), &[]);
    assert_eq!(out.status.code(), Some(1), "{}", text(&out.stderr));
    assert_eq!(text(&out.stdout), "");
    assert!(
        text(&out.stderr).contains(&format!("could not read banner file '{missing}': ")),
        "{}",
        text(&out.stderr)
    );
}

/// An unknown type or font is sb-go's error with its list, exit 1,
/// before anything is shown (Command flow step 3).
#[test]
fn an_unknown_type_or_font_is_refused() {
    if !root_gate::requested() {
        return;
    }
    let logs = temp();
    let out = motd(
        &["--title", "x", "--type", "nope", "--kernel"],
        logs.path(),
        &[],
    );
    assert_eq!(out.status.code(), Some(1), "{}", text(&out.stderr));
    assert_eq!(text(&out.stdout), "");
    let stderr = text(&out.stderr);
    let lines: Vec<&str> = stderr.lines().collect();
    assert_eq!(
        lines[0], "✗ invalid banner type specified: nope",
        "{stderr}"
    );
    assert_eq!(lines[1..3], ["Available types:", ""], "{stderr}");
    assert!(
        lines[3].starts_with("  ada-box           ada-cmt"),
        "{stderr}"
    );
    assert!(stderr.contains("unicornthink"), "{stderr}");
    assert!(
        lines[lines.len() - 1].starts_with("  details: "),
        "{stderr}"
    );
    let out = motd(
        &["--title", "x", "--font", "no-such-font", "--kernel"],
        logs.path(),
        &[],
    );
    assert_eq!(out.status.code(), Some(1), "{}", text(&out.stderr));
    let stderr = text(&out.stderr);
    assert!(
        stderr.contains("invalid font specified: no-such-font"),
        "{stderr}"
    );
    assert!(
        stderr.contains("Available fonts (from /usr/share/figlet):"),
        "{stderr}"
    );
    assert!(stderr.contains("term"), "{stderr}");
}

/// `--json` (motd spec, `--json`; decision 28): one line of JSON on
/// stdout, the chosen sections in order, no banner and no colour even
/// under `CLICOLOR_FORCE=1`; motd.yml's issues on stderr.
#[test]
fn json_prints_the_sections_document() {
    if !root_gate::requested() {
        return;
    }
    let logs = temp();
    let bare = saltbox(Some("plex: {}\nplex: {}\ncolors: {}\ncolors: {}\n"));
    let out = motd(
        // The banner's flags aren't read: an unknown type is no error.
        &[
            "--kernel", "--distro", "--json", "--title", "Saltbox", "--type", "bogus",
        ],
        logs.path(),
        &[("CLICOLOR_FORCE", "1"), root_env(&bare)],
    );
    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
    let stdout = text(&out.stdout);
    assert!(
        stdout.ends_with('\n') && stdout.lines().count() == 1,
        "{stdout:?}"
    );
    assert!(!out.stdout.contains(&0x1b), "{stdout:?}");
    let document: serde_json::Value = serde_json::from_str(&stdout).expect("JSON");
    assert_eq!(document["schema"], 1);
    let sections = document["sections"].as_array().expect("sections");
    let names: Vec<&str> = sections
        .iter()
        .map(|s| s["section"].as_str().unwrap())
        .collect();
    assert_eq!(names, ["distribution", "kernel"]);
    let release = rustix::system::uname();
    let kernel = String::from_utf8_lossy(release.release().to_bytes()).into_owned();
    assert_eq!(sections[1]["value"]["release"], kernel.as_str());
    assert!(
        text(&out.stderr).contains("motd.yml has 2 issues; run sb validate-config"),
        "{}",
        text(&out.stderr)
    );
}

/// `--json` takes the selection's error, with nothing on stdout, and
/// never goes with `--generate-config` (a usage error).
#[test]
fn json_without_sections_or_with_generate_config_fails() {
    if !root_gate::requested() {
        return;
    }
    let logs = temp();
    let none = motd(&["--json"], logs.path(), &[]);
    assert_eq!(none.status.code(), Some(1), "{}", text(&none.stderr));
    assert_eq!(text(&none.stdout), "");
    assert!(
        text(&none.stderr).contains("no information selected to display"),
        "{}",
        text(&none.stderr)
    );
    let both = motd(&["--json", "--generate-config"], logs.path(), &[]);
    assert_eq!(both.status.code(), Some(2), "{}", text(&both.stderr));
    assert_eq!(text(&both.stdout), "");
}

/// `--all` renders all available offline system sections cleanly (both plain
/// text and `--json`) when no external services or `motd.yml` are present.
#[test]
fn all_selects_every_available_section_offline() {
    use sb_motd::logins::testing::{login, logout};
    if !root_gate::requested() {
        return;
    }
    let logs = temp();
    let files = temp();
    let wtmp = files.path().join("wtmp");
    let at = 1_794_697_800;
    std::fs::write(
        &wtmp,
        [
            login(1201, "pts/0", "sbuser", "192.0.2.9", at),
            logout(1201, "pts/0", at + 42 * 60),
        ]
        .concat(),
    )
    .expect("wtmp");
    let wtmp = wtmp.display().to_string();

    let out = motd(&["--all"], logs.path(), &[("SB_MOTD_WTMP", &wtmp)]);
    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
    let stdout = text(&out.stdout);
    for heading in [
        "Distribution:",
        "Kernel:",
        "Uptime:",
        "Load Averages:",
        "Processes:",
        "CPU:",
        "Memory Usage:",
        "Disk Usage:",
        "Last login:",
    ] {
        assert!(stdout.contains(heading), "missing {heading} in:\n{stdout}");
    }

    let json_out = motd(
        &["--all", "--json"],
        logs.path(),
        &[("SB_MOTD_WTMP", &wtmp)],
    );
    assert_eq!(
        json_out.status.code(),
        Some(0),
        "{}",
        text(&json_out.stderr)
    );
    let doc: serde_json::Value = serde_json::from_str(&text(&json_out.stdout)).expect("valid JSON");
    assert_eq!(doc["schema"], 1);
    let names: Vec<&str> = doc["sections"]
        .as_array()
        .expect("sections array")
        .iter()
        .filter_map(|s| s["section"].as_str())
        .collect();
    for required in [
        "distribution",
        "kernel",
        "uptime",
        "load_averages",
        "processes",
        "cpu",
        "memory",
        "disk",
        "last_login",
    ] {
        assert!(names.contains(&required), "missing {required} in {names:?}");
    }
}
