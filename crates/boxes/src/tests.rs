use super::*;

#[test]
fn from_env_names_ubuntus_global_locations() {
    let lookup = Lookup::from_env();
    let file = Path::new("/etc/boxes/boxes-config"); // compared, never read
    assert_eq!(lookup.global_file, file);
    let dirs = [
        "/etc/xdg/boxes",         // compared, never read
        "/usr/local/share/boxes", // compared, never read
        "/usr/share/boxes",       // compared, never read
    ];
    assert_eq!(lookup.global_dirs, dirs.map(PathBuf::from));
}

#[test]
fn messages_past_their_limit_keep_a_count_and_the_last() {
    let mut msgs = Messages::new(String::new(), false);
    let long = "x".repeat(MAX_MESSAGES / 2);
    msgs.plain(&long);
    msgs.plain("second");
    assert_eq!(msgs.lines().len(), 2);
    msgs.plain(&long);
    assert_eq!(
        msgs.lines().len(),
        3,
        "one past: kept as the last, no count"
    );
    msgs.plain("third");
    msgs.plain("last");
    let lines = msgs.lines();
    assert_eq!(
        lines[2..],
        [
            format!("boxes: 2 more messages left out (sb keeps {MAX_MESSAGES} bytes of them)"),
            "boxes: last".to_owned()
        ]
    );
}

#[test]
fn a_failure_names_its_cause_and_files() {
    let mut msgs = Messages::new(String::new(), false);
    msgs.plain("first");
    msgs.plain("unknown box design -- x");
    let Error::Failed {
        code,
        stderr,
        detail,
    } = msgs.fail(1, &[PathBuf::from("a.cfg"), PathBuf::from("b.cfg")])
    else {
        panic!("a failure");
    };
    assert_eq!(
        (code, stderr.as_str()),
        (1, "boxes: first\nboxes: unknown box design -- x\n")
    );
    assert_eq!(
        detail,
        "boxes: unknown box design -- x (config files read: a.cfg, b.cfg)"
    );
    assert_eq!(
        Error::NoConfig.to_string(),
        "boxes: Can't find config file."
    );
}
