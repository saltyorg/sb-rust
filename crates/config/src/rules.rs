//! sb-go's schema rules over a config file (config spec, "Schema rules";
//! sb-go's `saltbox/yaml_schema.go`), collecting every issue rather than
//! stopping at the first (decision 2): within one field the first failed
//! check is its issue, as in sb-go; every field and nested object is
//! checked. Messages keep sb-go's wording without its `field '<path>'`
//! prefix, which the issue's path replaces. "is required" points at the
//! parent key (1:1 at the top), "unknown field" at the key, everything
//! else at the value.

use std::collections::BTreeSet;

use crate::issue::Issue;
use crate::scalar::Value;
use crate::schema::{Additional, Format, Kind, Rule, Rules, Validator};
use crate::secret;
use crate::tree::{Data, Node};

/// The validators the rules call (Task 7's): type validators through the
/// validator they stand for, sync custom validators, the password
/// warning, and the credential sections' structure.
pub trait Validators {
    /// `validator` on `value`, whose parent mapping is `parent`: an error
    /// message, or a warning that doesn't fail the file. A `secret` value
    /// is never echoed in either (`secret::shown`).
    fn validate(&self, validator: Validator, value: &Node, parent: &Node, secret: bool) -> Verdict;

    /// The short-password warning for a `type: password` value, if any.
    fn password_warning(&self, value: &Node) -> Option<String>;

    /// The structure of a credential section (`validate_cloudflare_config`
    /// or `validate_dockerhub_config` on `value`, in `parent`): sb-go's
    /// `…Sync` half, before any network check.
    fn credentials(&self, validator: Validator, value: &Node, parent: &Node) -> Credentials;
}

/// A credential section's structure.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Credentials {
    /// None set: the check is skipped.
    Missing,
    /// Set wrongly (a scoped token beside a global key, say): the issue.
    Invalid(String),
    /// Set: the check runs with this login, if the section has no issues
    /// of its own. The login is what the structure check accepted, so the
    /// run checks exactly that and can't find a ready section without one.
    Ready(Login),
}

/// The login a ready credential section holds. Its debug output shows no
/// secret (both credential types redact theirs).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Login {
    /// `validate_cloudflare_config`: the credentials and accounts.yml's
    /// `user.domain`, the zone asked about.
    Cloudflare {
        credentials: crate::cloudflare::Credentials,
        domain: String,
    },
    /// `validate_dockerhub_config`.
    Dockerhub(crate::dockerhub::DockerhubLogin),
}

impl Login {
    /// The validator whose check this is.
    #[must_use]
    pub fn validator(&self) -> Validator {
        match self {
            Login::Cloudflare { .. } => Validator::ValidateCloudflareConfig,
            Login::Dockerhub(_) => Validator::ValidateDockerhubConfig,
        }
    }

    /// The key path of a value the login takes from outside its own
    /// section: Cloudflare's zone, accounts.yml's `user.domain`.
    #[must_use]
    pub fn reads(&self) -> Option<&'static str> {
        match self {
            Login::Cloudflare { .. } => Some("user.domain"),
            Login::Dockerhub(_) => None,
        }
    }
}

/// What a validator found.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Verdict {
    Valid,
    Warning(String),
    Invalid(String),
}

/// A credential check the rules asked for, run after validation (Tasks
/// 8-10). Its debug output names the check and the key, never the values
/// it carries (term-ui decision 8).
#[derive(Clone, PartialEq)]
pub struct Request {
    /// The section's key path (`cloudflare`, `dockerhub`).
    pub path: String,
    pub login: Login,
}

impl Request {
    /// The validator whose check this is.
    #[must_use]
    pub fn validator(&self) -> Validator {
        self.login.validator()
    }
}

impl std::fmt::Debug for Request {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Request")
            .field("validator", &self.validator())
            .field("path", &self.path)
            .finish_non_exhaustive()
    }
}

