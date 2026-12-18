use super::*;

/// `read` run on a thread of its own, so a read that blocks fails the
/// test instead of hanging it.
fn read_within_seconds(generation: &Path) -> Result<Option<Manifest>, ManifestError> {
    let (sent, received) = std::sync::mpsc::channel();
    let generation = generation.to_path_buf();
    let _reader = std::thread::spawn(move || {
        let _ = sent.send(read(&generation));
    });
    received
        .recv_timeout(std::time::Duration::from_secs(20))
        .expect("the read ended without blocking")
}

/// A manifest that is a link (here to a device) is refused, never
/// opened; one that is a FIFO is refused at once, never read; one
/// over 1 MiB isn't read whole.
#[test]
fn a_manifest_that_isnt_a_small_regular_file_is_refused() {
    let dir = tempfile::tempdir().expect("tempdir");
    let cases = [
        ("link", "is reached through a symbolic link"),
        ("fifo", "isn't a regular file"),
        ("big", "is bigger than 1048576 bytes"),
    ];
    for (case, said) in cases {
        let generation = dir.path().join(case);
        std::fs::create_dir(&generation).expect("generation");
        let path = generation.join(FILE);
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
        let err = read_within_seconds(&generation).expect_err(case);
        assert!(
            matches!(&err, ManifestError::Read { path: read, .. } if *read == path),
            "{case}: {err:?}"
        );
        assert!(err.to_string().contains(said), "{case}: {err}");
    }
}

/// sb-go's `TestManifestRoundTrip` values, as its `json.MarshalIndent`
/// writes them (two-space indent, a final newline).
const SB_GO: &str = r#"{
  "schema_version": 1,
  "generation_id": "20260807T120000.000000000-0123456789ab",
  "python_version": "3.12.13",
  "python_path": "/srv/python/releases/python-3-12-13/bin/python3.12",
  "python_install": "/srv/python/releases/python-3-12-13",
  "uv_version": "0.12.3",
  "lock_sha256": "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
  "saltbox_commit": "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb",
  "created_at": "2026-08-07T12:00:00Z",
  "exported_commands": [
    "ansible",
    "ansible-playbook",
    "apprise",
    "certbot"
  ]
}
"#;

fn sb_go() -> Manifest {
    Manifest {
        schema_version: 1,
        generation_id: "20260807T120000.000000000-0123456789ab".into(),
        python_version: "3.12.13".into(),
        python_path: "/srv/python/releases/python-3-12-13/bin/python3.12".into(),
        python_install: "/srv/python/releases/python-3-12-13".into(),
        uv_version: "0.12.3".into(),
        lock_sha256: "a".repeat(64),
        saltbox_commit: "b".repeat(40),
        created_at: "2026-08-07T12:00:00Z".into(),
        exported_commands: ["ansible", "ansible-playbook", "apprise", "certbot"]
            .map(String::from)
            .to_vec(),
        requirements_unhashed: false,
    }
}

fn written(text: &str) -> tempfile::TempDir {
    let dir = tempfile::tempdir().expect("tempdir");
    std::fs::write(dir.path().join(FILE), text).expect("write");
    dir
}

#[test]
fn sb_gos_manifest_is_read() {
    let dir = written(SB_GO);
    assert_eq!(read(dir.path()).expect("read"), Some(sb_go()));
}

/// `serde_json`'s pretty printer and Go's `MarshalIndent` agree on
/// these values: the same fields, order and indent. (Go also escapes
/// `<`, `>`, `&`, U+2028 and U+2029, which no value here holds.)
#[test]
fn the_fields_serialize_in_sb_gos_order() {
    let mut text = serde_json::to_string_pretty(&sb_go()).expect("json");
    text.push('\n');
    assert_eq!(text, SB_GO);
}

/// Go's `omitempty`: an empty Python install is left out, and a
/// manifest without it is read as empty.
#[test]
fn an_empty_python_install_is_left_out() {
    let manifest = Manifest {
        python_install: String::new(),
        ..sb_go()
    };
    let text = serde_json::to_string_pretty(&manifest).expect("json");
    assert!(!text.contains("python_install"), "{text}");
    let dir = written(&text);
    assert_eq!(read(dir.path()).expect("read"), Some(manifest));
}

/// sb-go 69b968b's `requirements_unhashed,omitempty`: an unhashed
/// install is recorded after the other fields, and a manifest without
/// the field (every one written before it, sb-go's and sb's) was a
/// hashed install.
#[test]
fn an_unhashed_install_is_recorded_last_and_its_absence_is_hashed() {
    let unhashed = Manifest {
        requirements_unhashed: true,
        ..sb_go()
    };
    let mut text = serde_json::to_string_pretty(&unhashed).expect("json");
    text.push('\n');
    let want = SB_GO.replace("  ]\n}\n", "  ],\n  \"requirements_unhashed\": true\n}\n");
    assert_eq!(text, want);
    let dir = written(&text);
    assert_eq!(read(dir.path()).expect("read"), Some(unhashed));
    let dir = written(SB_GO);
    let read = read(dir.path()).expect("read").expect("complete");
    assert!(!read.requirements_unhashed);
}

