use super::*;
use crate::scalar::Value;
use crate::tree::Data;

fn node(data: Data) -> Node {
    Node {
        line: 1,
        column: 1,
        data,
        source: None,
    }
}

fn s(text: &str) -> Node {
    node(Data::Scalar(Value::Str(text.to_string())))
}

fn int(i: i128) -> Node {
    node(Data::Scalar(Value::Int(i)))
}

fn float(f: f64) -> Node {
    node(Data::Scalar(Value::Float(f)))
}

fn boolean(b: bool) -> Node {
    node(Data::Scalar(Value::Bool(b)))
}

fn null() -> Node {
    node(Data::Scalar(Value::Null))
}

/// A mapping node from a YAML text.
fn yaml(text: &str) -> Node {
    let root = crate::parse::parse("t.yml", text).expect("parses");
    crate::tree::build("t.yml", &root, &|_| false).expect("builds")
}

fn saltbox() -> Saltbox {
    Saltbox::with_zoneinfo(Vec::new())
}

/// The validator's verdict on `value` (parent: an empty mapping).
fn verdict(validator: Validator, value: &Node) -> Verdict {
    saltbox().validate(validator, value, &yaml("{}"), false)
}

fn valid(validator: Validator, value: &Node) {
    assert_eq!(
        verdict(validator, value),
        Verdict::Valid,
        "{validator:?} {value:?}"
    );
}

fn invalid(validator: Validator, value: &Node) -> String {
    match verdict(validator, value) {
        Verdict::Invalid(message) => message,
        other => panic!("{validator:?} {value:?}: {other:?}"),
    }
}

// sb-go's TestValidateAnsibleBool.
#[test]
fn ansible_booleans() {
    for text in [
        "yes", "YES", "true", "TRUE", "on", "ON", "1", "no", "NO", "false", "FALSE", "off", "OFF",
        "0",
    ] {
        valid(Validator::ValidateAnsibleBool, &s(text));
    }
    valid(Validator::ValidateAnsibleBool, &boolean(true));
    valid(Validator::ValidateAnsibleBool, &boolean(false));
    assert_eq!(
        invalid(Validator::ValidateAnsibleBool, &s("maybe")),
        "must be a valid Ansible boolean (yes/no, true/false, on/off, 1/0), got: maybe"
    );
    assert_eq!(
        invalid(Validator::ValidateAnsibleBool, &int(123)),
        "ansible boolean must be a string or boolean, got: int"
    );
    assert_eq!(
        invalid(Validator::ValidateAnsibleBool, &null()),
        "ansible boolean must be a string or boolean, got: <nil>"
    );
    // Not trimmed here (sb-go trims only for required_when_true).
    assert!(invalid(Validator::ValidateAnsibleBool, &s(" yes")).contains("got:  yes"));
}

// sb-go's TestValidateCronTime.
#[test]
fn cron_times() {
    for text in [
        "annually", "daily", "hourly", "monthly", "reboot", "weekly", "yearly", "DAILY",
    ] {
        valid(Validator::ValidateCronTime, &s(text));
    }
    assert_eq!(
        invalid(Validator::ValidateCronTime, &s("invalid")),
        "must be a valid Ansible cron special time (annually, daily, hourly, monthly, reboot, weekly, yearly), got: invalid"
    );
    assert_eq!(
        invalid(Validator::ValidateCronTime, &int(123)),
        "cron time must be a string"
    );
}

// sb-go's TestValidateSubdomain and TestValidateSubdomainCharacters.
#[test]
fn subdomains() {
    for text in ["app", "app123", "my-app", "MyApp", &"a".repeat(63)] {
        valid(Validator::ValidateSubdomain, &s(text));
    }
    let cases = [
        (
            "-app",
            "subdomain must start with a letter or number, not '-'",
        ),
        (
            "app-",
            "subdomain must end with a letter or number, not '-'",
        ),
        (
            "my--app",
            "subdomain cannot contain consecutive hyphens at position 4",
        ),
        (
            "my_app",
            "subdomain contains invalid character '_' at position 3. Only letters, numbers, and hyphens are allowed",
        ),
        (
            "my app",
            "subdomain contains invalid character ' ' at position 3. Only letters, numbers, and hyphens are allowed",
        ),
        ("", "subdomain cannot be empty"),
    ];
    for (text, message) in cases {
        assert_eq!(
            invalid(Validator::ValidateSubdomain, &s(text)),
            message,
            "{text}"
        );
    }
    assert_eq!(
        invalid(Validator::ValidateSubdomain, &s(&"a".repeat(64))),
        "subdomain cannot be longer than 63 characters, got 64"
    );
    assert_eq!(
        invalid(Validator::ValidateSubdomain, &int(1)),
        "subdomain must be a string"
    );
}

