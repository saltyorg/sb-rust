use super::*;

/// Tests that write a stand-in script or start a child hold this from
/// writing it until the run is over, so no other test's fork holds
/// the script's write descriptor when it runs (exec fails with
/// ETXTBSY otherwise), as sb-host's tests do.
pub(crate) static SPAWNS: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// Paths in `dir`, none of them there yet.
fn paths(dir: &Path) -> Paths {
    Paths {
        updates_available: dir.join("updates-available"),
        apt_check: dir.join("apt-check"),
        apt: dir.join("apt"),
        reboot_required: dir.join("reboot-required"),
        reboot_packages: dir.join("reboot-required.pkgs"),
    }
}

/// A stand-in program at `path` running `body` under sh, written by a
/// child (ETXTBSY otherwise: `sb_cli_core::testing::write_program`).
pub(crate) fn stand_in(path: &Path, body: &str) {
    sb_cli_core::testing::write_program(path, format!("#!/bin/sh\n{body}\n"));
}

fn painted() -> Paint {
    let theme = sb_cli_core::theme::Theme::resolve(
        &sb_cli_core::theme::Palette::default(),
        sb_cli_core::theme::Profile::TrueColor,
    );
    Paint::new(&theme, true)
}

#[test]
fn the_system_paths_are_update_notifiers() {
    let system = Paths::system();
    assert_eq!(
        system.reboot_required,
        Path::new("/var/run/reboot-required")
    );
    assert_eq!(
        system.reboot_packages,
        Path::new("/var/run/reboot-required.pkgs")
    );
}

#[tokio::test]
async fn the_flag_with_one_package_names_it() {
    let _spawns = SPAWNS.lock().await;
    let dir = tempfile::tempdir().unwrap();
    let paths = paths(dir.path());
    std::fs::write(&paths.reboot_required, "*** System restart required ***\n").unwrap();
    std::fs::write(&paths.reboot_packages, "linux-base\n").unwrap();
    assert_eq!(
        reboot(&paths, &Paint::plain()).text,
        "Reboot required (package: linux-base)"
    );
}

#[tokio::test]
async fn the_flag_with_several_packages_counts_them() {
    let _spawns = SPAWNS.lock().await;
    let dir = tempfile::tempdir().unwrap();
    let paths = paths(dir.path());
    std::fs::write(&paths.reboot_required, "").unwrap();
    std::fs::write(&paths.reboot_packages, "linux-base\n\nlibc6\ndbus\n").unwrap();
    assert_eq!(
        reboot(&paths, &Paint::plain()).text,
        "Reboot required (3 packages)"
    );
}

/// No list, an empty one or an unreadable one: the plain text.
#[tokio::test]
async fn the_flag_without_a_package_list_says_reboot_required() {
    let _spawns = SPAWNS.lock().await;
    let dir = tempfile::tempdir().unwrap();
    let paths = paths(dir.path());
    std::fs::write(&paths.reboot_required, "").unwrap();
    assert_eq!(reboot(&paths, &Paint::plain()).text, "Reboot required");
    std::fs::write(&paths.reboot_packages, "\n\n").unwrap();
    assert_eq!(reboot(&paths, &Paint::plain()).text, "Reboot required");
    std::fs::remove_file(&paths.reboot_packages).unwrap();
    std::fs::create_dir(&paths.reboot_packages).unwrap();
    assert_eq!(reboot(&paths, &Paint::plain()).text, "Reboot required");
}

#[tokio::test]
async fn a_package_name_is_made_safe_to_draw() {
    let _spawns = SPAWNS.lock().await;
    let dir = tempfile::tempdir().unwrap();
    let paths = paths(dir.path());
    std::fs::write(&paths.reboot_required, "").unwrap();
    std::fs::write(&paths.reboot_packages, "evil\x1b]0;title\x07pkg\n").unwrap();
    assert_eq!(
        reboot(&paths, &Paint::plain()).text,
        "Reboot required (package: evilpkg)"
    );
}

