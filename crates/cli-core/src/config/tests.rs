use super::*;

/// The Saltbox root: `SB_SALTBOX_DIR` when set and not empty, else
/// `/srv/git/saltbox`; the inventory lives under it.
#[test]
fn the_saltbox_root_follows_sb_saltbox_dir() {
    assert_eq!(saltbox_dir(None), Path::new("/srv/git/saltbox"));
    assert_eq!(saltbox_dir(Some("".into())), Path::new("/srv/git/saltbox"));
    assert_eq!(saltbox_dir(Some("/tmp/sbx".into())), Path::new("/tmp/sbx"));
    assert_eq!(
        inventory_path(Path::new("/tmp/sbx")),
        Path::new("/tmp/sbx/inventories/host_vars/localhost.yml")
    );
}

/// The Sandbox checkout: `SB_SANDBOX_DIR` when set and not empty, else
/// `<appdata>/sandbox`.
#[test]
fn the_sandbox_checkout_follows_sb_sandbox_dir() {
    let appdata = Path::new("/data/appdata");
    assert_eq!(
        sandbox_dir(None, appdata),
        Path::new("/data/appdata/sandbox")
    );
    assert_eq!(
        sandbox_dir(Some("".into()), appdata),
        Path::new("/data/appdata/sandbox")
    );
    assert_eq!(
        sandbox_dir(Some("/work/sandbox".into()), appdata),
        Path::new("/work/sandbox")
    );
    assert_eq!(
        sandbox_dir_or(Some("/work/sandbox".into()), || {
            panic!("appdata_path must not be called when SB_SANDBOX_DIR is set")
        }),
        Path::new("/work/sandbox")
    );
    assert_eq!(
        sandbox_dir_or(None, || appdata.to_path_buf()),
        Path::new("/data/appdata/sandbox")
    );
    assert_eq!(
        sandbox_dir_or(Some("".into()), || appdata.to_path_buf()),
        Path::new("/data/appdata/sandbox")
    );
}

/// `read`'s result, or a failure (not a hung test) when it blocks: a
/// FIFO opened without `NONBLOCK` never returns.
fn within_seconds<T: Send + 'static>(read: impl FnOnce() -> T + Send + 'static) -> T {
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || tx.send(read()));
    rx.recv_timeout(std::time::Duration::from_secs(5))
        .expect("the read blocked")
}

fn file(dir: &Path, name: &str, text: &str) -> PathBuf {
    let path = dir.join(name);
    std::fs::write(&path, text).expect("write");
    path
}

/// sb-go's `loadServerAppdataPath`: the inventory's absolute
/// `server_appdata_path`, cleaned; anything else means `/opt`.
#[test]
fn the_appdata_path_follows_sb_go() {
    let dir = tempfile::tempdir().expect("temp dir");
    let case = |text: &str| appdata_path(&file(dir.path(), "localhost.yml", text));
    assert_eq!(
        case("server_appdata_path: /data/appdata\n"),
        PathBuf::from("/data/appdata")
    );
    assert_eq!(
        case("server_appdata_path: /data//appdata/./\n"),
        PathBuf::from("/data/appdata")
    );
    assert_eq!(
        case("server_appdata_path: relative/path\n"),
        PathBuf::from("/opt")
    );
    assert_eq!(case("server_appdata_path: \"\"\n"), PathBuf::from("/opt"));
    assert_eq!(case("other: 1\n"), PathBuf::from("/opt"));
    assert_eq!(
        case("server_appdata_path: [not, a, string\n"),
        PathBuf::from("/opt")
    );
    assert_eq!(
        appdata_path(&dir.path().join("missing.yml")),
        PathBuf::from("/opt")
    );
}

/// The key spelled with escapes, which only a double-quoted scalar
/// has, still counts: a text without the key's name is skipped only
/// when it has no backslash either.
#[test]
fn a_key_spelled_with_escapes_is_still_read() {
    let dir = tempfile::tempdir().expect("temp dir");
    let case = |text: &str| appdata_path(&file(dir.path(), "localhost.yml", text));
    for text in [
        "\"server_appdata_\\x70ath\": /srv\n",
        "\"server_\\u0061ppdata_path\": /srv\n",
        // An explicit key may span lines; the escaped line break
        // joins them.
        "? \"server_appdata_\\\n  path\"\n: /srv\n",
    ] {
        assert!(!text.contains("server_appdata_path"), "{text:?}");
        assert_eq!(
            inventory_appdata(text).expect("reads"),
            Some("/srv".to_owned()),
            "{text:?}"
        );
        assert_eq!(case(text), PathBuf::from("/srv"), "{text:?}");
    }
}

/// Only a text with the key's name or a backslash is parsed: any
/// other holds no key and means `/opt` (Saltbox's default inventory
/// is a comment), whatever else is wrong with it.
#[test]
fn only_a_text_that_can_hold_the_key_is_parsed() {
    for text in [
        "",
        "# a comment\n",
        "other: 1\n",
        "[unclosed\n",
        "a: 1\na: 2\n",
        "x: !custom 1\n",
        "server_appdata: /srv\n",
    ] {
        assert!(!may_hold_key(text), "{text:?}");
        assert_eq!(appdata_in(text.to_owned()), None, "{text:?}");
        assert_eq!(inventory_appdata(text).ok().flatten(), None, "{text:?}");
    }
    for text in [
        "server_appdata_path: /srv\n",
        "# server_appdata_path\n",
        "x: \"\\t\"\n",
    ] {
        assert!(may_hold_key(text), "{text:?}");
    }
}

