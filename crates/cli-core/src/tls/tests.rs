use super::*;

/// A builder's error as reqwest makes it: its own text, the rustls
/// error as its source.
#[derive(Debug, thiserror::Error)]
#[error("builder error")]
struct Builder(#[source] rustls::Error);

#[test]
fn a_general_rustls_cause_is_the_missing_bundle() {
    let general =
        rustls::Error::General("No CA certificates were loaded from the system".to_owned());
    assert!(is_missing_ca(&Builder(general.clone())));
    assert!(is_missing_ca(&general));
}

#[test]
fn other_causes_are_not() {
    assert!(!is_missing_ca(&Builder(
        rustls::Error::NoCertificatesPresented
    )));
    assert!(!is_missing_ca(&std::io::Error::other("builder error")));
}

#[test]
fn the_message_names_the_fix() {
    assert_eq!(
        MISSING_CA,
        "the system's CA certificates are missing; run apt install --reinstall ca-certificates"
    );
}