#[tokio::test]
async fn a_needed_reboot_is_in_the_warning_colour() {
    let _spawns = SPAWNS.lock().await;
    let dir = tempfile::tempdir().unwrap();
    let paths = paths(dir.path());
    std::fs::write(&paths.reboot_required, "").unwrap();
    let paint = painted();
    assert_eq!(
        reboot(&paths, &paint).text,
        paint.warning("Reboot required")
    );
    assert_ne!(paint.warning("Reboot required"), "Reboot required");
}

/// No flag: the line is hidden and its value empty, with no child
/// (update-notifier's script would print only the absent file).
#[tokio::test]
async fn no_flag_hides_the_line() {
    let dir = tempfile::tempdir().unwrap();
    let paths = paths(dir.path());
    let out = reboot(&paths, &Paint::plain());
    assert_eq!(out.text, "");
    assert_eq!(out.json, crate::Json::Empty);
    // A `.pkgs` list alone needs no reboot.
    std::fs::write(&paths.reboot_packages, "libc6\n").unwrap();
    assert_eq!(reboot(&paths, &Paint::plain()).text, "");
}

#[test]
fn the_system_package_sources_are_update_notifiers_and_apt() {
    let system = Paths::system();
    assert_eq!(
        system.updates_available,
        Path::new("/var/lib/update-notifier/updates-available")
    );
    assert_eq!(
        system.apt_check,
        Path::new("/usr/lib/update-notifier/apt-check")
    );
    assert_eq!(system.apt, Path::new("apt"));
}

/// update-notifier's summary as Ubuntu writes it: the count, cut
/// after its full stop, the ESM lines skipped. No child runs.
#[tokio::test]
async fn the_summary_file_answers_first() {
    let _spawns = SPAWNS.lock().await;
    let dir = tempfile::tempdir().unwrap();
    let paths = paths(dir.path());
    stand_in(&paths.apt_check, "echo '9 packages can be updated.'");
    std::fs::write(
        &paths.updates_available,
        "\nExpanded Security Maintenance for Applications is not enabled.\n\n\
         2 additional security updates can be applied with ESM Apps. They can be applied immediately.\n\
         12 updates can be applied immediately. To see these additional updates run: apt list --upgradable\n",
    )
    .unwrap();
    assert_eq!(
        packages(&paths, &Paint::plain()).await,
        "12 updates can be applied immediately."
    );
    let paint = painted();
    assert_eq!(
        packages(&paths, &paint).await,
        format!("{} updates can be applied immediately.", paint.value("12"))
    );
}

#[tokio::test]
async fn a_summary_without_a_full_stop_is_shown_whole() {
    let _spawns = SPAWNS.lock().await;
    let dir = tempfile::tempdir().unwrap();
    let paths = paths(dir.path());
    std::fs::write(
        &paths.updates_available,
        "  1 update can be applied immediately\x1b[2J  \n",
    )
    .unwrap();
    assert_eq!(
        packages(&paths, &Paint::plain()).await,
        "1 update can be applied immediately"
    );
    std::fs::write(
        &paths.updates_available,
        "Updates can be applied immediately. Run apt.\n",
    )
    .unwrap();
    assert_eq!(
        packages(&paths, &painted()).await,
        "Updates can be applied immediately."
    );
}

#[tokio::test]
async fn a_summary_saying_up_to_date_says_so() {
    let _spawns = SPAWNS.lock().await;
    let dir = tempfile::tempdir().unwrap();
    let paths = paths(dir.path());
    stand_in(&paths.apt_check, "echo '9 packages can be updated.'");
    for text in ["Your system is up to date\n", "Up to date.\n"] {
        std::fs::write(&paths.updates_available, text).unwrap();
        assert_eq!(
            packages(&paths, &Paint::plain()).await,
            "System is up to date"
        );
    }
}