/// The value read last is kept for the same text, never for another:
/// an inventory rewritten while sb runs (a playbook's) is read again.
#[test]
fn a_changed_inventory_is_read_again() {
    let dir = tempfile::tempdir().expect("temp dir");
    let inventory = file(dir.path(), "localhost.yml", "server_appdata_path: /a\n");
    assert_eq!(appdata_path(&inventory), PathBuf::from("/a"));
    assert_eq!(appdata_path(&inventory), PathBuf::from("/a"));
    file(dir.path(), "localhost.yml", "server_appdata_path: /b\n");
    assert_eq!(appdata_path(&inventory), PathBuf::from("/b"));
    file(dir.path(), "localhost.yml", "x: 1\n");
    assert_eq!(appdata_path(&inventory), PathBuf::from("/opt"));
    file(dir.path(), "localhost.yml", "server_appdata_path: /b\n");
    assert_eq!(appdata_path(&inventory), PathBuf::from("/b"));
}

/// yaml.v3 refuses a mapping with a duplicate key, so sb-go falls back
/// to `/opt`. A second document, which sb-go ignored, is refused as
/// Ansible's loader refuses it (decision 38): `/opt` too.
#[test]
fn duplicate_keys_and_extra_documents_mean_opt() {
    let dir = tempfile::tempdir().expect("temp dir");
    let case = |text: &str| appdata_path(&file(dir.path(), "localhost.yml", text));
    assert_eq!(
        case("server_appdata_path: /a\nserver_appdata_path: /b\n"),
        PathBuf::from("/opt")
    );
    for text in [
        "server_appdata_path: /a\n---\nserver_appdata_path: /b\n",
        "server_appdata_path: /a\n---\n[unclosed\n",
        "  server_appdata_path: /a\nx: 1\n",
    ] {
        assert_eq!(case(text), PathBuf::from("/opt"), "{text:?}");
    }
    assert_eq!(
        case("server_appdata_path: /a\n...\n# c\n"),
        PathBuf::from("/a")
    );
    // A tag Ansible's loader has no constructor for is refused
    // (decision 41); its own `!unsafe` and `!vault` are read, as
    // yaml.v3 decodes them, into the string.
    assert_eq!(
        case("server_appdata_path: !custom /srv\n"),
        PathBuf::from("/opt")
    );
    for text in [
        "server_appdata_path: !unsafe /srv\n",
        "server_appdata_path: !vault /srv\n",
    ] {
        assert_eq!(case(text), PathBuf::from("/srv"), "{text:?}");
    }
    // A block scalar at the end without a final line break has none,
    // as in libyaml and yaml.v3.
    assert_eq!(
        inventory_appdata("server_appdata_path: |\n  /srv").expect("reads"),
        Some("/srv".to_string())
    );
}

/// The inventory read refuses what Ansible's loader refuses at the line
/// and column validate-config gives, saphyr's loader errors included.
#[test]
fn the_inventory_read_says_where_it_refuses() {
    let at = |text: &str| {
        let refusal = inventory_appdata(text).expect_err(text);
        (refusal.line, refusal.column)
    };
    assert_eq!(at("a: 1\n---\nb: 2\n"), (2, 1));
    assert_eq!(at("a: 1\n: x\n"), (2, 1));
    assert_eq!(at("a: [\n  1,\n  2\n"), (4, 1));
    assert_eq!(at("a: *nowhere\n"), (1, 4));
    assert_eq!(
        inventory_appdata("server_appdata_path: [\n  1]\n"),
        Ok(None)
    );
}

/// The read as it was before `appdata`'s receiver: saphyr's own
/// loader and its tree, the oracle the receiver must match.
fn by_the_loader(text: &str) -> Result<Option<String>, yaml::Refusal> {
    let prepared = yaml::prepare(text)?;
    let refusal = |err: &saphyr_parser::ScanError| {
        let marker = prepared.original(err.marker());
        yaml::Refusal {
            line: marker.line(),
            column: marker.col() + 1,
            message: err.info().to_string(),
            kind: yaml::Refused::Syntax,
        }
    };
    let load = || {
        let mut loader = saphyr::YamlLoader::<saphyr::YamlOwned>::default();
        prepared.load(&mut loader).map_err(|err| refusal(&err))?;
        if let Some(err) = loader.error() {
            return Err(refusal(err));
        }
        Ok(loader
            .into_documents()
            .into_iter()
            .next()
            .and_then(|document| {
                let value = document.as_mapping_get("server_appdata_path")?;
                value
                    .get_tagged_node()
                    .unwrap_or(value)
                    .as_str()
                    .map(str::to_string)
            }))
    };
    yaml::with_stack(prepared.depth(), load).expect("thread")
}

