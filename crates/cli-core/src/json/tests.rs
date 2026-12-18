use super::*;

#[derive(Serialize)]
struct Shape<'a> {
    schema: u32,
    name: &'a str,
    count: Option<u64>,
}

/// Compact, the fields' order, one newline; C0 as `serde_json` escapes it,
/// DEL and C1 as `\u00XX`, other text as it is.
#[test]
fn a_line_of_compact_json_with_every_control_escaped() {
    let shape = Shape {
        schema: 1,
        name: "a\u{1b}[31m\nb\u{7f}c\u{9b}d é ✓",
        count: None,
    };
    assert_eq!(
        line(&shape),
        "{\"schema\":1,\"name\":\"a\\u001b[31m\\nb\\u007fc\\u009bd é ✓\",\"count\":null}\n"
    );
    let plain = Shape {
        schema: 2,
        name: "plain-ascii 123",
        count: Some(7),
    };
    assert_eq!(
        line(&plain),
        "{\"schema\":2,\"name\":\"plain-ascii 123\",\"count\":7}\n"
    );
    assert_eq!(line(&[1, 2]), "[1,2]\n");
}
