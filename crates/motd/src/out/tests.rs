use super::*;

#[test]
fn a_line_is_empty_an_error_or_its_text() {
    assert_eq!(Out::from(String::new()).json, Json::Empty);
    assert_eq!(
        Out::from("Not available".to_owned()).json,
        Json::Error("Not available".to_owned())
    );
    assert_eq!(
        Out::from("Error: boom".to_owned()).json,
        Json::Error("Error: boom".to_owned())
    );
    assert_eq!(
        Out::from("6.8.0".to_owned()).json,
        Json::Value(serde_json::json!({"text": "6.8.0"}))
    );
    assert_eq!(
        Out::value(String::new(), serde_json::json!({})).json,
        Json::Empty
    );
    assert_eq!(Out::error("Error: x".to_owned()).text, "Error: x");
}