/// Everything the rules found in one file.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Report {
    /// Sorted by position.
    pub issues: Vec<Issue>,
    pub warnings: Vec<String>,
    pub requests: Vec<Request>,
    /// Credential checks with no credentials set.
    pub skipped: Vec<Validator>,
    /// Credential checks left out because a value they read from another
    /// section has an issue.
    pub blocked: Vec<Blocked>,
}

/// A credential check left out until a value it reads is fixed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Blocked {
    pub validator: Validator,
    /// The key path of the value with the issue (`user.domain`).
    pub reads: &'static str,
}

/// `root`, the file shown as `file`, checked against `rules`.
pub fn validate(file: &str, root: &Node, rules: &Rules, validators: &dyn Validators) -> Report {
    let mut walk = Walk {
        file,
        validators,
        report: Report::default(),
    };
    walk.object(root, rules, None, "", (1, 1));
    let report = &mut walk.report;
    report.issues.sort();
    // A check whose login reads another section's value waits for that
    // value's issue to be fixed (config spec, "When the checks run"), as
    // one waits for its own section's.
    let issues = &report.issues;
    let (blocked, requests) = std::mem::take(&mut report.requests)
        .into_iter()
        .partition::<Vec<_>, _>(|request| {
            request
                .login
                .reads()
                .is_some_and(|path| issues.iter().any(|issue| issue.path == path))
        });
    report.requests = requests;
    report.blocked = blocked
        .iter()
        .filter_map(|request| {
            Some(Blocked {
                validator: request.validator(),
                reads: request.login.reads()?,
            })
        })
        .collect();
    walk.report
}

/// The secret paths of files checked against `rules` (`secret::is_secret`
/// with each path's type), for `tree::build`'s messages before the rules
/// run: through properties, `[n]` items and `additionalProperties`. A path
/// the schema doesn't reach (a key in a structure it doesn't expect, such
/// as a list where a mapping belongs) is secret by its key's name: the
/// name of a credential key or of any `type: password` field (config-L2),
/// or a name the shared key-name rule calls secret, as on the schema.
pub fn secret_paths(rules: &Rules) -> impl Fn(&str) -> bool + '_ {
    let mut names: BTreeSet<&str> = secret::credential_names().collect();
    password_names(rules, &mut names);
    move |path| {
        if let Some(rule) = rule_at(rules, path) {
            secret::is_secret(path, rule.kind)
        } else {
            let key = secret::key_name(path);
            names.contains(key) || crate::facts::secret::is_secret_key(key)
        }
    }
}

/// The names of every `type: password` property in `rules`, at any depth
/// (an array's items or an `additionalProperties` rule has no name).
fn password_names<'a>(rules: &'a Rules, names: &mut BTreeSet<&'a str>) {
    fn walk<'a>(rule: &'a Rule, names: &mut BTreeSet<&'a str>) {
        if let Some(properties) = &rule.properties {
            password_names(properties, names);
        }
        if let Some(items) = &rule.items {
            walk(items, names);
        }
        if let Some(Additional::Rule(other)) = &rule.additional_properties {
            walk(other, names);
        }
    }
    for (name, rule) in rules {
        if rule.kind == Some(Kind::Password) {
            names.insert(name);
        }
        walk(rule, names);
    }
}

/// The rule a dotted path (with `[n]` items) reaches, if the schema
/// reaches it.
fn rule_at<'a>(rules: &'a Rules, path: &str) -> Option<&'a Rule> {
    let mut properties = Some(rules);
    let mut additional: Option<&Additional> = None;
    let mut rule: Option<&Rule> = None;
    for segment in path.split('.') {
        let name = segment.split('[').next().unwrap_or(segment);
        rule = properties.and_then(|p| p.get(name)).or(match additional {
            Some(Additional::Rule(r)) => Some(r),
            _ => None,
        });
        for _ in segment.matches('[') {
            rule = rule.and_then(|r| r.items.as_deref());
            if rule.is_none() {
                break;
            }
        }
        // Past the rules no deeper segment has one: a deep file's paths
        // are read only as far as its schema goes.
        rule?;
        properties = rule.and_then(|r| r.properties.as_ref());
        additional = rule.and_then(|r| r.additional_properties.as_ref());
    }
    rule
}

