use super::*;

/// The items by hand are regex's `\[[0-9]+\]`, each written `[]`, on
/// every short text of the characters that matter.
#[test]
fn the_items_are_the_patterns() {
    let pattern = regex::Regex::new(r"\[[0-9]+\]").expect("compiles");
    for text in crate::testing::texts(&["[", "]", "1", "23", "a", ".", "\u{FF16}"], 6) {
        let (ours, theirs) = (any_item(&text), pattern.replace_all(&text, "[]"));
        assert_eq!(ours, theirs, "{text:?}");
        // Borrowed when there is no item, as regex's.
        assert_eq!(
            matches!(ours, std::borrow::Cow::Borrowed(_)),
            matches!(theirs, std::borrow::Cow::Borrowed(_)),
            "{text:?}"
        );
    }
}

#[test]
fn the_credentials_and_passwords_are_secret() {
    for path in [
        "cloudflare.api",
        "cloudflare.scoped_token",
        "dockerhub.token",
    ] {
        assert!(is_secret(path, Some(Kind::String)), "{path}");
    }
    assert!(is_secret("user.pass", Some(Kind::Password)));
    assert!(is_secret("anything", Some(Kind::Password)));
    assert!(!is_secret("user.name", Some(Kind::String)));
    assert!(!is_secret("dockerhub.user", Some(Kind::String)));
    assert!(!is_secret("cloudflare.email", None));
    // A credential's key name, typed `string` and on no list.
    assert!(is_secret("newapp.instances[0].apikey", Some(Kind::String)));
    assert!(is_secret("newapp.client_secret", Some(Kind::String)));
}

/// The credentials the schemas type `string`, at any item of a list
/// (Task 60): motd.yml's tokens, API keys and passwords,
/// `backup_config.yml`'s restore password, accounts.yml's Apprise URL.
#[test]
fn string_typed_credentials_are_secret_by_path() {
    for path in [
        "plex.instances[0].token",
        "emby.instances[3].token",
        "sonarr.instances[12].apikey",
        "qbittorrent.instances[0].password",
        "backup.restore_service.pass",
        "apprise",
        "duckdns.token",
        "porkbun.secret_key",
        "cloudns.password",
        "netcup.api_password",
    ] {
        assert!(is_secret(path, Some(Kind::String)), "{path}");
    }
    // providers.yml's names and numbers aren't secret.
    for path in [
        "cloudns.client_id",
        "cloudns.email",
        "namedotcom.username",
        "namedotcom.server",
        "netcup.customer_number",
    ] {
        assert!(!is_secret(path, Some(Kind::String)), "{path}");
    }
    assert!(!is_secret("plex.instances[0].name", Some(Kind::String)));
    assert!(!is_secret("nzbget.instances[0].user", Some(Kind::String)));
    assert!(!is_secret(
        "backup.restore_service.user",
        Some(Kind::String)
    ));
    // Only `[n]` items match the list; such paths are still secret
    // by their key's name.
    for path in ["plex.instances.token[", "plex.instances[x].token"] {
        assert!(!SECRET_PATHS.contains(&any_item(path).as_ref()), "{path}");
        assert!(is_secret(path, Some(Kind::String)), "{path}");
    }
}

#[test]
fn items_are_read_as_any_item() {
    assert_eq!(any_item("a[0].b[12][3]"), "a[].b[][]");
    assert_eq!(any_item("a.b"), "a.b");
    assert_eq!(any_item("a[x]"), "a[x]");
    assert_eq!(any_item("a[1"), "a[1");
}

#[test]
fn the_key_name_is_the_last_key_without_items() {
    assert_eq!(key_name("user[0].pass[1]"), "pass");
    assert_eq!(key_name("pass"), "pass");
    assert_eq!(key_name("a.b"), "b");
    let names: std::collections::BTreeSet<_> = credential_names().collect();
    assert_eq!(
        names.into_iter().collect::<Vec<_>>(),
        [
            "api",
            "api_key",
            "api_password",
            "api_secret",
            "api_token",
            "api_url",
            "api_user",
            "apikey",
            "apprise",
            "pass",
            "password",
            "scoped_token",
            "secret_key",
            "token"
        ]
    );
}

#[test]
fn a_secret_is_shown_redacted() {
    assert_eq!(shown("hunter2", true), "[REDACTED]");
    assert_eq!(shown("plain", false), "plain");
}

#[test]
fn hide_takes_out_every_long_secret() {
    assert_eq!(
        hide("bad token s3cret-token.", "s3cret-token"),
        "bad token [REDACTED]."
    );
    assert_eq!(
        hide("xs3cret-tokenx and s3cret-token", "s3cret-token"),
        "x[REDACTED]x and [REDACTED]"
    );
    assert_eq!(hide("dckr_pat_abcd", "dckr_pat_abc"), "[REDACTED]d");
    // Eight characters is long: taken out inside a word too.
    assert_eq!(hide("xabcdefghx", "abcdefgh"), "x[REDACTED]x");
    assert_eq!(hide("xabcdefgx", "abcdefg"), "xabcdefgx");
}

#[test]
fn hide_takes_out_a_short_secret_only_as_a_word() {
    assert_eq!(
        hide("Incorrect token t. here", "t"),
        "Incorrect token [REDACTED]. here"
    );
    assert_eq!(hide("aa aa", "aa"), "[REDACTED] [REDACTED]");
    assert_eq!(hide("a-aa_aa", "aa"), "a-aa_aa");
    assert_eq!(hide("x", ""), "x");
}

#[test]
fn secret_paths_table_is_strictly_sorted_for_binary_search() {
    assert!(SECRET_PATHS.windows(2).all(|w| w[0] < w[1]));
}
