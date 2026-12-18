use super::*;

#[test]
fn the_service_is_crs_unless_the_variable_moves_it() {
    assert_eq!(service(None), "https://crs.saltbox.dev");
    assert_eq!(service(Some("".into())), "https://crs.saltbox.dev");
    assert_eq!(service(Some("http://fake".into())), "http://fake");
}
