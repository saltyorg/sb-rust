use super::*;

/// A client that can't be built names reqwest's cause, not only its
/// "builder error" (in a container without CA certificates, bench's
/// Speedtest row said nothing more): a User-Agent that isn't a header
/// value makes reqwest's builder fail with a cause of its own.
#[test]
fn a_client_that_cannot_be_built_names_the_cause() {
    let Err(Error::Client(text)) = Releases::production("sb/\n1") else {
        panic!("the client was built");
    };
    assert_eq!(text, "builder error: failed to parse header value");
}

/// Set in this test binary's child that runs without CA certificates:
/// the file it writes when its check ran.
const NO_CA_CHILD: &str = "SB_RELEASE_TEST_NO_CA_CHILD";

/// Without the system's CA certificates the client is
/// [`Error::MissingCa`], whose message is cli-core's sentence with the
/// fix, not reqwest's "builder error" (ops spec, decision 44). The
/// check runs in a child of this test binary with `SSL_CERT_FILE` an
/// empty file, which rustls-native-certs reads instead of the
/// system's store
/// (<https://docs.rs/rustls-native-certs/0.8.5/rustls_native_certs/fn.load_native_certs.html>),
/// so the variable is set only there.
#[test]
fn without_ca_certificates_the_client_says_so() {
    if let Some(ran) = std::env::var_os(NO_CA_CHILD) {
        let Err(err) = Releases::production("sb/1") else {
            panic!("the client was built");
        };
        assert!(matches!(err, Error::MissingCa), "{err}");
        assert_eq!(err.to_string(), sb_cli_core::tls::MISSING_CA);
        std::fs::write(ran, "ran").expect("mark");
        return;
    }
    let dir = tempfile::tempdir().expect("dir");
    let (empty, ran) = (dir.path().join("empty.pem"), dir.path().join("ran"));
    std::fs::write(&empty, "").expect("empty bundle");
    let child = std::process::Command::new(std::env::current_exe().expect("test binary"))
        .args([
            "--exact",
            "tests::without_ca_certificates_the_client_says_so",
        ])
        .env(NO_CA_CHILD, &ran)
        .env("SSL_CERT_FILE", &empty)
        .env_remove("SSL_CERT_DIR")
        .output()
        .expect("child");
    assert!(
        child.status.success(),
        "{}\n{}",
        String::from_utf8_lossy(&child.stdout),
        String::from_utf8_lossy(&child.stderr)
    );
    assert!(ran.exists(), "the child's check didn't run");
}

/// A base that isn't a URL is the client's error, naming the base.
#[test]
fn a_base_that_isnt_a_url_is_named() {
    let Err(Error::Client(text)) = Releases::with(builder("sb/1"), ["not a url", API, DOWNLOAD])
    else {
        panic!("the client was made");
    };
    assert_eq!(text, "base not a url: relative URL without a base");
}

#[test]
fn the_architecture_is_std_s_name() {
    assert_eq!(Arch::named("x86_64").expect("amd64"), Arch::Amd64);
    assert_eq!(Arch::named("aarch64").expect("arm64"), Arch::Arm64);
    assert_eq!(
        Arch::named("riscv64").expect_err("none").to_string(),
        "unsupported architecture riscv64"
    );
}

#[test]
fn each_architecture_has_go_s_and_rust_s_names() {
    assert_eq!(Arch::Amd64.go_name(), "amd64");
    assert_eq!(Arch::Arm64.go_name(), "arm64");
    assert_eq!(Arch::Amd64.rust_name(), "x86_64");
    assert_eq!(Arch::Arm64.rust_name(), "aarch64");
}

#[cfg(target_arch = "x86_64")]
#[test]
fn an_x86_64_build_is_amd64() {
    assert_eq!(Arch::current().expect("this build's"), Arch::Amd64);
}

#[cfg(target_arch = "aarch64")]
#[test]
fn an_aarch64_build_is_arm64() {
    assert_eq!(Arch::current().expect("this build's"), Arch::Arm64);
}
