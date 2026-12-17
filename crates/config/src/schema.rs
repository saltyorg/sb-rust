//! Saltbox's schema files (`schema/*.schema.yml`), loaded strictly into
//! typed rules (config spec, "Schema rules" and decision 5): sb-go's
//! `SchemaRule`, plus `pattern` and `additionalProperties`. Any key, type,
//! format or validator name sb doesn't know, a malformed value or a
//! pattern that doesn't compile fails loading, naming the file and the
//! line and column (and the key or value, where one is at fault).

use std::cell::Cell;
use std::collections::{BTreeMap, HashMap};
use std::fmt;
use std::marker::PhantomData;
use std::path::Path;

use serde::Deserialize;
use serde::de::{self, Deserializer, IntoDeserializer, MapAccess, SeqAccess, Visitor};

mod events;

/// A schema file's rules: its top-level keys, each a config file's key.
pub type Rules = BTreeMap<String, Rule>;

/// One key's rule (sb-go's `SchemaRule`).
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Rule {
    /// None: no type check (sb-go's empty or missing type).
    #[serde(rename = "type", default, deserialize_with = "name")]
    pub kind: Option<Kind>,
    #[serde(default)]
    pub required: bool,
    #[serde(default, deserialize_with = "name")]
    pub format: Option<Format>,
    /// In bytes, as sb-go's `len`.
    #[serde(default)]
    pub min_length: usize,
    /// In bytes; 0 means no limit, as sb-go.
    #[serde(default)]
    pub max_length: usize,
    pub not_equals: Option<Scalar>,
    #[serde(default)]
    pub required_with: Vec<String>,
    #[serde(default)]
    pub required_when_true: Vec<String>,
    #[serde(default)]
    pub validate_when_true: Vec<String>,
    #[serde(default, deserialize_with = "name")]
    pub custom_validator: Option<Validator>,
    #[serde(default, deserialize_with = "pattern")]
    pub pattern: Option<regex::Regex>,
    pub properties: Option<Rules>,
    pub items: Option<Box<Rule>>,
    #[serde(rename = "additionalProperties")]
    pub additional_properties: Option<Additional>,
    /// For the example a file's generator writes (`sb motd
    /// --generate-config`, motd decision 18); no check reads it.
    #[serde(default, deserialize_with = "description")]
    pub description: Option<String>,
    /// The example value, as written (any YAML value with string keys);
    /// for the generator, as `description`. A `null` reads as none, as
    /// yaml.v3's `nil` does for sb-go.
    #[serde(default, deserialize_with = "example")]
    pub example: Option<serde_json::Value>,
}

/// A rule's `type`: sb-go's plain types and its type validators.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    Object,
    Array,
    String,
    Boolean,
    Number,
    Float,
    AnsibleBool,
    Subdomain,
    Hostname,
    DirectoryPath,
    Url,
    Timezone,
    CronTime,
    RcloneTemplate,
    SshKeyOrUrl,
    Password,
}

/// A rule's `format` (sb-go's `validateFormat`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Format {
    Email,
    Hostname,
    Url,
}

/// A rule's `custom_validator`: sb-go's registry, without
/// `validate_rclone_remote` (decision 6).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Validator {
    ValidateSshKeyOrUrl,
    ValidatePasswordStrength,
    ValidateCloudflareConfig,
    ValidateDockerhubConfig,
    ValidateAnsibleBool,
    ValidateTimezone,
    ValidateCronTime,
    ValidateDirectoryPath,
    ValidateRcloneTemplate,
    ValidateWholeNumber,
    ValidateUrl,
    ValidatePositiveNumber,
    ValidateSubdomain,
    ValidateHostname,
}

/// A `not_equals` value: a scalar, as serde-saphyr 2.0.0 resolved it and
/// sb's schema reader still does ([`events`]). Unquoted `yes`, `on`, `y`
/// and leading-zero numbers resolve differently from sb-go's yaml.v3 (the
/// spec's differences); Saltbox quotes its values.
#[derive(Clone, Debug, PartialEq)]
pub enum Scalar {
    Bool(bool),
    Int(i64),
    Float(f64),
    Str(String),
}

/// `additionalProperties`: a rule for every key outside `properties`, or
/// whether such keys are allowed at all.
#[derive(Clone, Debug)]
pub enum Additional {
    Allowed(bool),
    Rule(Box<Rule>),
}

/// A schema file that can't be used.
#[derive(Debug, thiserror::Error)]
pub enum SchemaError {
    #[error("schema {file}: {source}")]
    Read {
        file: String,
        #[source]
        source: sb_cli_core::config::ConfigError,
    },
    #[error("schema {file} doesn't exist")]
    Missing { file: String },
    #[error("schema {file}: {message}")]
    Invalid { file: String, message: String },
}

