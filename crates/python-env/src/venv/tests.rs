use super::*;

fn at(second: i64, nanosecond: i32) -> jiff::Timestamp {
    jiff::Timestamp::new(second, nanosecond).expect("timestamp")
}

/// 2026-08-07T12:00:00Z, sb-go's test generation's time.
const NOON: i64 = 1_786_104_000;

/// Go's `20060102T150405.000000000`: always nine digits.
#[test]
fn stamps_are_gos_layout() {
    assert_eq!(stamp(at(NOON, 0)), "20260807T120000.000000000");
    assert_eq!(stamp(at(NOON, 1_200)), "20260807T120000.000001200");
}

/// Go's `RFC3339Nano`: trailing zeros cut, no fraction when zero.
#[test]
fn created_at_is_rfc3339_nano() {
    assert_eq!(created_at(at(NOON, 0)), "2026-08-07T12:00:00Z");
    assert_eq!(created_at(at(NOON, 120_000_000)), "2026-08-07T12:00:00.12Z");
    assert_eq!(
        created_at(at(NOON, 123_456_789)),
        "2026-08-07T12:00:00.123456789Z"
    );
}

fn executable(path: &Path) {
    sb_cli_core::testing::write_program(path, "#!/bin/sh\n");
}

/// sb-go's `TestDiscoverCommands`: regular executables named
/// `ansible*`, `certbot` or `apprise`, sorted; a symlink, a plain file,
/// a directory and other names left out.
#[test]
fn commands_are_the_venvs_entry_points() {
    let dir = tempfile::tempdir().expect("tempdir");
    let bin = dir.path().join("bin");
    std::fs::create_dir(&bin).expect("bin");
    for name in [
        "certbot",
        "ansible-playbook",
        "apprise",
        "ansible",
        "pip",
        "python3",
    ] {
        executable(&bin.join(name));
    }
    std::fs::write(bin.join("ansible-notes"), "").expect("plain file");
    std::fs::create_dir(bin.join("ansible-dir")).expect("dir");
    std::os::unix::fs::symlink(bin.join("ansible"), bin.join("ansible-link")).expect("link");
    assert_eq!(
        discover(dir.path()).expect("commands").commands,
        ["ansible", "ansible-playbook", "apprise", "certbot"]
    );
}

/// sb-go's `TestDiscoverCommandsRequiresEntrypoints`.
#[test]
fn each_entry_point_is_required() {
    for missing in ENTRY_POINTS {
        let dir = tempfile::tempdir().expect("tempdir");
        let bin = dir.path().join("bin");
        std::fs::create_dir(&bin).expect("bin");
        for name in ENTRY_POINTS.iter().filter(|name| **name != missing) {
            executable(&bin.join(name));
        }
        let err = discover(dir.path()).expect_err(missing);
        assert_eq!(
            err.to_string(),
            format!("required command {missing} is missing from staged venv")
        );
    }
}

/// An `ansible*` program whose name a wrapper can't hold (a byte a
/// shell would read, a line break) is skipped, named among the
/// skipped ones, and the build goes on with the others: its wrapper's
/// `exec` line holds the name unquoted.
#[test]
fn a_command_name_a_wrapper_cant_hold_is_skipped() {
    let dir = tempfile::tempdir().expect("tempdir");
    let bin = dir.path().join("bin");
    std::fs::create_dir(&bin).expect("bin");
    for name in ENTRY_POINTS.iter().chain(&["ansible-ok"]) {
        executable(&bin.join(name));
    }
    let mut bad = vec!["ansible\nx", "ansible;id", "ansible foo", "ansible$(id)"];
    for name in &bad {
        executable(&bin.join(name));
    }
    let found = discover(dir.path()).expect("commands");
    assert_eq!(
        found.commands,
        ["ansible", "ansible-ok", "apprise", "certbot"]
    );
    bad.sort_unstable();
    assert_eq!(found.skipped, bad);
}

/// A failed build's Python release that the active manifest names
/// (a reused one) is no leftover: it stays; another is removed.
#[test]
fn the_active_python_is_never_a_leftover() {
    let tree = crate::testing::Tree::new();
    let active = tree.generation(crate::testing::GENERATION, crate::testing::PYTHON_RELEASE);
    tree.activate(&active.venv);
    remove_leftovers(&tree.layout, None, Some(&active.python_install));
    assert!(active.python_install.is_dir());
    let other = tree.layout.python_releases.join("python-3-12-7-other");
    std::fs::create_dir_all(other.join("bin")).expect("other");
    remove_leftovers(&tree.layout, None, Some(&other));
    assert!(!other.exists());
}