/// The event reader decides as saphyr's loader does, case by case:
/// the value (plain, quoted, tagged, through an alias, under an
/// anchored root), what isn't a string, the duplicate keys anywhere
/// (scalar, tagged, aliased and collection keys, a key the loader
/// can't parse, which leaves the key's place open), and the alias
/// budget.
#[test]
fn the_event_read_matches_the_loader() {
    use std::fmt::Write as _;
    let bomb = {
        let mut text = String::from("a0: &a0 [x, x, x, x, x, x, x, x, x, x]\n");
        for i in 1..6 {
            let prev = i - 1;
            let aliases = vec![format!("*a{prev}"); 10].join(", ");
            writeln!(text, "a{i}: &a{i} [{aliases}]").expect("a String");
        }
        text.push_str("server_appdata_path: /srv\n");
        text
    };
    let cases = [
        "server_appdata_path: /srv\n",
        "server_appdata_path: '/srv'\nx: 1\n",
        "x: {a: 1, b: [1, 2]}\nserver_appdata_path: \"/srv\"\n",
        "server_appdata_path: !!str /srv\n",
        "server_appdata_path: !unsafe /srv\n",
        "server_appdata_path: 12\n",
        "server_appdata_path: ~\n",
        "server_appdata_path: [a]\n",
        "server_appdata_path: {a: b}\n",
        "server_appdata_path: !unsafe [a]\n",
        "'server_appdata_path': /srv\n",
        "!!str server_appdata_path: /srv\n",
        "!unsafe server_appdata_path: /srv\n",
        "x: &p /srv\nserver_appdata_path: *p\n",
        "x: &p [/srv]\nserver_appdata_path: *p\n",
        "&root\nserver_appdata_path: /srv\ny: 1\n",
        "&root\nserver_appdata_path: /srv\nserver_appdata_path: /x\n",
        "- server_appdata_path: /srv\n",
        "/srv\n",
        "",
        "# only a comment\n",
        "server_appdata_path: /srv\nserver_appdata_path: /x\n",
        "a: 1\nb:\n  c: 1\n  c: 2\nserver_appdata_path: /srv\n",
        "a: 1\n'a': 2\n",
        "1: a\n'1': b\n",
        "1: a\n01: b\n",
        "a: 1\n!!str a: 2\n",
        "a: 1\n!unsafe a: 2\n",
        "x: &k a\n*k : 1\n",
        "l:\n  - {a: 1, a: 2}\n",
        "l: [{a: 1}, {a: 1}]\nserver_appdata_path: /srv\n",
        "!!int abc: [1]\nserver_appdata_path: /srv\n",
        "!!int abc: {k: v}\nv2: w\nserver_appdata_path: /srv\n",
        "!!int abc: x\n!!int def: y\nserver_appdata_path: /srv\n",
        "m:\n  !!int abc: [1]\n  [1]: z\nserver_appdata_path: /srv\n",
        "a: &x {k: v}\nb: *x\nc: *x\nserver_appdata_path: /srv\n",
        "a: !custom [1]\n",
        // A tagged root is the tag's, not a mapping, to the lookup.
        "--- !unsafe\nserver_appdata_path: /srv\n",
        "!unsafe\nserver_appdata_path: /srv\n",
        "--- !vault\nserver_appdata_path: /srv\n",
        "--- !\nserver_appdata_path: /srv\n",
        "!unsafe {server_appdata_path: /srv}\n",
        "--- !!map\nserver_appdata_path: /srv\n",
        "--- !unsafe &r\nserver_appdata_path: /srv\n",
        "--- !!map &r\nserver_appdata_path: /srv\n",
        bomb.as_str(),
    ];
    // The alias budget counts through tags, as the loader's does.
    let tagged_bomb = bomb
        .replace("&a", "!unsafe &a")
        .replace(": !unsafe &a", ": &a !unsafe");
    let budget = |tag: &str, outer: bool, aliases: usize| {
        let items = vec!["x"; 9_999].join(", ");
        let list = if outer {
            format!("[{tag} [{items}]]")
        } else {
            format!("{tag} [{items}]")
        };
        let mut text = format!("a: &a {list}\n");
        for k in 0..aliases {
            writeln!(text, "k{k}: *a").expect("a String");
        }
        text.push_str("server_appdata_path: /srv\n");
        text
    };
    let mut generated = vec![tagged_bomb];
    for tag in ["", "!unsafe"] {
        for outer in [false, true] {
            for aliases in [9, 10, 11] {
                generated.push(budget(tag, outer, aliases));
            }
        }
    }
    generated.push(
        budget("", false, 0)
            .replace("[x,", "!unsafe {m: [x,")
            .replace(", x]", ", x]}"),
    );
    for text in cases
        .iter()
        .copied()
        .chain(generated.iter().map(String::as_str))
    {
        assert_eq!(inventory_appdata(text), by_the_loader(text), "{text:.200?}");
    }
    assert!(by_the_loader(&bomb).is_err(), "the bomb trips the budget");
    // The budget's edge: 10 copies of 10,000 nodes read, 11 refuse.
    std::assert_matches!(by_the_loader(&budget("", false, 10)), Ok(_));
    std::assert_matches!(by_the_loader(&budget("", false, 11)), Err(_));
    std::assert_matches!(by_the_loader(&budget("!unsafe", false, 11)), Err(_));
}