#[test]
fn hostnames() {
    valid(Validator::ValidateHostname, &s("example.com"));
    valid(Validator::ValidateHostname, &s("a-b.example.co.uk"));
    assert_eq!(
        invalid(Validator::ValidateHostname, &s("-bad.com")),
        "invalid hostname format"
    );
    assert_eq!(
        invalid(Validator::ValidateHostname, &s("a--b.example.com")),
        "invalid characters in hostname label 1 ('a--b'): subdomain cannot contain consecutive hyphens at position 3"
    );
    assert_eq!(
        invalid(Validator::ValidateHostname, &int(1)),
        "hostname must be a string"
    );
}

/// sb-go joins a relative path with the working directory, which then
/// always looks absolute: only a non-string fails.
#[test]
fn directory_paths() {
    valid(Validator::ValidateDirectoryPath, &s("/mnt/local"));
    valid(Validator::ValidateDirectoryPath, &s("relative/dir"));
    assert_eq!(
        invalid(Validator::ValidateDirectoryPath, &int(1)),
        "directory path must be a string"
    );
}

// sb-go's TestValidateURL.
#[test]
fn urls() {
    for text in [
        "https://example.com",
        "http://example.com",
        "https://example.com/path/to/resource",
        "https://example.com?key=value",
        "",
    ] {
        valid(Validator::ValidateUrl, &s(text));
    }
    valid(Validator::ValidateUrl, &null());
    assert_eq!(
        invalid(Validator::ValidateUrl, &s("example.com")),
        "must be a valid URL format (e.g., https://example.com)"
    );
    assert_eq!(
        invalid(Validator::ValidateUrl, &s("https://example.com/<script>")),
        "contains invalid character '<' at position 21. URLs can only contain letters, numbers, and these special characters: -._~!*'();:@&=+$,/?#[]%"
    );
    assert_eq!(
        invalid(Validator::ValidateUrl, &int(123)),
        "must be a string"
    );
}

#[test]
fn rclone_templates() {
    for text in ["dropbox", "Google", "SFTP", "nfs"] {
        valid(Validator::ValidateRcloneTemplate, &s(text));
    }
    let dir = tempfile::tempdir().expect("temp dir");
    let file = dir.path().join("template.conf");
    std::fs::write(&file, "x").expect("write");
    valid(
        Validator::ValidateRcloneTemplate,
        &s(&file.display().to_string()),
    );
    let missing = dir.path().join("missing.conf").display().to_string();
    assert_eq!(
        invalid(Validator::ValidateRcloneTemplate, &s(&missing)),
        format!("rclone template file not found: {missing}")
    );
    assert_eq!(
        invalid(Validator::ValidateRcloneTemplate, &s("relative.conf")),
        "must be one of 'dropbox', 'google', 'sftp', 'nfs', or a valid absolute file path, got: relative.conf"
    );
    assert_eq!(
        invalid(Validator::ValidateRcloneTemplate, &int(1)),
        "rclone template must be a string"
    );
}

