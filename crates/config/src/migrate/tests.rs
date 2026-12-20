use std::time::Duration;

use super::*;
use crate::http::{Http, Proxy};

/// A Saltbox root holding the pinned current schema and `motd`.
fn root(motd: &str) -> tempfile::TempDir {
    let root = tempfile::tempdir().expect("root");
    fs::create_dir(root.path().join("schema")).expect("schema dir");
    fs::copy(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/saltbox-schemas/motd.schema.yml"),
        root.path().join("schema/motd.schema.yml"),
    )
    .expect("schema");
    fs::write(root.path().join("motd.yml"), motd).expect("motd.yml");
    root
}

fn settings(root: &Path) -> Settings {
    Settings {
        root: root.to_path_buf(),
        sandbox_var: None,
        zoneinfo: Vec::new(),
        http: Http::new(&Proxy::Off, Duration::from_secs(1)).expect("client"),
        cloudflare_url: String::new(),
        dockerhub_url: String::new(),
        backoff: crate::cloudflare::backoff,
    }
}

/// A backups parent made meanwhile by someone else (the folder was
/// missing, then `mkdirat` found it) is opened with its mode kept, as
/// one found there is; one sb makes is 0755 whatever the umask; a
/// link or a file found there is refused.
#[test]
fn a_parent_made_meanwhile_keeps_its_mode() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().expect("dir");
    let theirs = dir.path().join("theirs");
    fs::create_dir(&theirs).expect("theirs");
    fs::set_permissions(&theirs, fs::Permissions::from_mode(0o700)).expect("0700");
    let parent = open_folder(dir.path()).expect("parent");
    made_parent(&parent, std::ffi::OsStr::new("theirs")).expect("opened");
    let mode = |path: &Path| fs::metadata(path).expect("stat").permissions().mode() & 0o7777;
    assert_eq!(mode(&theirs), 0o700);
    made_parent(&parent, std::ffi::OsStr::new("ours")).expect("made");
    assert_eq!(mode(&dir.path().join("ours")), 0o755);
    // A link to a folder, or a file, put there meanwhile isn't opened.
    std::os::unix::fs::symlink(&theirs, dir.path().join("link")).expect("link");
    made_parent(&parent, std::ffi::OsStr::new("link")).expect_err("a link");
    fs::write(dir.path().join("file"), "").expect("file");
    made_parent(&parent, std::ffi::OsStr::new("file")).expect_err("a file");
}

/// A current motd.yml's text and parse go to its check; a migrated
/// one's don't (its check reads the new text), nor do a file's that
/// the plan keeps in the older format.
#[test]
fn a_current_files_parse_goes_to_its_check() {
    let current = "plex:\n  enabled: true\n  instances:\n    - name: Plex\n      url: http://plex:32400\n      token: t\n";
    let root = root(current);
    let backups = root.path().join("backups");
    let mut parsed = None;
    assert_eq!(
        motd_stamped(&settings(root.path()), &backups, "s", &mut parsed),
        Ok(None)
    );
    let parsed = parsed.expect("handed on");
    assert_eq!(parsed.text, current);
    assert!(
        parsed
            .parse
            .is_ok_and(|parse| matches!(parse.loaded, Some(Ok(_))))
    );
    // Block mappings: saphyr's flow level stops at 255.
    let mut deep = String::new();
    for level in 0..=yaml::SHALLOW {
        deep.push_str(&" ".repeat(level));
        deep.push_str("k:\n");
    }
    let root = self::root(&deep);
    let mut parsed = None;
    assert_eq!(
        motd_stamped(&settings(root.path()), &backups, "s", &mut parsed),
        Ok(None)
    );
    let parsed = parsed.expect("handed on");
    assert!(parsed.parse.is_ok_and(|parse| parse.loaded.is_none()));
    for kept in [T1, "plex:\n  - name: Plex\n"] {
        let root = self::root(kept);
        let mut parsed = None;
        let _ = motd_stamped(
            &settings(root.path()),
            &root.path().join("backups"),
            "s",
            &mut parsed,
        );
        assert!(parsed.is_none(), "{kept:?}");
    }
}

fn plan_of(motd: &str) -> Plan {
    let root = root(motd);
    plan(&settings(root.path()), motd).0
}

