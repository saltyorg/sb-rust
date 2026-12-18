//! sb-go's validators (`saltbox/custom_validators.go`, `ssh_key.go`) for
//! the rules (config spec, "Validators"): the type validators and the
//! sync custom validators with sb-go's messages, the short-password
//! warning, and the credential sections' structure. A value marked secret
//! is never echoed (`secret::shown`). What touches the host is a
//! parameter: the zoneinfo places for `timezone` (decision 7).

use std::ffi::OsString;
use std::io::Read as _;
use std::path::{Path, PathBuf};

use crate::cloudflare;
use crate::dockerhub::DockerhubLogin;
use crate::rules::{Credentials, Login, Validators, Verdict, go_float, go_type};
use crate::scalar::Value;
use crate::schema::Validator;
use crate::secret::shown;
use crate::tree::{Data, Node};

/// sb-go's validators, with the zoneinfo directories `timezone` looks in.
#[derive(Debug)]
pub struct Saltbox {
    zoneinfo: Vec<PathBuf>,
}

/// Go's `LoadLocation` places after `ZONEINFO` (`platformZoneSources`).
const SYSTEM_ZONEINFO: [&str; 4] = [
    "/usr/share/zoneinfo/",
    "/usr/share/lib/zoneinfo/",
    "/usr/lib/locale/TZ/",
    "/etc/zoneinfo",
];

/// Go's `readFile` limit for a zone file.
const MAX_ZONE_FILE: u64 = 10 << 20;

impl Saltbox {
    /// The validators with these zoneinfo directories, in the order looked
    /// in (tests pass fixture directories).
    #[must_use]
    pub fn with_zoneinfo(zoneinfo: Vec<PathBuf>) -> Self {
        Self { zoneinfo }
    }

    /// The zoneinfo directories Go's `LoadLocation` looks in: `ZONEINFO`
    /// (the environment variable's value) when it names a directory (a
    /// zip isn't read, a listed difference), then Go's four.
    pub fn zoneinfo_places(zoneinfo: Option<OsString>) -> Vec<PathBuf> {
        zoneinfo
            .filter(|dir| {
                // Go reads a `ZONEINFO` ending in `.zip` as a zip file.
                // (the raw name's suffix, as Go's strings.HasSuffix).
                let zip = dir.as_encoded_bytes().ends_with(b".zip");
                !dir.is_empty() && !zip && Path::new(dir).is_dir()
            })
            .map(PathBuf::from)
            .into_iter()
            .chain(SYSTEM_ZONEINFO.iter().map(PathBuf::from))
            .collect()
    }

    /// Go's `LoadLocation(name)` succeeding: `""`, `UTC` and `Local`; a
    /// name with `..` or a leading `/` or `\` refused before any file is
    /// opened; else the first place with a valid `TZif` file of exactly that
    /// name (a missing file, a directory, a file over 10 MB or one that
    /// isn't `TZif` moves on to the next), parsed with jiff's
    /// `TimeZone::tzif` (<https://docs.rs/jiff/1.1.1/jiff/tz/struct.TimeZone.html#method.tzif>).
    /// Why not jiff's `TimeZoneDatabase::from_dir`: it matches names in
    /// any case, skips `posix/` and `right/`, and reads one directory
    /// (decision 7).
    fn load_location(&self, name: &str) -> bool {
        if name.is_empty() || name == "UTC" || name == "Local" {
            return true;
        }
        if name.contains("..") || name.starts_with(['/', '\\']) {
            return false;
        }
        self.zoneinfo
            .iter()
            .any(|dir| zone_file(&dir.join(name), name))
    }
}