// sb-go's TestIsValidSSHKey and TestValidateSSHKeyOrURL.
#[test]
fn ssh_keys_or_urls() {
    for text in [
        "ssh-rsa AAAAB3NzaC1yc2E user@host",
        "sk-ecdsa-sha2-nistp256@openssh.com AAAA",
        "ssh-xmss@openssh.com AAAA",
        "rsa-sha2-512 AAAA",
        "no-pty,command=\"x\" ssh-ed25519 AAAA comment",
        "ecdsa-sha2-nistp256 AAAA",
        "https://github.com/user.keys",
        "file:///root/.ssh/key.pub",
        "# a comment\nssh-ed25519 AAAA\n\nssh-rsa BBBB",
        "",
    ] {
        valid(Validator::ValidateSshKeyOrUrl, &s(text));
    }
    valid(Validator::ValidateSshKeyOrUrl, &null());
    for text in [
        "ssh-rsa",
        "ssh-unknown AAAA",
        "ssh-ed25519 AAAA\nnot a key",
        "# only a comment",
    ] {
        assert_eq!(
            invalid(Validator::ValidateSshKeyOrUrl, &s(text)),
            "must be a valid SSH public key or URL",
            "{text}"
        );
    }
    assert_eq!(
        invalid(Validator::ValidateSshKeyOrUrl, &int(1)),
        "must be a string"
    );
}

// sb-go's TestValidatePasswordStrength.
#[test]
fn passwords() {
    valid(
        Validator::ValidatePasswordStrength,
        &s("a-long-enough-password"),
    );
    valid(Validator::ValidatePasswordStrength, &s("short"));
    assert_eq!(
        invalid(Validator::ValidatePasswordStrength, &s("")),
        "password cannot be empty"
    );
    assert_eq!(
        invalid(Validator::ValidatePasswordStrength, &int(1)),
        "password must be a string"
    );
}

#[test]
fn short_passwords_warn() {
    let saltbox = saltbox();
    assert_eq!(
        saltbox.password_warning(&s("short")).as_deref(),
        Some(
            "Password is shorter than 12 characters (5). It's recommended to use a stronger password as some automated application setup flows may require it (Portainer skips user setup as an example)."
        )
    );
    assert_eq!(saltbox.password_warning(&s("twelve-chars")), None);
    assert_eq!(saltbox.password_warning(&s("")), None);
    assert_eq!(saltbox.password_warning(&int(1)), None);
}

// sb-go's TestValidateWholeNumber.
#[test]
fn whole_numbers() {
    for value in [
        int(42),
        int(0),
        int(-10),
        s("42"),
        s("0"),
        s("-10"),
        float(42.0),
    ] {
        valid(Validator::ValidateWholeNumber, &value);
    }
    assert_eq!(
        invalid(Validator::ValidateWholeNumber, &float(42.5)),
        "must be a whole number (integer), got: 42.5 (has decimal part)"
    );
    // Through int64 as Rust's saturating cast gives it: whole numbers
    // from -2^63 to 2^63 pass; beyond, NaN and infinities don't.
    for value in [
        float(9_223_372_036_854_775_808.0),
        float(-9_223_372_036_854_775_808.0),
        float(-0.0),
    ] {
        valid(Validator::ValidateWholeNumber, &value);
    }
    for value in [
        float(1e20),
        float(-1e20),
        float(f64::INFINITY),
        float(f64::NEG_INFINITY),
        float(f64::NAN),
    ] {
        let _ = invalid(Validator::ValidateWholeNumber, &value);
    }
    assert_eq!(
        invalid(Validator::ValidateWholeNumber, &s("abc")),
        "must be a whole number (integer), got: abc"
    );
    assert_eq!(
        invalid(Validator::ValidateWholeNumber, &s("42.5")),
        "must be a whole number (integer), got: 42.5"
    );
    assert_eq!(
        invalid(Validator::ValidateWholeNumber, &boolean(true)),
        "must be a whole number (integer), got: true (type: bool)"
    );
}

/// NaN and +Inf aren't numbers above 0 a value can use: refused, as
/// -Inf is, in Go's `%f`; sb-go's `<= 0` passed them (config spec,
/// Differences). At the edge, 0.0 is refused and the smallest
/// positive float passes.
#[test]
fn positive_numbers_refuse_nan_and_infinity() {
    assert_eq!(
        invalid(Validator::ValidatePositiveNumber, &float(0.0)),
        "must be greater than 0, got: 0.000000"
    );
    valid(Validator::ValidatePositiveNumber, &float(f64::MIN_POSITIVE));
    assert_eq!(
        invalid(Validator::ValidatePositiveNumber, &float(f64::NAN)),
        "must be greater than 0, got: NaN"
    );
    assert_eq!(
        invalid(Validator::ValidatePositiveNumber, &float(f64::INFINITY)),
        "must be greater than 0, got: +Inf"
    );
    assert_eq!(
        invalid(Validator::ValidatePositiveNumber, &float(f64::NEG_INFINITY)),
        "must be greater than 0, got: -Inf"
    );
}