/// `Scalar` by hand rather than serde's `untagged`, which reports any
/// mismatch as "did not match any variant" at the mapping's start; a
/// visitor keeps the reader's own error and position
/// (<https://serde.rs/impl-deserialize.html>).
impl<'de> Deserialize<'de> for Scalar {
    fn deserialize<D: Deserializer<'de>>(de: D) -> Result<Self, D::Error> {
        struct ScalarVisitor;
        impl Visitor<'_> for ScalarVisitor {
            type Value = Scalar;
            fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
                f.write_str("a string, number or boolean")
            }
            fn visit_bool<E: de::Error>(self, v: bool) -> Result<Scalar, E> {
                Ok(Scalar::Bool(v))
            }
            fn visit_i64<E: de::Error>(self, v: i64) -> Result<Scalar, E> {
                Ok(Scalar::Int(v))
            }
            fn visit_u64<E: de::Error>(self, v: u64) -> Result<Scalar, E> {
                i64::try_from(v)
                    .map(Scalar::Int)
                    .map_err(|_| E::custom("number too large"))
            }
            fn visit_f64<E: de::Error>(self, v: f64) -> Result<Scalar, E> {
                Ok(Scalar::Float(v))
            }
            fn visit_str<E: de::Error>(self, v: &str) -> Result<Scalar, E> {
                Ok(Scalar::Str(v.to_string()))
            }
        }
        de.deserialize_any(ScalarVisitor)
    }
}

/// `Additional` by hand, as `Scalar`: a bool, or a mapping read as a
/// `Rule` through `MapAccessDeserializer`, so an error inside the rule
/// keeps its message and position.
impl<'de> Deserialize<'de> for Additional {
    fn deserialize<D: Deserializer<'de>>(de: D) -> Result<Self, D::Error> {
        struct AdditionalVisitor;
        impl<'de> Visitor<'de> for AdditionalVisitor {
            type Value = Additional;
            fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
                f.write_str("true, false or a rule")
            }
            fn visit_bool<E: de::Error>(self, v: bool) -> Result<Additional, E> {
                Ok(Additional::Allowed(v))
            }
            fn visit_map<A: MapAccess<'de>>(self, map: A) -> Result<Additional, A::Error> {
                Rule::deserialize(de::value::MapAccessDeserializer::new(map))
                    .map(|rule| Additional::Rule(Box::new(rule)))
            }
        }
        de.deserialize_any(AdditionalVisitor)
    }
}

/// A `type`, `format` or `custom_validator` name; empty means none, as an
/// empty string does in sb-go.
fn name<'de, D, T>(de: D) -> Result<Option<T>, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de>,
{
    match Option::<String>::deserialize(de)? {
        Some(text) if !text.is_empty() => {
            let value: de::value::StringDeserializer<D::Error> = text.into_deserializer();
            T::deserialize(value).map(Some)
        }
        _ => Ok(None),
    }
}

/// A `pattern`, compiled when the schema loads, so one that doesn't
/// compile fails loading where it stands (serde's custom error, which
/// the reader places at the value).
fn pattern<'de, D: Deserializer<'de>>(de: D) -> Result<Option<regex::Regex>, D::Error> {
    Option::<String>::deserialize(de)?
        .map(|source| {
            compile(&source).map_err(|reason| {
                de::Error::custom(format!("pattern `{source}` doesn't compile: {reason}"))
            })
        })
        .transpose()
}

/// A rule's `description`: validated as a string or null, and discarded
/// without allocating when [`SKIP_DOCS`] is active (validation runs never
/// read descriptions; `--generate-config` keeps them).
fn description<'de, D: Deserializer<'de>>(de: D) -> Result<Option<String>, D::Error> {
    struct SkipOptionStr;
    impl<'de> Visitor<'de> for SkipOptionStr {
        type Value = Option<String>;
        fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
            f.write_str("a string or null")
        }
        fn visit_none<E: de::Error>(self) -> Result<Self::Value, E> {
            Ok(None)
        }
        fn visit_some<D: Deserializer<'de>>(self, de: D) -> Result<Self::Value, D::Error> {
            SkipStr::deserialize(de).map(|SkipStr| None)
        }
    }
    if SKIP_DOCS.get() == 0 {
        return Option::<String>::deserialize(de);
    }
    de.deserialize_option(SkipOptionStr)
}