/// A file as Saltbox's list-era template wrote it (lists with url and
/// credential, `[]` for an app not installed), with comments, a blank
/// line and the colours: each list moves under `instances`, all else
/// stays as written.
const T1: &str = "---\n# Saltbox MOTD\nlidarr:\n  []\nplex:\n  - name: Plex\n    url: http://plex:32400\n    token: plex-token-zz # the token\n\n# Radarr's instances\nradarr:\n  - name: Radarr\n    url: http://radarr:7878\n    apikey: radarr-key-zz\n  # a comment in the list\n  - name: Radarr 4K\n    url: http://radarr4k:7878\n    apikey: radarr4k-key-zz\n    timeout: 2\ncolors:\n  text:\n    label: '#FF79D0'\n";

#[test]
fn a_list_era_file_is_rewritten_keeping_its_comments() {
    let Plan::Migrate(new) = plan_of(T1) else {
        panic!("{:?}", plan_of(T1));
    };
    assert_eq!(
        new,
        "---\n# Saltbox MOTD\nlidarr:\n  []\nplex:\n  instances:\n    - name: Plex\n      url: http://plex:32400\n      token: plex-token-zz # the token\n\n# Radarr's instances\nradarr:\n  instances:\n    - name: Radarr\n      url: http://radarr:7878\n      apikey: radarr-key-zz\n    # a comment in the list\n    - name: Radarr 4K\n      url: http://radarr4k:7878\n      apikey: radarr4k-key-zz\n      timeout: 2\ncolors:\n  text:\n    label: '#FF79D0'\n"
    );
}

/// Lists at the key's column, in flow style, with CRLF line ends, and
/// the last section in the file.
#[test]
fn other_list_layouts_are_rewritten() {
    let compact = "sonarr:\n- name: Sonarr\n  url: http://sonarr:8989\n  apikey: k1\n";
    assert_eq!(
        plan_of(compact),
        Plan::Migrate(
            "sonarr:\n  instances:\n    - name: Sonarr\n      url: http://sonarr:8989\n      apikey: k1\n"
                .to_string()
        )
    );
    let flow = "emby: [{name: Emby, url: 'http://emby:8096', token: t1}] # one\nplex: []\n";
    assert_eq!(
        plan_of(flow),
        Plan::Migrate(
            "emby:\n  instances: [{name: Emby, url: 'http://emby:8096', token: t1}] # one\nplex: []\n"
                .to_string()
        )
    );
    let crlf = "plex:\r\n  - name: Plex\r\n    url: http://plex:32400\r\n    token: t\r\n";
    assert_eq!(
        plan_of(crlf),
        Plan::Migrate(
            "plex:\r\n  instances:\r\n    - name: Plex\r\n      url: http://plex:32400\r\n      token: t\r\n"
                .to_string()
        )
    );
    let deep = "nzbget:\n      - name: N\n        url: http://nzbget:6789\n        user: u\n        password: p\n";
    assert_eq!(
        plan_of(deep),
        Plan::Migrate(
            "nzbget:\n  instances:\n        - name: N\n          url: http://nzbget:6789\n          user: u\n          password: p\n"
                .to_string()
        )
    );
}

/// The current form, an empty list, no app section, and a file that
/// doesn't parse are left to the check as they are.
#[test]
fn a_current_file_is_left_alone() {
    for motd in [
        "plex:\n  instances:\n    - name: Plex\n      url: http://plex:32400\n      token: t\n",
        "plex: []\nradarr:\n  []\n",
        "colors:\n  text:\n    label: '#FF79D0'\n",
        "plex: [\n",
        "",
    ] {
        assert_eq!(plan_of(motd), Plan::Current, "{motd}");
    }
}

/// An old file that doesn't pass V4 (an item without its url, an
/// unknown key such as an older template's `rutorrent:`, V3's
/// `strip_prefixes`) is kept: nothing changes, and the check
/// reports it.
#[test]
fn an_old_file_that_fails_the_older_schema_is_kept() {
    for motd in [
        "plex:\n  - name: Plex\n    token: t\n",
        "plex:\n  - name: Plex\n    url: http://plex:32400\n    token: t\nrutorrent:\n  - name: R\n",
        "plex:\n  - name: Plex\n    url: http://plex:32400\n    token: t\nsystemd:\n  strip_prefixes: [saltbox_managed_]\n",
    ] {
        assert_eq!(
            plan_of(motd),
            Plan::Kept("it doesn't pass the older schema"),
            "{motd}"
        );
    }
}