/// Whether `path` is a `TZif` file of at most 10 MB: a regular file,
/// opened without blocking on a FIFO (`O_NONBLOCK`) or taking a terminal
/// (`O_NOCTTY`) and checked on the handle (rustix's `open`,
/// <https://docs.rs/rustix/1.1.6/rustix/fs/fn.open.html>); a link is
/// followed, as Go's `LoadLocation` follows it.
fn zone_file(path: &Path, name: &str) -> bool {
    let Ok(fd) = rustix::fs::open(path, crate::defaults::READ_FLAGS, rustix::fs::Mode::empty())
    else {
        return false;
    };
    let file = std::fs::File::from(fd);
    if !file.metadata().is_ok_and(|meta| meta.is_file()) {
        return false;
    }
    let mut data = Vec::new();
    // One byte past the limit says the file is too big.
    if file.take(MAX_ZONE_FILE + 1).read_to_end(&mut data).is_err()
        || data.len() as u64 > MAX_ZONE_FILE
    {
        return false;
    }
    jiff::tz::TimeZone::tzif(name, &data).is_ok()
}

impl Validators for Saltbox {
    fn validate(&self, validator: Validator, value: &Node, _: &Node, secret: bool) -> Verdict {
        let result = match validator {
            Validator::ValidateAnsibleBool => ansible_bool(value, secret),
            Validator::ValidateSubdomain => match string(value) {
                Some(text) => subdomain(text, secret),
                None => Err("subdomain must be a string".to_string()),
            },
            Validator::ValidateHostname => hostname(value, secret),
            Validator::ValidateDirectoryPath => match string(value) {
                // sb-go joins a relative path with the working directory,
                // which is absolute, so its format check always passes
                // (it fails only when the working directory can't be read,
                // which sb doesn't check).
                Some(_) => Ok(()),
                None => Err("directory path must be a string".to_string()),
            },
            Validator::ValidateUrl => url(value, secret),
            Validator::ValidateTimezone => match string(value) {
                Some(text) if text.eq_ignore_ascii_case("auto") || self.load_location(text) => {
                    Ok(())
                }
                Some(text) => Err(format!("invalid timezone: {}", shown(text, secret))),
                None => Err("timezone must be a string".to_string()),
            },
            Validator::ValidateCronTime => cron_time(value, secret),
            Validator::ValidateRcloneTemplate => rclone_template(value, secret),
            Validator::ValidateSshKeyOrUrl => ssh_key_or_url(value),
            Validator::ValidatePasswordStrength => match string(value) {
                Some("") => Err("password cannot be empty".to_string()),
                Some(_) => Ok(()),
                None => Err("password must be a string".to_string()),
            },
            Validator::ValidateWholeNumber => whole_number(value, secret),
            Validator::ValidatePositiveNumber => positive_number(value, secret),
            // The rules ask `credentials` for these.
            Validator::ValidateCloudflareConfig | Validator::ValidateDockerhubConfig => Ok(()),
        };
        match result {
            Ok(()) => Verdict::Valid,
            Err(message) => Verdict::Invalid(message),
        }
    }

    /// sb-go's `passwordStrengthWarning`: a password under 12 bytes, its
    /// text without sb-go's `WARNING: ` (the notice's `!` marks it).
    fn password_warning(&self, value: &Node) -> Option<String> {
        let length = string(value)?.len();
        (1..12).contains(&length).then(|| {
            format!(
                "Password is shorter than 12 characters ({length}). It's recommended to use a stronger password as some automated application setup flows may require it (Portainer skips user setup as an example)."
            )
        })
    }

    /// sb-go's `parseCloudflareCredentials` with `validateCloudflareConfigSync`,
    /// and `validateDockerhubConfigSync`.
    fn credentials(&self, validator: Validator, value: &Node, parent: &Node) -> Credentials {
        match validator {
            Validator::ValidateCloudflareConfig => cloudflare(value, parent),
            Validator::ValidateDockerhubConfig => dockerhub(value),
            _ => Credentials::Missing,
        }
    }
}

fn string(value: &Node) -> Option<&str> {
    match &value.data {
        Data::Scalar(Value::Str(text)) => Some(text),
        _ => None,
    }
}

/// sb-go's `getNonEmptyString`.
fn non_empty(section: &Node, key: &str) -> bool {
    section
        .get(key)
        .and_then(string)
        .is_some_and(|text| !text.is_empty())
}

