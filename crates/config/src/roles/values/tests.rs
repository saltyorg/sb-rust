//! The users' values sb reads (the announcement-conditions spec, "Rules",
//! D9 and D12), on invented text.

use super::*;

/// The reference to the bare name `name`.
fn bare(name: &str) -> Piece<'_> {
    Piece::Var(Reference {
        name,
        keys: Vec::new(),
    })
}

#[test]
fn literal_text_and_bare_variables() {
    assert_eq!(
        pieces("/srv/appdata"),
        Ok(vec![Piece::Text("/srv/appdata")])
    );
    assert_eq!(
        pieces("{{ base }}/apps/{{\tsonarr_name\n}}"),
        Ok(vec![
            bare("base"),
            Piece::Text("/apps/"),
            bare("sonarr_name"),
        ])
    );
    assert_eq!(pieces("{{x}}"), Ok(vec![bare("x")]));
    assert_eq!(pieces("a}}b"), Ok(vec![Piece::Text("a}}b")]));
    assert_eq!(pieces(""), Ok(vec![]));
}

#[test]
fn anything_but_a_bare_variable_is_refused() {
    for (text, reason) in [
        (
            "{{ x | lower }}",
            "a `{{ }}` block holds more than a variable and its keys",
        ),
        (
            "{{ lookup('env', 'A') }}",
            "a `{{ }}` block holds more than a variable and its keys",
        ),
        (
            "{{ a + b }}",
            "a `{{ }}` block holds more than a variable and its keys",
        ),
        (
            "{{ a.b() }}",
            "a `{{ }}` block holds more than a variable and its keys",
        ),
        (
            "{{- x }}",
            "a `{{ }}` block holds more than a variable and its keys",
        ),
        (
            "{{ x -}}",
            "a `{{ }}` block holds more than a variable and its keys",
        ),
        (
            "{{ 1x }}",
            "a `{{ }}` block holds more than a variable and its keys",
        ),
        (
            "{{ }}",
            "a `{{ }}` block holds more than a variable and its keys",
        ),
        ("/a/{{ x", "`{{` isn't closed"),
        ("{% if x %}a{% endif %}", "`{%` and `{#` aren't read"),
        ("a{# c #}", "`{%` and `{#` aren't read"),
    ] {
        assert_eq!(pieces(text), Err(reason.to_string()), "{text}");
    }
}

#[test]
fn jinja_constants_and_ansibles_special_names_are_refused() {
    for name in [
        "not",
        "true",
        "False",
        "none",
        "None",
        "omit",
        "hostvars",
        "inventory_hostname",
        "role_name",
        "ansible_facts",
        "ansible_hostname",
        "lookup",
        "range",
    ] {
        let text = format!("/x/{{{{ {name} }}}}");
        assert_eq!(
            pieces(&text),
            Err("a `{{ }}` block names a variable Jinja or Ansible defines".to_string()),
            "{name}"
        );
    }
    assert_eq!(pieces("{{ ansible }}"), Ok(vec![bare("ansible")]));
}

#[test]
fn references_into_mappings() {
    let user = |keys: &[&'static str]| {
        Piece::Var(Reference {
            name: "user",
            keys: keys.to_vec(),
        })
    };
    for (text, keys) in [
        ("{{ user.name }}", &["name"][..]),
        ("{{user . name}}", &["name"]),
        ("{{ user['name'] }}", &["name"]),
        ("{{ user[ \"a b\" ] }}", &["a b"]),
        ("{{ user.sub['items'].deep }}", &["sub", "items", "deep"]),
    ] {
        assert_eq!(pieces(text), Ok(vec![user(keys)]), "{text}");
    }
    assert_eq!(
        Reference {
            name: "user",
            keys: vec!["sub", "a b"]
        }
        .to_string(),
        "user.sub['a b']"
    );
    assert_eq!(
        Reference {
            name: "m",
            keys: vec!["a']['b"]
        }
        .to_string(),
        "m[\"a']['b\"]",
        "not the label of `m['a']['b']`"
    );
}

#[test]
fn what_jinja_would_read_as_an_attribute_or_an_index_is_refused() {
    for text in [
        "{{ user.items }}",
        "{{ user.get }}",
        "{{ user._ansible_tags_mapping }}",
        "{{ user._x }}",
        "{{ user.0 }}",
        "{{ user[0] }}",
        "{{ user[name] }}",
        "{{ user['a\\'b'] }}",
        "{{ user['a' }}",
        "{{ user. }}",
        "{{ user.name. }}",
        "{{ user..name }}",
    ] {
        assert!(pieces(text).is_err(), "{text}");
    }
    assert_eq!(
        pieces("{{ user.items }}"),
        Err("a `{{ }}` block names a method of Ansible's mappings, not a key".into())
    );
}

/// A subscript key sb would quote in a reason is one a terminal shows as
/// written and short: a control character, an invisible or direction
/// mark, or more than 255 bytes make the block unknown (the spec's Never
/// list: reasons name keys, and keys mustn't carry anything else).
#[test]
fn subscript_keys_with_controls_or_past_255_bytes_are_refused() {
    let refused = "a `{{ }}` block has a key sb won't quote in a reason";
    for key in ["a\u{1b}[31m", "a\nb", "a\u{202e}b", "a\u{200b}b"] {
        assert_eq!(
            pieces(&format!("{{{{ user['{key}'] }}}}")),
            Err(refused.into()),
            "{key:?}"
        );
    }
    let long = "k".repeat(256);
    assert_eq!(
        pieces(&format!("{{{{ user['{long}'] }}}}")),
        Err(refused.into())
    );
    let most = "k".repeat(255);
    assert!(pieces(&format!("{{{{ user['{most}'] }}}}")).is_ok());
    assert!(pieces("{{ user[\"it's\"] }}").is_ok(), "quotes stay keys");
}
