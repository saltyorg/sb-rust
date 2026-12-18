use super::*;

/// The error loading `text` as `strict.schema.yml`, as shown.
fn error(text: &str) -> String {
    parse("strict.schema.yml", text)
        .expect_err("loads")
        .to_string()
}

#[test]
fn a_rule_with_every_key_loads() {
    let rules = parse(
        "full.schema.yml",
        "user:\n  type: object\n  required: true\n  description: the user\n  properties:\n    email:\n      type: string\n      format: email\n      not_equals: your@example.com\n      min_length: 3\n      max_length: 64\n      required_with: [name]\n      example: me@example.com\n    colour:\n      type: string\n      pattern: '^#[0-9a-f]{3}$'\n    flag:\n      type: ansible_bool\n      required_when_true: [token]\n      validate_when_true: [token]\n    token:\n      type: string\n      custom_validator: validate_cloudflare_config\n    names:\n      type: object\n      additionalProperties:\n        type: string\n    list:\n      type: array\n      items:\n        type: number\n",
    )
    .expect("loads");
    let user = &rules["user"];
    assert_eq!(user.kind, Some(Kind::Object));
    assert!(user.required);
    let props = user.properties.as_ref().expect("properties");
    let email = &props["email"];
    assert_eq!(email.format, Some(Format::Email));
    assert_eq!(
        email.not_equals,
        Some(Scalar::Str("your@example.com".into()))
    );
    assert_eq!((email.min_length, email.max_length), (3, 64));
    assert_eq!(email.required_with, ["name"]);
    let pattern = props["colour"].pattern.as_ref().expect("pattern");
    assert!(pattern.is_match("#a1f") && !pattern.is_match("a1f"));
    assert_eq!(props["flag"].kind, Some(Kind::AnsibleBool));
    assert_eq!(props["flag"].required_when_true, ["token"]);
    assert_eq!(
        props["token"].custom_validator,
        Some(Validator::ValidateCloudflareConfig)
    );
    assert!(matches!(
        &props["names"].additional_properties,
        Some(Additional::Rule(rule)) if rule.kind == Some(Kind::String)
    ));
    let items = props["list"].items.as_ref().expect("items");
    assert_eq!(items.kind, Some(Kind::Number));
    assert_eq!(user.description.as_deref(), Some("the user"));
    assert_eq!(email.example, Some("me@example.com".into()));
}

/// motd's schema writes its examples as booleans, numbers, strings
/// and empty collections; each is kept as written, and `null` is none.
#[test]
fn examples_keep_their_values() {
    let rules = parse(
        "examples.schema.yml",
        "a:
  example: false
b:
  example: 0
c:
  example: 1.5
d:
  example: \"x\"
\
         e:
  example: []
f:
  example: {}
g:
  example: null
h:
  example: [1, {k: v}]
",
    )
    .expect("loads");
    let example = |key: &str| rules[key].example.clone();
    assert_eq!(example("a"), Some(false.into()));
    assert_eq!(example("b"), Some(0.into()));
    assert_eq!(example("c"), Some(1.5.into()));
    assert_eq!(example("d"), Some("x".into()));
    assert_eq!(example("e"), Some(serde_json::json!([])));
    assert_eq!(example("f"), Some(serde_json::json!({})));
    assert_eq!(example("g"), None);
    assert_eq!(example("h"), Some(serde_json::json!([1, {"k": "v"}])));
}

#[test]
fn additional_properties_can_be_a_bool() {
    let rules = parse(
        "bool.schema.yml",
        "a:\n  type: object\n  additionalProperties: false\nb:\n  type: object\n  additionalProperties: true\n",
    )
    .expect("loads");
    assert!(matches!(
        rules["a"].additional_properties,
        Some(Additional::Allowed(false))
    ));
    assert!(matches!(
        rules["b"].additional_properties,
        Some(Additional::Allowed(true))
    ));
}

#[test]
fn an_unknown_key_names_the_file_and_key() {
    let message = error("user:\n  type: string\n  requird: true\n");
    assert!(message.contains("strict.schema.yml"), "{message}");
    assert!(message.contains("requird"), "{message}");
    assert!(message.contains("line 3"), "{message}");
}

