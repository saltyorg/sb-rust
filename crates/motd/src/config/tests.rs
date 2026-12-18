use super::*;

#[test]
fn hex_takes_both_lengths() {
    assert_eq!(hex("#FF79D0"), Some(RgbColor(0xFF, 0x79, 0xD0)));
    assert_eq!(hex("#abc"), Some(RgbColor(0xAA, 0xBB, 0xCC)));
    for bad in ["FF79D0", "#FF79D", "#ggg", "#", "", "#abcd", "#+bc"] {
        assert_eq!(hex(bad), None, "{bad}");
    }
}

#[test]
fn each_slot_has_its_built_in_colour_and_key() {
    // GitHub Dark Colorblind's blue, green (the same), purple, yellow
    // and red (motd decision 5, amended 2026-11-19).
    let colours: Vec<RgbColor> = Slot::ALL.iter().map(|slot| slot.built_in()).collect();
    assert_eq!(
        colours,
        [
            RgbColor(0x58, 0xA6, 0xFF),
            RgbColor(0x58, 0xA6, 0xFF),
            RgbColor(0xBC, 0x8C, 0xFF),
            RgbColor(0xD2, 0x99, 0x22),
            RgbColor(0x58, 0xA6, 0xFF),
            RgbColor(0xEC, 0x8E, 0x2C),
            RgbColor(0x58, 0xA6, 0xFF),
            RgbColor(0xD2, 0x99, 0x22),
            RgbColor(0xEC, 0x8E, 0x2C)
        ]
    );
    let keys: Vec<String> = Slot::ALL
        .iter()
        .map(|slot| format!("{}.{}", slot.key().0, slot.key().1))
        .collect();
    assert_eq!(
        keys,
        [
            "text.label",
            "text.value",
            "text.app_name",
            "status.warning",
            "status.success",
            "status.error",
            "progress_bar.low",
            "progress_bar.high",
            "progress_bar.critical"
        ]
    );
    for (i, slot) in Slot::ALL.iter().enumerate() {
        assert_eq!(slot.index(), i);
    }
}