/// A rewrite the current schema refuses, or one whose values differ,
/// or a key not at the start of its line, is kept.
#[test]
fn a_rewrite_that_fails_is_kept() {
    // The current schema without `instances` for plex refuses it.
    let root = root("");
    fs::write(
        root.path().join("schema/motd.schema.yml"),
        "plex:\n  type: object\n  properties:\n    enabled: {type: boolean}\n",
    )
    .expect("schema");
    let old = "plex:\n  - name: Plex\n    url: http://plex:32400\n    token: t\n";
    assert_eq!(
        plan(&settings(root.path()), old).0,
        Plan::Kept("the rewritten file doesn't pass the current schema")
    );
    fs::write(
        root.path().join("schema/motd.schema.yml"),
        "plex:\n  kind: x\n",
    )
    .expect("schema");
    assert_eq!(
        plan(&settings(root.path()), old).0,
        Plan::Kept("the current schema doesn't load")
    );
    // A document indented as a whole: its keys aren't at column 1.
    assert_eq!(
        plan_of("  plex:\n    - name: Plex\n      url: http://plex:32400\n      token: t\n"),
        Plan::Kept("its lists can't be rewritten in place")
    );
    // A literal block in an item moves with it, its value kept.
    let block = "plex:\n  - name: |\n      Plex\n    url: http://plex:32400\n    token: t\n";
    assert!(
        matches!(plan_of(block), Plan::Migrate(_)),
        "{:?}",
        plan_of(block)
    );
}

/// The quick format check decides as the full one did (the
/// performance pass, 2026-11-18): every text the tests here use, the
/// fixture set's motd.yml, and texts the tree build or the parser treat
/// apart (a key that is a mapping, a bad tag, one under a secret key,
/// an alias, a duplicate key, nesting past the reader's shallow stack,
/// a second document) give the same plan both ways, and the quick
/// check passes exactly the files the full one takes past current.
#[test]
fn the_quick_check_decides_as_the_full_one() {
    let valid = fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/valid/motd.yml"),
    )
    .expect("the valid fixture");
    let deep = (0..300).fold(
        String::from("plex:\n  - name: P\n    url: http://p\n    token: t\n    x:\n"),
        |text, i| format!("{text}{}k:\n", "  ".repeat(i + 3)),
    );
    assert!(
        parse::prepare(MOTD.path, &deep).expect("prepares").depth() > yaml::SHALLOW,
        "the deep text is read on the reader's own thread"
    );
    let texts = [
        T1,
        valid.as_str(),
        deep.as_str(),
        "sonarr:\n- name: Sonarr\n  url: http://sonarr:8989\n  apikey: k1\n",
        "emby: [{name: Emby, url: 'http://emby:8096', token: t1}] # one\nplex: []\n",
        "plex:\r\n  - name: Plex\r\n    url: http://plex:32400\r\n    token: t\r\n",
        "nzbget:\n      - name: N\n        url: http://nzbget:6789\n        user: u\n        password: p\n",
        "plex:\n  instances:\n    - name: Plex\n      url: http://plex:32400\n      token: t\n",
        "plex: []\nradarr:\n  []\n",
        "colors:\n  text:\n    label: '#FF79D0'\n",
        "plex: [\n",
        "",
        "plex:\n  - name: Plex\n    token: t\n",
        "plex:\n  - name: Plex\n    url: http://plex:32400\n    token: t\nrutorrent:\n  - name: R\n",
        "  plex:\n    - name: Plex\n      url: http://plex:32400\n      token: t\n",
        "plex:\n  - name: |\n      Plex\n    url: http://plex:32400\n    token: t\n",
        "? {a: 1}\n: x\nplex:\n  - name: P\n    url: http://p\n    token: t\n",
        "plex:\n  - name: !!int nope\n    url: http://p\n    token: t\n",
        "plex:\n  - name: P\n    url: http://p\n    token: !!int nope\n",
        "base: &b\n  - name: P\n    url: http://p\n    token: t\nplex: *b\n",
        "plex:\n  - name: P\nplex:\n  - name: Q\n",
        "plex:\n  - name: P\n    url: http://p\n    token: t\n---\nplex: []\n",
        "sonarr: 3\nradarr: {a: 1}\n",
    ];
    let root = root("");
    let settings = settings(root.path());
    for text in texts {
        assert_eq!(
            plan(&settings, text).0,
            plan_checked(&settings, text),
            "{text:?}"
        );
        assert_eq!(
            lists_apps(text).0,
            plan_checked(&settings, text) != Plan::Current,
            "{text:?}"
        );
    }
}