fn cloudflare(value: &Node, parent: &Node) -> Credentials {
    if !matches!(value.data, Data::Mapping(_)) {
        return Credentials::Invalid("cloudflare config must be an object".to_string());
    }
    let (api, email, token) = (
        non_empty(value, "api"),
        non_empty(value, "email"),
        non_empty(value, "scoped_token"),
    );
    if token && (api || email) {
        return Credentials::Invalid(
            "'scoped_token' cannot be combined with 'api' or 'email'".to_string(),
        );
    }
    if !token {
        match (api, email) {
            (false, false) => return Credentials::Missing,
            (true, true) => {}
            _ => {
                return Credentials::Invalid(
                    "both 'api' and 'email' must be provided together".to_string(),
                );
            }
        }
    }
    if parent
        .get("user")
        .is_none_or(|user| !matches!(user.data, Data::Mapping(_)))
    {
        return Credentials::Invalid(
            "user config is required for Cloudflare validation".to_string(),
        );
    }
    match cloudflare_login(value, parent) {
        Some((credentials, domain)) => Credentials::Ready(Login::Cloudflare {
            credentials,
            domain,
        }),
        None => {
            Credentials::Invalid("user domain is required for Cloudflare validation".to_string())
        }
    }
}

fn dockerhub(value: &Node) -> Credentials {
    if !matches!(value.data, Data::Mapping(_)) {
        return Credentials::Invalid("dockerhub config must be an object".to_string());
    }
    if let Some(login) = dockerhub_login(value) {
        return Credentials::Ready(Login::Dockerhub(login));
    }
    match (non_empty(value, "user"), non_empty(value, "token")) {
        (false, false) => Credentials::Missing,
        _ => Credentials::Invalid("both 'user' and 'token' must be provided together".to_string()),
    }
}

/// A non-empty string at `key` in `section`.
fn login_text(section: &Node, key: &str) -> Option<String> {
    section
        .get(key)
        .and_then(string)
        .filter(|text| !text.is_empty())
        .map(str::to_string)
}

/// The Cloudflare check's credentials and domain in a `cloudflare:`
/// section `value` of `parent` (accounts.yml's root): what makes the
/// section `Ready`.
fn cloudflare_login(value: &Node, parent: &Node) -> Option<(cloudflare::Credentials, String)> {
    let domain = parent
        .get("user")?
        .get("domain")
        .and_then(string)?
        .to_string();
    let credentials = match (
        login_text(value, "scoped_token"),
        login_text(value, "api"),
        login_text(value, "email"),
    ) {
        (Some(token), None, None) => cloudflare::Credentials::Token(token),
        (None, Some(key), Some(email)) => cloudflare::Credentials::Global { key, email },
        _ => return None,
    };
    Some((credentials, domain))
}

/// The Docker Hub user and token in a `dockerhub:` section `value`: what
/// makes the section `Ready`.
fn dockerhub_login(value: &Node) -> Option<DockerhubLogin> {
    Some(DockerhubLogin {
        user: login_text(value, "user")?,
        token: login_text(value, "token")?,
    })
}

/// sb-go's `validateAnsibleBoolValue`: a boolean, or the Ansible words in
/// any case (not trimmed).
fn ansible_bool(value: &Node, secret: bool) -> Result<(), String> {
    let text = match &value.data {
        Data::Scalar(Value::Bool(_)) => return Ok(()),
        Data::Scalar(Value::Str(text)) => text,
        _ => {
            return Err(format!(
                "ansible boolean must be a string or boolean, got: {}",
                go_type(value)
            ));
        }
    };
    match go_lower(text).as_str() {
        "yes" | "true" | "on" | "1" | "no" | "false" | "off" | "0" => Ok(()),
        _ => Err(format!(
            "must be a valid Ansible boolean (yes/no, true/false, on/off, 1/0), got: {}",
            shown(text, secret)
        )),
    }
}