#[test]
fn go_quote_is_strconv_quotes() {
    // Go 1.27's `strconv.Quote` of the same strings.
    assert_eq!(go_quote("a\"b\\c"), r#""a\"b\\c""#);
    assert_eq!(
        go_quote("\x07\x08\x0c\n\r\t\x0b\x00\x1f\x7f"),
        r#""\a\b\f\n\r\t\v\x00\x1f\x7f""#
    );
    assert_eq!(go_quote("é ü"), "\"é ü\"");
    assert_eq!(
        go_quote("\u{a0}\u{ad}\u{200b}\u{2028}\u{feff}\u{e000}"),
        r#""\u00a0\u00ad\u200b\u2028\ufeff\ue000""#
    );
    assert_eq!(go_quote("\u{1F600}"), "\"\u{1F600}\"");
    assert_eq!(go_quote("\u{F0000}"), r#""\U000f0000""#);
    // Tag, format and unassigned characters and a noncharacter.
    assert_eq!(
        go_quote("\u{E0001}\u{180E}\u{61C}\u{FFFE}\u{378}"),
        r#""\U000e0001\u180e\u061c\ufffe\u0378""#
    );
    assert_eq!(go_quote("your-api-key-here"), r#""your-api-key-here""#);
}

#[test]
fn go_float_is_percent_vs() {
    // Go 1.27's `%v` of the same float64s.
    for (float, shown) in [
        (1.5, "1.5"),
        (100_000.0, "100000"),
        (1e6, "1e+06"),
        (1_234_567.0, "1.234567e+06"),
        (0.0001, "0.0001"),
        (0.00001, "1e-05"),
        (-2.5e-7, "-2.5e-07"),
        (1e21, "1e+21"),
        (123_456.789, "123456.789"),
        (0.5, "0.5"),
    ] {
        assert_eq!(go_float(float), shown, "{float}");
    }
}

#[test]
fn go_values_are_format_values() {
    use serde_json::json;
    assert_eq!(go_value(&json!("x")), r#""x""#);
    assert_eq!(go_value(&json!(false)), "false");
    assert_eq!(go_value(&json!(0)), "0");
    assert_eq!(go_value(&json!(-3)), "-3");
    assert_eq!(go_value(&json!(1.5)), "1.5");
    // A float as `%v`, an integer beyond f64's as its digits.
    assert_eq!(go_value(&json!(1e6)), "1e+06");
    assert_eq!(
        go_value(&json!(9_007_199_254_740_993_u64)),
        "9007199254740993"
    );
    assert_eq!(go_value(&json!([])), "[]");
    assert_eq!(go_value(&json!({})), "{}");
    // Go 1.27's `json.Marshal` of the same floats.
    assert_eq!(
        go_value(&json!([
            1.0, 2.5, 1e21, 1e20, 1e-7, 1.5e-10, -0.0, 0.000_001
        ])),
        "[1,2.5,1e+21,100000000000000000000,1e-7,1.5e-10,-0,0.000001]"
    );
    assert_eq!(go_value(&json!({"a": 1.0})), r#"{"a":1}"#);
    // Go 1.27's `json.Marshal` of the same map.
    assert_eq!(
        go_value(&json!({"b": "<&>", "a": [1, "x\u{2028}\u{2029}"]})),
        r#"{"a":[1,"x\u2028\u2029"],"b":"\u003c\u0026\u003e"}"#
    );
}

/// The pinned copy of Saltbox's motd schema (sb-config's fixture).
fn pinned_schema() -> std::path::PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../config/tests/fixtures/saltbox-schemas/motd.schema.yml")
}

/// A Saltbox root holding the pinned schema and, if given, motd.yml.
fn root_with(motd: Option<&str>) -> tempfile::TempDir {
    let root = tempfile::tempdir().unwrap();
    std::fs::create_dir(root.path().join("schema")).unwrap();
    std::fs::copy(pinned_schema(), root.path().join("schema/motd.schema.yml")).unwrap();
    if let Some(motd) = motd {
        std::fs::write(root.path().join("motd.yml"), motd).unwrap();
    }
    root
}

fn settings(root: &Path) -> Settings {
    Settings {
        root: root.to_path_buf(),
        sandbox_var: None,
        zoneinfo: Vec::new(),
        http: Http::new(&Proxy::Off, Duration::from_secs(1)).unwrap(),
        cloudflare_url: String::new(),
        dockerhub_url: String::new(),
        backoff: sb_config::cloudflare::backoff,
    }
}

#[test]
fn the_file_is_motd_yml_with_its_schema() {
    assert_eq!(FILE.path, "motd.yml");
    assert_eq!(FILE.schema, Some("motd.schema.yml"));
    assert_eq!((FILE.required, FILE.capped), (false, true));
}

/// sb-go's `GenerateExampleConfig` on the pinned schema, captured once
/// (a copy of its code run by Go 1.27 against this file; motd spec,
/// Testing), byte for byte, but for the `colors` block: motd's
/// built-in colours (Difference 36).
#[test]
fn generate_config_is_the_golden() {
    let root = root_with(None);
    let golden = std::fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/generate-config.golden"),
    )
    .unwrap();
    assert_eq!(generate(root.path()).unwrap(), golden);
}

/// The generated file, read back as motd.yml, sets every slot to its
/// built-in colour, so a generated motd.yml looks as no motd.yml does
/// (Difference 36).
#[test]
fn a_generated_file_sets_the_built_in_colours() {
    let root = root_with(None);
    let example = generate(root.path()).unwrap();
    std::fs::write(root.path().join("motd.yml"), &example).unwrap();
    let colours = load(&settings(root.path())).motd.expect("a model").colours;
    for slot in Slot::ALL {
        assert_eq!(colours.get(slot), Some(slot.built_in()), "{slot:?}");
    }
}

#[test]
fn generate_config_without_a_schema_names_the_file() {
    let root = tempfile::tempdir().unwrap();
    let err = generate(root.path()).unwrap_err().to_string();
    assert!(err.contains("schema/motd.schema.yml"), "{err}");
    assert!(err.contains("doesn't exist"), "{err}");
}

/// The writer's corners, as sb-go's: a description trimmed and split,
/// a section without properties, `instances` that isn't a list of
/// objects, an item rule without properties, a field without an
/// example, and sections it doesn't know.
#[test]
fn the_example_follows_sb_gos_writer() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("x.schema.yml");
    std::fs::write(
        &path,
        "emby:\n  description: \"  two\\n lines \"\n\
         jellyfin:\n  properties:\n    instances:\n      type: array\n      example: []\n\
         lidarr:\n  properties:\n    instances:\n      type: array\n      items:\n        type: object\n\
         nzbget:\n  description: \"\"\n  properties:\n    instances:\n      type: array\n      items:\n        properties:\n          name:\n            example: \"Nz\"\n          url:\n            type: string\n          timeout:\n            example: 2.5\n    enabled:\n      type: boolean\n\
         other:\n  description: not written\n",
    )
    .unwrap();
    let rules = schema::load(&path, "x.schema.yml").unwrap();
    assert_eq!(
        example(&rules),
        "# Saltbox MOTD Configuration\n\
         # All sections are disabled by default. Set enabled: true and fill in the values to use.\n\
         \n# two\n#  lines\nemby:\n\
         \njellyfin:\n  instances: []\n\
         \nlidarr:\n  instances:\n\
         \nnzbget:\n  instances:\n    - name: \"Nz\"\n      timeout: 2.5\n"
    );
}

/// An item rule with properties but no example writes the dash alone,
/// with no line end, as sb-go does.
#[test]
fn an_instance_without_examples_is_a_bare_dash() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("x.schema.yml");
    std::fs::write(
        &path,
        "sonarr:\n  properties:\n    instances:\n      type: array\n      items:\n        properties:\n          name:\n            type: string\n",
    )
    .unwrap();
    let rules = schema::load(&path, "x.schema.yml").unwrap();
    assert!(example(&rules).ends_with("\nsonarr:\n  instances:\n    - "));
}

const VALID: &str = "colors:\n  text:\n    label: '#abc'\n    value: '#12C78F'\n    app_name: ''\n  status:\n    error: '#EB4268'\n  progress_bar:\n    critical: '#E88388'\n\
    sonarr:\n  instances:\n    - name: Sonarr\n      url: http://sonarr:8989\n      apikey: sonarr-key-zz\n      timeout: 2\n    - name: Sonarr 4K\n      url: http://sonarr4k:8989\n      apikey: other-key-zz\n      enabled: false\n      timeout: 0\n\
    plex:\n  enabled: false\n  instances:\n    - name: Plex\n      url: http://plex:32400\n      token: plex-token-zz\n      timeout: 3\n\
    radarr: []\n\
    nzbget:\n  instances:\n    - name: NZBGet\n      url: http://nzbget:6789\n      user: nzb-user\n      password: nzb-pass-zz\n\
    systemd:\n  additional_services: [rclone_vfs, mergerfs]\n  display_names:\n    rclone_vfs: Rclone\n";

/// A valid file drives the model: the colours it sets (`#abc` as
/// `#aabbcc`, an empty one left to its built-in colour), each app's
/// `enabled` and instances, the timeouts above zero, Services'
/// additions; an empty list is no section (decision 4).
#[test]
fn a_valid_file_becomes_the_model() {
    let root = root_with(Some(VALID));
    let loaded = load(&settings(root.path()));
    assert_eq!(loaded.line, None);
    let motd = loaded.motd.expect("a model");
    let colours = motd.colours;
    assert_eq!(colours.get(Slot::Label), Some(RgbColor(0xAA, 0xBB, 0xCC)));
    assert_eq!(colours.get(Slot::Value), Some(RgbColor(0x12, 0xC7, 0x8F)));
    assert_eq!(colours.get(Slot::AppName), None);
    assert_eq!(colours.get(Slot::Warning), None);
    assert_eq!(colours.get(Slot::Error), Some(RgbColor(0xEB, 0x42, 0x68)));
    assert_eq!(
        colours.get(Slot::Critical),
        Some(RgbColor(0xE8, 0x83, 0x88))
    );
    assert_eq!(colours.get(Slot::Low), None);
    let apps: Vec<App> = motd.apps.keys().copied().collect();
    assert_eq!(apps, [App::Nzbget, App::Plex, App::Sonarr]);
    let sonarr = &motd.apps[&App::Sonarr];
    assert!(sonarr.enabled);
    assert_eq!(sonarr.instances.len(), 2);
    let first = &sonarr.instances[0];
    assert_eq!(
        (first.name.as_str(), first.url.as_str()),
        ("Sonarr", "http://sonarr:8989")
    );
    assert_eq!(first.apikey.as_deref(), Some("sonarr-key-zz"));
    assert_eq!(
        (first.token.as_deref(), first.user.as_deref()),
        (None, None)
    );
    assert_eq!(first.timeout, Some(Duration::from_secs(2)));
    assert!(first.enabled);
    let second = &sonarr.instances[1];
    assert!(!second.enabled);
    assert_eq!(second.timeout, None);
    let plex = &motd.apps[&App::Plex];
    assert!(!plex.enabled);
    assert_eq!(plex.instances[0].token.as_deref(), Some("plex-token-zz"));
    assert_eq!(plex.instances[0].timeout, Some(Duration::from_secs(3)));
    let nzbget = &motd.apps[&App::Nzbget].instances[0];
    assert_eq!(nzbget.user.as_deref(), Some("nzb-user"));
    assert_eq!(nzbget.password.as_deref(), Some("nzb-pass-zz"));
    let systemd = motd.systemd.expect("systemd");
    assert!(systemd.enabled);
    assert_eq!(systemd.additional_services, ["rclone_vfs", "mergerfs"]);
    assert_eq!(systemd.display_names["rclone_vfs"], "Rclone");
    assert_eq!(systemd.display_names.len(), 1);
}

/// An instance's debug output names no credential.
#[test]
fn an_instances_debug_output_hides_its_credentials() {
    let root = root_with(Some(VALID));
    let motd = load(&settings(root.path())).motd.unwrap();
    let shown = format!("{:?}", motd.apps);
    for secret in ["sonarr-key-zz", "plex-token-zz", "nzb-pass-zz", "nzb-user"] {
        assert!(!shown.contains(secret), "{shown}");
    }
    assert!(
        shown.contains("Sonarr 4K") && shown.contains("apikey: true"),
        "{shown}"
    );
}

/// A file with issues gives the `Config:` line with their count and
/// no model: a pattern miss, the older bare list (decision 4), an
/// unknown key.
#[test]
fn a_file_that_does_not_parse_gives_the_config_line() {
    for (motd, count) in [
        ("colors:\n  text: [\n", "1 issue"),
        ("plex: {}\nplex: {}\n", "1 issue"),
        ("colors: {}\ncolors: {}\nplex: {}\nplex: {}\n", "2 issues"),
        ("plex:\n  enabled: !!bool maybe\n", "1 issue"),
    ] {
        let root = root_with(Some(motd));
        let loaded = load(&settings(root.path()));
        assert_eq!(loaded.motd, None, "{motd}");
        assert_eq!(
            loaded.line.as_deref(),
            Some(format!("motd.yml has {count}; run sb validate-config").as_str()),
            "{motd}"
        );
    }
}

/// The schema isn't checked at login (decision 17, amended
/// 2026-11-21): a file with what validate-config calls issues is read,
/// a value of another type as absent, an unknown key or a section in
/// the older bare-list form as nothing, and gives no line.
#[test]
fn schema_issues_are_not_checked_at_login() {
    let root = root_with(Some(
        "colors:\n  text:\n    label: pink\n    value: '#abc'\nsonar: {}\n\
         sonarr:\n  - name: Sonarr\n    url: http://sonarr:8989\n    apikey: k\n\
         plex:\n  instances:\n    - name: Plex\n      url: http://plex:32400\n      token: t\n      timeout: 1.5\n",
    ));
    let loaded = load(&settings(root.path()));
    assert_eq!(loaded.line, None);
    let motd = loaded.motd.expect("a model");
    assert_eq!(motd.colours.get(Slot::Label), None);
    assert_eq!(
        motd.colours.get(Slot::Value),
        Some(RgbColor(0xaa, 0xbb, 0xcc))
    );
    assert_eq!(motd.apps.keys().collect::<Vec<_>>(), [&App::Plex]);
    let plex = &motd.apps[&App::Plex].instances[0];
    assert_eq!(
        (plex.name.as_str(), plex.token.as_deref()),
        ("Plex", Some("t"))
    );
    // A fraction where the schema takes a whole number (Difference 19).
    assert_eq!(plex.timeout, Some(Duration::from_millis(1500)));
}

/// No file: no model and no line (the built-in colours, no HTTP
/// section).
#[test]
fn no_file_is_no_model_and_no_line() {
    let root = root_with(None);
    let loaded = load(&settings(root.path()));
    assert_eq!((loaded.motd, loaded.line), (None, None));
}

/// An unreadable file has its own line (decision 3); a schema that
/// won't load isn't read at login.
#[test]
fn an_unreadable_file_has_its_own_line_and_the_schema_is_not_read() {
    let root = root_with(None);
    std::fs::create_dir(root.path().join("motd.yml")).unwrap();
    assert_eq!(
        load(&settings(root.path())).line.as_deref(),
        Some(UNREADABLE)
    );
    let root = root_with(Some("colors: {}\n"));
    std::fs::write(
        root.path().join("schema/motd.schema.yml"),
        "colors:\n  kind: x\n",
    )
    .unwrap();
    let loaded = load(&settings(root.path()));
    assert_eq!(loaded.line, None);
    assert_eq!(loaded.motd, Some(Motd::default()));
    // A change detector (kept as one, the maintainer, 2026-11-26): the motd spec's texts (M42;
    // Difference 33 for the denied one).
    assert_eq!(UNREADABLE, "motd.yml can't be read; run sb validate-config");
    assert_eq!(DENIED, "motd.yml can't be read: permission denied");
    // A read refused with a permission error drops the validate-config
    // pointer (Difference 33); any other unreadable file keeps it.
    let denied = Err(std::io::Error::from(std::io::ErrorKind::PermissionDenied));
    assert_eq!(unreadable_line(&denied), DENIED);
    let eperm = Err(std::io::Error::from_raw_os_error(1));
    assert_eq!(unreadable_line(&eperm), DENIED);
    let other = Err(std::io::Error::from(std::io::ErrorKind::InvalidData));
    assert_eq!(unreadable_line(&other), UNREADABLE);
    assert_eq!(unreadable_line(&Ok(())), UNREADABLE);
    // A FIFO with no writer: the reopen mustn't wait for one.
    let root = root_with(None);
    rustix::fs::mkfifoat(
        rustix::fs::CWD,
        root.path().join("motd.yml"),
        rustix::fs::Mode::RUSR | rustix::fs::Mode::WUSR,
    )
    .expect("mkfifo");
    let (sent, received) = std::sync::mpsc::channel();
    let fifo = settings(root.path());
    sb_cli_core::spawn::thread(std::thread::Builder::new(), move || {
        sent.send(load(&fifo).line)
    })
    .expect("thread");
    let line = received.recv_timeout(Duration::from_secs(10));
    assert_eq!(line.expect("load returns").as_deref(), Some(UNREADABLE));
}

/// An unquoted credential that looks like a number or a boolean reads
/// as written, as sb-go's Go `string` fields read it (spec,
/// verification notes; M44): `0123` stays `0123`, not 83.
#[test]
fn an_unquoted_credential_reads_as_written() {
    let root = root_with(Some(
        "nzbget:\n  instances:\n    - name: 2024\n      url: http://nzbget:6789\n      user: 0x1F\n      password: 0123\n\
         sabnzbd:\n  instances:\n    - name: SABnzbd\n      url: http://sabnzbd:8080\n      apikey: true\n\
         plex:\n  instances:\n    - name: Plex\n      url: http://plex:32400\n      token: 1.50\n",
    ));
    let motd = load(&settings(root.path())).motd.expect("a model");
    let nzbget = &motd.apps[&App::Nzbget].instances[0];
    assert_eq!(nzbget.name, "2024");
    assert_eq!(nzbget.user.as_deref(), Some("0x1F"));
    assert_eq!(nzbget.password.as_deref(), Some("0123"));
    let sabnzbd = &motd.apps[&App::Sabnzbd].instances[0];
    assert_eq!(sabnzbd.apikey.as_deref(), Some("true"));
    let plex = &motd.apps[&App::Plex].instances[0];
    assert_eq!(plex.token.as_deref(), Some("1.50"));
}

/// Fields of another type than the schema's read as absent; a
/// non-mapping section is none.
#[test]
fn odd_values_read_as_absent() {
    let root = sb_config::tree::Node {
        line: 1,
        column: 1,
        data: Data::Mapping(Vec::new()),
        source: None,
    };
    assert_eq!(Motd::from_tree(&root), Motd::default());
    let node = |data| sb_config::tree::Node {
        line: 1,
        column: 1,
        data,
        source: None,
    };
    assert_eq!(
        text(&node(Data::Scalar(Value::Str("7".into())))).as_deref(),
        Some("7")
    );
    // A resolved scalar without its text (built by hand) reads none.
    assert_eq!(text(&node(Data::Scalar(Value::Bool(true)))), None);
    assert_eq!(text(&node(Data::Scalar(Value::Null))), None);
    assert_eq!(seconds(&node(Data::Scalar(Value::Int(-1)))), None);
    assert_eq!(seconds(&node(Data::Scalar(Value::Float(-0.5)))), None);
    assert_eq!(
        seconds(&node(Data::Scalar(Value::Float(f64::INFINITY)))),
        None
    );
    assert_eq!(seconds(&node(Data::Scalar(Value::Str("1".into())))), None);
    assert_eq!(
        seconds(&node(Data::Scalar(Value::Float(0.25)))),
        Some(Duration::from_millis(250))
    );
    assert!(flag(None));
    assert!(flag(Some(&node(Data::Scalar(Value::Bool(true))))));
    assert!(!flag(Some(&node(Data::Scalar(Value::Bool(false))))));
}