/// The type validators and the validator each stands for (sb-go's
/// `builtInValidators`).
fn type_validator(kind: Kind) -> Option<Validator> {
    Some(match kind {
        Kind::AnsibleBool => Validator::ValidateAnsibleBool,
        Kind::Subdomain => Validator::ValidateSubdomain,
        Kind::Hostname => Validator::ValidateHostname,
        Kind::DirectoryPath => Validator::ValidateDirectoryPath,
        Kind::Url => Validator::ValidateUrl,
        Kind::Timezone => Validator::ValidateTimezone,
        Kind::CronTime => Validator::ValidateCronTime,
        Kind::RcloneTemplate => Validator::ValidateRcloneTemplate,
        Kind::SshKeyOrUrl => Validator::ValidateSshKeyOrUrl,
        Kind::Password => Validator::ValidatePasswordStrength,
        Kind::Object | Kind::Array | Kind::String | Kind::Boolean | Kind::Number | Kind::Float => {
            return None;
        }
    })
}

fn join(path: &str, key: &str) -> String {
    if path.is_empty() {
        key.to_string()
    } else {
        format!("{path}.{key}")
    }
}

struct Walk<'a> {
    file: &'a str,
    validators: &'a dyn Validators,
    report: Report,
}

impl Walk<'_> {
    fn issue(&mut self, (line, column): (usize, usize), path: &str, message: String) {
        self.report.issues.push(Issue {
            file: self.file.to_string(),
            line,
            column,
            path: path.to_string(),
            message,
            kind: crate::issue::Kind::Rule,
        });
    }

    /// The mapping `obj` at `path` (its key at `key_at`) against
    /// `properties`, its other keys against `additional` (unknown fields
    /// when there is none or it is `false`). sb-go's
    /// `validateObjectWithTypeFlexibility`.
    fn object(
        &mut self,
        obj: &Node,
        properties: &Rules,
        additional: Option<&Additional>,
        path: &str,
        key_at: (usize, usize),
    ) {
        for (name, rule) in properties {
            let field = join(path, name);
            let Some((key, value)) = obj.entry(name) else {
                if required(rule, obj) {
                    self.issue(key_at, &field, "is required".to_string());
                } else if let Some(validator) = credential(rule) {
                    self.report.skipped.push(validator);
                }
                continue;
            };
            if validated(rule, obj) {
                self.field(value, rule, &field, obj, (key.line, key.column));
            }
        }
        let Data::Mapping(entries) = &obj.data else {
            return;
        };
        for (key, value) in entries
            .iter()
            .filter(|(k, _)| !properties.contains_key(&k.text))
        {
            let field = join(path, &key.text);
            match additional {
                Some(Additional::Allowed(true)) => {}
                Some(Additional::Rule(rule)) => {
                    if validated(rule, obj) {
                        self.field(value, rule, &field, obj, (key.line, key.column));
                    }
                }
                Some(Additional::Allowed(false)) | None => {
                    self.issue((key.line, key.column), &field, "unknown field".to_string());
                }
            }
        }
    }

    /// `value` at `path` (its key at `key_at`) against `rule`, `parent`
    /// the mapping it sits in (an array's for its items, as sb-go): the
    /// first failed check is its issue; otherwise its object or items are
    /// walked. sb-go's `validateFieldWithTypeFlexibility`.
    fn field(
        &mut self,
        value: &Node,
        rule: &Rule,
        path: &str,
        parent: &Node,
        key_at: (usize, usize),
    ) {
        if let Some(message) = self.checks(value, rule, parent, path) {
            self.issue((value.line, value.column), path, message);
            return;
        }
        // A credential section: its structure first (an issue at its key
        // when wrong, the section still walked); a check only when set and
        // the section has no issues of its own; skipped when not set.
        let mut request = None;
        if let Some(validator) = credential(rule) {
            if value.is_empty() {
                self.report.skipped.push(validator);
            } else {
                match self.validators.credentials(validator, value, parent) {
                    Credentials::Missing => self.report.skipped.push(validator),
                    Credentials::Invalid(message) => self.issue(key_at, path, message),
                    Credentials::Ready(login) => {
                        request = Some(Request {
                            path: path.to_string(),
                            login,
                        });
                    }
                }
            }
        }
        let before = self.report.issues.len();
        match (rule.kind, &value.data) {
            (Some(Kind::Object), Data::Mapping(_))
                if rule.properties.is_some() || rule.additional_properties.is_some() =>
            {
                let none = Rules::new();
                let properties = rule.properties.as_ref().unwrap_or(&none);
                self.object(
                    value,
                    properties,
                    rule.additional_properties.as_ref(),
                    path,
                    key_at,
                );
            }
            // A list where the schema describes an object's keys (Task 60;
            // sb-go skips it, a listed difference): its keys would go
            // unchecked, and Ansible can't read them as the object's. An
            // empty list stays as sb-go has it, as an empty value; a
            // credential section has its own structure issue.
            (Some(Kind::Object), Data::Sequence(items))
                if !items.is_empty()
                    && (rule.properties.is_some() || rule.additional_properties.is_some())
                    && credential(rule).is_none() =>
            {
                // motd.yml's older bare lists are migrated before the
                // check (`migrate`, motd decision 4); one left is this
                // issue too.
                let message = "must be an object, got a list".to_string();
                self.issue((value.line, value.column), path, message);
            }
            (Some(Kind::Array), Data::Sequence(items)) => {
                if let Some(item_rule) = &rule.items {
                    for (index, item) in items.iter().enumerate() {
                        let at = (item.line, item.column);
                        self.field(item, item_rule, &format!("{path}[{index}]"), parent, at);
                    }
                }
            }
            _ => {}
        }
        if let Some(request) = request
            && self.report.issues.len() == before
        {
            self.report.requests.push(request);
        }
    }

    /// The checks on one value in sb-go's order; the first that fails.
    fn checks(&mut self, value: &Node, rule: &Rule, parent: &Node, path: &str) -> Option<String> {
        if rule
            .not_equals
            .as_ref()
            .is_some_and(|forbidden| equals(value, forbidden))
        {
            return Some("must not equal its configured default value".to_string());
        }
        if !rule.required_with.is_empty()
            && rule
                .required_with
                .iter()
                .any(|other| parent.get(other).is_some_and(|v| !v.is_empty()))
            && value.is_empty()
        {
            return Some(format!(
                "is required when any of {} are present",
                rule.required_with.join(", ")
            ));
        }
        if !rule.required && value.is_empty() {
            return None;
        }
        if let Some(format) = rule.format {
            let Some(text) = string(value) else {
                return Some("must be a string".to_string());
            };
            let (valid, name) = match format {
                Format::Email => (valid_email(text), "a valid email address"),
                Format::Hostname => (valid_hostname(text), "a valid hostname"),
                Format::Url => (valid_url(text), "a valid URL"),
            };
            if !valid {
                return Some(format!("must be {name}"));
            }
        }
        if rule.min_length > 0 || rule.max_length > 0 {
            let Some(text) = string(value) else {
                return Some("must be a string".to_string());
            };
            let length = text.len();
            if length < rule.min_length {
                return Some(format!(
                    "must be at least {} characters long, got {length}",
                    rule.min_length
                ));
            }
            if rule.max_length > 0 && length > rule.max_length {
                return Some(format!(
                    "must be at most {} characters long, got {length}",
                    rule.max_length
                ));
            }
        }
        if let Some(pattern) = &rule.pattern {
            let Some(text) = string(value) else {
                return Some("must be a string".to_string());
            };
            if !pattern.is_match(text) {
                return Some(format!("must match the pattern `{}`", pattern.as_str()));
            }
        }
        let mut is_secret_cached = None;
        let mut is_secret =
            || *is_secret_cached.get_or_insert_with(|| secret::is_secret(path, rule.kind));
        match rule.kind {
            Some(Kind::Number) => {
                if let Some(message) = whole_number(value, is_secret()) {
                    return Some(message);
                }
            }
            Some(Kind::Float) => {
                if let Some(message) = float(value, is_secret()) {
                    return Some(message);
                }
            }
            _ => {}
        }
        if let Some(validator) = rule.kind.and_then(type_validator) {
            if let Some(message) = self.run(validator, value, parent, is_secret()) {
                return Some(message);
            }
            if rule.kind == Some(Kind::Password)
                && let Some(warning) = self.validators.password_warning(value)
            {
                self.report.warnings.push(warning);
            }
        }
        match rule.custom_validator {
            // The credential checks are `field`'s.
            Some(Validator::ValidateCloudflareConfig | Validator::ValidateDockerhubConfig)
            | None => None,
            Some(validator) => self.run(validator, value, parent, is_secret()),
        }
    }

    /// A sync validator's error; its warning is kept.
    fn run(
        &mut self,
        validator: Validator,
        value: &Node,
        parent: &Node,
        secret: bool,
    ) -> Option<String> {
        match self.validators.validate(validator, value, parent, secret) {
            Verdict::Valid => None,
            Verdict::Warning(warning) => {
                self.report.warnings.push(warning);
                None
            }
            Verdict::Invalid(message) => Some(message),
        }
    }
}