// sb-go's TestValidatePositiveNumber.
#[test]
fn positive_numbers() {
    for value in [int(42), float(2.5), s("100")] {
        valid(Validator::ValidatePositiveNumber, &value);
    }
    assert_eq!(
        invalid(Validator::ValidatePositiveNumber, &int(0)),
        "must be greater than 0, got: 0"
    );
    assert_eq!(
        invalid(Validator::ValidatePositiveNumber, &int(-5)),
        "must be greater than 0, got: -5"
    );
    assert_eq!(
        invalid(Validator::ValidatePositiveNumber, &float(-2.5)),
        "must be greater than 0, got: -2.500000"
    );
    assert_eq!(
        invalid(Validator::ValidatePositiveNumber, &s("0")),
        "must be greater than 0, got: 0"
    );
    assert_eq!(
        invalid(Validator::ValidatePositiveNumber, &s("-10")),
        "must be greater than 0, got: -10"
    );
    assert_eq!(
        invalid(Validator::ValidatePositiveNumber, &s("abc")),
        "must be a valid number, got: abc"
    );
    assert_eq!(
        invalid(Validator::ValidatePositiveNumber, &boolean(true)),
        "must be a number, got: bool"
    );
    // Past i64, yaml.v3 decodes a uint64, which sb-go's switch doesn't take.
    assert_eq!(
        invalid(
            Validator::ValidatePositiveNumber,
            &int(9_223_372_036_854_775_808)
        ),
        "must be a number, got: uint64"
    );
}

/// A zoneinfo directory under `root` holding the fixture zone as `name`.
fn zoneinfo_with(root: &std::path::Path, name: &str) -> PathBuf {
    let fixture = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/zoneinfo/Europe/London");
    let path = root.join(name);
    std::fs::create_dir_all(path.parent().expect("parent")).expect("dirs");
    std::fs::copy(fixture, &path).expect("copy");
    root.to_path_buf()
}

fn timezone(dirs: Vec<PathBuf>, text: &str) -> Verdict {
    Saltbox::with_zoneinfo(dirs).validate(Validator::ValidateTimezone, &s(text), &yaml("{}"), false)
}

/// Decision 7: Go's `LoadLocation` over the given places.
#[test]
fn timezones_follow_load_location() {
    let first = tempfile::tempdir().expect("temp dir");
    let second = tempfile::tempdir().expect("temp dir");
    let dirs = vec![
        zoneinfo_with(first.path(), "Europe/London"),
        zoneinfo_with(second.path(), "posix/America/New_York"),
    ];
    for text in [
        "auto",
        "AUTO",
        "UTC",
        "Local",
        "",
        "Europe/London",
        "posix/America/New_York",
    ] {
        assert_eq!(timezone(dirs.clone(), text), Verdict::Valid, "{text}");
    }
    for text in [
        "europe/london",
        "Mars/Olympus",
        "../Europe/London",
        "/Europe/London",
        "\\Europe",
        "Europe",
    ] {
        assert_eq!(
            timezone(dirs.clone(), text),
            Verdict::Invalid(format!("invalid timezone: {text}")),
            "{text}"
        );
    }
    assert_eq!(
        Saltbox::with_zoneinfo(dirs).validate(
            Validator::ValidateTimezone,
            &int(1),
            &yaml("{}"),
            false
        ),
        Verdict::Invalid("timezone must be a string".into())
    );
}