/// A manifest's Python is managed only as a real release directory
/// holding an interpreter named by an absolute path: a release that
/// is a link to such a directory, and a relative interpreter path,
/// are not.
#[test]
fn a_linked_release_or_a_relative_python_is_not_managed() {
    let tree = crate::testing::Tree::new();
    let active = tree.generation(crate::testing::GENERATION, crate::testing::PYTHON_RELEASE);
    let mut manifest = active.manifest.clone();
    assert!(python_managed(&tree.layout, &manifest));
    let linked = tree.layout.python_releases.join("python-linked");
    std::os::unix::fs::symlink(&active.python_install, &linked).expect("link");
    manifest.python_install = linked.display().to_string();
    manifest.python_path = linked.join("bin/python3.12").display().to_string();
    assert!(!python_managed(&tree.layout, &manifest), "a linked release");
    let mut manifest = active.manifest.clone();
    manifest.python_path = "bin/python3.12".to_string();
    assert!(!python_managed(&tree.layout, &manifest), "a relative path");
    // A symlink at `python_releases` itself is not managed, even when
    // the child directory inside the target is a real directory.
    let elsewhere = tree.root.path().join("elsewhere-python");
    std::fs::rename(&tree.layout.python_releases, &elsewhere).expect("move");
    std::os::unix::fs::symlink(&elsewhere, &tree.layout.python_releases).expect("link");
    assert!(
        !python_managed(&tree.layout, &active.manifest),
        "a linked python_releases directory"
    );
}

/// A failed build's leftovers under a `releases/` that is a link
/// stay where the link points: nothing is removed through it.
#[test]
fn leftovers_are_never_removed_through_a_linked_releases() {
    let dir = tempfile::tempdir().expect("tempdir");
    let layout = Layout::under(dir.path());
    for releases in [&layout.ansible_releases, &layout.python_releases] {
        let elsewhere = releases.with_file_name("elsewhere");
        std::fs::create_dir_all(elsewhere.join("built/venv")).expect("built");
        std::os::unix::fs::symlink(&elsewhere, releases).expect("link");
    }
    remove_leftovers(
        &layout,
        Some(&layout.ansible_releases.join("built")),
        Some(&layout.python_releases.join("built")),
    );
    for releases in [&layout.ansible_releases, &layout.python_releases] {
        let elsewhere = releases.with_file_name("elsewhere");
        assert!(
            elsewhere.join("built/venv").is_dir(),
            "{}",
            elsewhere.display()
        );
    }
}

/// A tree with an active `old` generation and a staged `new` one
/// exporting `ansible`.
fn staged_tree(layout: &Layout) -> (PathBuf, Staged<'_>) {
    let (old, staged) = staged_tree_at(layout);
    std::os::unix::fs::symlink(&old, &layout.active_venv).expect("link");
    (old, staged)
}

/// [`staged_tree`] without the active link.
fn staged_tree_at(layout: &Layout) -> (PathBuf, Staged<'_>) {
    let old = layout.ansible_releases.join("old/venv");
    let generation = layout.ansible_releases.join("new");
    std::fs::create_dir_all(&old).expect("old");
    std::fs::create_dir_all(generation.join("venv")).expect("new");
    std::fs::create_dir_all(&layout.wrappers).expect("bin");
    let staged = Staged {
        leftovers: Leftovers {
            layout,
            generation: Some(generation.clone()),
            python: None,
            armed: true,
        },
        venv: generation.join("venv"),
        generation: generation.clone(),
        manifest: Manifest {
            schema_version: manifest::SCHEMA,
            generation_id: "new".to_string(),
            python_version: "3.12.7".to_string(),
            python_path: String::new(),
            python_install: String::new(),
            uv_version: "0.13.4".to_string(),
            lock_sha256: String::new(),
            saltbox_commit: String::new(),
            created_at: String::new(),
            exported_commands: vec!["ansible".to_string()],
            requirements_unhashed: false,
        },
    };
    (old, staged)
}

/// Ctrl-C after the build, before activation: the build goes, the
/// active link and the wrappers stay (spec, step 17).
#[tokio::test]
async fn a_cancel_before_activation_keeps_the_active_venv() {
    let dir = tempfile::tempdir().expect("tempdir");
    let layout = Layout::under(dir.path());
    let (old, staged) = staged_tree(&layout);
    let generation = staged.generation.clone();
    let fake = sb_release::testing::Fake::start().expect("fake");
    let releases = fake.releases("sb/test").expect("client");
    let env = Env::new(&layout, &releases, "0.13.4", sb_release::Arch::Amd64);
    let token = CancellationToken::new();
    token.cancel();
    let err = activate_staged(&env, staged, &token)
        .await
        .expect_err("cancelled");
    assert!(matches!(err, VenvError::Interrupted), "{err}");
    assert_eq!(std::fs::read_link(&layout.active_venv).expect("link"), old);
    assert!(!generation.exists());
    assert!(
        !layout.wrappers.join("ansible").exists(),
        "no wrapper written"
    );
}