/// sb-go's `validateCronTime`.
fn cron_time(value: &Node, secret: bool) -> Result<(), String> {
    let text = string(value).ok_or("cron time must be a string")?;
    match go_lower(text).as_str() {
        "annually" | "daily" | "hourly" | "monthly" | "reboot" | "weekly" | "yearly" => Ok(()),
        _ => Err(format!(
            "must be a valid Ansible cron special time (annually, daily, hourly, monthly, reboot, weekly, yearly), got: {}",
            shown(text, secret)
        )),
    }
}

/// sb-go's `validateRcloneTemplate`: a template name in any case, or an
/// absolute path that exists (Go's `os.Stat`, following links).
fn rclone_template(value: &Node, secret: bool) -> Result<(), String> {
    let text = string(value).ok_or("rclone template must be a string")?;
    if matches!(
        go_lower(text).as_str(),
        "dropbox" | "google" | "sftp" | "nfs"
    ) {
        return Ok(());
    }
    if text.starts_with('/') {
        return std::fs::metadata(text)
            .map(|_| ())
            .map_err(|_| format!("rclone template file not found: {}", shown(text, secret)));
    }
    Err(format!(
        "must be one of 'dropbox', 'google', 'sftp', 'nfs', or a valid absolute file path, got: {}",
        shown(text, secret)
    ))
}

/// sb-go's `validateSubdomainCharacters`: 1-63 bytes, letters, digits and
/// single hyphens, starting and ending with a letter or digit. Positions
/// are byte positions, as Go's `range` gives them.
fn subdomain(text: &str, secret: bool) -> Result<(), String> {
    if text.is_empty() {
        return Err("subdomain cannot be empty".to_string());
    }
    if text.len() > 63 {
        return Err(format!(
            "subdomain cannot be longer than 63 characters, got {}",
            text.len()
        ));
    }
    let mut previous_hyphen = false;
    for (at, c) in text.char_indices() {
        if !(c.is_ascii_alphanumeric() || c == '-') {
            return Err(format!(
                "subdomain contains invalid character '{}' at position {}. Only letters, numbers, and hyphens are allowed",
                shown(&c.to_string(), secret),
                at + 1
            ));
        }
        if c == '-' && previous_hyphen {
            return Err(format!(
                "subdomain cannot contain consecutive hyphens at position {}",
                at + 1
            ));
        }
        previous_hyphen = c == '-';
    }
    // Every character is ASCII by now.
    if text.starts_with('-') {
        return Err("subdomain must start with a letter or number, not '-'".to_string());
    }
    if text.ends_with('-') {
        return Err("subdomain must end with a letter or number, not '-'".to_string());
    }
    Ok(())
}

/// sb-go's `validateHostnameStrict`: the format check, then each label as
/// a subdomain.
fn hostname(value: &Node, secret: bool) -> Result<(), String> {
    let text = string(value).ok_or("hostname must be a string")?;
    if !crate::rules::valid_hostname(text) {
        return Err("invalid hostname format".to_string());
    }
    for (index, label) in text.split('.').enumerate() {
        subdomain(label, secret).map_err(|err| {
            format!(
                "invalid characters in hostname label {} ('{}'): {err}",
                index + 1,
                shown(label, secret)
            )
        })?;
    }
    Ok(())
}

/// sb-go's `validateURL`: null and empty pass; then the URL pattern and
/// RFC 3986's characters (positions in bytes, as Go's `range`). Why not
/// the `url` crate: its parser percent-encodes characters sb-go refuses
/// (`<`, `>`, spaces), so it would accept them.
fn url(value: &Node, secret: bool) -> Result<(), String> {
    let text = match &value.data {
        Data::Scalar(Value::Null) => return Ok(()),
        Data::Scalar(Value::Str(text)) => text,
        _ => return Err("must be a string".to_string()),
    };
    if text.is_empty() {
        return Ok(());
    }
    if !crate::rules::valid_url(text) {
        return Err("must be a valid URL format (e.g., https://example.com)".to_string());
    }
    let allowed = |c: char| c.is_ascii_alphanumeric() || "-._~!*'();:@&=+$,/?#[]%".contains(c);
    match text.char_indices().find(|(_, c)| !allowed(*c)) {
        Some((at, c)) => Err(format!(
            "contains invalid character '{}' at position {}. URLs can only contain letters, numbers, and these special characters: -._~!*'();:@&=+$,/?#[]%",
            shown(&c.to_string(), secret),
            at + 1
        )),
        None => Ok(()),
    }
}