/// A file that isn't `TZif` (or is too big) moves on to the next place.
#[test]
fn a_bad_zone_file_moves_on_to_the_next_place() {
    let first = tempfile::tempdir().expect("temp dir");
    std::fs::write(first.path().join("zone.tab"), "not tzif").expect("write");
    std::fs::create_dir_all(first.path().join("Europe")).expect("dir");
    std::fs::write(first.path().join("Europe/Paris"), "not tzif").expect("write");
    let second = tempfile::tempdir().expect("temp dir");
    let dirs = vec![
        first.path().to_path_buf(),
        zoneinfo_with(second.path(), "Europe/Paris"),
    ];
    assert_eq!(timezone(dirs.clone(), "Europe/Paris"), Verdict::Valid);
    assert_eq!(
        timezone(dirs, "zone.tab"),
        Verdict::Invalid("invalid timezone: zone.tab".into())
    );
}

/// A FIFO where a zone is looked for moves on to the next place
/// without blocking; a link to a zone file is followed, as Go's
/// `LoadLocation` follows it.
#[test]
fn a_fifo_zone_moves_on_without_blocking_and_a_link_is_followed() {
    let first = tempfile::tempdir().expect("temp dir");
    std::fs::create_dir_all(first.path().join("Europe")).expect("dir");
    rustix::fs::mknodat(
        rustix::fs::CWD,
        first.path().join("Europe/Paris"),
        rustix::fs::FileType::Fifo,
        rustix::fs::Mode::from_raw_mode(0o600),
        0,
    )
    .expect("mkfifo");
    let second = tempfile::tempdir().expect("temp dir");
    let second = zoneinfo_with(second.path(), "Europe/Paris");
    std::os::unix::fs::symlink("Paris", second.join("Europe/Lisbon")).expect("link");
    let dirs = vec![first.path().to_path_buf(), second];
    let (sent, received) = std::sync::mpsc::channel();
    let _checker = std::thread::spawn(move || {
        let _ = sent.send([
            timezone(dirs.clone(), "Europe/Paris"),
            timezone(dirs, "Europe/Lisbon"),
        ]);
    });
    let verdicts = received
        .recv_timeout(std::time::Duration::from_secs(20))
        .expect("the check ended without blocking");
    assert_eq!(verdicts, [Verdict::Valid, Verdict::Valid]);
}

/// The places: `ZONEINFO` when it names a directory, then Go's four.
#[test]
fn the_places_are_go_s() {
    let dir = tempfile::tempdir().expect("temp dir");
    let places = Saltbox::zoneinfo_places(Some(dir.path().as_os_str().to_owned()));
    assert_eq!(
        places,
        [
            dir.path().to_path_buf(),
            PathBuf::from("/usr/share/zoneinfo/"),
            PathBuf::from("/usr/share/lib/zoneinfo/"),
            PathBuf::from("/usr/lib/locale/TZ/"),
            PathBuf::from("/etc/zoneinfo"),
        ]
    );
    assert_eq!(Saltbox::zoneinfo_places(None).len(), 4);
    assert_eq!(Saltbox::zoneinfo_places(Some("".into())).len(), 4);
    // A zip (or anything not a directory) isn't read (a listed difference).
    let zip = dir.path().join("zoneinfo.zip");
    std::fs::write(&zip, "PK").expect("write");
    assert_eq!(
        Saltbox::zoneinfo_places(Some(zip.into_os_string())).len(),
        4
    );
}