/// A missing field makes the generation unhealthy, not an error.
#[test]
fn a_missing_field_reads_as_incomplete() {
    for field in [
        "schema_version",
        "python_version",
        "lock_sha256",
        "exported_commands",
    ] {
        let mut value: serde_json::Value = serde_json::from_str(SB_GO).expect("json");
        value.as_object_mut().expect("object").remove(field);
        let dir = written(&value.to_string());
        assert_eq!(read(dir.path()).expect(field), None, "{field}");
    }
}

/// `write` gives sb-go's bytes, 0644, and leaves no temporary file.
#[test]
fn the_written_manifest_is_sb_gos_bytes() {
    use std::os::unix::fs::PermissionsExt as _;
    let dir = tempfile::tempdir().expect("tempdir");
    write(dir.path(), &sb_go()).expect("written");
    let path = dir.path().join(FILE);
    assert_eq!(std::fs::read_to_string(&path).expect("read"), SB_GO);
    let mode = std::fs::metadata(&path).expect("meta").permissions().mode();
    assert_eq!(mode & 0o7777, 0o644);
    let names: Vec<_> = std::fs::read_dir(dir.path())
        .expect("list")
        .map(|entry| entry.expect("entry").file_name())
        .collect();
    assert_eq!(names, [FILE]);
}

/// A manifest that can't take its place (a directory there) fails
/// its activation, and the temporary file goes.
#[test]
fn a_manifest_that_cant_replace_its_place_leaves_no_temporary() {
    let dir = tempfile::tempdir().expect("tempdir");
    std::fs::create_dir_all(dir.path().join(FILE).join("taken")).expect("in the way");
    let err = write(dir.path(), &sb_go()).expect_err("not activated");
    assert!(matches!(err, WriteError::Activate(_)), "{err:?}");
    assert!(
        err.to_string()
            .starts_with("activate generation manifest: "),
        "{err}"
    );
    let names: Vec<_> = std::fs::read_dir(dir.path())
        .expect("list")
        .map(|entry| entry.expect("entry").file_name())
        .collect();
    assert_eq!(names, [FILE]);
}

#[test]
fn a_manifest_in_a_missing_generation_is_named() {
    let err = write(Path::new("/nonexistent/generation"), &sb_go()).expect_err("missing");
    assert!(
        err.to_string().starts_with("create generation manifest: "),
        "{err}"
    );
}

#[test]
fn unknown_fields_are_ignored() {
    let text = SB_GO.replacen('{', "{\n  \"later\": true,", 1);
    let dir = written(&text);
    assert_eq!(read(dir.path()).expect("read"), Some(sb_go()));
}

#[test]
fn a_bad_manifest_is_named() {
    let dir = written("{ not json");
    let err = read(dir.path()).expect_err("bad json");
    let path = dir.path().join(FILE);
    assert!(
        err.to_string()
            .starts_with(&format!("parse generation manifest {}: ", path.display())),
        "{err}"
    );
    std::fs::remove_file(&path).expect("rm");
    let err = read(dir.path()).expect_err("missing");
    assert!(
        err.to_string()
            .starts_with(&format!("read generation manifest {}: ", path.display())),
        "{err}"
    );
}

/// `write_in` writes `manifest.json` into the pinned directory descriptor
/// even after its original path is moved away and replaced by a symlink.
#[test]
fn write_in_pins_the_manifest_to_the_held_descriptor() {
    let dir = tempfile::tempdir().expect("tempdir");
    let made = dir.path().join("gen");
    let moved = dir.path().join("moved");
    let elsewhere = dir.path().join("elsewhere");
    std::fs::create_dir(&made).expect("gen");
    std::fs::create_dir(&elsewhere).expect("elsewhere");
    let fd = rustix::fs::open(
        &made,
        rustix::fs::OFlags::RDONLY
            .union(rustix::fs::OFlags::DIRECTORY)
            .union(rustix::fs::OFlags::NOFOLLOW)
            .union(rustix::fs::OFlags::CLOEXEC),
        rustix::fs::Mode::empty(),
    )
    .expect("open");
    std::fs::rename(&made, &moved).expect("move");
    std::os::unix::fs::symlink(&elsewhere, &made).expect("link");
    write_in(&fd, &sb_go()).expect("write_in");
    assert!(moved.join(FILE).is_file());
    assert!(!elsewhere.join(FILE).exists());
}
