use super::*;
use sb_cli_core::config::yaml;

fn user(text: &str) -> Result<String, UserError> {
    user_in(text)
}

#[test]
fn the_name_is_read() {
    assert_eq!(user("user:\n  name: seed\n").expect("user"), "seed");
    assert_eq!(user("user:\n  name: '123'\n").expect("user"), "123");
    assert_eq!(user("user:\n  name: ''\n").expect("user"), "");
}

#[test]
fn an_unrelated_schema_issue_doesnt_stop_it() {
    let text = "user:\n  name: seed\n  email: not-an-email\n  domain: ''\n\
                cloudflare:\n  api: [1, 2]\nunknown_key: true\n";
    assert_eq!(user(text).expect("user"), "seed");
}

#[test]
fn no_user_section_is_sb_gos_text() {
    for text in [
        "",
        "other: 1\n",
        "user: seed\n",
        "user:\n  - name: seed\n",
        "user:\n",
    ] {
        let error = user(text).expect_err(text);
        assert_eq!(
            error.to_string(),
            "user section not found in accounts.yml",
            "{text:?}"
        );
    }
}

#[test]
fn no_name_string_is_sb_gos_text() {
    for text in [
        "user:\n  email: a@b.c\n",
        "user:\n  name: 123\n",
        "user:\n  name: true\n",
        "user:\n  name:\n",
        "user:\n  name: [a]\n",
    ] {
        let error = user(text).expect_err(text);
        assert_eq!(
            error.to_string(),
            "user.name not found in accounts.yml",
            "{text:?}"
        );
    }
}

#[test]
fn yaml_ansible_refuses_is_the_unmarshal_error() {
    for text in [
        "user: [\n",
        "- a\n- b\n",
        "user:\n  name: a\nuser:\n  name: b\n",
    ] {
        let error = user(text).expect_err(text);
        assert!(
            error
                .to_string()
                .starts_with("failed to unmarshal accounts.yml: accounts.yml:"),
            "{error}"
        );
    }
}

#[test]
fn a_tag_error_never_shows_the_value() {
    let error = user("user:\n  name: seed\n  pass: !!int not-a-real-secret-7\n").expect_err("tag");
    let text = error.to_string();
    assert!(
        text.starts_with("failed to unmarshal accounts.yml: "),
        "{text}"
    );
    assert!(!text.contains("not-a-real-secret-7"), "{text}");
}

#[test]
fn a_deep_file_is_read_on_the_deep_stack() {
    let text = format!(
        "user:\n  name: seed\ndeep:\n  {}v\n",
        "- ".repeat(yaml::MAX_DEPTH - 1)
    );
    assert_eq!(user(&text).expect("user"), "seed");
}

#[test]
fn the_file_is_read_under_the_root() {
    let root = tempfile::tempdir().expect("root");
    std::fs::write(root.path().join(ACCOUNTS), "user:\n  name: seed\n").expect("write");
    assert_eq!(saltbox_user(root.path()).expect("user"), "seed");
}

#[test]
fn a_missing_file_is_the_read_error() {
    let root = tempfile::tempdir().expect("root");
    let error = saltbox_user(root.path()).expect_err("missing");
    assert_eq!(
        error.to_string(),
        format!(
            "failed to read accounts.yml: {}/accounts.yml: no such file or directory",
            root.path().display()
        )
    );
}

#[test]
fn an_unreadable_file_is_the_read_error() {
    let root = tempfile::tempdir().expect("root");
    std::fs::create_dir(root.path().join(ACCOUNTS)).expect("dir");
    let error = saltbox_user(root.path()).expect_err("a directory");
    assert!(
        error.to_string().starts_with(&format!(
            "failed to read accounts.yml: {}/accounts.yml: ",
            root.path().display()
        )),
        "{error}"
    );
}