/// A secret is never echoed: `[REDACTED]` in its place, in every
/// message that would show the value or a piece of it.
#[test]
fn a_secret_is_not_echoed() {
    let saltbox = saltbox();
    let secret = |validator: Validator, value: &Node| match saltbox.validate(
        validator,
        value,
        &yaml("{}"),
        true,
    ) {
        Verdict::Invalid(message) => message,
        other => panic!("{validator:?}: {other:?}"),
    };
    let cases = [
        (
            Validator::ValidateAnsibleBool,
            s("hunter2"),
            "must be a valid Ansible boolean (yes/no, true/false, on/off, 1/0), got: [REDACTED]",
        ),
        (
            Validator::ValidateCronTime,
            s("hunter2"),
            "must be a valid Ansible cron special time (annually, daily, hourly, monthly, reboot, weekly, yearly), got: [REDACTED]",
        ),
        (
            Validator::ValidateRcloneTemplate,
            s("hunter2"),
            "must be one of 'dropbox', 'google', 'sftp', 'nfs', or a valid absolute file path, got: [REDACTED]",
        ),
        (
            Validator::ValidateRcloneTemplate,
            s("/no/such/hunter2"),
            "rclone template file not found: [REDACTED]",
        ),
        (
            Validator::ValidateTimezone,
            s("hunter2"),
            "invalid timezone: [REDACTED]",
        ),
        (
            Validator::ValidateSubdomain,
            s("hunt:er2"),
            "subdomain contains invalid character '[REDACTED]' at position 5. Only letters, numbers, and hyphens are allowed",
        ),
        (
            Validator::ValidateHostname,
            s("hu--nter.example.com"),
            "invalid characters in hostname label 1 ('[REDACTED]'): subdomain cannot contain consecutive hyphens at position 4",
        ),
        (
            Validator::ValidateUrl,
            s("https://x/hunter<2"),
            "contains invalid character '[REDACTED]' at position 17. URLs can only contain letters, numbers, and these special characters: -._~!*'();:@&=+$,/?#[]%",
        ),
        (
            Validator::ValidateWholeNumber,
            s("hunter2"),
            "must be a whole number (integer), got: [REDACTED]",
        ),
        (
            Validator::ValidateWholeNumber,
            float(1.5),
            "must be a whole number (integer), got: [REDACTED] (has decimal part)",
        ),
        (
            Validator::ValidateWholeNumber,
            boolean(true),
            "must be a whole number (integer), got: [REDACTED] (type: bool)",
        ),
        (
            Validator::ValidatePositiveNumber,
            s("hunter2"),
            "must be a valid number, got: [REDACTED]",
        ),
        (
            Validator::ValidatePositiveNumber,
            int(-7),
            "must be greater than 0, got: [REDACTED]",
        ),
        (
            Validator::ValidatePositiveNumber,
            float(-1.5),
            "must be greater than 0, got: [REDACTED]",
        ),
    ];
    for (validator, value, message) in cases {
        assert_eq!(secret(validator, &value), message, "{validator:?}");
    }
}