/// sb-go's `IsValidAuthorizedKeyOrURL`: empty, an `http` or `file`
/// source, or `authorized_keys` lines (comments and blank lines skipped)
/// each holding a known key type with data after it.
fn ssh_key_or_url(value: &Node) -> Result<(), String> {
    let text = match &value.data {
        Data::Scalar(Value::Null) => return Ok(()),
        Data::Scalar(Value::Str(text)) => text.trim(),
        _ => return Err("must be a string".to_string()),
    };
    if text.is_empty() || text.starts_with("http") || text.starts_with("file") {
        return Ok(());
    }
    let mut lines = text
        .split('\n')
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
        .peekable();
    let valid = lines.peek().is_some() && lines.all(authorized_key_line);
    if valid {
        Ok(())
    } else {
        Err("must be a valid SSH public key or URL".to_string())
    }
}

/// sb-go's `authorizedKeyTypes`.
const KEY_TYPES: [&str; 23] = [
    "sk-ecdsa-sha2-nistp256@openssh.com",
    "sk-ecdsa-sha2-nistp256-cert-v01@openssh.com",
    "webauthn-sk-ecdsa-sha2-nistp256@openssh.com",
    "ecdsa-sha2-nistp256",
    "ecdsa-sha2-nistp256-cert-v01@openssh.com",
    "ecdsa-sha2-nistp384",
    "ecdsa-sha2-nistp384-cert-v01@openssh.com",
    "ecdsa-sha2-nistp521",
    "ecdsa-sha2-nistp521-cert-v01@openssh.com",
    "sk-ssh-ed25519@openssh.com",
    "sk-ssh-ed25519-cert-v01@openssh.com",
    "ssh-ed25519",
    "ssh-ed25519-cert-v01@openssh.com",
    "ssh-dss",
    "ssh-rsa",
    "ssh-xmss@openssh.com",
    "ssh-xmss-cert-v01@openssh.com",
    "rsa-sha2-256",
    "rsa-sha2-512",
    "ssh-rsa-cert-v01@openssh.com",
    "rsa-sha2-256-cert-v01@openssh.com",
    "rsa-sha2-512-cert-v01@openssh.com",
    "ssh-dss-cert-v01@openssh.com",
];

/// sb-go's `IsValidAuthorizedKeyLine`: the first field that is a known key
/// type has another field after it. (A syntax check only, as sb-go's: the
/// key data isn't decoded, so a key crate's parser would refuse lines
/// sb-go accepts.)
fn authorized_key_line(line: &str) -> bool {
    let fields: Vec<&str> = line.split_whitespace().collect();
    fields
        .iter()
        .position(|field| KEY_TYPES.contains(field))
        .is_some_and(|at| at + 1 < fields.len())
}

/// Go's `%v` for a decoded value, as sb-go's "got: %v (type: %T)" prints
/// it: maps sorted by key (as Go's fmt), slices spaced; a timestamp as
/// written, where Go prints its `time.Time` (a listed difference).
fn go_value(value: &Node) -> String {
    match &value.data {
        Data::Scalar(Value::Null) => "<nil>".to_string(),
        Data::Scalar(Value::Bool(b)) => b.to_string(),
        Data::Scalar(Value::Int(i)) => i.to_string(),
        Data::Scalar(Value::Float(f)) => go_float(*f),
        Data::Scalar(Value::Str(text) | Value::Timestamp(text)) => text.clone(),
        Data::Sequence(items) => format!(
            "[{}]",
            items.iter().map(go_value).collect::<Vec<_>>().join(" ")
        ),
        Data::Mapping(entries) => {
            let mut sorted: Vec<_> = entries.iter().collect();
            sorted.sort_by(|(a, _), (b, _)| a.text.cmp(&b.text));
            let pairs: Vec<String> = sorted
                .iter()
                .map(|(k, v)| format!("{}:{}", k.text, go_value(v)))
                .collect();
            format!("map[{}]", pairs.join(" "))
        }
    }
}