#[test]
fn values_are_compared_whole() {
    let tree = |text: &str| {
        let root = parse::parse("motd.yml", text).expect("parses");
        tree::build("motd.yml", &root, &|_| true).expect("builds")
    };
    let old = tree("plex:\n  - name: a\n");
    let new = tree("plex:\n  instances:\n    - name: a\n");
    assert!(same_values(&old, &new, &["plex"]));
    for other in [
        "plex:\n  instances:\n    - name: b\n",
        "plex:\n  instances:\n    - name: a\n  enabled: true\n",
        "plex:\n  other:\n    - name: a\n",
        "plex:\n  instances:\n    - name: a\n      url: x\n",
        "plex:\n  instances:\n    - name: a\n    - name: b\n",
        "plex:\n  instances: x\n",
        "emby:\n  instances:\n    - name: a\n",
        "plex:\n  instances:\n    - name: a\nemby: []\n",
        "plex:\n  instances:\n    - other: a\n",
        "plex:\n  instances:\n    - [a]\n",
    ] {
        assert!(!same_values(&old, &tree(other), &["plex"]), "{other}");
    }
    // A root that isn't a mapping (built by hand: no file parses so).
    let list = Node {
        line: 1,
        column: 1,
        data: Data::Sequence(Vec::new()),
        source: None,
    };
    assert!(!same_values(&list, &new, &["plex"]));
    assert!(!same_values(&old, &list, &["plex"]));
}

/// A test build never defaults to a backups folder, and never
/// migrates a file under /srv (the host's checkout).
#[test]
fn a_test_build_has_no_default_folder_and_skips_srv() {
    assert_eq!(default_backups(), PathBuf::new());
    assert_eq!(BACKUPS, "/opt/saltbox/backups");
    let root = root(T1);
    let err = motd_stamped(&settings(root.path()), &default_backups(), "s", &mut None)
        .expect_err("no folder");
    assert!(err.ends_with("no parent folder"), "{err}");
    assert_eq!(
        fs::read_to_string(root.path().join("motd.yml")).expect("read"),
        T1
    );
    let mut host = settings(root.path());
    host.root = PathBuf::from("/srv/git/saltbox");
    assert_eq!(
        motd_stamped(&host, &root.path().join("backups"), "s", &mut None),
        Ok(None)
    );
}

#[test]
fn the_file_is_motd_yml() {
    assert_eq!(MOTD.path, "motd.yml");
    assert_eq!(MOTD.schema, Some("motd.schema.yml"));
    assert!(schema::parse("motd-d7eb9712.schema.yml", OLD_SCHEMA).is_ok());
}

/// A half-migrated file (one section already in the current form) is
/// finished: V4 doesn't check a mapping where it wants a list, and the
/// rewrite passes the current schema.
#[test]
fn a_half_migrated_file_is_finished() {
    let mixed = "plex:\n  instances:\n    - name: Plex\n      url: http://plex:32400\n      token: t\nsonarr:\n  - name: Sonarr\n    url: http://sonarr:8989\n    apikey: k\n";
    assert_eq!(
        plan_of(mixed),
        Plan::Migrate(
            "plex:\n  instances:\n    - name: Plex\n      url: http://plex:32400\n      token: t\nsonarr:\n  instances:\n    - name: Sonarr\n      url: http://sonarr:8989\n      apikey: k\n"
                .to_string()
        )
    );
}

/// Whether we run as root: a file we make is ours.
fn as_root(path: &Path) -> bool {
    use std::os::unix::fs::MetadataExt as _;
    fs::metadata(path).expect("meta").uid() == 0
}