/// The credential check a rule names, if any (`field` handles these).
fn credential(rule: &Rule) -> Option<Validator> {
    rule.custom_validator.filter(|validator| {
        matches!(
            validator,
            Validator::ValidateCloudflareConfig | Validator::ValidateDockerhubConfig
        )
    })
}

/// sb-go's `isFieldRequired`: `required`, or an Ansible true in one of
/// `required_when_true`'s keys.
fn required(rule: &Rule, parent: &Node) -> bool {
    rule.required || any_ansible_true(&rule.required_when_true, parent)
}

/// sb-go's `shouldValidateField`: no `validate_when_true`, or an Ansible
/// true in one of its keys.
fn validated(rule: &Rule, parent: &Node) -> bool {
    rule.validate_when_true.is_empty() || any_ansible_true(&rule.validate_when_true, parent)
}

fn any_ansible_true(keys: &[String], parent: &Node) -> bool {
    keys.iter()
        .any(|key| parent.get(key).is_some_and(ansible_true))
}

/// sb-go's `parseAnsibleBool` giving true: a YAML `true`, or yes, true,
/// on or 1 as a string, trimmed, any case (an integer 1 isn't one).
fn ansible_true(value: &Node) -> bool {
    match &value.data {
        Data::Scalar(Value::Bool(b)) => *b,
        Data::Scalar(Value::Str(text)) => {
            matches!(
                text.trim().to_lowercase().as_str(),
                "yes" | "true" | "on" | "1"
            )
        }
        _ => false,
    }
}

