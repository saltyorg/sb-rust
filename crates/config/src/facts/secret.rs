//! Which values hold a secret, for text that leaves the screen: the key's
//! name (proto-facts `looks_secret`), or a value that is a URL carrying
//! credentials. validate-config masks by the key-name half, on its
//! schemas' fields and off them (config spec, "Secrets"), and sb-config's
//! logged URLs mask such query values (`http::loggable_url`). The screens
//! no longer mask (the maintainer, 2026-11-18; tui spec, "Keys: one map
//! for every screen", "Secrets: where masking stays"), so the value half
//! has no caller now; it stays for output meant for sharing. Masking too
//! much is harmless; a secret under another name is quoted until the list
//! grows (tui spec, Known limits).

/// The words that make a key secret, in any case: the fact editor's
/// five, then `apprise` (its URLs carry tokens), `auth`, `credential` and
/// `hook` (the maintainer, 2026-11-17; validate-config's credential
/// names have the last ones), then `hmac` (`ZeroSSL`'s `hmacencoded`, an
/// ACME EAB HMAC key) and `claim` (Sandbox tracearr's `claim_code`, which
/// claims the first admin account; Plex's claim tokens).
const SECRET_WORDS: [&str; 11] = [
    "pass",
    "secret",
    "token",
    "key",
    "api",
    "apprise",
    "auth",
    "credential",
    "hook",
    "hmac",
    "claim",
];

/// The words that make a key secret only as a whole word of its name
/// (split at every character that isn't a letter or a digit), because
/// they sit inside common words (`kids`, `seabed`): `kid` (`ZeroSSL`'s
/// EAB key id, half of the ACME credential) and `eab`, for an ACME EAB
/// credential however a role spells it (`eab`, `eab_id`).
const SECRET_NAME_WORDS: [&str; 2] = ["kid", "eab"];

/// Whether the key `key` names a secret.
///
/// It does when its name, in any case, contains one of the secret words
/// or has one of the whole-word ones as a word.
#[must_use]
pub fn is_secret_key(key: &str) -> bool {
    let key = key.to_lowercase();
    SECRET_WORDS.iter().any(|word| key.contains(word))
        || key
            .split(|c: char| !c.is_alphanumeric())
            .any(|word| SECRET_NAME_WORDS.contains(&word))
}

/// Whether `value` is a secret by its look: its first word (a comment
/// after it ignored; quotes around it too) is a URL with a user or
/// password in it, or with a query parameter whose name is a secret key
/// or `sig` (an Azure SAS signature), parsed with the url crate reqwest
/// uses (<https://docs.rs/url/2.5.8/url/struct.Url.html>).
#[must_use]
pub fn is_secret_value(value: &str) -> bool {
    let Some(word) = value.split_whitespace().next() else {
        return false;
    };
    let Ok(url) = reqwest::Url::parse(word.trim_matches(['"', '\''])) else {
        return false;
    };
    !url.username().is_empty()
        || url.password().is_some()
        || url
            .query_pairs()
            .any(|(name, _)| name == "sig" || is_secret_key(&name))
}

/// Whether the value under `key` is masked: the key's name or the
/// value's look says it is a secret.
#[must_use]
pub fn is_secret(key: &str, value: &str) -> bool {
    is_secret_key(key) || is_secret_value(value)
}

#[cfg(test)]
mod tests;