/// The whole migration: the backup is the original, with its owner
/// and mode (0640: neither tempfile's 0600 nor a umask's 0644), in a
/// folder made 0755 with the file's owner, its missing parents root's;
/// the new file is written atomically (a new inode, no temporary
/// left) with the original's owner and mode.
#[test]
fn the_file_is_backed_up_then_replaced() {
    use std::os::unix::fs::MetadataExt as _;
    let root = root(T1);
    let path = root.path().join("motd.yml");
    fs::set_permissions(&path, fs::Permissions::from_mode(0o640)).expect("chmod");
    let me = {
        let meta = fs::metadata(&path).expect("meta");
        (meta.uid(), meta.gid())
    };
    // As root, a Saltbox user's file; otherwise the test's own.
    let owner = if as_root(&path) {
        std::os::unix::fs::chown(&path, Some(4321), Some(4322)).expect("chown");
        (4321, 4322)
    } else {
        me
    };
    let inode = fs::metadata(&path).expect("meta").ino();
    let backups = root.path().join("opt/saltbox/backups");
    let migrated = motd_stamped(
        &settings(root.path()),
        &backups,
        "20261115T120000Z",
        &mut None,
    )
    .expect("migrated")
    .expect("a backup");
    assert_eq!(
        migrated,
        Migrated {
            backup: backups.join("motd.yml.20261115T120000Z"),
            unsynced: None,
        }
    );
    let backup = migrated.backup;
    assert_eq!(fs::read_to_string(&backup).expect("backup"), T1);
    let saltbox = root.path().join("opt/saltbox");
    for (made, mode, by) in [
        (backup.as_path(), 0o640, owner),
        (backups.as_path(), 0o755, owner),
        (saltbox.as_path(), 0o755, me),
        (root.path().join("opt").as_path(), 0o755, me),
    ] {
        let meta = fs::symlink_metadata(made).expect("meta");
        assert_eq!(meta.mode() & 0o7777, mode, "{}", made.display());
        assert_eq!((meta.uid(), meta.gid()), by, "{}", made.display());
    }
    let meta = fs::metadata(&path).expect("meta");
    assert_ne!(meta.ino(), inode, "written through a new file");
    assert_eq!(meta.mode() & 0o7777, 0o640);
    assert_eq!((meta.uid(), meta.gid()), owner);
    let new = fs::read_to_string(&path).expect("new");
    assert!(
        new.contains("plex:\n  instances:\n    - name: Plex\n"),
        "{new}"
    );
    let mut left: Vec<String> = fs::read_dir(root.path())
        .expect("list")
        .map(|entry| {
            entry
                .expect("entry")
                .file_name()
                .to_string_lossy()
                .into_owned()
        })
        .collect();
    left.sort();
    assert_eq!(left, ["motd.yml", "opt", "schema"]);
    // Now current: a second run changes nothing.
    assert_eq!(motd(&settings(root.path()), &backups, &mut None), Ok(None));
    assert_eq!(fs::read_dir(&backups).expect("list").count(), 1);
}

/// A folder sync that fails after the rename is reported as that:
/// the file is migrated and backed up, not "not migrated".
#[test]
fn a_failed_folder_sync_after_the_rename_still_reports_the_migration() {
    let root = root(T1);
    let backups = root.path().join("backups");
    let migrated = motd_synced(&settings(root.path()), &backups, "s", &mut None, |_| {
        Err(std::io::Error::from_raw_os_error(Errno::IO.raw_os_error()))
    })
    .expect("migrated")
    .expect("a backup");
    assert_eq!(migrated.backup, backups.join("motd.yml.s"));
    assert_eq!(fs::read_to_string(&migrated.backup).expect("backup"), T1);
    let unsynced = migrated.unsynced.expect("the sync's error");
    assert!(
        unsynced.starts_with(&format!("{}: ", root.path().display())),
        "{unsynced}"
    );
    assert!(unsynced.contains("os error 5"), "{unsynced}");
    let new = fs::read_to_string(root.path().join("motd.yml")).expect("new");
    assert!(
        new.contains("plex:\n  instances:\n    - name: Plex\n"),
        "{new}"
    );
}