/// A rule's `example`: validated with the exact same rules as
/// `Option<serde_json::Value>` (string map keys, duplicate keys, finite
/// floats, depth and node budgets), without allocating a JSON value tree
/// when [`SKIP_DOCS`] is active.
fn example<'de, D: Deserializer<'de>>(de: D) -> Result<Option<serde_json::Value>, D::Error> {
    struct SkipOptionValue;
    impl<'de> Visitor<'de> for SkipOptionValue {
        type Value = Option<serde_json::Value>;
        fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
            f.write_str("any valid YAML value")
        }
        fn visit_none<E: de::Error>(self) -> Result<Self::Value, E> {
            Ok(None)
        }
        fn visit_some<D: Deserializer<'de>>(self, de: D) -> Result<Self::Value, D::Error> {
            SkipValue::deserialize(de).map(|SkipValue| None)
        }
    }
    if SKIP_DOCS.get() == 0 {
        return Option::<serde_json::Value>::deserialize(de);
    }
    de.deserialize_option(SkipOptionValue)
}

/// Validates a borrowed string without allocating a `String`
/// (<https://serde.rs/impl-deserialize.html>).
struct SkipStr;

impl<'de> Deserialize<'de> for SkipStr {
    fn deserialize<D: Deserializer<'de>>(de: D) -> Result<Self, D::Error> {
        struct StrVisitor;
        impl Visitor<'_> for StrVisitor {
            type Value = SkipStr;
            fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
                f.write_str("a string")
            }
            fn visit_str<E: de::Error>(self, _: &str) -> Result<SkipStr, E> {
                Ok(SkipStr)
            }
        }
        de.deserialize_str(StrVisitor)
    }
}

/// Validates any JSON-compatible YAML value (with string map keys, matching
/// `serde_json::Value`'s `Deserialize`) without allocating a value tree
/// (<https://serde.rs/impl-deserialize.html>). Why not
/// `serde::de::IgnoredAny`: its `visit_map` deserializes keys with
/// `IgnoredAny` too, which would accept non-string map keys (such as
/// `{[k]: 1}` or `{~: 1}`) that `serde_json::Value` refuses.
struct SkipValue;

impl<'de> Deserialize<'de> for SkipValue {
    fn deserialize<D: Deserializer<'de>>(de: D) -> Result<Self, D::Error> {
        struct ValueVisitor;
        impl<'de> Visitor<'de> for ValueVisitor {
            type Value = SkipValue;
            fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
                f.write_str("any valid YAML value")
            }
            fn visit_unit<E: de::Error>(self) -> Result<SkipValue, E> {
                Ok(SkipValue)
            }
            fn visit_bool<E: de::Error>(self, _: bool) -> Result<SkipValue, E> {
                Ok(SkipValue)
            }
            fn visit_i64<E: de::Error>(self, _: i64) -> Result<SkipValue, E> {
                Ok(SkipValue)
            }
            fn visit_u64<E: de::Error>(self, _: u64) -> Result<SkipValue, E> {
                Ok(SkipValue)
            }
            fn visit_f64<E: de::Error>(self, _: f64) -> Result<SkipValue, E> {
                Ok(SkipValue)
            }
            fn visit_str<E: de::Error>(self, _: &str) -> Result<SkipValue, E> {
                Ok(SkipValue)
            }
            fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<SkipValue, A::Error> {
                while seq.next_element::<SkipValue>()?.is_some() {}
                Ok(SkipValue)
            }
            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<SkipValue, A::Error> {
                while map.next_key::<SkipStr>()?.is_some() {
                    map.next_value::<SkipValue>()?;
                }
                Ok(SkipValue)
            }
        }
        de.deserialize_any(ValueVisitor)
    }
}

std::thread_local! {
    /// The patterns compiled while a schema loads ([`parse`]), by their
    /// text: Saltbox's motd schema holds one colour pattern nine times
    /// (the performance pass, 2026-11-20: with regex-syntax parsing only
    /// what regex refused, 1.5 M instructions fewer per load). None
    /// outside a load. Why not a
    /// `DeserializeSeed` carrying the map: every derived rule type would
    /// need a seed written by hand, for state only `pattern` reads. A clone
    /// shares the compiled regex, reference counted, with a search cache
    /// of its own
    /// (<https://docs.rs/regex/1.13.1/regex/index.html#sharing-a-regex-across-threads-can-result-in-contention>).
    static COMPILED: std::cell::RefCell<Option<HashMap<String, regex::Regex>>> =
        const { std::cell::RefCell::new(None) };

    /// Nesting depth of active [`Compiled`] guards on this thread, so
    /// non-LIFO drops cannot clear the cache while an inner guard is live.
    static COMPILED_DEPTH: Cell<usize> = const { Cell::new(0) };

    /// Nesting depth of active [`SkipDocs`] guards on this thread: when
    /// non-zero, `description` and `example` are validated without
    /// allocating strings or JSON value trees.
    static SKIP_DOCS: Cell<usize> = const { Cell::new(0) };
}

