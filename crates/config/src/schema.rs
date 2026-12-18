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
mod tests;