#[test]
fn an_unknown_type_is_named() {
    let message = error("user:\n  type: strng\n");
    assert!(message.contains("strict.schema.yml"), "{message}");
    assert!(message.contains("strng"), "{message}");
    assert!(message.contains("line 2"), "{message}");
}

#[test]
fn an_unknown_format_is_named() {
    let message = error("user:\n  type: string\n  format: ipv4\n");
    assert!(
        message.contains("ipv4") && message.contains("line 3"),
        "{message}"
    );
}

/// Decision 6: no Saltbox schema uses it, so sb doesn't carry it.
#[test]
fn validate_rclone_remote_is_refused() {
    let message = error("remote:\n  type: string\n  custom_validator: validate_rclone_remote\n");
    assert!(message.contains("validate_rclone_remote"), "{message}");
}

#[test]
fn a_pattern_that_does_not_compile_is_named() {
    let message = error("colour:\n  type: string\n  pattern: '^#(['\n");
    assert_eq!(
        message,
        "schema strict.schema.yml: pattern `^#([` doesn't compile: \
         unclosed character class at line 3, column 12"
    );
}

/// Lookaround isn't Rust regex syntax: refused, not misread.
#[test]
fn a_lookaround_pattern_is_refused() {
    let message = error("colour:\n  type: string\n  pattern: '^(?=a)'\n");
    assert!(message.contains("^(?=a)"), "{message}");
}

#[test]
fn an_unknown_validator_is_named() {
    let message = error("user:\n  type: string\n  custom_validator: validate_nothing\n");
    assert!(message.contains("strict.schema.yml"), "{message}");
    assert!(
        message.contains("validate_nothing") && message.contains("line 3"),
        "{message}"
    );
}

#[test]
fn a_malformed_value_is_named() {
    let message = error("user:\n  type: string\n  required: maybe\n");
    assert_eq!(
        message,
        "schema strict.schema.yml: invalid boolean at line 3, column 13"
    );
    let message = error("user:\n  type: string\n  min_length: -1\n");
    assert!(
        message.contains("strict.schema.yml") && message.contains("line 3"),
        "{message}"
    );
}

/// An empty name means none, as in sb-go; a missing one too.
#[test]
fn empty_names_mean_none() {
    let rules = parse(
        "empty.schema.yml",
        "a:\n  type: ''\n  format: ''\n  custom_validator: ''\nb:\n  type:\n",
    )
    .expect("loads");
    assert_eq!(rules["a"].kind, None);
    assert_eq!(rules["a"].format, None);
    assert_eq!(rules["a"].custom_validator, None);
    assert_eq!(rules["b"].kind, None);
}

/// An error inside an `additionalProperties` rule keeps its message and
/// position (not "did not match any variant").
#[test]
fn an_error_inside_additional_properties_is_named() {
    let message = error("names:\n  type: object\n  additionalProperties:\n    type: strng\n");
    assert!(
        message.contains("strng") && message.contains("line 4"),
        "{message}"
    );
    let message = error("names:\n  type: object\n  additionalProperties:\n    typ: string\n");
    assert!(
        message.contains("`typ`") && message.contains("line 4"),
        "{message}"
    );
    let message = error("names:\n  type: object\n  additionalProperties: maybe\n");
    assert!(message.contains("true, false or a rule"), "{message}");
}

#[test]
fn not_equals_takes_any_scalar() {
    let rules = parse(
        "scalars.schema.yml",
        "a:\n  not_equals: true\nb:\n  not_equals: -3\nc:\n  not_equals: 1.5\nd:\n  not_equals: x\ne:\n  not_equals: 7\n",
    )
    .expect("loads");
    assert_eq!(rules["a"].not_equals, Some(Scalar::Bool(true)));
    assert_eq!(rules["b"].not_equals, Some(Scalar::Int(-3)));
    assert_eq!(rules["c"].not_equals, Some(Scalar::Float(1.5)));
    assert_eq!(rules["d"].not_equals, Some(Scalar::Str("x".into())));
    assert_eq!(rules["e"].not_equals, Some(Scalar::Int(7)));
    let message = error("a:\n  not_equals: [1]\n");
    assert!(
        message.contains("a string, number or boolean") && message.contains("line 2"),
        "{message}"
    );
    let message = error("a:\n  not_equals: 18446744073709551615\n");
    assert!(message.contains("number too large"), "{message}");
}