/// Every case of sb-config's YAML corpus (`crates/config/tests/
/// yaml-corpus/cases`, the shapes Ansible's acceptance was checked on),
/// with and without `server_appdata_path` added, reads the same both
/// ways.
#[test]
fn the_yaml_corpus_reads_as_the_loader_reads_it() {
    let cases = Path::new(env!("CARGO_MANIFEST_DIR")).join("../config/tests/yaml-corpus/cases");
    let mut read = 0;
    for entry in std::fs::read_dir(cases).expect("the corpus") {
        let path = entry.expect("an entry").path();
        let Ok(text) = std::fs::read_to_string(&path) else {
            continue;
        };
        for text in [text.clone(), format!("server_appdata_path: /srv\n{text}")] {
            assert_eq!(
                inventory_appdata(&text),
                by_the_loader(&text),
                "{}",
                path.display()
            );
        }
        read += 1;
    }
    assert!(read > 50, "{read}");
}

/// The inventory follow-up's shape, larger: a long flat inventory with
/// its key last, read the same both ways.
#[test]
fn a_long_inventory_reads_as_the_loader_reads_it() {
    use std::fmt::Write as _;
    let mut text = String::new();
    for i in 0..50_000 {
        writeln!(text, "role_{i}: {{a: {i}, b: [x, y]}}").expect("a String");
    }
    text.push_str("server_appdata_path: /data\n");
    assert_eq!(inventory_appdata(&text), Ok(Some("/data".to_string())));
    assert_eq!(inventory_appdata(&text), by_the_loader(&text));
}

/// Depth is limited, never length: a 40 KB `- - - …` inventory, which
/// overflowed the stack before, is read on the deep stack, and one
/// past `MAX_DEPTH` is refused where it goes too deep.
#[test]
fn a_deep_inventory_is_read_or_refused_without_overflow() {
    let deep = |n: usize| format!("x:\n  {}v\nserver_appdata_path: /data\n", "- ".repeat(n));
    assert_eq!(
        inventory_appdata(&deep(20_000)),
        Ok(Some("/data".to_string()))
    );
    assert_eq!(
        inventory_appdata(&deep(yaml::MAX_DEPTH - 1)),
        Ok(Some("/data".to_string()))
    );
    let refusal = inventory_appdata(&deep(yaml::MAX_DEPTH)).expect_err("too deep");
    assert_eq!(
        (refusal.line, refusal.column),
        (2, 3 + 2 * (yaml::MAX_DEPTH - 1))
    );
    assert!(refusal.message.starts_with("nested deeper than"));
    let dir = tempfile::tempdir().expect("temp dir");
    assert_eq!(
        appdata_path(&file(dir.path(), "localhost.yml", &deep(20_000))),
        PathBuf::from("/data")
    );
}

/// The inventory is read as Ansible reads it (decision 28): a layout
/// libyaml accepts and saphyr alone refuses keeps its appdata path,
/// and a tab libyaml refuses means `/opt`, as a parse error does.
#[test]
fn the_inventory_is_read_as_ansible_reads_it() {
    let dir = tempfile::tempdir().expect("temp dir");
    let case = |text: &str| appdata_path(&file(dir.path(), "localhost.yml", text));
    assert_eq!(
        case("domains: [\n  \"a\",\n]\nserver_appdata_path: /data\n"),
        PathBuf::from("/data")
    );
    assert_eq!(
        case("server_appdata_path:\t/data\n"),
        PathBuf::from("/data")
    );
    assert_eq!(
        case("server_appdata_path: /data\n\t\nx: 1\n"),
        PathBuf::from("/opt")
    );
}

#[test]
fn the_config_lives_in_sb_under_appdata() {
    assert_eq!(
        config_path(Path::new("/opt")),
        PathBuf::from("/opt/sb/config.toml")
    );
    assert_eq!(
        config_path(Path::new("/opt")),
        Path::new("/opt").join(CONFIG_FILE)
    );
}

/// No file means the built-in theme, with no profile set.
#[test]
fn no_file_means_the_built_in_theme() {
    let dir = tempfile::tempdir().expect("temp dir");
    let choice = load_theme(&dir.path().join("config.toml")).expect("no file is fine");
    assert_eq!(choice, ThemeChoice::default());
    assert_eq!(choice.palette, Palette::default());
    assert_eq!(choice.color_profile, None);
}

/// A named built-in theme plus per-role overrides, and a profile.
#[test]
fn a_theme_names_a_built_in_and_overrides_roles() {
    let dir = tempfile::tempdir().expect("temp dir");
    let path = file(
        dir.path(),
        "config.toml",
        "[theme]\nname = \"default\"\ncolor_profile = \"ansi256\"\n\n[theme.colors]\nproblem = \"#ff0000\"\nok = \"#00FF00\"\n",
    );
    let choice = load_theme(&path).expect("valid");
    assert_eq!(
        choice.palette.get(Role::Problem),
        anstyle::RgbColor(0xFF, 0, 0)
    );
    assert_eq!(choice.palette.get(Role::Ok), anstyle::RgbColor(0, 0xFF, 0));
    assert_eq!(
        choice.palette.get(Role::Muted),
        Palette::default().get(Role::Muted)
    );
    assert_eq!(choice.color_profile, Some(crate::theme::Profile::Ansi256));
}

