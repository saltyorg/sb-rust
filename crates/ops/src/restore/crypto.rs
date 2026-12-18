//! OpenSSL's `enc -aes-256-cbc -pbkdf2` format (ops spec, "Decryption"),
//! as Saltbox's backup role writes its uploads with OpenSSL 3's defaults:
//! `Salted__`, an 8-byte salt, then the ciphertext; the key (32 bytes)
//! and IV (16) from PBKDF2-HMAC-SHA256 over the password and the salt,
//! 10000 iterations; AES-256-CBC with PKCS#7 padding. The checks and
//! their texts are sb-go's (cmd/restore.go, `decryptFile`). Why the
//! header and length are checked here: no crate reads OpenSSL's `enc`
//! container (the `openssl` crate's `symm::decrypt` takes the key and IV
//! too), and cipher's own length error is the padding error, while sb-go
//! keeps "invalid ciphertext length" apart from a wrong password.

use aes::Aes256;
use cbc::cipher::block_padding::Pkcs7;
use cbc::cipher::{BlockModeDecrypt as _, KeyIvInit as _};
use sha2::Sha256;
use zeroize::Zeroizing;

/// OpenSSL's header of a salted file.
const MAGIC: &[u8] = b"Salted__";

/// The salt's length after [`MAGIC`].
const SALT: usize = 8;

/// OpenSSL 3's `enc -pbkdf2` iteration count when `-iter` isn't given.
const ITERATIONS: u32 = 10_000;

/// AES's block size.
const BLOCK: usize = 16;

/// Why a file didn't decrypt, in sb-go's words.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum DecryptError {
    /// No `Salted__` header, or too short to hold the salt.
    #[error("invalid ciphertext format (missing 'Salted__' prefix)")]
    Format,
    /// No ciphertext, or not a whole number of blocks.
    #[error("invalid ciphertext length: {0}")]
    Length(usize),
    /// The padding didn't check out: the likely sign of a wrong password
    /// (CBC has no other; the caller says so, as sb-go).
    #[error("invalid padding")]
    Padding,
    /// The padding checked out but the plaintext isn't UTF-8: a wrong
    /// password that passed the padding check (about once in 256), since
    /// every file the service keeps is text (the maintainer, 2026-11-16;
    /// ops difference 44).
    #[error("the decrypted file isn't text")]
    NotText,
}

impl DecryptError {
    /// Whether this is a wrong password's sign: bad padding, or garbage
    /// that isn't text. The caller then says the password looks wrong
    /// and places nothing.
    #[must_use]
    pub fn is_wrong_password(&self) -> bool {
        matches!(self, Self::Padding | Self::NotText)
    }
}

/// `data`, a file in OpenSSL's salted format, decrypted with `password`.
///
/// The key and IV are derived into a buffer cleared on drop; the
/// ciphertext is copied into another and decrypted there in place,
/// cbc's `decrypt_padded` with PKCS#7
/// (<https://docs.rs/cbc/0.2.1/cbc/>, the crate's in-place example), so
/// a wrong password's garbage is cleared too, not only a good plaintext.
/// Why not `decrypt_padded_vec`: its buffer would be a plain `Vec` on
/// the error path. PBKDF2 is `pbkdf2_hmac::<Sha256>`
/// (<https://docs.rs/pbkdf2/0.13.0/pbkdf2/fn.pbkdf2_hmac.html>).
///
/// Clearing is best effort: sb's buffers (the key and IV, the plaintext
/// or the garbage), AES's key schedule, CBC's IV and the SHA-256 state
/// are cleared on drop; hmac 0.13's padded key block and PBKDF2's
/// intermediate blocks are stack temporaries the crates don't clear (ops
/// spec, Known limits).
///
/// # Errors
///
/// [`DecryptError`]: no header, a length that isn't whole blocks, padding
/// that doesn't check out, or a plaintext that isn't UTF-8 (the last two
/// a wrong password, most likely: [`DecryptError::is_wrong_password`]).
///
/// # Panics
///
/// Never: the key and IV slices are the 32 and 16 bytes AES-256-CBC takes.
pub fn decrypt(data: &[u8], password: &[u8]) -> Result<Zeroizing<Vec<u8>>, DecryptError> {
    let rest = data.strip_prefix(MAGIC).ok_or(DecryptError::Format)?;
    let (salt, ciphertext) = rest.split_at_checked(SALT).ok_or(DecryptError::Format)?;
    if ciphertext.is_empty() || ciphertext.len() % BLOCK != 0 {
        return Err(DecryptError::Length(ciphertext.len()));
    }
    let mut key_iv = Zeroizing::new([0u8; 48]);
    pbkdf2::pbkdf2_hmac::<Sha256>(password, salt, ITERATIONS, key_iv.as_mut());
    let (key, iv) = key_iv.split_at(32);
    let decryptor = cbc::Decryptor::<Aes256>::new_from_slices(key, iv)
        .expect("PBKDF2 gave AES-256-CBC its 32 key and 16 IV bytes");
    let mut buffer = Zeroizing::new(ciphertext.to_vec());
    let length = decryptor
        .decrypt_padded::<Pkcs7>(buffer.as_mut_slice())
        .map_err(|_| DecryptError::Padding)?
        .len();
    buffer.truncate(length);
    // std's check, on the buffer that is cleared on drop (no copy).
    if std::str::from_utf8(&buffer).is_err() {
        return Err(DecryptError::NotText);
    }
    Ok(buffer)
}

#[cfg(test)]
mod tests;