/// An empty summary, one saying nothing sb-go reads, or one that
/// isn't text: apt-check is asked, its older line first.
#[tokio::test]
async fn apt_check_answers_when_the_summary_says_nothing() {
    let _spawns = SPAWNS.lock().await;
    let dir = tempfile::tempdir().unwrap();
    let paths = paths(dir.path());
    stand_in(
        &paths.apt_check,
        "echo '1 additional security update can be applied with ESM Apps.'\n\
         echo '  3 updates can be applied immediately.'\n\
         echo '7 packages can be updated.'",
    );
    stand_in(&paths.apt, "exit 1");
    assert_eq!(
        packages(&paths, &Paint::plain()).await,
        "7 packages can be updated."
    );
    for summary in [&b""[..], b"\n", b"nothing here\n", b"\xff\xfe"] {
        std::fs::write(&paths.updates_available, summary).unwrap();
        assert_eq!(
            packages(&paths, &Paint::plain()).await,
            "7 packages can be updated."
        );
    }
    stand_in(
        &paths.apt_check,
        "echo; echo 'Learn more about ESM'; echo '  3 updates can be applied immediately.  '",
    );
    let paint = painted();
    assert_eq!(
        packages(&paths, &paint).await,
        format!("{} updates can be applied immediately.", paint.value("3"))
    );
    stand_in(&paths.apt_check, "echo 'No package: all good'");
    assert_eq!(packages(&paths, &paint).await, "No package: all good");
}

/// sb-go's colouring writes the line's first number for each number.
#[test]
fn every_number_takes_the_first_numbers_colour() {
    let paint = painted();
    assert_eq!(
        coloured("4 of 10 updates", &paint),
        format!("{0} of {0} updates", paint.value("4"))
    );
    assert_eq!(
        coloured("4 of 10 updates", &Paint::plain()),
        "4 of 4 updates"
    );
    assert_eq!(coloured("no number", &paint), "no number");
}

/// The runs by hand are regex's `[0-9]+` on every short text of the
/// characters that matter: each replaced with the first, as regex's
/// `replace_all` replaces them.
#[test]
fn the_digit_runs_are_the_patterns() {
    let pattern = regex::Regex::new("[0-9]+").expect("compiles");
    let alphabet = ["1", "23", "a", " ", "\u{FF16}", "é"];
    // Every text of up to five parts.
    let mut texts = vec![String::new()];
    let mut last = texts.clone();
    for _ in 0..5 {
        last = last
            .iter()
            .flat_map(|text| alphabet.iter().map(move |part| format!("{text}{part}")))
            .collect();
        texts.extend(last.iter().cloned());
    }
    let paint = painted();
    for text in &texts {
        let expected = match pattern.find(text) {
            Some(first) => pattern
                .replace_all(text, regex::NoExpand(&paint.value(first.as_str())))
                .into_owned(),
            None => text.clone(),
        };
        assert_eq!(coloured(text, &paint), expected, "{text:?}");
    }
}

/// apt-check missing, failing, silent or only about ESM: apt counts.
#[tokio::test]
async fn apt_list_counts_when_apt_check_has_no_answer() {
    let _spawns = SPAWNS.lock().await;
    let dir = tempfile::tempdir().unwrap();
    let paths = paths(dir.path());
    stand_in(
        &paths.apt,
        "[ \"$1 $2\" = 'list --upgradable' ] || exit 3\n\
         echo 'Listing... Done'\n\
         echo 'curl/jammy-updates 7.81.0-1ubuntu1.20 amd64 [upgradable from: 7.81.0-1ubuntu1.18]'\n\
         echo 'not a package line'\n\
         echo 'tzdata/jammy-updates 2024a-0ubuntu0.22.04 all [upgradable from: 2023c]'",
    );
    let paint = painted();
    let two = format!("{} updates can be applied immediately", paint.value("2"));
    assert_eq!(packages(&paths, &paint).await, two);
    for body in [
        "echo '3 packages can be updated.'; exit 1",
        "true",
        "echo 'ESM updates: 4 packages'",
        "echo 'nothing to say'",
    ] {
        stand_in(&paths.apt_check, body);
        assert_eq!(packages(&paths, &paint).await, two, "{body}");
    }
}