#[test]
fn a_duplicate_key_is_named_for_the_reader() {
    let message = error("user:\n  type: string\n  type: number\n");
    assert!(
        message.contains("duplicate key `type`") && message.contains("line 3"),
        "{message}"
    );
    assert!(!message.contains("DuplicateKeyPolicy"), "{message}");
}

#[test]
fn a_second_document_is_named_for_the_reader() {
    let message = error("a:\n  type: string\n---\nb:\n  type: string\n");
    assert!(message.contains("more than one YAML document"), "{message}");
    assert!(!message.contains("from_str_multiple"), "{message}");
}

/// Schema files don't use anchors, aliases, tags or merge keys
/// (the maintainer, 2026-11-21): each is refused where it stands.
#[test]
fn anchors_aliases_tags_and_merge_keys_are_refused() {
    for (text, refused) in [
        (
            "a: &x\n  type: string\n",
            "YAML anchors and aliases aren't supported in schema files at line 1, column 4",
        ),
        (
            "a: &x\n  type: string\nb: *x\n",
            "YAML anchors and aliases aren't supported in schema files at line 1, column 4",
        ),
        (
            "a:\n  type: !!str string\n",
            "YAML tags aren't supported in schema files at line 2, column 9",
        ),
        (
            "a: !rule\n  type: string\n",
            "YAML tags aren't supported in schema files at line 1, column 4",
        ),
        (
            "a:\n  <<: {type: string}\n",
            "YAML merge keys aren't supported in schema files at line 2, column 3",
        ),
    ] {
        assert_eq!(error(text), format!("schema strict.schema.yml: {refused}"));
    }
    // Quoted, `<<` is a key like any other.
    let message = error("a:\n  '<<': {type: string}\n");
    assert!(message.contains("unknown field `<<`"), "{message}");
}

/// A plain whole number is one key however it is spelt.
#[test]
fn a_whole_number_key_is_a_duplicate_by_value() {
    let message = error("a:\n  example: {1: x, 0x1: y}\n");
    assert_eq!(
        message,
        "schema strict.schema.yml: duplicate key `0x1` at line 2, column 19"
    );
    let message = error("a:\n  example: {-0: x, 0: y}\n");
    assert!(message.contains("duplicate key `0`"), "{message}");
    // Quoted, it is text.
    let rules = parse("keys.schema.yml", "a:\n  example: {1: p, '1': q, -1: r}\n").expect("loads");
    assert_eq!(
        rules["a"].example,
        Some(serde_json::json!({"1": "q", "-1": "r"}))
    );
}

/// A null reads as none where an option belongs, as an empty list or
/// mapping where one of those does, and an empty file as no rules.
#[test]
fn a_null_reads_as_nothing() {
    let rules = parse(
        "nulls.schema.yml",
        "a:\nb:\n  required_with: ~\n  properties: null\n  items:\n  description:\n",
    )
    .expect("loads");
    assert!(rules["a"].kind.is_none() && !rules["a"].required);
    assert_eq!(rules["b"].required_with, Vec::<String>::new());
    assert!(rules["b"].properties.is_none() && rules["b"].items.is_none());
    assert!(rules["b"].description.is_none());
    for empty in ["", "# only a comment\n", "~\n", "---\n"] {
        assert!(parse("empty.schema.yml", empty).expect("loads").is_empty());
    }
    let message = error("~: {type: string}\n");
    assert_eq!(
        message,
        "schema strict.schema.yml: null where a string belongs at line 1, column 1"
    );
    let message = error("a:\n  required_with: [x, ~]\n");
    assert!(message.contains("null where a string belongs"), "{message}");
}

