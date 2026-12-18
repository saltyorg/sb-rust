use super::*;

fn issue(line: usize, column: usize, path: &str) -> Issue {
    Issue {
        file: "accounts.yml".into(),
        line,
        column,
        path: path.into(),
        message: "must be a valid email address".into(),
        kind: Kind::Rule,
    }
}

#[test]
fn an_issue_reads_file_line_column_path_message() {
    assert_eq!(
        issue(3, 10, "user.email").to_string(),
        "accounts.yml:3:10: user.email: must be a valid email address"
    );
    assert_eq!(
        issue(1, 1, "").to_string(),
        "accounts.yml:1:1: must be a valid email address"
    );
}

/// Keys and messages may hold anything a group-writable file does:
/// control characters are escaped, the rest kept.
#[test]
fn control_characters_are_escaped() {
    let issue = Issue {
        file: "accounts.yml".into(),
        line: 1,
        column: 1,
        path: "\u{1b}[31mred".into(),
        message: "bad \u{7}value `x` 'y' \"z\" \u{202e}rtl \u{200b}gap é".into(),
        kind: Kind::Rule,
    };
    assert_eq!(
        issue.to_string(),
        "accounts.yml:1:1: \\u{1b}[31mred: bad \\u{7}value `x` 'y' \"z\" \\u{202e}rtl \\u{200b}gap é"
    );
}

#[test]
fn issues_sort_by_position() {
    let mut issues = [issue(4, 1, "b"), issue(2, 9, "c"), issue(2, 3, "a")];
    issues.sort();
    let order: Vec<_> = issues.iter().map(|i| (i.line, i.column)).collect();
    assert_eq!(order, [(2, 3), (2, 9), (4, 1)]);
}