/// A set-id or sticky bit isn't carried to the backup or the file.
#[test]
fn only_the_permission_bits_are_carried() {
    use std::os::unix::fs::MetadataExt as _;
    let root = root(T1);
    let path = root.path().join("motd.yml");
    fs::set_permissions(&path, fs::Permissions::from_mode(0o4640)).expect("chmod");
    let backups = root.path().join("backups");
    let backup = motd_stamped(&settings(root.path()), &backups, "s", &mut None)
        .expect("migrated")
        .expect("a backup")
        .backup;
    for made in [&backup, &path] {
        let meta = fs::metadata(made).expect("meta");
        assert_eq!(meta.mode() & 0o7777, 0o640, "{}", made.display());
    }
}

/// No file, a link where the file belongs, a file the plan keeps: no
/// change and no backup. A backups path that is a file or a link, or a
/// folder others may write, or a backup already there, fails with the
/// original unchanged.
#[test]
fn nothing_is_written_unless_it_all_succeeds() {
    let root = root(T1);
    let path = root.path().join("motd.yml");
    let backups = root.path().join("backups");
    let settings = settings(root.path());
    fs::remove_file(&path).expect("remove");
    assert_eq!(motd(&settings, &backups, &mut None), Ok(None));
    // An old-format file of the test's own, told apart from motd.yml.
    let elsewhere = root.path().join("elsewhere.yml");
    let other = format!("{T1}# elsewhere\n");
    fs::write(&elsewhere, &other).expect("write");
    std::os::unix::fs::symlink(&elsewhere, &path).expect("link");
    assert_eq!(motd(&settings, &backups, &mut None), Ok(None));
    fs::remove_file(&path).expect("remove");
    fs::write(&path, "plex:\n  - name: Plex\n").expect("write");
    assert_eq!(motd(&settings, &backups, &mut None), Ok(None));
    fs::write(&path, vec![b'#'; MAX_FILE_BYTES + 1]).expect("write");
    assert_eq!(motd(&settings, &backups, &mut None), Ok(None));
    fs::write(&path, b"plex: \xff\n").expect("write");
    assert_eq!(motd(&settings, &backups, &mut None), Ok(None));
    assert!(!backups.exists());
    fs::write(&path, T1).expect("write");
    fs::write(&backups, "").expect("a file in the way");
    let err = motd(&settings, &backups, &mut None).expect_err("not a folder");
    assert!(
        err.ends_with("backups: a link or not a folder, or a link on its path; not followed"),
        "{err}"
    );
    fs::remove_file(&backups).expect("remove");
    let target = root.path().join("target");
    fs::create_dir(&target).expect("dir");
    std::os::unix::fs::symlink(&target, &backups).expect("link");
    let err = motd(&settings, &backups, &mut None).expect_err("a link");
    assert!(
        err.ends_with("backups: a link or not a folder, or a link on its path; not followed"),
        "{err}"
    );
    assert_eq!(fs::read_dir(&target).expect("list").count(), 0);
    fs::remove_file(&backups).expect("remove");
    fs::create_dir(&backups).expect("dir");
    fs::set_permissions(&backups, fs::Permissions::from_mode(0o777)).expect("chmod");
    let err = motd(&settings, &backups, &mut None).expect_err("writable by others");
    assert!(err.contains("writable by others; not used"), "{err}");
    fs::set_permissions(&backups, fs::Permissions::from_mode(0o755)).expect("chmod");
    if as_root(&path) {
        std::os::unix::fs::chown(&backups, Some(4321), None).expect("chown");
        let err = motd(&settings, &backups, &mut None).expect_err("someone else's");
        assert!(
            err.contains("not owned by root or motd.yml's owner"),
            "{err}"
        );
        std::os::unix::fs::chown(&backups, Some(0), None).expect("chown");
    }
    assert_eq!(fs::read_to_string(&path).expect("read"), T1);
    // The backup's name already taken, by a link to a file in the
    // test's folder: refused, the link's target untouched.
    std::os::unix::fs::symlink(&elsewhere, backups.join("motd.yml.taken")).expect("link");
    let err = motd_stamped(&settings, &backups, "taken", &mut None).expect_err("taken");
    assert!(err.contains("File exists"), "{err}");
    assert_eq!(fs::read_to_string(&path).expect("read"), T1);
    assert_eq!(fs::read_to_string(&elsewhere).expect("read"), other);
}