/// A value of the wrong shape names what was found.
#[test]
fn a_value_of_the_wrong_shape_is_named() {
    for (text, expected) in [
        (
            "- a\n",
            "expected a mapping, found a sequence at line 1, column 1",
        ),
        (
            "a: x\n",
            "expected a mapping, found a scalar at line 1, column 4",
        ),
        (
            "a:\n  required_with: x\n",
            "expected a sequence, found a scalar at line 2, column 18",
        ),
        (
            "a:\n  required: [true]\n",
            "expected a boolean, found a sequence at line 2, column 13",
        ),
        (
            "a:\n  min_length: {}\n",
            "expected a whole number, found a mapping at line 2, column 15",
        ),
        (
            "a:\n  min_length: 1.5\n",
            "invalid whole number at line 2, column 15",
        ),
        (
            "a:\n  description: [x]\n",
            "expected a string, found a sequence at line 2, column 16",
        ),
        (
            "a:\n  example: .inf\n",
            "`.inf` isn't a finite number at line 2, column 12",
        ),
        (
            "a:\n  type: string\n...\n]\n",
            "syntax error: misplaced bracket at line 4, column 1",
        ),
    ] {
        assert_eq!(
            error(text),
            format!("schema strict.schema.yml: {expected}"),
            "{text:?}"
        );
    }
}

/// Booleans and whole numbers read from any scalar style, as
/// serde-saphyr read them.
#[test]
fn booleans_and_lengths_read_as_before() {
    let rules = parse(
        "forms.schema.yml",
        "a:\n  required: yes\n  min_length: 0x10\n  max_length: 1_000\nb:\n  required: \"ON\"\n  min_length: '7'\n",
    )
    .expect("loads");
    assert!(rules["a"].required && rules["b"].required);
    assert_eq!((rules["a"].min_length, rules["a"].max_length), (16, 1000));
    assert_eq!(rules["b"].min_length, 7);
}

/// A quoted scalar's continuation at its key's indentation, which
/// libyaml and yaml.v3 read and saphyr-parser (and serde-saphyr's
/// parser) refuse,
/// is read through cli-core's pre-pass; an error after it keeps the
/// file's own line and column.
#[test]
fn a_continuation_saphyr_refuses_is_read_through_the_pre_pass() {
    let rules = parse(
        "wrapped.schema.yml",
        "a:\n  description: \"first\n  second\"\n  type: string\n",
    )
    .expect("loads");
    assert_eq!(rules["a"].description.as_deref(), Some("first second"));
    assert_eq!(rules["a"].kind, Some(Kind::String));
    let message = error("a:\n  description: \"first\n  second\"\n  typ: string\n");
    assert!(
        message.contains("unknown field `typ`") && message.ends_with("at line 4, column 3"),
        "{message}"
    );
    // A syntax error the pre-pass can't mend is saphyr's own.
    let message = error("a: {type: string\n");
    assert!(
        message.starts_with("schema strict.schema.yml: syntax error: "),
        "{message}"
    );
}

/// A pattern repeated in a schema (motd's colour) is one compiled
/// regex for every rule that holds it, kept only while that schema
/// loads; a repeated pattern that doesn't compile fails at its first
/// place.
#[test]
fn a_repeated_pattern_is_compiled_once_per_load() {
    let rules = parse(
        "colours.schema.yml",
        "a:\n  pattern: '^#[0-9a-f]{3}$'\nb:\n  pattern: '^#[0-9a-f]{3}$'\nc:\n  pattern: '^x$'\n",
    )
    .expect("loads");
    let [a, b, c] = ["a", "b", "c"].map(|key| rules[key].pattern.as_ref().expect("pattern"));
    assert!(a.is_match("#a1f") && b.is_match("#a1f") && !b.is_match("a1f"));
    assert!(c.is_match("x") && !c.is_match("#a1f"));
    assert!(COMPILED.with_borrow(Option::is_none));
    let message = error("a:\n  pattern: '^#(['\nb:\n  pattern: '^#(['\n");
    assert!(message.contains("line 2"), "{message}");
    assert!(COMPILED.with_borrow(Option::is_none));
    // Outside a load, nothing is kept.
    compile("^y$").expect("compiles");
    assert!(COMPILED.with_borrow(Option::is_none));
}

/// A pattern too big for regex's size limit says so, on one line.
#[test]
fn a_pattern_too_big_says_so() {
    let message = error("colour:\n  type: string\n  pattern: 'a{1000}{1000}{1000}'\n");
    assert!(
        message.contains("byte limit") && message.contains("line 3"),
        "{message}"
    );
    assert!(!message.contains('\n'), "{message}");
}