/// Go's `strings.ToLower`: Rust's, except that `İ` becomes a plain `i`
/// (Go's single-rune mapping; Rust adds a combining dot).
fn go_lower(text: &str) -> String {
    if text.is_ascii() {
        return text.to_ascii_lowercase();
    }
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        if c == 'İ' {
            out.push('i');
        } else {
            out.extend(c.to_lowercase());
        }
    }
    out
}

/// sb-go's `validateWholeNumber` (the `validate_whole_number` validator,
/// not `type: number`): an integer, a string `Atoi` reads, or a float
/// with no fraction.
fn whole_number(value: &Node, secret: bool) -> Result<(), String> {
    match &value.data {
        Data::Scalar(Value::Int(_)) => Ok(()),
        Data::Scalar(Value::Str(text)) if text.parse::<i64>().is_ok() => Ok(()),
        Data::Scalar(Value::Str(text)) => Err(format!(
            "must be a whole number (integer), got: {}",
            shown(text, secret)
        )),
        Data::Scalar(Value::Float(f)) if survives_int64(*f) => Ok(()),
        Data::Scalar(Value::Float(f)) => Err(format!(
            "must be a whole number (integer), got: {} (has decimal part)",
            shown(&go_float(*f), secret)
        )),
        _ => Err(format!(
            "must be a whole number (integer), got: {} (type: {})",
            shown(&go_value(value), secret),
            go_type(value)
        )),
    }
}

/// Whether `f` equals itself through int64, as Go compares it, with Rust's
/// saturating cast: a whole number from -2^63 to 2^63, which gives Go's
/// verdicts except at exactly 2^63 (accepted here, refused by Go on
/// amd64). Spelled out without the casts (clippy's `cast_*` lints). Why
/// not num-traits' `ToPrimitive::to_i64`: its range ends below 2^63, which
/// would change that kept verdict.
fn survives_int64(f: f64) -> bool {
    /// 2^63, exact as an `f64`.
    const LIMIT: f64 = 9_223_372_036_854_775_808.0;
    f.fract() == 0.0 && (-LIMIT..=LIMIT).contains(&f)
}

/// sb-go's `validatePositiveNumber`: Go's `int` (an integer within i64; a
/// larger one is a `uint64` its switch doesn't take), a float (printed
/// with `%f`), or a string `Atoi` reads; each above 0. A float must also
/// be finite: sb-go's `<= 0` passed NaN and +Inf (config spec,
/// Differences).
fn positive_number(value: &Node, secret: bool) -> Result<(), String> {
    let above_zero = |got: String| {
        Err(format!(
            "must be greater than 0, got: {}",
            shown(&got, secret)
        ))
    };
    match &value.data {
        Data::Scalar(Value::Int(i)) if i64::try_from(*i).is_ok() => {
            if *i <= 0 {
                above_zero(i.to_string())
            } else {
                Ok(())
            }
        }
        Data::Scalar(Value::Float(f)) => {
            if f.is_finite() && *f > 0.0 {
                Ok(())
            } else {
                // Go's %f: six decimals, or NaN, +Inf, -Inf.
                above_zero(if f.is_finite() {
                    format!("{f:.6}")
                } else {
                    go_float(*f)
                })
            }
        }
        Data::Scalar(Value::Str(text)) => match text.parse::<i64>() {
            Ok(n) if n <= 0 => above_zero(n.to_string()),
            Ok(_) => Ok(()),
            Err(_) => Err(format!(
                "must be a valid number, got: {}",
                shown(text, secret)
            )),
        },
        _ => Err(format!("must be a number, got: {}", go_type(value))),
    }
}

#[cfg(test)]
mod tests;