/// An old-format file whose rewrite would be over the reader's 1 MiB
/// is refused before its backup or any write, naming the file and the
/// limit; one whose rewrite is exactly the limit is migrated, and its
/// check can read it.
#[test]
fn a_rewrite_over_the_readers_limit_writes_nothing() {
    let head = "plex:\n  - name: Plex\n    url: http://plex:32400\n    token: plex-token-zz\n#";
    // The rewrite's growth, measured on the short file: the padding is
    // a comment the rewrite keeps as it is.
    let Plan::Migrate(short) = plan_of(head) else {
        panic!("{head:?} migrates");
    };
    let growth = short.len() - head.len();
    let padded = |size: usize| format!("{head}{}", "x".repeat(size - head.len()));
    let over = padded(MAX_FILE_BYTES - growth + 1);
    let root = root(&over);
    let path = root.path().join("motd.yml");
    let backups = root.path().join("backups");
    let err = motd_stamped(&settings(root.path()), &backups, "s", &mut None).expect_err("too big");
    assert_eq!(
        err,
        format!(
            "{}: the migrated file would be bigger than 1048576 bytes, the most sb reads",
            path.display()
        )
    );
    assert_eq!(fs::read_to_string(&path).expect("read"), over);
    assert!(!backups.exists(), "no backup");
    let left: Vec<_> = fs::read_dir(root.path())
        .expect("list")
        .map(|entry| entry.expect("entry").file_name())
        .collect();
    assert_eq!(left.len(), 2, "no temporary file: {left:?}");
    // Exactly at the limit: migrated, and readable by the check.
    let at = padded(MAX_FILE_BYTES - growth);
    fs::write(&path, &at).expect("write");
    let migrated = motd_stamped(&settings(root.path()), &backups, "s", &mut None)
        .expect("migrated")
        .expect("written");
    assert!(migrated.backup.exists());
    assert_eq!(
        fs::metadata(&path).expect("meta").len(),
        MAX_FILE_BYTES as u64
    );
    sb_cli_core::config::read_small(&path)
        .expect("the reader takes it")
        .expect("there");
}

/// The Saltbox root's handle, as `motd` opens it.
fn handle(root: &Path) -> OwnedFd {
    let dir = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC;
    rustix::fs::open(root, dir, Mode::empty()).expect("root")
}

/// A file changed after it was read is not replaced, and the
/// temporary file goes.
#[test]
fn a_file_changed_meanwhile_is_not_replaced() {
    let root = root(T1);
    let path = root.path().join("motd.yml");
    let dir = handle(root.path());
    let original = Original::read(&dir).expect("read");
    assert!(original.unchanged(&dir));
    fs::write(&path, format!("{T1}# edited\n")).expect("edit");
    assert!(!original.unchanged(&dir));
    let err = write(&dir, "x: 1\n", &original, "s").expect_err("changed");
    assert_eq!(
        err.to_string(),
        "changed while it was checked; not migrated"
    );
    assert!(
        fs::read_to_string(&path)
            .expect("read")
            .ends_with("# edited\n")
    );
    let mut left: Vec<String> = fs::read_dir(root.path())
        .expect("list")
        .map(|entry| {
            entry
                .expect("entry")
                .file_name()
                .to_string_lossy()
                .into_owned()
        })
        .collect();
    left.sort();
    assert_eq!(left, ["motd.yml", "schema"]);
}

