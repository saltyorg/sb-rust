use super::*;

#[test]
fn the_asset_is_named_as_go_names_the_architecture() {
    assert_eq!(asset_name(Arch::Amd64), "saltbox-facts-amd64");
    assert_eq!(asset_name(Arch::Arm64), "saltbox-facts-arm64");
}

/// sb-go's `parseFactVersionOutput` cases (e82c34d).
#[test]
fn a_plain_or_legacy_version_is_read() {
    for (output, want) in [
        ("1.4.0\n", "1.4.0"),
        ("  v1.4.0  ", "v1.4.0"),
        (
            r#"{"saltbox_facts_version": " 1.2.3 ", "other": 1}"#,
            "1.2.3",
        ),
    ] {
        assert_eq!(
            parse_version_output(output).as_deref(),
            Ok(want),
            "{output}"
        );
    }
}

#[test]
fn other_output_is_named_as_sb_go_names_it() {
    for (output, want) in [
        ("", "fact version output is empty"),
        (" \n", "fact version output is empty"),
        ("1.4.0\n1.4.1", "plain fact version output must be one line"),
        (
            r#"{"other": 1}"#,
            "legacy fact JSON has no saltbox_facts_version",
        ),
        (
            r#"{"saltbox_facts_version": " "}"#,
            "legacy fact JSON has an empty saltbox_facts_version",
        ),
    ] {
        assert_eq!(
            parse_version_output(output),
            Err(want.to_owned()),
            "{output:?}"
        );
    }
    for (output, starts) in [
        ("{not json", "parsing legacy fact JSON: "),
        ("[1, 2]", "parsing legacy fact JSON: "),
        (
            r#"{"saltbox_facts_version": 3}"#,
            "parsing saltbox_facts_version from legacy fact JSON: ",
        ),
        ("1.4", "invalid plain fact version \"1.4\": "),
        ("saltbox.fact 1.4.0", "invalid plain fact version "),
    ] {
        let err = parse_version_output(output).expect_err(output);
        assert!(err.starts_with(starts), "{output}: {err}");
    }
}

/// Precedence, as sb-go's `Compare`: build metadata is no newer.
#[test]
fn versions_decide_by_precedence() {
    let v = |text: &str| version(text).expect(text);
    assert_eq!(action(&v("1.3.9"), &v("v1.4.0")), Action::Update);
    assert_eq!(action(&v("1.5.0"), &v("1.4.0")), Action::Keep);
    assert_eq!(action(&v("v1.4.0"), &v("1.4.0")), Action::CheckDigest);
    assert_eq!(action(&v("1.4.0+b1"), &v("1.4.0")), Action::CheckDigest);
    assert!(version("latest").is_err());
}

#[test]
fn the_elf_errors_are_sb_gos() {
    assert_eq!(
        ValidateError::from(ElfError::WrongMachine(Arch::Amd64)).to_string(),
        "file is not an x86-64 ELF binary"
    );
    assert_eq!(
        ValidateError::from(ElfError::WrongMachine(Arch::Arm64)).to_string(),
        "file is not an aarch64 ELF binary"
    );
    assert_eq!(
        ValidateError::from(ElfError::NotElf("Unknown file magic".to_owned())).to_string(),
        "file is not a valid ELF binary: Unknown file magic"
    );
}