/// A ready section's login is carried, and its debug output (derived
/// through `Credentials`) shows no secret.
#[test]
fn a_ready_section_debugs_without_its_secrets() {
    let saltbox = saltbox();
    let parent = yaml("user:\n  domain: example.com\n");
    for (validator, section) in [
        (
            Validator::ValidateCloudflareConfig,
            "scoped_token: hunter2\n",
        ),
        (
            Validator::ValidateCloudflareConfig,
            "api: hunter2\nemail: me@example.com\n",
        ),
        (
            Validator::ValidateDockerhubConfig,
            "user: me\ntoken: hunter2\n",
        ),
    ] {
        let shown = format!(
            "{:?}",
            saltbox.credentials(validator, &yaml(section), &parent)
        );
        assert!(shown.starts_with("Ready("), "{shown}");
        assert!(!shown.contains("hunter2"), "{shown}");
        assert!(!shown.contains("me@example.com"), "{shown}");
    }
    let login = DockerhubLogin {
        user: "me".into(),
        token: "hunter2".into(),
    };
    assert_eq!(format!("{login:?}"), r#"DockerhubLogin { user: "me", .. }"#);
}

// sb-go's TestParseCloudflareCredentials, and the structure checks.
#[test]
fn cloudflare_structure() {
    let saltbox = saltbox();
    let parent = yaml("user:\n  domain: example.com\n");
    let check = |section: &str| {
        saltbox.credentials(Validator::ValidateCloudflareConfig, &yaml(section), &parent)
    };
    assert_eq!(check("{}"), Credentials::Missing);
    let cloudflare = |credentials| {
        Credentials::Ready(Login::Cloudflare {
            credentials,
            domain: "example.com".into(),
        })
    };
    assert_eq!(
        check("scoped_token: token\n"),
        cloudflare(cloudflare::Credentials::Token("token".into()))
    );
    assert_eq!(
        check("api: key\nemail: me@example.com\n"),
        cloudflare(cloudflare::Credentials::Global {
            key: "key".into(),
            email: "me@example.com".into()
        })
    );
    assert_eq!(check("api: ''\nemail: ''\n"), Credentials::Missing);
    for (section, message) in [
        (
            "api: key\n",
            "both 'api' and 'email' must be provided together",
        ),
        (
            "email: me@example.com\n",
            "both 'api' and 'email' must be provided together",
        ),
        (
            "scoped_token: t\napi: k\nemail: e\n",
            "'scoped_token' cannot be combined with 'api' or 'email'",
        ),
        (
            "scoped_token: t\nemail: e\n",
            "'scoped_token' cannot be combined with 'api' or 'email'",
        ),
    ] {
        assert_eq!(
            check(section),
            Credentials::Invalid(message.into()),
            "{section}"
        );
    }
    assert_eq!(
        saltbox.credentials(Validator::ValidateCloudflareConfig, &s("token"), &parent),
        Credentials::Invalid("cloudflare config must be an object".into())
    );
    let section = yaml("scoped_token: t\n");
    assert_eq!(
        saltbox.credentials(
            Validator::ValidateCloudflareConfig,
            &section,
            &yaml("other: 1\n")
        ),
        Credentials::Invalid("user config is required for Cloudflare validation".into())
    );
    assert_eq!(
        saltbox.credentials(
            Validator::ValidateCloudflareConfig,
            &section,
            &yaml("user:\n  name: x\n")
        ),
        Credentials::Invalid("user domain is required for Cloudflare validation".into())
    );
}

#[test]
fn dockerhub_structure() {
    let saltbox = saltbox();
    let check =
        |value: &Node| saltbox.credentials(Validator::ValidateDockerhubConfig, value, &yaml("{}"));
    assert_eq!(check(&yaml("{}")), Credentials::Missing);
    assert_eq!(
        check(&yaml("user: u\ntoken: t\n")),
        Credentials::Ready(Login::Dockerhub(DockerhubLogin {
            user: "u".into(),
            token: "t".into()
        }))
    );
    assert_eq!(
        check(&yaml("user: u\n")),
        Credentials::Invalid("both 'user' and 'token' must be provided together".into())
    );
    assert_eq!(
        check(&yaml("token: 5\n")),
        Credentials::Missing,
        "a non-string token counts as unset, as sb-go's getNonEmptyString"
    );
    assert_eq!(
        check(&s("x")),
        Credentials::Invalid("dockerhub config must be an object".into())
    );
}

/// Go's `%v` and `%T` in "got: %v (type: %T)": maps sorted by key,
/// slices spaced, null `<nil>`, past i64 a `uint64`.
#[test]
fn whole_number_prints_values_as_go() {
    assert_eq!(
        invalid(
            Validator::ValidateWholeNumber,
            &yaml("a: 1\na b: 3\na-: 2.5\n")
        ),
        "must be a whole number (integer), got: map[a:1 a b:3 a-:2.5] (type: map[string]interface {})"
    );
    assert_eq!(
        invalid(
            Validator::ValidateWholeNumber,
            &yaml("l: [x, 2]\n").get("l").expect("l").clone()
        ),
        "must be a whole number (integer), got: [x 2] (type: []interface {})"
    );
    assert_eq!(
        invalid(Validator::ValidateWholeNumber, &null()),
        "must be a whole number (integer), got: <nil> (type: <nil>)"
    );
    assert_eq!(
        invalid(
            Validator::ValidateAnsibleBool,
            &int(9_223_372_036_854_775_808)
        ),
        "ansible boolean must be a string or boolean, got: uint64"
    );
}

/// Go's `strings.ToLower` turns `İ` into a plain `i` (Rust adds a dot).
#[test]
fn words_lowercase_as_go() {
    valid(Validator::ValidateCronTime, &s("DAİLY"));
}

/// sb-go's own cases: a lone word and an `@` aren't keys or labels.
#[test]
fn more_of_sb_go_s_cases() {
    assert_eq!(
        invalid(Validator::ValidateSshKeyOrUrl, &s("not-a-key")),
        "must be a valid SSH public key or URL"
    );
    assert!(invalid(Validator::ValidateSubdomain, &s("my@app")).contains("'@' at position 3"));
    // Lengths are bytes: 32 two-byte characters are 64.
    assert_eq!(
        invalid(Validator::ValidateSubdomain, &s(&"é".repeat(32))),
        "subdomain cannot be longer than 63 characters, got 64"
    );
    assert_eq!(
        invalid(Validator::ValidatePositiveNumber, &float(f64::NEG_INFINITY)),
        "must be greater than 0, got: -Inf"
    );
}

/// A zone file over 10 MB (Go's limit) moves on to the next place.
#[test]
fn an_oversized_zone_file_moves_on() {
    let first = tempfile::tempdir().expect("temp dir");
    let big = std::fs::File::create(first.path().join("Big")).expect("create");
    big.set_len((10 << 20) + 1).expect("size");
    assert_eq!(
        timezone(vec![first.path().to_path_buf()], "Big"),
        Verdict::Invalid("invalid timezone: Big".into())
    );
    let second = tempfile::tempdir().expect("temp dir");
    let dirs = vec![
        first.path().to_path_buf(),
        zoneinfo_with(second.path(), "Big"),
    ];
    assert_eq!(timezone(dirs, "Big"), Verdict::Valid);
}

/// Go reads a `ZONEINFO` ending in `.zip` as a zip, even a directory:
/// sb skips it (a zip isn't read, a listed difference).
#[test]
fn a_zip_named_zoneinfo_is_skipped() {
    let dir = tempfile::tempdir().expect("temp dir");
    let zip_dir = dir.path().join("zones.zip");
    std::fs::create_dir(&zip_dir).expect("dir");
    assert_eq!(
        Saltbox::zoneinfo_places(Some(zip_dir.into_os_string())).len(),
        4
    );
}

/// With a trailing slash the name no longer ends in `.zip`: Go reads
/// the directory, and so does sb.
#[test]
fn a_zip_name_with_a_slash_is_a_directory() {
    let dir = tempfile::tempdir().expect("temp dir");
    let zip_dir = dir.path().join("zones.zip");
    std::fs::create_dir(&zip_dir).expect("dir");
    let mut slashed = zip_dir.into_os_string();
    slashed.push("/");
    assert_eq!(Saltbox::zoneinfo_places(Some(slashed)).len(), 5);
}

/// `..` and an absolute name are refused before any file is read: a
/// real zone file they would reach doesn't count.
#[test]
fn traversal_never_reaches_a_zone_file() {
    let root = tempfile::tempdir().expect("temp dir");
    let inner = root.path().join("zoneinfo");
    std::fs::create_dir(&inner).expect("dir");
    zoneinfo_with(root.path(), "Europe/London");
    let dirs = vec![inner];
    assert_eq!(
        timezone(dirs.clone(), "../Europe/London"),
        Verdict::Invalid("invalid timezone: ../Europe/London".into())
    );
    let absolute = root.path().join("Europe/London").display().to_string();
    assert_eq!(
        timezone(dirs, &absolute),
        Verdict::Invalid(format!("invalid timezone: {absolute}"))
    );
}

/// Go's 10 MB limit, at the boundary: exactly 10 MB is read, a byte
/// more isn't.
#[test]
fn the_zone_file_limit_is_exact() {
    let fixture = std::fs::read(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/zoneinfo/Europe/London"),
    )
    .expect("fixture");
    let dir = tempfile::tempdir().expect("temp dir");
    for (name, size) in [("Fits", 10usize << 20), ("Over", (10 << 20) + 1)] {
        let mut data = fixture.clone();
        data.resize(size, b'\n');
        std::fs::write(dir.path().join(name), data).expect("write");
    }
    let dirs = vec![dir.path().to_path_buf()];
    let fits = timezone(dirs.clone(), "Fits");
    let over = timezone(dirs, "Over");
    assert_eq!(over, Verdict::Invalid("invalid timezone: Over".into()));
    assert_eq!(
        fits,
        Verdict::Valid,
        "jiff takes trailing data after the footer"
    );
}
