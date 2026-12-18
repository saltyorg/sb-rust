use sha2::{Digest as _, Sha256};

use super::*;

#[test]
fn a_pin_is_one_exact_version_trimmed() {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join(".python-version");
    std::fs::write(&path, " 3.12.7\n").expect("write");
    assert_eq!(
        read_pin(&path, "Python").expect("pin").as_deref(),
        Some("3.12.7")
    );
}

/// sb-go's text for each malformed pin.
#[test]
fn a_malformed_pin_is_refused_with_sb_gos_text() {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join(".uv-version");
    for bad in [
        "3.12",
        "3.12.7.rc1",
        "v3.12.7",
        "3.12.x",
        "",
        "3..7",
        "3.12.7\n3.13.0",
    ] {
        std::fs::write(&path, bad).expect("write");
        let err = read_pin(&path, "uv").expect_err(bad);
        assert_eq!(
            err.to_string(),
            format!(
                "load Saltbox Python toolchain: {} must contain one exact major.minor.patch version, got {:?}",
                path.display(),
                bad.trim()
            )
        );
    }
}

/// A checkout without the file pins nothing (ADR-031, D7): sb-go
/// 69b968b's `readOptionalExactVersion`.
#[test]
fn a_missing_pin_is_no_pin() {
    let path = Path::new("/nonexistent/.python-version");
    assert_eq!(read_pin(path, "Python").expect("no pin"), None);
}

/// A pin that is there but can't be read still fails, naming its file.
#[test]
fn an_unreadable_pin_names_its_file() {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join(".python-version");
    std::fs::create_dir(&path).expect("a directory in its place");
    let err = read_pin(&path, "Python").expect_err("unreadable");
    assert!(
        err.to_string().starts_with(&format!(
            "load Saltbox Python toolchain: read Python version from {}: ",
            path.display()
        )),
        "{err}"
    );
}

/// Invented `uv python list --output-format json` output (sb-go's
/// `pythonListFixture`): the newest 3.12 among `CPython`'s default
/// builds is 3.12.41 by number, not by text; a pre-release, a
/// free-threaded build and `PyPy` are left out.
const DOWNLOADS: &str = r#"[
      {"key": "cpython-3.13.50-linux-x86_64-gnu", "version": "3.13.50", "implementation": "cpython", "variant": "default"},
      {"key": "cpython-3.12.80rc1-linux-x86_64-gnu", "version": "3.12.80rc1", "implementation": "cpython", "variant": "default"},
      {"key": "cpython-3.12.60+freethreaded-linux-x86_64-gnu", "version": "3.12.60", "implementation": "cpython", "variant": "freethreaded"},
      {"key": "pypy-3.12.70-linux-x86_64-gnu", "version": "3.12.70", "implementation": "pypy", "variant": "default"},
      {"key": "cpython-3.12.9-linux-x86_64-gnu", "version": "3.12.9", "implementation": "cpython", "variant": "default"},
      {"key": "cpython-3.12.41-linux-x86_64-gnu", "version": "3.12.41", "implementation": "cpython", "variant": "default"},
      {"key": "cpython-3.12.7-linux-x86_64-gnu", "version": "3.12.7", "implementation": "cpython", "variant": "default"}
    ]"#;