/// Wrappers that can't be written stop the activation: the build goes,
/// the active link stays.
#[tokio::test]
async fn a_failed_wrapper_keeps_the_active_venv() {
    let dir = tempfile::tempdir().expect("tempdir");
    let layout = Layout::under(dir.path());
    let (old, staged) = staged_tree(&layout);
    let generation = staged.generation.clone();
    std::fs::remove_dir(&layout.wrappers).expect("rm bin");
    let fake = sb_release::testing::Fake::start().expect("fake");
    let releases = fake.releases("sb/test").expect("client");
    let env = Env::new(&layout, &releases, "0.13.4", sb_release::Arch::Amd64);
    let err = activate_staged(&env, staged, &CancellationToken::new())
        .await
        .expect_err("no bin");
    assert!(
        err.to_string()
            .starts_with("install Ansible command wrappers: "),
        "{err}"
    );
    assert_eq!(std::fs::read_link(&layout.active_venv).expect("link"), old);
    assert!(!generation.exists());
}

/// A failed activation puts the wrappers back: a replaced one is the
/// same file again and a new one is gone, as the active link stays.
#[tokio::test]
async fn a_failed_activation_puts_the_wrappers_back() {
    use std::os::unix::fs::MetadataExt as _;
    let dir = tempfile::tempdir().expect("tempdir");
    let mut layout = Layout::under(dir.path());
    // The switch makes its new link beside the active one: in a
    // folder that isn't there, it fails.
    layout.active_venv = dir.path().join("gone/venv");
    let (_, mut staged) = staged_tree_at(&layout);
    staged.manifest.exported_commands = vec!["ansible".to_string(), "ansible-new".to_string()];
    let generation = staged.generation.clone();
    let wrapper = layout.wrappers.join("ansible");
    std::fs::write(&wrapper, "before").expect("old wrapper");
    let inode = std::fs::metadata(&wrapper).expect("meta").ino();
    let fake = sb_release::testing::Fake::start().expect("fake");
    let releases = fake.releases("sb/test").expect("client");
    let env = Env::new(&layout, &releases, "0.13.4", sb_release::Arch::Amd64);
    let err = activate_staged(&env, staged, &CancellationToken::new())
        .await
        .expect_err("no folder for the link");
    assert!(matches!(err, VenvError::Activate(_)), "{err}");
    assert_eq!(
        std::fs::read_to_string(&wrapper).expect("wrapper"),
        "before"
    );
    assert_eq!(std::fs::metadata(&wrapper).expect("meta").ino(), inode);
    let left: Vec<_> = std::fs::read_dir(&layout.wrappers)
        .expect("list")
        .map(|entry| entry.expect("entry").file_name())
        .collect();
    assert_eq!(left, ["ansible"], "the new wrapper and every copy went");
    assert!(!generation.exists());
}

/// The retry rule (spec, Testing Strategy): the normal path only,
/// never after a cancel.
#[test]
fn only_the_normal_path_retries_and_never_after_a_cancel() {
    assert!(retries(Force::None, false));
    assert!(!retries(Force::None, true));
    for force in [Force::Venv, Force::Python] {
        assert!(!retries(force, false), "{force:?}");
        assert!(!retries(force, true), "{force:?}");
    }
}

/// The retry's cause: a nested step's own error, else the build's.
#[test]
fn a_builds_cause_is_its_steps_error() {
    let stopped = BuildError::Stopped {
        exit: Exit(1),
        cause: Some("error syncing requirements: exit 1".to_string()),
    };
    assert_eq!(stopped.cause(), "error syncing requirements: exit 1");
    let quiet = BuildError::Stopped {
        exit: Exit(1),
        cause: None,
    };
    assert_eq!(
        quiet.cause(),
        "a step stopped the Ansible virtual environment's build"
    );
    assert_eq!(
        BuildError::Missing("certbot").cause(),
        "required command certbot is missing from staged venv"
    );
}

#[test]
fn a_venv_without_bin_is_named() {
    let dir = tempfile::tempdir().expect("tempdir");
    let err = discover(dir.path()).expect_err("no bin");
    assert!(err.to_string().starts_with("read venv commands: "), "{err}");
}