/// [`COMPILED`] kept for one schema load or a multi-schema validation pass:
/// re-entrant and `!Send + !Sync` (cannot be held across an `.await` in a
/// `Send` future). Cleared when the last active guard on this thread drops.
pub(crate) struct Compiled(PhantomData<*const ()>);

impl Compiled {
    pub(crate) fn start() -> Self {
        let depth = COMPILED_DEPTH.get();
        COMPILED_DEPTH.set(depth + 1);
        if depth == 0 {
            COMPILED.with_borrow_mut(|compiled| *compiled = Some(HashMap::new()));
        }
        Self(PhantomData)
    }
}

impl Drop for Compiled {
    fn drop(&mut self) {
        let remaining = COMPILED_DEPTH.get().saturating_sub(1);
        COMPILED_DEPTH.set(remaining);
        if remaining == 0 {
            COMPILED.with_borrow_mut(|compiled| *compiled = None);
        }
    }
}

/// Skips allocating `description` and `example` values during schema loads
/// on this thread while keeping full validation. Re-entrant and `!Send + !Sync`
/// (cannot be held across an `.await` in a `Send` future).
pub(crate) struct SkipDocs(PhantomData<*const ()>);

impl SkipDocs {
    pub(crate) fn start() -> Self {
        SKIP_DOCS.set(SKIP_DOCS.get() + 1);
        Self(PhantomData)
    }
}

impl Drop for SkipDocs {
    fn drop(&mut self) {
        SKIP_DOCS.set(SKIP_DOCS.get().saturating_sub(1));
    }
}

/// `source` as a regex ([`COMPILED`]'s when this load has compiled it),
/// or why not, in one line: a syntax error's kind from regex-syntax (the
/// parser regex uses, with the same defaults; `regex::Error` only carries
/// its multi-line rendering), or regex's size limit. regex-syntax parses
/// only a pattern regex refused, which parsed it already.
fn compile(source: &str) -> Result<regex::Regex, String> {
    if let Some(found) = COMPILED.with_borrow(|compiled| compiled.as_ref()?.get(source).cloned()) {
        return Ok(found);
    }
    let compiled = regex::Regex::new(source).map_err(|err| match regex_syntax::parse(source) {
        Err(regex_syntax::Error::Parse(err)) => err.kind().to_string(),
        Err(regex_syntax::Error::Translate(err)) => err.kind().to_string(),
        Err(other) => other.to_string(),
        Ok(_) => match err {
            regex::Error::CompiledTooBig(limit) => {
                format!("it compiles to more than the {limit}-byte limit")
            }
            other => other.to_string(),
        },
    })?;
    COMPILED.with_borrow_mut(|cache| {
        if let Some(cache) = cache {
            cache.insert(source.to_string(), compiled.clone());
        }
    });
    Ok(compiled)
}

/// `text`, the schema file shown as `file` (already escaped for the
/// screen), as rules.
///
/// # Errors
///
/// [`SchemaError::Invalid`] when the text isn't a valid schema.
pub fn parse(file: &str, text: &str) -> Result<Rules, SchemaError> {
    let _compiled = Compiled::start();
    events::from_str(text).map_err(|err| SchemaError::Invalid {
        file: file.to_string(),
        message: err.to_string(),
    })
}

/// The schema file at `path`, shown as `file` (already escaped), as rules:
/// read as cli-core reads Saltbox's files (a regular file up to 1 MiB, in
/// UTF-8).
///
/// # Errors
///
/// A [`SchemaError`] when the file is missing or can't be read, or isn't a
/// valid schema.
pub fn load(path: &Path, file: &str) -> Result<Rules, SchemaError> {
    let file = file.to_string();
    match sb_cli_core::config::read_small(path) {
        Ok(Some(text)) => parse(&file, &text),
        Ok(None) => Err(SchemaError::Missing { file }),
        Err(source) => Err(SchemaError::Read { file, source }),
    }
}

#[cfg(test)]
mod tests {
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
        let message =
            error("remote:\n  type: string\n  custom_validator: validate_rclone_remote\n");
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
        let rules =
            parse("keys.schema.yml", "a:\n  example: {1: p, '1': q, -1: r}\n").expect("loads");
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
}