#[test]
fn the_download_list_keeps_cpythons_default_exact_releases() {
    assert_eq!(
        downloads(DOWNLOADS).expect("parsed"),
        ["3.13.50", "3.12.9", "3.12.41", "3.12.7"]
    );
    assert!(downloads("not json").is_err());
    // An entry without its implementation or variant is left out.
    assert_eq!(
        downloads(r#"[{"version": "3.12.7"}]"#).expect("parsed"),
        Vec::<String>::new()
    );
    assert!(downloads(r#"[{"implementation": "cpython"}]"#).is_err());
}

#[test]
fn the_fallback_is_the_newest_312_by_number() {
    let available = downloads(DOWNLOADS).expect("parsed");
    assert_eq!(
        newest_fallback(&available, "0.90.1").expect("found"),
        "3.12.41"
    );
    // A leading zero semver refuses is skipped, not picked.
    let available = ["3.12.09".to_string(), "3.12.8".to_string()];
    assert_eq!(
        newest_fallback(&available, "0.90.1").expect("found"),
        "3.12.8"
    );
}

/// A pin uv's list has is installed; one it lacks, and the same
/// version as another variant or implementation only, is D8's message
/// (sb-go's `TestResolveToolchainRefusesPinTheUVCannotInstall`).
#[test]
fn a_pin_must_be_in_the_list() {
    let available = downloads(DOWNLOADS).expect("parsed");
    assert!(check_listed(&available, "3.12.9", "0.90.1").is_ok());
    for pin in ["3.12.42", "3.12.60", "3.12.70"] {
        let err = check_listed(&available, pin, "0.90.1").expect_err(pin);
        assert_eq!(
            err.to_string(),
            format!(
                "this Saltbox branch needs Python {pin}, which this sb's uv (0.90.1) can't install; run sb self-update"
            )
        );
    }
}

/// The comparator and the text the messages name are one minor.
#[test]
fn the_fallback_comparator_is_the_fallback_minor() {
    assert_eq!(FALLBACK.to_string(), format!("={FALLBACK_MINOR}"));
}

#[test]
fn no_312_in_the_list_is_named() {
    let available = [
        "3.13.50".to_string(),
        "3.11.9".to_string(),
        "4.12.1".to_string(),
    ];
    let err = newest_fallback(&available, "0.90.1").expect_err("none");
    assert_eq!(
        err.to_string(),
        "this Saltbox branch has no pinned Python, and this sb's uv (0.90.1) offers no Python 3.12; run sb self-update"
    );
}

#[test]
fn only_an_unhashed_toolchain_has_a_notice() {
    let fallback = Toolchain {
        python: "3.12.41".to_string(),
        hashed: false,
        lock_sha256: "d".repeat(64),
        commit: "c".repeat(40),
    };
    assert_eq!(
        fallback.notice("0.90.1").as_deref(),
        Some(
            "This Saltbox branch has no pinned Python; using Python 3.12.41, the newest 3.12 this sb's uv (0.90.1) provides"
        )
    );
    let pinned = Toolchain {
        hashed: true,
        ..fallback
    };
    assert_eq!(pinned.notice("0.90.1"), None);
}

/// By semver, not by text: 0.13.10 is newer than 0.13.4.
#[test]
fn the_uv_minimum_compares_by_semver() {
    assert!(check_uv_minimum("0.13.4", "0.13.10").is_ok());
    assert!(check_uv_minimum("0.13.4", "0.13.4").is_ok());
    let err = check_uv_minimum("0.13.10", "0.13.4").expect_err("older");
    assert_eq!(
        err.to_string(),
        "saltbox requires uv 0.13.10 or newer, but this sb release provides 0.13.4; run sb self-update"
    );
    assert!(check_uv_minimum("1.0.0", "0.99.99").is_err());
}

#[test]
fn a_version_semver_refuses_is_named() {
    let err = check_uv_minimum("0.13.04", "0.13.4").expect_err("leading zero");
    assert!(
        err.to_string().starts_with("invalid minimum version: "),
        "{err}"
    );
    let err = check_uv_minimum("0.13.4", "x").expect_err("bad actual");
    assert!(
        err.to_string().starts_with("invalid actual version: "),
        "{err}"
    );
}

/// An inherited `GIT_DIR`, `GIT_WORK_TREE`, `GIT_INDEX_FILE`,
/// `GIT_COMMON_DIR`, `GIT_OBJECT_DIRECTORY` or `GIT_TRACE` (sb run
/// from a git hook, or through `sudo -E`) never reaches the checkout's `git rev-parse HEAD`: this test runs
/// its own binary again (filtered to [`inherited_repository_inner`])
/// with them set, as `isolate`'s inherited-variables test does,
/// since `std::env::set_var` is `unsafe` and `unsafe` is forbidden.
#[test]
fn an_inherited_repository_never_reaches_rev_parse() {
    let out = std::process::Command::new(std::env::current_exe().expect("test binary"))
        .args([
            "--exact",
            "toolchain::tests::inherited_repository_inner",
            "--nocapture",
        ])
        .env(INNER, "1")
        .env("GIT_DIR", "/elsewhere/.git")
        .env("GIT_WORK_TREE", "/elsewhere")
        .env("GIT_INDEX_FILE", "/elsewhere/.git/index")
        .env("GIT_COMMON_DIR", "/elsewhere/.git")
        .env("GIT_OBJECT_DIRECTORY", "/elsewhere/.git/objects")
        .env("GIT_TRACE", "1")
        .output()
        .expect("run the inner test");
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        out.status.success() && stdout.contains("1 passed"),
        "{stdout}\n{}",
        String::from_utf8_lossy(&out.stderr)
    );
}

/// The variable telling [`inherited_repository_inner`] it runs for
/// [`an_inherited_repository_never_reaches_rev_parse`].
const INNER: &str = "SB_PYTHON_ENV_INHERITED_GIT_TEST";

/// The inner half of
/// [`an_inherited_repository_never_reaches_rev_parse`]; passes at once
/// in any other run. Its git answers another commit when any of the
/// variables the outer test sets reaches it.
#[tokio::test]
async fn inherited_repository_inner() {
    // Set only by the outer test, which runs this binary again.
    if std::env::var_os(INNER).is_none() {
        return;
    }
    let _spawns = crate::tests::SPAWNS.lock().await;
    let tree = crate::testing::Tree::new();
    let script = format!(
        "[ \"$*\" = 'rev-parse HEAD' ] || exit 2\n\
         if [ -n \"${{GIT_DIR+x}}${{GIT_WORK_TREE+x}}${{GIT_INDEX_FILE+x}}${{GIT_COMMON_DIR+x}}\
         ${{GIT_OBJECT_DIRECTORY+x}}${{GIT_TRACE+x}}\" ]; then\n\
         echo ffffffffffffffffffffffffffffffffffffffff; exit 0; fi\n\
         echo {}",
        crate::testing::COMMIT
    );
    let _ = crate::testing::stand_in(&tree.stand_ins(), "git", &script);
    let pins = read_pins(&tree.env(), &CancellationToken::new())
        .await
        .expect("pins");
    assert_eq!(pins.commit, crate::testing::COMMIT);
}

/// A pin file that is a link (here to a device) is refused, never
/// opened; one that is a FIFO is refused at once, never read; one
/// over 1 MiB isn't read whole. On a thread of its own, so a read
/// that blocks fails the test instead of hanging it.
#[test]
fn a_pin_that_isnt_a_small_regular_file_is_refused() {
    let dir = tempfile::tempdir().expect("tempdir");
    let cases = [
        ("link", "is reached through a symbolic link"),
        ("fifo", "isn't a regular file"),
        ("big", "is bigger than 1048576 bytes"),
    ];
    for (case, said) in cases {
        let path = dir.path().join(case);
        match case {
            "link" => std::os::unix::fs::symlink("/dev/zero", &path).expect("link"),
            "fifo" => rustix::fs::mknodat(
                rustix::fs::CWD,
                &path,
                rustix::fs::FileType::Fifo,
                rustix::fs::Mode::from_raw_mode(0o600),
                0,
            )
            .expect("mkfifo"),
            _ => std::fs::write(&path, vec![b' '; (1 << 20) + 1]).expect("big"),
        }
        let (sent, received) = std::sync::mpsc::channel();
        let reading = path.clone();
        let _reader = std::thread::spawn(move || {
            let _ = sent.send(read_pin(&reading, "Python"));
        });
        let read = received
            .recv_timeout(std::time::Duration::from_secs(20))
            .expect("the read ended without blocking");
        let err = read.expect_err(case);
        assert!(
            matches!(&err, ToolchainError::Read { path: read, .. } if *read == path),
            "{case}: {err:?}"
        );
        assert!(err.to_string().contains(said), "{case}: {err}");
    }
}

#[test]
fn the_lock_digest_is_its_sha256() {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("lock.txt");
    std::fs::write(&path, "abc").expect("write");
    assert_eq!(
        file_sha256(&path).expect("digest"),
        // The file's bytes, hashed by sha2 itself.
        hex::encode(Sha256::digest(b"abc"))
    );
    // Longer than one block.
    std::fs::write(&path, vec![b'a'; 200_000]).expect("write");
    let digest = file_sha256(&path).expect("digest");
    assert_eq!(digest, hex::encode(Sha256::digest(vec![b'a'; 200_000])));
}

/// The lock sits in the Saltbox user's checkout: a link there (even
/// to a regular file) and a FIFO are refused, the FIFO without
/// blocking.
#[test]
fn a_lock_that_is_a_link_or_a_fifo_is_refused_without_blocking() {
    let dir = tempfile::tempdir().expect("tempdir");
    std::fs::write(dir.path().join("real.txt"), "abc").expect("real");
    for case in ["link", "fifo"] {
        let path = dir.path().join(case);
        if case == "link" {
            std::os::unix::fs::symlink("real.txt", &path).expect("link");
        } else {
            rustix::fs::mknodat(
                rustix::fs::CWD,
                &path,
                rustix::fs::FileType::Fifo,
                rustix::fs::Mode::from_raw_mode(0o600),
                0,
            )
            .expect("mkfifo");
        }
        let (sent, received) = std::sync::mpsc::channel();
        let _reader = std::thread::spawn(move || {
            let _ = sent.send(file_sha256(&path));
        });
        let read = received
            .recv_timeout(std::time::Duration::from_secs(20))
            .expect("the read ended without blocking");
        let err = read.expect_err(case);
        if case == "link" {
            assert_eq!(
                err.raw_os_error(),
                Some(rustix::io::Errno::LOOP.raw_os_error()),
                "{err}"
            );
        } else {
            assert!(err.to_string().contains("not a regular file"), "{err}");
        }
    }
}