/// A pattern regex-syntax refuses after parsing (an unknown Unicode
/// property) gives its reason too.
#[test]
fn a_pattern_refused_in_translation_says_why() {
    let message = error("colour:\n  type: string\n  pattern: '\\p{Nope}'\n");
    assert!(message.contains("Unicode property not found"), "{message}");
}

#[test]
fn a_missing_file_says_so() {
    let dir = tempfile::tempdir().expect("temp dir");
    let message = load(&dir.path().join("gone.schema.yml"), "gone.schema.yml")
        .expect_err("missing")
        .to_string();
    assert_eq!(message, "schema gone.schema.yml doesn't exist");
}

/// A valid schema padded past 1 MiB: only the size can refuse it.
#[test]
fn a_file_over_a_mebibyte_is_refused() {
    let dir = tempfile::tempdir().expect("temp dir");
    let path = dir.path().join("huge.schema.yml");
    let schema = format!("user:\n  type: string\n# {}\n", "x".repeat(1 << 20));
    assert!(parse("huge.schema.yml", &schema).is_ok());
    std::fs::write(&path, schema).expect("write");
    let message = load(&path, "huge.schema.yml")
        .expect_err("too big")
        .to_string();
    assert!(message.starts_with("schema huge.schema.yml: "), "{message}");
    assert!(message.contains("bigger than"), "{message}");
}

#[test]
fn load_reads_and_parses_the_file() {
    let dir = tempfile::tempdir().expect("temp dir");
    let path = dir.path().join("one.schema.yml");
    std::fs::write(&path, "user:\n  type: string\n").expect("write");
    let rules = load(&path, "one.schema.yml").expect("loads");
    assert_eq!(rules["user"].kind, Some(Kind::String));
    std::fs::write(&path, "user:\n  typ: string\n").expect("write");
    let message = load(&path, "one.schema.yml")
        .expect_err("strict")
        .to_string();
    assert!(
        message.contains("one.schema.yml") && message.contains("`typ`"),
        "{message}"
    );
}

#[test]
fn skip_docs_discards_doc_fields_while_keeping_validation_errors() {
    let valid = "a:\n  type: string\n  description: text\n  example: [1, {k: v, b: true, f: 1.5, n: null}]\nb:\n  description:\n  example:\n";
    let outer = SkipDocs::start();
    let inner = SkipDocs::start();
    let rules = parse("docs.schema.yml", valid).expect("loads");
    assert_eq!(rules["a"].kind, Some(Kind::String));
    assert!(rules["a"].description.is_none());
    assert!(rules["a"].example.is_none());
    assert!(rules["b"].description.is_none());
    assert!(rules["b"].example.is_none());
    // Non-LIFO drop keeps skipping active until every guard drops.
    drop(outer);
    assert_eq!(SKIP_DOCS.get(), 1);
    drop(inner);
    assert_eq!(SKIP_DOCS.get(), 0);
}

#[test]
fn skip_docs_matches_every_example_error_and_restores_state() {
    let cases = [
        "a:\n  description: [x]\n",
        "a:\n  example: .inf\n",
        "a:\n  example: {1: x, 0x1: y}\n",
        "a:\n  example: {[k]: 1}\n",
        "a:\n  example: {~: 1}\n",
    ];
    for bad in cases {
        let full_err = error(bad);
        let skipped_err = {
            let _guard = SkipDocs::start();
            error(bad)
        };
        assert_eq!(SKIP_DOCS.get(), 0);
        assert_eq!(skipped_err, full_err, "{bad}");
    }
}

#[test]
fn compiled_cache_is_reentrant_across_loads() {
    let outer = Compiled::start();
    let inner = Compiled::start();
    parse("one.schema.yml", "a:\n  pattern: '^#[0-9a-f]{3}$'\n").expect("loads");
    assert!(COMPILED.with_borrow(|c| c.as_ref().is_some_and(|m| m.len() == 1)));
    drop(outer);
    parse("two.schema.yml", "b:\n  pattern: '^#[0-9a-f]{6}$'\n").expect("loads");
    assert!(COMPILED.with_borrow(|c| c.as_ref().is_some_and(|m| m.len() == 2)));
    drop(inner);
    assert!(COMPILED.with_borrow(Option::is_none));
}