/// Go's `reflect.DeepEqual` of a decoded value and a `not_equals`: the
/// same kind and value.
fn equals(value: &Node, forbidden: &crate::schema::Scalar) -> bool {
    use crate::schema::Scalar;
    match (&value.data, forbidden) {
        (Data::Scalar(Value::Bool(a)), Scalar::Bool(b)) => a == b,
        (Data::Scalar(Value::Int(a)), Scalar::Int(b)) => *a == i128::from(*b),
        // Exactly `==` (Go's), NaN unequal and -0 equal to 0; clippy's
        // `float_cmp` wants the comparison spelled out.
        (Data::Scalar(Value::Float(a)), Scalar::Float(b)) => {
            a.partial_cmp(b) == Some(std::cmp::Ordering::Equal)
        }
        (Data::Scalar(Value::Str(a)), Scalar::Str(b)) => a == b,
        _ => false,
    }
}

fn string(value: &Node) -> Option<&str> {
    match &value.data {
        Data::Scalar(Value::Str(text)) => Some(text),
        _ => None,
    }
}

// sb-go's email, hostname and URL patterns are matched by hand, each the
// same answer as regex's match of the pattern (the tests compare them on
// every short text of the characters that matter): why not regex, these
// three patterns' compile and the float's and the `[n]` item's
// (`scalar.rs`, `secret.rs`), the hostname's two `{0,61}` repeats most of
// it, were 1.9 M instructions, 8% of validate-config (the performance
// pass, 2026-11-20: 22.9 → 21.0 M); nor regex-lite, a crate new to the
// tree for a few lines each. Classes are ASCII, as written in the
// patterns.

