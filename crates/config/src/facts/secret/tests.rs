use super::{is_secret, is_secret_key, is_secret_value};

#[test]
fn keys_naming_a_secret_word_are_secret_in_any_case() {
    for key in [
        "password",
        "PASS",
        "client_secret",
        "claim_token",
        "api_key",
        "ApiKey",
        "monkey",
        "rapid",
        "apprise",
        "Apprise",
        "oauth",
        "service_account_credentials",
        "webhook",
    ] {
        assert!(is_secret_key(key), "{key}");
    }
}

/// Every key Saltbox's and Sandbox's roles store through
/// `saltbox_facts` that holds a secret (researched 2026-11-18 at
/// Saltbox b3ddcd1 and Sandbox 98b7054), by role.
#[test]
fn the_saltbox_and_sandbox_fact_secrets_are_secret() {
    for key in [
        // Saltbox: arcane, authentik, plex, zerossl (traefik).
        "encryption_key",
        "secret_key",
        "api_token",
        "token",
        "kid",
        "hmacencoded",
        // Sandbox: bookstack, dockhand, homebox, n8n, teslamate, tofa,
        // tracearr; the others store `secret_key`.
        "app_key",
        "oidc_client_secret",
        "api_key_pepper",
        "runners_auth_token",
        "postgres_password",
        "setup_access_token",
        "session_signing_key",
        "jwt_secret",
        "cookie_secret",
        "claim_code",
    ] {
        assert!(is_secret_key(key), "{key}");
    }
}

/// The new names generalise: ACME EAB credentials however a role
/// spells them, HMAC keys and claim codes or tokens.
#[test]
fn eab_hmac_and_claim_names_are_secret() {
    for key in [
        "eab_kid",
        "EAB_KID",
        "zerossl-kid",
        "acme.eab",
        "eab_hmac",
        "hmac",
        "HMACEncoded",
        "claim",
        "plex_claim",
    ] {
        assert!(is_secret_key(key), "{key}");
    }
}

/// `kid` and `eab` count only as a whole word of the name, so words
/// that merely contain them stay visible.
#[test]
fn kid_and_eab_inside_other_words_are_not() {
    for key in [
        "kids",
        "skid",
        "kidney_count",
        "seabed",
        "agreeable",
        "seaboard_id",
    ] {
        assert!(!is_secret_key(key), "{key}");
    }
}

/// Plex's `client_identifier` (the one non-secret key those roles
/// store) and other plausible non-secret names stay visible.
#[test]
fn saltbox_non_secret_fact_names_are_not() {
    for key in [
        "client_identifier",
        "host",
        "port",
        "username",
        "user",
        "email",
        "path",
        "name",
        "instance",
        "enabled",
    ] {
        assert!(!is_secret_key(key), "{key}");
    }
}

#[test]
fn other_keys_are_not() {
    for key in ["url", "transcode_path", "enabled", "user", "cookie", ""] {
        assert!(!is_secret_key(key), "{key}");
    }
}

/// A URL with credentials in its user part or a secret-named query
/// parameter is secret, quoted or not; other URLs and plain text are
/// not.
#[test]
fn urls_with_credentials_are_secret() {
    for value in [
        "https://user:pw@example.test/",
        "https://token@example.test/",
        "mailto://someone:pw@example.test",
        "\"https://user:pw@example.test\"",
        "'https://example.test/hook?token=abc'",
        "https://example.test/x?api_key=abc&a=b",
        "https://user:pw@example.test # home",
        "https://account.example.test/c?sv=1&sig=abc",
    ] {
        assert!(is_secret_value(value), "{value}");
    }
    for value in [
        "https://example.test/",
        "https://example.test/x?page=2",
        "/mnt/local",
        "yes",
        "",
        "user: pw",
    ] {
        assert!(!is_secret_value(value), "{value}");
    }
}

#[test]
fn a_key_or_a_value_makes_it_secret() {
    assert!(is_secret("token", "abc"));
    assert!(is_secret("url", "https://u:p@example.test"));
    assert!(!is_secret("url", "https://example.test"));
    assert!(!is_secret("name", "demo"));
}
