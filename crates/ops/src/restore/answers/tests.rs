use super::*;

fn read(bytes: &[u8]) -> Result<Vec<u8>, PasswordFileError> {
    read_password(bytes).map(|p| p.to_vec())
}

/// One trailing newline goes (`\n` or `\r\n`), and only one; spaces
/// and inner newlines stay.
#[test]
fn one_trailing_newline_is_dropped() {
    assert_eq!(read(b"secret\n"), Ok(b"secret".to_vec()));
    assert_eq!(read(b"secret\r\n"), Ok(b"secret".to_vec()));
    assert_eq!(read(b"secret"), Ok(b"secret".to_vec()));
    assert_eq!(read(b"secret\n\n"), Ok(b"secret\n".to_vec()));
    assert_eq!(read(b" two words \n"), Ok(b" two words ".to_vec()));
    assert_eq!(read(b"a\r"), Ok(b"a\r".to_vec()));
}

#[test]
fn an_empty_file_is_refused() {
    for bytes in [&b""[..], b"\n", b"\r\n"] {
        assert_eq!(read(bytes), Err(PasswordFileError::Empty), "{bytes:?}");
    }
}

/// 4 KiB is the most; a byte more is refused, not cut.
#[test]
fn the_file_is_at_most_4_kib() {
    let most = vec![b'x'; MAX_PASSWORD_FILE];
    assert_eq!(read(&most), Ok(most.clone()));
    let mut newline = most.clone();
    newline.push(b'\n');
    assert_eq!(read(&newline), Err(PasswordFileError::TooLong));
    assert_eq!(
        read(&vec![b'x'; MAX_PASSWORD_FILE + 1]),
        Err(PasswordFileError::TooLong)
    );
}

/// A reader that always fails, as a file sb may not read.
struct Failing;

impl Read for Failing {
    fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
        Err(io::Error::from(io::ErrorKind::PermissionDenied))
    }
}

/// The errors never carry the content.
#[test]
fn the_errors_name_no_content() {
    assert_eq!(
        PasswordFileError::Empty.to_string(),
        "the password file is empty"
    );
    assert_eq!(
        PasswordFileError::TooLong.to_string(),
        "the password file is over 4 KiB"
    );
    let err = read_password(Failing).expect_err("fails");
    assert_eq!(
        err.to_string(),
        "can't read the password file: permission denied"
    );
}

/// A given empty user name is refused; a given one is used; none
/// names the flag.
#[test]
fn a_given_user_is_used_and_an_empty_one_refused() {
    assert_eq!(user(Some("someone")).expect("given").as_str(), "someone");
    assert_eq!(
        user(Some("")).expect_err("empty").to_string(),
        "the user name is empty"
    );
    assert!(
        user(None)
            .expect_err("missing")
            .to_string()
            .ends_with("answer it with --user")
    );
}

/// A password file is read; none given names the flag; a missing
/// file says why.
#[test]
fn the_password_comes_from_the_file() {
    let dir = tempfile::tempdir().expect("dir");
    let path = dir.path().join("password");
    std::fs::write(&path, "pw\n").expect("file");
    assert_eq!(password(Some(&path)).expect("read").as_slice(), b"pw");
    assert!(given_password(None).expect("none").is_none());
    assert!(
        password(None)
            .expect_err("missing")
            .to_string()
            .ends_with("answer it with --password-file")
    );
    let gone = dir.path().join("gone");
    assert!(
        password(Some(&gone))
            .expect_err("gone")
            .to_string()
            .starts_with("can't read the password file:")
    );
}