/// Mistakes are errors with the reason; the caller warns and falls back.
#[test]
fn mistakes_are_errors_that_say_what() {
    let dir = tempfile::tempdir().expect("temp dir");
    let error = |text: &str| {
        load_theme(&file(dir.path(), "config.toml", text))
            .expect_err("invalid")
            .to_string()
    };
    assert!(error("[theme]\nname = \"solarized\"\n").contains("unknown theme \"solarized\""));
    assert!(
        error("[theme.colors]\nproblme = \"#ff0000\"\n")
            .contains("unknown colour role \"problme\"")
    );
    assert!(
        error("[theme.colors]\nproblem = \"red\"\n").contains("\"red\" isn't a #RRGGBB colour")
    );
    assert!(error("[theme.colors]\nproblem = \"#ff00\"\n").contains("isn't a #RRGGBB colour"));
    assert!(error("[thme]\n").contains("unknown field"));
    assert!(error("[theme\n").contains("isn't a valid sb config"));
    assert!(
        error("[theme]\ncolor_profile = \"bogus\"\n").contains("unknown colour profile \"bogus\"")
    );
}

/// A config that exists but isn't a file (here a directory) is an
/// error, not "no file".
#[test]
fn a_directory_config_is_an_error() {
    let dir = tempfile::tempdir().expect("temp dir");
    let err = load_theme(dir.path()).expect_err("a directory");
    assert!(err.to_string().contains("isn't a regular file"), "{err}");
}

/// A path that can't be opened for another reason than "missing" (here
/// it runs through a file) is an error too.
#[test]
fn a_config_that_cant_be_opened_is_an_error() {
    let dir = tempfile::tempdir().expect("temp dir");
    let not_a_dir = file(dir.path(), "plain", "");
    let err = load_theme(&not_a_dir.join("config.toml")).expect_err("ENOTDIR");
    assert!(err.to_string().contains("can't read it"), "{err}");
}

/// The byte reader, never through a link: a regular file's bytes (at
/// the cap too); a link refused as one, a FIFO at once as not a file,
/// a file over the cap as too big, a missing one as none; bytes that
/// aren't UTF-8 are read.
#[test]
fn the_byte_reader_follows_no_link_and_keeps_to_the_cap() {
    let dir = tempfile::tempdir().expect("dir");
    let at = |name: &str| dir.path().join(name);
    std::fs::write(at("plain"), b"\xff\xfe").expect("plain");
    assert_eq!(
        read_bytes_nofollow(&at("plain"), 2).expect("read"),
        Some(b"\xff\xfe".to_vec())
    );
    assert!(matches!(
        read_bytes_nofollow(&at("plain"), 1),
        Err(ConfigError::TooBig(1))
    ));
    std::os::unix::fs::symlink(at("plain"), at("link")).expect("link");
    assert!(matches!(
        read_bytes_nofollow(&at("link"), 2),
        Err(ConfigError::Refused)
    ));
    rustix::fs::mknodat(
        rustix::fs::CWD,
        at("fifo"),
        rustix::fs::FileType::Fifo,
        rustix::fs::Mode::from_raw_mode(0o644),
        0,
    )
    .expect("fifo");
    assert!(matches!(
        read_bytes_nofollow(&at("fifo"), 2),
        Err(ConfigError::NotAFile)
    ));
    assert!(matches!(read_bytes_nofollow(&at("missing"), 2), Ok(None)));
    assert!(matches!(
        read_bytes_nofollow(&at("missing/below"), 2),
        Ok(None)
    ));
    std::fs::create_dir(at("dir")).expect("dir");
    assert!(matches!(
        read_bytes_nofollow(&at("dir"), 2),
        Err(ConfigError::NotAFile)
    ));
}

/// A FIFO (or device) in the config's place must not hang sb: every
/// command reads it at startup, and the directory is group-writable.
#[test]
fn a_fifo_is_refused_without_hanging() {
    let dir = tempfile::tempdir().expect("temp dir");
    let fifo = dir.path().join("config.toml");
    rustix::fs::mknodat(
        rustix::fs::CWD,
        &fifo,
        rustix::fs::FileType::Fifo,
        rustix::fs::Mode::from_raw_mode(0o600),
        0,
    )
    .expect("mkfifo");
    let path = fifo.clone();
    let err = within_seconds(move || load_theme(&path)).expect_err("not a regular file");
    assert!(err.to_string().contains("isn't a regular file"), "{err}");
    assert_eq!(
        within_seconds(move || appdata_path(&fifo)),
        PathBuf::from("/opt")
    );
}

/// `read_small_no_link` reads a small regular file, has nothing for a
/// missing one, and refuses a link (here to a device, never opened),
/// a FIFO (at once) and a file over the cap.
#[test]
fn a_read_with_no_link_refuses_a_link_and_a_fifo() {
    let dir = tempfile::tempdir().expect("temp dir");
    let plain = file(dir.path(), "plain", "3.12.7\n");
    assert_eq!(
        read_small_no_link(&plain).expect("read").as_deref(),
        Some("3.12.7\n")
    );
    assert!(
        read_small_no_link(&dir.path().join("missing"))
            .expect("none")
            .is_none()
    );
    let link = dir.path().join("link");
    std::os::unix::fs::symlink("/dev/zero", &link).expect("link");
    assert!(matches!(
        within_seconds(move || read_small_no_link(&link)),
        Err(ConfigError::Refused)
    ));
    let fifo = dir.path().join("fifo");
    rustix::fs::mknodat(
        rustix::fs::CWD,
        &fifo,
        rustix::fs::FileType::Fifo,
        rustix::fs::Mode::from_raw_mode(0o600),
        0,
    )
    .expect("mkfifo");
    assert!(matches!(
        within_seconds(move || read_small_no_link(&fifo)),
        Err(ConfigError::NotAFile)
    ));
    let big = file(dir.path(), "big", &" ".repeat(MAX_FILE_BYTES + 1));
    assert!(matches!(
        read_small_no_link(&big),
        Err(ConfigError::TooBig(MAX_FILE_BYTES))
    ));
    let bad_utf8 = dir.path().join("bad-utf8");
    std::fs::write(&bad_utf8, [0xff, 0xfe]).expect("write");
    assert!(matches!(
        read_small_no_link(&bad_utf8),
        Err(ConfigError::NotUtf8)
    ));
}

