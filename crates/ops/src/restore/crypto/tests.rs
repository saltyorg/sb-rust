use super::*;

/// The password the fixtures were made with
/// (tests/fixtures/restore/made-with.sh).
const PASSWORD: &[u8] = b"synthetic-restore-pass";

fn fixture(name: &str) -> Vec<u8> {
    let path = format!(
        "{}/tests/fixtures/restore/{name}",
        env!("CARGO_MANIFEST_DIR")
    );
    std::fs::read(&path).unwrap_or_else(|err| panic!("{path}: {err}"))
}

/// Each openssl-made file decrypts to its plaintext: one block, an
/// empty plaintext (a block of padding), many blocks, and text beyond
/// ASCII.
#[test]
fn openssl_made_files_decrypt_to_their_plaintext() {
    for name in ["settings.yml", "empty.yml", "long.conf", "utf8.yml"] {
        let plaintext: Zeroizing<Vec<u8>> =
            decrypt(&fixture(&format!("{name}.enc")), PASSWORD).expect(name);
        assert_eq!(*plaintext, fixture(name), "{name}");
    }
}

/// A wrong password gives the padding error, the caller's "wrong
/// password" sign (these passwords' garbage happens to fail the check
/// on every fixture; any one could pass with odds of about 1 in 256).
#[test]
fn a_wrong_password_is_the_padding_error() {
    for name in ["settings.yml.enc", "empty.yml.enc", "long.conf.enc"] {
        for password in [&b"wrong"[..], b"", b"synthetic-restore-pas"] {
            assert_eq!(
                decrypt(&fixture(name), password),
                Err(DecryptError::Padding),
                "{name} with {password:?}"
            );
        }
    }
}

/// A plaintext that isn't UTF-8 text counts as a wrong password (the
/// maintainer, 2026-11-16; ops difference 44): all nine files are
/// text, and a wrong key that passes the padding check (about once in
/// 256) gives garbage, which this catches.
#[test]
fn a_plaintext_that_isnt_text_is_a_is_wrong_password() {
    let err = decrypt(&fixture("binary.dat.enc"), PASSWORD).expect_err("not text");
    assert_eq!(err, DecryptError::NotText);
    assert!(err.is_wrong_password());
    assert!(DecryptError::Padding.is_wrong_password());
    assert!(!DecryptError::Format.is_wrong_password());
    assert!(!DecryptError::Length(17).is_wrong_password());
}

/// The case the text check is for: a wrong password whose garbage
/// passes the padding check. `wrong-65` is one for settings.yml.enc,
/// found offline by trying `wrong-0`, `wrong-1` and on with `openssl
/// enc -d` (which accepts the padding) until the output wasn't UTF-8.
#[test]
fn a_wrong_password_that_passes_the_padding_is_caught_as_not_text() {
    let err = decrypt(&fixture("settings.yml.enc"), b"wrong-65").expect_err("garbage");
    assert_eq!(err, DecryptError::NotText);
    assert!(err.is_wrong_password());
}

/// No header, or too short for the salt: the format error; no
/// ciphertext, or a partial block: the length error, with its length.
#[test]
fn a_malformed_file_is_refused_before_decrypting() {
    let good = fixture("settings.yml.enc");
    assert_eq!(decrypt(&good[8..], PASSWORD), Err(DecryptError::Format));
    assert_eq!(decrypt(b"", PASSWORD), Err(DecryptError::Format));
    assert_eq!(
        decrypt(b"Salted__1234567", PASSWORD),
        Err(DecryptError::Format)
    );
    assert_eq!(decrypt(&good[..16], PASSWORD), Err(DecryptError::Length(0)));
    assert_eq!(
        decrypt(&good[..good.len() - 1], PASSWORD),
        Err(DecryptError::Length(good.len() - 17))
    );
    assert_eq!(
        decrypt(&good[..33], PASSWORD),
        Err(DecryptError::Length(17))
    );
}

/// The errors read as sb-go's.
#[test]
fn the_errors_are_sb_gos_words() {
    assert_eq!(
        DecryptError::Format.to_string(),
        "invalid ciphertext format (missing 'Salted__' prefix)"
    );
    assert_eq!(
        DecryptError::Length(17).to_string(),
        "invalid ciphertext length: 17"
    );
    assert_eq!(DecryptError::Padding.to_string(), "invalid padding");
    assert_eq!(
        DecryptError::NotText.to_string(),
        "the decrypted file isn't text"
    );
}