/// sb-go's email pattern, `^[a-zA-Z0-9._%+-]+@[a-zA-Z0-9.-]+\.[a-zA-Z]{2,}$`:
/// one `@`, a local part of its characters, and a domain whose last `.`
/// follows at least one of its characters and precedes two letters or
/// more.
fn valid_email(text: &str) -> bool {
    let Some((local, domain)) = text.split_once('@') else {
        return false;
    };
    let Some((name, top)) = domain.rsplit_once('.') else {
        return false;
    };
    let all = |part: &str, more: &[u8]| {
        !part.is_empty()
            && part
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || more.contains(&b))
    };
    all(local, b"._%+-")
        && all(name, b".-")
        && top.len() >= 2
        && top.bytes().all(|b| b.is_ascii_alphabetic())
}

/// sb-go's URL pattern, `^https?://[^\s]+$` (Go's `\s` is ASCII white
/// space, `[\t\n\f\r ]`; Rust's is Unicode): `http://` or `https://`,
/// then one character or more, none of them that white space.
pub(crate) fn valid_url(text: &str) -> bool {
    text.strip_prefix("https://")
        .or_else(|| text.strip_prefix("http://"))
        .is_some_and(|rest| !rest.is_empty() && !rest.bytes().any(|b| b"\t\n\x0c\r ".contains(&b)))
}

/// sb-go's `isValidHostname`: 1 to 253 bytes, then its pattern,
/// `^[a-zA-Z0-9]([a-zA-Z0-9\-]{0,61}[a-zA-Z0-9])?(\.[a-zA-Z0-9]([a-zA-Z0-9\-]{0,61}[a-zA-Z0-9])?)*$`:
/// labels between dots of 1 to 63 letters, digits and `-`, each starting
/// and ending with a letter or digit.
pub(crate) fn valid_hostname(text: &str) -> bool {
    (1..=253).contains(&text.len())
        && text.split('.').all(|label| {
            let b = label.as_bytes();
            (1..=63).contains(&b.len())
                && b.iter().all(|c| c.is_ascii_alphanumeric() || *c == b'-')
                && b.first().is_some_and(u8::is_ascii_alphanumeric)
                && b.last().is_some_and(u8::is_ascii_alphanumeric)
        })
}

/// sb-go's `validateNumberValue`: an integer, or a string Go's `Atoi`
/// reads (as `i64`'s parse: a sign, digits, no underscores; Go's `int`
/// is 64 bits where sb runs). A secret isn't echoed.
fn whole_number(value: &Node, secret: bool) -> Option<String> {
    let got = match &value.data {
        Data::Scalar(Value::Str(text)) if text.parse::<i64>().is_ok() => return None,
        Data::Scalar(Value::Str(text)) => secret::shown(text, secret),
        Data::Scalar(Value::Int(_)) => return None,
        Data::Scalar(Value::Float(f)) => secret::shown(&go_float(*f), secret),
        _ => go_type(value).to_string(),
    };
    Some(format!("must be a whole number (integer), got: {got}"))
}