/// Content toml does echo back (a quoted key's escapes) is escaped, and
/// so is content in the other messages.
#[test]
fn echoed_content_is_escaped() {
    let dir = tempfile::tempdir().expect("temp dir");
    let key = file(
        dir.path(),
        "key.toml",
        "[theme]\n\"a\\u001b]0;pwn\\u0007\" = 1\n",
    );
    let message = load_theme(&key).expect_err("unknown key").to_string();
    assert!(!message.chars().any(char::is_control), "{message:?}");
    assert!(
        message.contains("\\u{1b}") && message.contains("line 2, column 1"),
        "{message:?}"
    );
    let value = file(
        dir.path(),
        "value.toml",
        "[theme]\nname = \"\\u001b[31m\"\n",
    );
    let message = load_theme(&value).expect_err("unknown theme").to_string();
    assert!(!message.chars().any(char::is_control), "{message:?}");
}

/// The real config is opened beneath the appdata path, refusing
/// symlinks: a link to a device must not make root open the device
/// (opening `/dev/watchdog` arms it), and a link to a root-only file
/// must not be read.
#[test]
fn the_config_beneath_appdata_refuses_symlinks() {
    let appdata = tempfile::tempdir().expect("temp dir");
    std::fs::create_dir(appdata.path().join("sb")).expect("mkdir");
    std::os::unix::fs::symlink("/dev/null", appdata.path().join("sb/config.toml"))
        .expect("symlink");
    let err = load_theme_in(appdata.path()).expect_err("a symlink");
    assert_eq!(
        err.to_string(),
        "is reached through a symbolic link or another mount (refused: root reads this file)"
    );
}

#[test]
fn a_symlinked_sb_directory_is_refused() {
    let appdata = tempfile::tempdir().expect("temp dir");
    let elsewhere = tempfile::tempdir().expect("temp dir");
    file(elsewhere.path(), "config.toml", "[theme]\n");
    std::os::unix::fs::symlink(elsewhere.path(), appdata.path().join("sb")).expect("symlink");
    assert!(matches!(
        load_theme_in(appdata.path()),
        Err(ConfigError::Refused)
    ));
}

/// A link that stays beneath appdata is refused too (`BENEATH` alone
/// would follow it).
#[test]
fn a_relative_symlink_beneath_appdata_is_refused() {
    let appdata = tempfile::tempdir().expect("temp dir");
    let sb = appdata.path().join("sb");
    std::fs::create_dir(&sb).expect("mkdir");
    file(&sb, "real.toml", "[theme]\n");
    std::os::unix::fs::symlink("real.toml", sb.join("config.toml")).expect("symlink");
    assert!(matches!(
        load_theme_in(appdata.path()),
        Err(ConfigError::Refused)
    ));
}

/// A mount point on the way is refused (a FUSE mount could hang root's
/// run). `/proc` is its own mount on every Linux host; `proc/version`
/// is a plain file (`proc/self` would be refused as a link).
#[test]
fn crossing_a_mount_is_refused() {
    assert!(matches!(
        read_beneath(Path::new("/"), "proc/version"),
        Err(ConfigError::Refused)
    ));
}

/// An appdata path that isn't a directory can't be read beneath.
#[test]
fn an_appdata_file_is_an_error() {
    let dir = tempfile::tempdir().expect("temp dir");
    let not_a_dir = file(dir.path(), "appdata", "");
    let err = load_theme_in(&not_a_dir).expect_err("not a directory");
    assert!(err.to_string().contains("can't read it"), "{err}");
}

/// The root path (openat2) opens a FIFO without blocking and refuses
/// it, as the `SB_CONFIG` path does.
#[test]
fn a_fifo_beneath_appdata_is_refused_without_hanging() {
    let appdata = tempfile::tempdir().expect("temp dir");
    std::fs::create_dir(appdata.path().join("sb")).expect("mkdir");
    rustix::fs::mknodat(
        rustix::fs::CWD,
        appdata.path().join(CONFIG_FILE),
        rustix::fs::FileType::Fifo,
        rustix::fs::Mode::from_raw_mode(0o600),
        0,
    )
    .expect("mkfifo");
    let path = appdata.path().to_path_buf();
    assert!(matches!(
        within_seconds(move || load_theme_in(&path)),
        Err(ConfigError::NotAFile)
    ));
}

/// The normal cases: a real file beneath appdata, and none at all.
#[test]
fn the_config_beneath_appdata_is_read() {
    let appdata = tempfile::tempdir().expect("temp dir");
    assert_eq!(
        load_theme_in(appdata.path()).expect("no file"),
        ThemeChoice::default()
    );
    std::fs::create_dir(appdata.path().join("sb")).expect("mkdir");
    file(
        &appdata.path().join("sb"),
        "config.toml",
        "[theme.colors]\nok = \"#000001\"\n",
    );
    let choice = load_theme_in(appdata.path()).expect("valid");
    assert_eq!(choice.palette.get(Role::Ok), anstyle::RgbColor(0, 0, 1));
}