/// Nothing answers: sb-go's `Update status unknown`.
#[tokio::test]
async fn no_source_says_update_status_unknown() {
    let _spawns = SPAWNS.lock().await;
    let dir = tempfile::tempdir().unwrap();
    let paths = paths(dir.path());
    assert_eq!(packages(&paths, &Paint::plain()).await, UNKNOWN);
    // A change detector (kept as one, the maintainer, 2026-11-26): sb-go's text.
    assert_eq!(UNKNOWN, "Update status unknown");
    for body in [
        "echo 'Listing... Done'",
        "echo 'Listing...'; echo",
        "echo 'Listing...'; echo 'WARNING: nothing to list'",
        "exit 1",
    ] {
        stand_in(&paths.apt, body);
        assert_eq!(packages(&paths, &Paint::plain()).await, UNKNOWN, "{body}");
    }
    // One package line alone is not counted: sb-go wants two lines.
    stand_in(&paths.apt, "echo 'curl/jammy 1 amd64'");
    assert_eq!(packages(&paths, &Paint::plain()).await, UNKNOWN);
    stand_in(&paths.apt, "echo 'Listing...'; echo 'curl/jammy 1 amd64'");
    assert_eq!(
        packages(&paths, &Paint::plain()).await,
        "1 updates can be applied immediately"
    );
}

/// apt-check that hangs is ended at 5 s and apt is asked.
#[tokio::test]
async fn a_hanging_apt_check_is_ended_at_the_limit() {
    let _spawns = SPAWNS.lock().await;
    let dir = tempfile::tempdir().unwrap();
    let paths = paths(dir.path());
    stand_in(
        &paths.apt_check,
        "echo '3 packages can be updated.'; exec sleep 60",
    );
    stand_in(&paths.apt, "echo 'Listing...'; echo 'a/b 1 all'");
    let start = std::time::Instant::now();
    assert_eq!(
        packages(&paths, &Paint::plain()).await,
        "1 updates can be applied immediately"
    );
    let took = start.elapsed();
    assert!(took >= CHILD_TIMEOUT, "{took:?}");
    assert!(took < Duration::from_secs(20), "{took:?}");
}

/// Reboot Status's and Package Status's `--json` values (motd spec,
/// `--json`): the flag file's packages; the line's count.
#[tokio::test]
async fn the_values_carry_the_packages_and_the_count() {
    use crate::Json;
    let _spawns = SPAWNS.lock().await;
    let dir = tempfile::tempdir().unwrap();
    let paths = paths(dir.path());
    std::fs::write(&paths.reboot_required, "").unwrap();
    std::fs::write(&paths.reboot_packages, "linux-image\nlibc6\n").unwrap();
    assert_eq!(
        reboot(&paths, &Paint::plain()).json,
        Json::Value(json!({
            "required": true,
            "packages": ["linux-image", "libc6"],
            "text": "Reboot required (2 packages)"
        }))
    );
    assert_eq!(
        first_number("12 updates can be applied immediately."),
        Some(12)
    );
    assert_eq!(first_number("no number"), None);
}

/// Package Status's `--json` value for each answer: the line's count,
/// 0 for `System is up to date`, `null` when the status is unknown.
#[tokio::test]
async fn the_package_value_counts_each_answer() {
    use crate::Json;
    let _spawns = SPAWNS.lock().await;
    let dir = tempfile::tempdir().unwrap();
    let paths = paths(dir.path());
    let value = |updates: serde_json::Value, text: &str| {
        Json::Value(json!({ "updates": updates, "text": text }))
    };
    assert_eq!(
        packages_out(&paths, &Paint::plain()).await.json,
        value(serde_json::Value::Null, UNKNOWN)
    );
    std::fs::write(&paths.updates_available, "Your system is up to date\n").unwrap();
    assert_eq!(
        packages_out(&paths, &Paint::plain()).await.json,
        value(json!(0), "System is up to date")
    );
    std::fs::write(
        &paths.updates_available,
        "3 updates can be applied immediately.\n",
    )
    .unwrap();
    assert_eq!(
        packages_out(&paths, &Paint::plain()).await.json,
        value(json!(3), "3 updates can be applied immediately.")
    );
}