/// sb-go's `validateFloatValue`: a float, or a string Go's `ParseFloat`
/// reads. A secret isn't echoed.
fn float(value: &Node, secret: bool) -> Option<String> {
    let got = match &value.data {
        Data::Scalar(Value::Str(text)) if go_parses_float(text) => return None,
        Data::Scalar(Value::Str(text)) => secret::shown(text, secret),
        Data::Scalar(Value::Float(_)) => return None,
        Data::Scalar(Value::Int(i)) => secret::shown(&i.to_string(), secret),
        _ => go_type(value).to_string(),
    };
    Some(format!("must be a float, got: {got}"))
}

/// Whether Go's `ParseFloat` reads `text`: decimal (underscores only
/// between digits, Go's `underscoreOK`), or `inf`, `infinity` and `nan`
/// in any case, a sign only on the infinities; within f64's range. Rust's
/// parse reads the same decimal and named forms but no underscores, takes
/// a signed nan, and turns an overflow into infinity, so those are
/// handled here. Go's hex floats aren't read (a listed difference).
pub(crate) fn go_parses_float(text: &str) -> bool {
    let unsigned = text.strip_prefix(['+', '-']).unwrap_or(text);
    match unsigned.to_ascii_lowercase().as_str() {
        "nan" => return unsigned.len() == text.len(),
        "inf" | "infinity" => return true,
        _ => {}
    }
    let b = text.as_bytes();
    let digit_at = |at: Option<usize>| at.and_then(|at| b.get(at)).is_some_and(u8::is_ascii_digit);
    let between_digits = b
        .iter()
        .enumerate()
        .all(|(at, &c)| c != b'_' || (digit_at(at.checked_sub(1)) && digit_at(Some(at + 1))));
    between_digits
        && text
            .replace('_', "")
            .parse::<f64>()
            .is_ok_and(f64::is_finite)
}

/// Go's `%T` for a decoded value, as sb-go's messages print it.
pub(crate) fn go_type(value: &Node) -> &'static str {
    match &value.data {
        Data::Mapping(_) => "map[string]interface {}",
        Data::Sequence(_) => "[]interface {}",
        Data::Scalar(Value::Null) => "<nil>",
        Data::Scalar(Value::Bool(_)) => "bool",
        // yaml.v3 decodes an integer past i64 as a `uint64`.
        Data::Scalar(Value::Int(i)) if i64::try_from(*i).is_err() => "uint64",
        Data::Scalar(Value::Int(_)) => "int",
        Data::Scalar(Value::Float(_)) => "float64",
        Data::Scalar(Value::Str(_)) => "string",
        Data::Scalar(Value::Timestamp(_)) => "time.Time",
    }
}

/// Go's `%v` for a float64: `%g` with the shortest digits, in exponent
/// form when the exponent is below -4 or at least 6 (Go's
/// `internal/strconv/ftoa.go`, `fmtEFG`: `eprec = 6` when shortest), with
/// a sign and at least two exponent digits; `NaN`, `+Inf`, `-Inf`. No
/// crate reproduces Go's `%g` (ryu has its own cutoffs); Rust's `{:e}`
/// gives the same shortest digits. Also motd's `--generate-config`'s, for
/// a schema example.
#[must_use]
pub fn go_float(f: f64) -> String {
    if f.is_nan() {
        return "NaN".to_string();
    }
    if f.is_infinite() {
        return if f.is_sign_positive() { "+Inf" } else { "-Inf" }.to_string();
    }
    let shortest = format!("{f:e}");
    let (mantissa, exponent) = shortest.split_once('e').unwrap_or((&shortest, "0"));
    let exponent: i32 = exponent.parse().unwrap_or(0);
    if (-4..6).contains(&exponent) {
        format!("{f}")
    } else {
        // A sign and at least two digits: `e+06`, `e-05`.
        format!("{mantissa}e{exponent:+03}")
    }
}

#[cfg(test)]
mod tests;