/// A combining mark stays with its base character (an NFD file name)
/// and is escaped where it has none: at the start, or after an
/// escaped quote (plan decision 40).
#[test]
fn combining_marks_stay_with_their_base() {
    assert_eq!(escape_controls("Ame\u{301}lie.mkv"), "Ame\u{301}lie.mkv");
    assert_eq!(escape_controls("\u{301}\"\u{301}"), "\\u{301}\\\"\\u{301}");
}

/// No mark the escaper keeps as itself is a control, separator,
/// format, private-use or unassigned character, a direction control
/// or an invisible one, over every character (a guard on an ICU4X
/// data update).
#[test]
fn no_kept_mark_can_disturb_a_line() {
    use icu_properties::props::{BidiControl, DefaultIgnorableCodePoint, GeneralCategory as Gc};
    use icu_properties::{CodePointMapData, CodePointSetData};
    let kept: Vec<char> = (char::MIN..=char::MAX)
        .filter(|&c| is_combining_mark(c))
        .collect();
    assert!(kept.len() > 1000, "{}", kept.len());
    for c in kept {
        let category = CodePointMapData::<Gc>::new().get(c);
        assert!(
            !matches!(
                category,
                Gc::Unassigned
                    | Gc::SpaceSeparator
                    | Gc::LineSeparator
                    | Gc::ParagraphSeparator
                    | Gc::Control
                    | Gc::Format
                    | Gc::PrivateUse
                    | Gc::Surrogate
            ) && !CodePointSetData::new::<BidiControl>().contains(c)
                && !CodePointSetData::new::<DefaultIgnorableCodePoint>().contains(c),
            "{c:?} {category:?}"
        );
    }
}

/// Printable ASCII but for the quotes and the backslash (and those
/// too with `quotes_as_they_are`) is exactly what the character by
/// character escape shows as it is: the fast path's test, for each
/// byte below 128 in both modes.
#[test]
fn the_ascii_fast_path_takes_what_is_shown_as_it_is() {
    for byte in 0..=0x7f_u8 {
        let text = char::from(byte).to_string();
        for quotes_as_they_are in [false, true] {
            assert_eq!(
                shown_as_it_is(byte, quotes_as_they_are),
                escape_each(&text, quotes_as_they_are) == text,
                "{byte:#04x} {quotes_as_they_are}"
            );
        }
    }
}

/// A text of printable ASCII escapes as it did character by
/// character, the quotes and the backslash included, in both modes;
/// one character outside it sends the whole text through that path.
#[test]
fn ascii_text_escapes_as_each_character_does() {
    let printable: String = (b' '..=b'~').map(char::from).collect();
    for text in [
        printable.as_str(),
        "plex",
        "sandbox-plex,sonarr",
        "it's \"quoted\" \\ here",
        "tab\there",
        "e\u{301}",
        "",
    ] {
        for quotes_as_they_are in [false, true] {
            assert_eq!(
                escape(text, quotes_as_they_are),
                escape_each(text, quotes_as_they_are),
                "{text:?} {quotes_as_they_are}"
            );
        }
    }
    assert_eq!(escape_controls("it's"), "it\\'s");
    assert_eq!(escape("a\"b", true), "a\"b");
}

/// Invisible direction marks could reorder a warning line on screen.
#[test]
fn direction_marks_are_escaped() {
    assert_eq!(
        escape_controls("a\u{202e}b\u{2066}c"),
        "a\\u{202e}b\\u{2066}c"
    );
    // Marks the first hand-written list missed: Arabic letter mark,
    // zero-width space, byte order mark.
    let marks = escape_controls("\u{61c}\u{200b}\u{feff}");
    assert!(
        !marks.contains(['\u{61c}', '\u{200b}', '\u{feff}']),
        "{marks:?}"
    );
}

/// One byte over the limit is refused.
#[test]
fn one_byte_over_the_limit_is_refused() {
    let dir = tempfile::tempdir().expect("temp dir");
    let comment = format!("#{}\n", "x".repeat(MAX_FILE_BYTES - 1));
    assert_eq!(comment.len(), MAX_FILE_BYTES + 1);
    std::assert_matches!(
        load_theme(&file(dir.path(), "config.toml", &comment)),
        Err(_)
    );
}

/// Bytes that aren't UTF-8 say so, rather than reading like a
/// permissions problem.
#[test]
fn non_utf8_says_so() {
    let dir = tempfile::tempdir().expect("temp dir");
    let path = dir.path().join("config.toml");
    std::fs::write(&path, b"[theme]\nname = \"\xff\"\n").expect("write");
    let message = load_theme(&path).expect_err("not UTF-8").to_string();
    assert!(message.contains("isn't UTF-8"), "{message}");
}

/// The limit is a size, not a cut: a file of exactly the limit is read.
#[test]
fn a_file_of_exactly_the_limit_is_read() {
    let dir = tempfile::tempdir().expect("temp dir");
    let comment = format!("#{}\n", "x".repeat(MAX_FILE_BYTES - 2));
    assert_eq!(comment.len(), MAX_FILE_BYTES);
    std::assert_matches!(
        load_theme(&file(dir.path(), "config.toml", &comment)),
        Ok(_)
    );
}

