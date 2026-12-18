//! restore's answers (ops spec, "`sb restore` (hidden)"; decisions 8
//! and 32): without a terminal, the user from `--user` and the password
//! from `--password-file` (a path, or stdin with `-`), each required; on
//! a terminal the screen's form asks, the flags filling it
//! ([`given_password`]).

use std::io::{self, IsTerminal as _, Read};
use std::path::Path;

use zeroize::Zeroizing;

/// The password file's cap (ops spec, "The password file": at most 4 KiB).
pub const MAX_PASSWORD_FILE: usize = 4096;

/// Why an answer is missing without a terminal: term-ui's prompt error,
/// naming the flag.
fn missing(question: &str, flag: &'static str) -> anyhow::Error {
    sb_term_ui::PromptError::NoTerminal {
        question: question.to_owned(),
        reason: "stdout is not a terminal".to_owned(),
        flag,
    }
    .into()
}

/// The user name from `--user`, without a terminal. An empty one is
/// refused (difference 11).
///
/// # Errors
///
/// No `--user` (naming it), or an empty one.
pub fn user(given: Option<&str>) -> anyhow::Result<Zeroizing<String>> {
    let name = given.ok_or_else(|| missing("Username", "--user"))?;
    anyhow::ensure!(!name.is_empty(), "the user name is empty");
    Ok(Zeroizing::new(name.to_owned()))
}

/// The password from `--password-file`, without a terminal.
///
/// # Errors
///
/// No `--password-file` (naming it), `-` with a terminal on stdin (it
/// would echo), or the password file's error.
pub fn password(file: Option<&Path>) -> anyhow::Result<Zeroizing<Vec<u8>>> {
    match given_password(file)? {
        Some(password) => Ok(password),
        None if file.is_some() => Err(anyhow::anyhow!(
            "--password-file - reads the password piped in, but stdin is a terminal"
        )),
        None => Err(missing("Password", "--password-file")),
    }
}

/// The password `--password-file` gives ([`read_password`]: a path, or
/// stdin for `-`); none without the flag, or for `-` with a terminal on
/// stdin: reading the terminal would echo the password, so the form asks.
///
/// # Errors
///
/// The password file's error.
pub fn given_password(file: Option<&Path>) -> anyhow::Result<Option<Zeroizing<Vec<u8>>>> {
    let stdin = io::stdin();
    match file {
        Some(path) if path == Path::new("-") && !stdin.is_terminal() => {
            Ok(Some(read_password(stdin.lock())?))
        }
        Some(path) if path != Path::new("-") => {
            let opened = std::fs::File::open(path)
                .map_err(|err| PasswordFileError::Read(err.to_string()))?;
            Ok(Some(read_password(opened)?))
        }
        _ => Ok(None),
    }
}

/// Why the password file was refused; never with its content.
#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum PasswordFileError {
    #[error("the password file is empty")]
    Empty,
    #[error("the password file is over 4 KiB")]
    TooLong,
    /// The I/O error's text: std's says what failed, never the path or
    /// the content.
    #[error("can't read the password file: {0}")]
    Read(String),
}

/// The password in `source`: at most [`MAX_PASSWORD_FILE`] bytes (more is
/// refused: a longer file isn't a password), one trailing `\n` or `\r\n`
/// dropped, an empty result refused. The bytes are read into a buffer
/// cleared on drop, reserved up front so it never moves.
///
/// # Errors
///
/// [`PasswordFileError`]: empty, over the cap, or a read error.
pub fn read_password(source: impl Read) -> Result<Zeroizing<Vec<u8>>, PasswordFileError> {
    let mut password = Zeroizing::new(Vec::with_capacity(MAX_PASSWORD_FILE + 1));
    source
        .take(u64::try_from(MAX_PASSWORD_FILE + 1).unwrap_or(u64::MAX))
        .read_to_end(&mut password)
        .map_err(|err| PasswordFileError::Read(err.to_string()))?;
    if password.len() > MAX_PASSWORD_FILE {
        return Err(PasswordFileError::TooLong);
    }
    if password.last() == Some(&b'\n') {
        password.pop();
        if password.last() == Some(&b'\r') {
            password.pop();
        }
    }
    if password.is_empty() {
        return Err(PasswordFileError::Empty);
    }
    Ok(password)
}

#[cfg(test)]
mod tests;
