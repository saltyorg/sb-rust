use super::*;

#[test]
fn a_replaced_executable_is_refused() {
    let gone = executable(Ok("/usr/local/bin/sb (deleted)".into()));
    assert_eq!(
        gone.expect_err("replaced").to_string(),
        "sb was replaced while running; run it again"
    );
    let here = executable(Ok("/usr/local/bin/sb".into()));
    assert_eq!(
        here.expect("here"),
        std::path::PathBuf::from("/usr/local/bin/sb")
    );
    let err = executable(Err(std::io::Error::from_raw_os_error(2)));
    assert!(
        err.expect_err("none")
            .to_string()
            .starts_with("get executable path: ")
    );
}
