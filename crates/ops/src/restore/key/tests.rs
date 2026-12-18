use super::*;

/// Known SHA-1s (`printf <name> | sha1sum`): the empty name, ASCII,
/// and UTF-8 hashed as its bytes.
#[test]
fn the_key_is_the_names_lowercase_sha1_hex() {
    for (name, key) in [
        ("", "da39a3ee5e6b4b0d3255bfef95601890afd80709"),
        ("saltbox", "1a54fdb5d4243613b47942b76811eeff127f25e7"),
        ("Søren", "815df487277c3defdd86a6874a3a724411fb4f63"),
    ] {
        assert_eq!(user_key(name).as_str(), key, "{name:?}");
    }
}

/// The key never shows through `Debug` (a log record's `?key`).
#[test]
fn debug_hides_the_key() {
    let key = user_key("saltbox");
    let shown = format!("{key:?}");
    assert_eq!(shown, "UserKey([REDACTED])");
    assert!(!shown.contains(key.as_str()));
}