/// The position is the line and column (1-based) where toml found the
/// mistake.
#[test]
fn the_position_is_exact() {
    let dir = tempfile::tempdir().expect("temp dir");
    let path = file(
        dir.path(),
        "config.toml",
        "[theme]\nname = \"default\"\n  bogus = 1\n",
    );
    let message = load_theme(&path).expect_err("unknown key").to_string();
    assert!(message.contains("(line 3, column 3)"), "{message}");
}

/// The file is 0664: whatever it holds must not reach a terminal or the
/// log as control characters. Errors are one line, with the position.
#[test]
fn errors_are_one_line_without_control_characters() {
    let dir = tempfile::tempdir().expect("temp dir");
    let path = file(
        dir.path(),
        "config.toml",
        "[theme]\nx\x1b[31m = 1\n# \x1b]0;pwn\x07\n",
    );
    let message = load_theme(&path).expect_err("invalid").to_string();
    assert!(!message.chars().any(char::is_control), "{message:?}");
    assert!(message.contains("line 2"), "{message:?}");
}

/// Bigger than any real file: invalid, not read whole.
#[test]
fn an_oversized_file_is_refused() {
    let dir = tempfile::tempdir().expect("temp dir");
    let big = format!("# {}\n", "x".repeat(MAX_FILE_BYTES));
    let message = load_theme(&file(dir.path(), "config.toml", &big))
        .expect_err("too big")
        .to_string();
    assert!(message.contains("bigger than"), "{message}");
}

/// The inventory has no length cap (decision 41): one well over the
/// cap is read whole, its last key included.
#[test]
fn the_inventory_has_no_length_cap() {
    use std::fmt::Write as _;
    let dir = tempfile::tempdir().expect("temp dir");
    let mut long = String::new();
    for i in 0..200_000 {
        writeln!(long, "key_{i}: value").expect("a String");
    }
    assert!(long.len() > 3 * MAX_FILE_BYTES, "{}", long.len());
    let inventory = file(
        dir.path(),
        "localhost.yml",
        &format!("{long}server_appdata_path: /data\n"),
    );
    std::assert_matches!(read_inventory(&inventory).expect("read"), Some(_));
    std::assert_matches!(read_small(&inventory), Err(_));
    assert_eq!(appdata_path(&inventory), PathBuf::from("/data"));
}

/// A `usize::MAX` cap saturates rather than overflowing `cap as u64 + 1`.
#[test]
fn read_bytes_nofollow_accepts_usize_max_cap() {
    let dir = tempfile::tempdir().expect("temp dir");
    let path = file(dir.path(), "small.txt", "hello");
    assert_eq!(
        read_bytes_nofollow(&path, usize::MAX).expect("read"),
        Some(b"hello".to_vec())
    );
}

/// A file that needs rewriting (tab after `:`) and also has a duplicate
/// key takes the reload path and still reports the original position.
#[test]
fn rewritten_inventory_reports_duplicate_key_on_reload_path() {
    let err = inventory_appdata("server_appdata_path:\t/data\nserver_appdata_path:\t/other\n")
        .expect_err("duplicate key");
    assert_eq!(err.line, 2);
    assert_eq!(err.column, 1);
    assert!(err.message.contains("duplicated key"), "{err}");
}

#[test]
fn appdata_from_prepared_matches_appdata_path_and_cache() {
    let dir = tempfile::tempdir().expect("temp dir");
    for (text, expected) in [
        ("other: 1\n", "/opt"),
        ("server_appdata_path: /srv/appdata/.\n", "/srv/appdata"),
        ("server_appdata_path: relative/path\n", "/opt"),
        (
            "\"server_appdata_\\x70ath\": /srv/escaped\n",
            "/srv/escaped",
        ),
    ] {
        let prepared = yaml::prepare(text).expect("prepared");
        assert_eq!(
            appdata_from_prepared(&prepared),
            PathBuf::from(expected),
            "{text}"
        );
        // Populate LAST_APPDATA via appdata_path, then verify the cache hit
        // returns the same normalized path.
        let inv = file(dir.path(), "localhost.yml", text);
        assert_eq!(appdata_path(&inv), PathBuf::from(expected), "{text}");
        assert_eq!(
            appdata_from_prepared(&prepared),
            PathBuf::from(expected),
            "cached: {text}"
        );
    }
}

#[test]
fn file_matches_nofollow_checks_type_mode_length_and_bytes() {
    use std::os::unix::fs::PermissionsExt as _;

    let dir = tempfile::tempdir().expect("temp dir");
    let path = file(dir.path(), "stub", "same");
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).expect("chmod");
    assert!(file_matches_nofollow(&path, 0o644, b"same"));
    assert!(!file_matches_nofollow(&path, 0o755, b"same"));
    assert!(!file_matches_nofollow(&path, 0o644, b"diff"));
    assert!(!file_matches_nofollow(&path, 0o644, b"shorter"));
    assert!(!file_matches_nofollow(
        &dir.path().join("missing"),
        0o644,
        b"same"
    ));
    assert!(!file_matches_nofollow(dir.path(), 0o755, b""));

    let link = dir.path().join("link");
    std::os::unix::fs::symlink(&path, &link).expect("symlink");
    assert!(!file_matches_nofollow(&link, 0o644, b"same"));
}