/// A link planted at any path the migration touches is refused, and
/// nothing is written through it: the Saltbox root, motd.yml, the
/// temporary file's name, the backups folder and the backup's name.
/// Every link points at a path in the test's own folder that doesn't
/// exist, which must still not exist after: these tests run as root,
/// under cargo-mutants too, whose mutants of the open flags would
/// otherwise write through a link onto the host.
#[test]
fn no_planted_link_is_written_through() {
    let place = tempfile::tempdir().expect("place");
    let outside = place.path().join("outside");
    let link = |at: &Path, name: &str| {
        let target = outside.join(name);
        std::os::unix::fs::symlink(&target, at).expect("link");
        target
    };
    let mut targets = Vec::new();
    // The temporary file's name.
    let saltbox = root(T1);
    let dir = handle(saltbox.path());
    let original = Original::read(&dir).expect("read");
    let temporary = format!(".motd.yml.{}.t.sb-tmp", std::process::id());
    targets.push(link(&saltbox.path().join(&temporary), "temporary"));
    let err = write(&dir, "x: 1\n", &original, "t").expect_err("refused");
    assert_eq!(err.kind(), std::io::ErrorKind::AlreadyExists, "{err}");
    assert_eq!(
        fs::read_to_string(saltbox.path().join("motd.yml")).expect("read"),
        T1
    );
    // The backup's name.
    let backups = saltbox.path().join("backups");
    fs::create_dir(&backups).expect("dir");
    targets.push(link(&backups.join("motd.yml.b"), "backup"));
    let err =
        motd_stamped(&settings(saltbox.path()), &backups, "b", &mut None).expect_err("refused");
    assert!(err.contains("File exists"), "{err}");
    // The backups folder.
    let elsewhere = saltbox.path().join("elsewhere");
    targets.push(link(&elsewhere, "folder"));
    let err =
        motd_stamped(&settings(saltbox.path()), &elsewhere, "c", &mut None).expect_err("refused");
    assert!(
        err.ends_with("a link or not a folder, or a link on its path; not followed"),
        "{err}"
    );
    assert_eq!(
        fs::read_to_string(saltbox.path().join("motd.yml")).expect("read"),
        T1
    );
    // motd.yml itself.
    let other = root(T1);
    fs::remove_file(other.path().join("motd.yml")).expect("remove");
    targets.push(link(&other.path().join("motd.yml"), "motd.yml"));
    assert_eq!(
        motd_stamped(&settings(other.path()), &backups, "d", &mut None),
        Ok(None)
    );
    // The Saltbox root.
    let linked = place.path().join("saltbox");
    targets.push(link(&linked, "saltbox"));
    let mut through_link = settings(saltbox.path());
    through_link.root.clone_from(&linked);
    assert_eq!(
        motd_stamped(&through_link, &backups, "e", &mut None),
        Ok(None)
    );
    // A link above the backups folder, and above the Saltbox root, to
    // a real folder of the test's own: refused, nothing made there.
    let real = place.path().join("real");
    fs::create_dir(&real).expect("dir");
    let up = place.path().join("up");
    std::os::unix::fs::symlink(&real, &up).expect("link");
    let err = motd_stamped(
        &settings(saltbox.path()),
        &up.join("backups"),
        "f",
        &mut None,
    )
    .expect_err("refused");
    assert!(err.contains("a link on its path; not followed"), "{err}");
    let copy = real.join("saltbox");
    fs::create_dir(&copy).expect("dir");
    fs::write(copy.join("motd.yml"), T1).expect("write");
    let mut above = settings(saltbox.path());
    above.root = up.join("saltbox");
    assert_eq!(motd_stamped(&above, &backups, "g", &mut None), Ok(None));
    let mut made: Vec<String> = fs::read_dir(&real)
        .expect("list")
        .map(|entry| {
            entry
                .expect("entry")
                .file_name()
                .to_string_lossy()
                .into_owned()
        })
        .collect();
    made.sort();
    assert_eq!(made, ["saltbox"]);
    assert_eq!(fs::read_to_string(copy.join("motd.yml")).expect("read"), T1);
    for target in &targets {
        assert!(
            fs::symlink_metadata(target).is_err(),
            "{}",
            target.display()
        );
    }
    assert!(fs::symlink_metadata(&outside).is_err());
}

/// A Saltbox root that is a link, or a motd.yml with a second name,
/// is left alone: nothing is written through them.
#[test]
fn a_linked_root_or_a_hard_linked_file_is_left_alone() {
    let target = root(T1);
    let place = tempfile::tempdir().expect("place");
    let linked = place.path().join("saltbox");
    std::os::unix::fs::symlink(target.path(), &linked).expect("link");
    let backups = place.path().join("backups");
    let mut through_link = settings(target.path());
    through_link.root.clone_from(&linked);
    assert_eq!(motd(&through_link, &backups, &mut None), Ok(None));
    assert_eq!(
        fs::read_to_string(target.path().join("motd.yml")).expect("read"),
        T1
    );
    assert!(!backups.exists());
    let root = root(T1);
    fs::hard_link(root.path().join("motd.yml"), root.path().join("other.yml")).expect("link");
    assert_eq!(motd(&settings(root.path()), &backups, &mut None), Ok(None));
    assert_eq!(
        fs::read_to_string(root.path().join("motd.yml")).expect("read"),
        T1
    );
}
