//! motd.yml (motd spec, Command flow step 4; decisions 3, 4, 5, 17 and
//! 18; Differences 2, 3, 4, 19 and 36): the file read once through
//! sb-config's `read_file`, which parses it as `sb edit` and
//! validate-config do but doesn't check it against its schema (decision
//! 17, amended 2026-11-21: they and `sb update` still do), and its tree
//! mapped to motd's typed model, where a value of another type reads as
//! absent. A file that doesn't parse, or can't be read, gives one
//! `Config:` line and no model, so only the config-driven parts are
//! skipped.
//! `--generate-config` writes sb-go's example file from Saltbox's schema,
//! its colours motd's built-in ones.
//!
//! Library-backed: the read, the YAML parse, the schema (for the
//! generator), the issues and their secret-safe wording are sb-config's; the colours
//! are resolved by cli-core's `Profile::resolve`. motd's own code is the
//! mapping from the parsed tree (domain logic: Saltbox's motd.yml
//! layout), the `#rgb` form, and sb-go's example writer.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::path::Path;
use std::time::Duration;

use anstyle::RgbColor;
use sb_config::http::{Http, Proxy};
use sb_config::rules::go_float;
use sb_config::run::{self, Checked, FileError, Settings};
use sb_config::scalar::Value;
use sb_config::schema::{self, Kind, Rule, SchemaError};
use sb_config::tree::{Data, Node};
use sb_config::validators::Saltbox;

/// motd.yml under the Saltbox root, and its schema (sb-config's list).
const FILE: run::File = run::FILES[6];

/// One of motd.yml's nine colours (motd decision 5).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Slot {
    Label,
    Value,
    AppName,
    Warning,
    Success,
    Error,
    Low,
    High,
    Critical,
}

impl Slot {
    /// Every slot, in motd.yml's order.
    pub const ALL: [Slot; 9] = [
        Slot::Label,
        Slot::Value,
        Slot::AppName,
        Slot::Warning,
        Slot::Success,
        Slot::Error,
        Slot::Low,
        Slot::High,
        Slot::Critical,
    ];

    /// The slot's colour when motd.yml doesn't set it.
    ///
    /// The "GitHub Dark Colorblind" palette, GitHub Primer's dark
    /// colorblind terminal colours as iTerm2-Color-Schemes publishes them
    /// (<https://github.com/mbadolato/iTerm2-Color-Schemes/blob/b4500fc87ea20546f53274df5b6062f557051000/windowsterminal/GitHub%20Dark%20Colorblind.json>): its blue for label, value, success and low; purple for
    /// `app_name`; yellow for warning and high; red (an orange) for error
    /// and critical (motd decision 5, amended 2026-11-19). sb's theme file
    /// has no motd entry, so its roles don't reach these.
    #[must_use]
    pub fn built_in(self) -> RgbColor {
        match self {
            Slot::Label | Slot::Value | Slot::Success | Slot::Low => RgbColor(0x58, 0xA6, 0xFF),
            Slot::AppName => RgbColor(0xBC, 0x8C, 0xFF),
            Slot::Warning | Slot::High => RgbColor(0xD2, 0x99, 0x22),
            Slot::Error | Slot::Critical => RgbColor(0xEC, 0x8E, 0x2C),
        }
    }

    /// Its group and key under `colors` (sb-go's `MOTDColors`).
    fn key(self) -> (&'static str, &'static str) {
        match self {
            Slot::Label => ("text", "label"),
            Slot::Value => ("text", "value"),
            Slot::AppName => ("text", "app_name"),
            Slot::Warning => ("status", "warning"),
            Slot::Success => ("status", "success"),
            Slot::Error => ("status", "error"),
            Slot::Low => ("progress_bar", "low"),
            Slot::High => ("progress_bar", "high"),
            Slot::Critical => ("progress_bar", "critical"),
        }
    }

    /// Its place in [`Slot::ALL`], which is its declaration order.
    pub(crate) fn index(self) -> usize {
        self as usize
    }
}

/// motd.yml's colours: each slot's, where the file sets one.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SlotColours([Option<RgbColor>; 9]);

impl SlotColours {
    /// The slot's colour, if motd.yml sets it.
    #[must_use]
    pub fn get(&self, slot: Slot) -> Option<RgbColor> {
        self.0[slot.index()]
    }

    /// `colors` read from the file: a key that is absent, empty or not a
    /// hex colour leaves its slot to its built-in colour (sb-go keeps its
    /// default for an empty one).
    fn from_node(node: Option<&Node>) -> Self {
        let mut colours = SlotColours::default();
        for slot in Slot::ALL {
            let (group, key) = slot.key();
            colours.0[slot.index()] = node
                .and_then(|node| node.get(group))
                .and_then(|group| group.get(key))
                .and_then(text)
                .and_then(|value| hex(&value));
        }
        colours
    }
}

/// `#rrggbb`, or `#rgb` as `#rrggbb` (the schema's pattern; motd
/// decision 5). Why not cli-core's theme-file parser: it takes the six
/// digit form only, and is private to the theme file.
fn hex(value: &str) -> Option<RgbColor> {
    let digits = value.strip_prefix('#')?;
    if !digits.chars().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    let digits = match digits.len() {
        6 => digits.to_string(),
        3 => digits.chars().flat_map(|c| [c, c]).collect(),
        _ => return None,
    };
    let [_, r, g, b] = u32::from_str_radix(&digits, 16).ok()?.to_be_bytes();
    Some(RgbColor(r, g, b))
}

/// The HTTP sections motd.yml configures, in sb-go's `MOTDConfig` order of
/// keys sorted (the generator's order).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum App {
    Emby,
    Jellyfin,
    Lidarr,
    Nzbget,
    Plex,
    Qbittorrent,
    Radarr,
    Readarr,
    Rtorrent,
    Sabnzbd,
    Sonarr,
}

impl App {
    /// Every app.
    pub const ALL: [App; 11] = [
        App::Emby,
        App::Jellyfin,
        App::Lidarr,
        App::Nzbget,
        App::Plex,
        App::Qbittorrent,
        App::Radarr,
        App::Readarr,
        App::Rtorrent,
        App::Sabnzbd,
        App::Sonarr,
    ];

    /// Its key in motd.yml.
    #[must_use]
    pub fn key(self) -> &'static str {
        match self {
            App::Emby => "emby",
            App::Jellyfin => "jellyfin",
            App::Lidarr => "lidarr",
            App::Nzbget => "nzbget",
            App::Plex => "plex",
            App::Qbittorrent => "qbittorrent",
            App::Radarr => "radarr",
            App::Readarr => "readarr",
            App::Rtorrent => "rtorrent",
            App::Sabnzbd => "sabnzbd",
            App::Sonarr => "sonarr",
        }
    }
}

/// One app's section: `enabled` (absent means on, as sb-go's
/// `IsEnabled`) and its instances.
#[derive(Clone, Debug, PartialEq)]
pub struct AppSection {
    pub enabled: bool,
    pub instances: Vec<Instance>,
}

/// One instance. The credentials are whichever the app takes (`apikey`,
/// `token`, or `user` and `password`); its debug output names none.
#[derive(Clone, PartialEq)]
pub struct Instance {
    pub name: String,
    pub url: String,
    pub apikey: Option<String>,
    pub token: Option<String>,
    pub user: Option<String>,
    pub password: Option<String>,
    /// A `timeout` above zero, in seconds; fractions where the schema
    /// allows them (Difference 19); none for the default.
    pub timeout: Option<Duration>,
    pub enabled: bool,
}

/// The name, URL and timeout; the credentials only as whether they're set.
impl std::fmt::Debug for Instance {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Instance")
            .field("name", &self.name)
            .field(
                "url",
                &sb_config::http::loggable_url(
                    self.url.split(['?', '#']).next().unwrap_or_default(),
                ),
            )
            .field("apikey", &self.apikey.is_some())
            .field("token", &self.token.is_some())
            .field("user", &self.user.is_some())
            .field("password", &self.password.is_some())
            .field("timeout", &self.timeout)
            .field("enabled", &self.enabled)
            .finish()
    }
}

/// `systemd`: Services' additions and display names (sb-go's
/// `SystemdConfig`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Systemd {
    pub enabled: bool,
    pub additional_services: Vec<String>,
    pub display_names: BTreeMap<String, String>,
}

/// A checked motd.yml, as motd uses it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Motd {
    pub colours: SlotColours,
    /// The apps configured as a section; an empty list (`radarr: []`,
    /// which validate-config passes, as sb-go does) is no section
    /// (decision 4).
    pub apps: BTreeMap<App, AppSection>,
    pub systemd: Option<Systemd>,
}

impl Motd {
    /// The model of a parsed tree with no issues.
    #[must_use]
    pub fn from_tree(root: &Node) -> Self {
        let apps = App::ALL
            .into_iter()
            .filter_map(|app| {
                let section = root.get(app.key())?;
                matches!(section.data, Data::Mapping(_)).then(|| {
                    let instances = match section.get("instances").map(|list| &list.data) {
                        Some(Data::Sequence(items)) => items.iter().map(instance).collect(),
                        _ => Vec::new(),
                    };
                    let section = AppSection {
                        enabled: flag(section.get("enabled")),
                        instances,
                    };
                    (app, section)
                })
            })
            .collect();
        let systemd = root
            .get("systemd")
            .filter(|node| matches!(node.data, Data::Mapping(_)))
            .map(|node| Systemd {
                enabled: flag(node.get("enabled")),
                additional_services: match node.get("additional_services").map(|n| &n.data) {
                    Some(Data::Sequence(items)) => items.iter().filter_map(text).collect(),
                    _ => Vec::new(),
                },
                display_names: match node.get("display_names").map(|n| &n.data) {
                    Some(Data::Mapping(entries)) => entries
                        .iter()
                        .filter_map(|(key, value)| Some((key.text.clone(), text(value)?)))
                        .collect(),
                    _ => BTreeMap::new(),
                },
            });
        Motd {
            colours: SlotColours::from_node(root.get("colors")),
            apps,
            systemd,
        }
    }
}

/// One item of `instances`; a field of another type reads as absent.
fn instance(node: &Node) -> Instance {
    let field = |key| node.get(key).and_then(text);
    Instance {
        name: field("name").unwrap_or_default(),
        url: field("url").unwrap_or_default(),
        apikey: field("apikey"),
        token: field("token"),
        user: field("user"),
        password: field("password"),
        timeout: node.get("timeout").and_then(seconds),
        enabled: flag(node.get("enabled")),
    }
}

/// A field's text as sb-go's Go `string` field reads it: sb-config's
/// `go_string`, a string as it is and any other scalar as written (an
/// unquoted `password: 0123` is `0123`, `apikey: true` is `true`); null
/// and collections are none.
fn text(node: &Node) -> Option<String> {
    node.go_string().map(ToString::to_string)
}

/// `enabled`: on unless it is `false` (sb-go's `IsEnabled`).
fn flag(node: Option<&Node>) -> bool {
    !matches!(
        node.map(|node| &node.data),
        Some(Data::Scalar(Value::Bool(false)))
    )
}

/// A `timeout` above zero, as a duration (sb-go took only whole seconds
/// above zero; fractions are read for a schema that allows them,
/// Difference 19).
fn seconds(node: &Node) -> Option<Duration> {
    let seconds = match node.data {
        Data::Scalar(Value::Int(number)) => u32::try_from(number).ok().map(f64::from)?,
        Data::Scalar(Value::Float(number)) => number,
        _ => return None,
    };
    (seconds > 0.0)
        .then(|| Duration::try_from_secs_f64(seconds).ok())
        .flatten()
}

/// motd.yml as this run uses it: the model, or the `Config:` line's text
/// when the file doesn't parse or can't be read (decision 3); neither
/// when there is no file.
#[derive(Debug, Default)]
pub struct Loaded {
    pub motd: Option<Motd>,
    pub line: Option<String>,
}

/// The `Config:` line's text for a file with `count` issues
/// (Difference 2).
fn issues_line(count: usize) -> String {
    let issues = if count == 1 { "issue" } else { "issues" };
    format!("motd.yml has {count} {issues}; run sb validate-config")
}

/// The line for a file that can't be read.
const UNREADABLE: &str = "motd.yml can't be read; run sb validate-config";

/// The line for a file that answered with a permission error: no pointer
/// to validate-config, which can't fix that (Difference 33).
const DENIED: &str = "motd.yml can't be read: permission denied";

/// The line for a file that can't be read, given what opening it again
/// answers (`open`): a permission error is [`DENIED`]. Why reopen:
/// sb-config's `FileError::Read` carries the cause as text.
fn unreadable_line(open: &std::io::Result<()>) -> &'static str {
    match open {
        Err(err) if crate::text::is_denial(err) => DENIED,
        _ => UNREADABLE,
    }
}

/// motd.yml read once, without its schema (decision 17, amended
/// 2026-11-21: the schema's load and rules were 6.6 M instructions of a
/// login, performance round 5; sb-go's motd doesn't validate there
/// either), the issues and causes logged: each issue with its position,
/// in sb-config's wording, which never shows a credential's value.
#[must_use]
pub fn load(settings: &Settings) -> Loaded {
    let mut loaded = loaded(run::read_file(settings, FILE));
    if loaded.line.as_deref() == Some(UNREADABLE) {
        // Opened as cli-core's reader opens it: never blocking on a FIFO,
        // never taking a terminal.
        let open = rustix::fs::open(
            settings.root.join(FILE.path),
            rustix::fs::OFlags::RDONLY
                | rustix::fs::OFlags::NONBLOCK
                | rustix::fs::OFlags::NOCTTY
                | rustix::fs::OFlags::CLOEXEC,
            rustix::fs::Mode::empty(),
        )
        .map(drop)
        .map_err(std::io::Error::from);
        loaded.line = Some(unreadable_line(&open).to_string());
    }
    loaded
}

/// [`load`] with the run's settings: the Saltbox root from
/// `SB_SALTBOX_DIR` and the zoneinfo places from `ZONEINFO`. The check
/// makes no request, so its client reads no proxy setting; the HTTP
/// sections get their own (M44). The client is built only for a request,
/// so this check builds none; `Http::new` fails only on a proxy URL, which
/// `Proxy::Off` doesn't have, and would leave the file unread.
#[must_use]
pub fn load_here() -> Loaded {
    let http = match Http::new(&Proxy::Off, Duration::from_secs(1)) {
        Ok(http) => http,
        Err(err) => {
            tracing::warn!(error = %err, "motd.yml not read: no HTTP client");
            return Loaded {
                motd: None,
                line: Some(UNREADABLE.to_string()),
            };
        }
    };
    load(&Settings {
        root: sb_cli_core::config::saltbox_dir(std::env::var_os("SB_SALTBOX_DIR")),
        // motd.yml alone is read: no inventory, so no Sandbox roles.
        sandbox_var: None,
        zoneinfo: Saltbox::zoneinfo_places(std::env::var_os("ZONEINFO")),
        http,
        // No request is made: `read_file` runs no credential check.
        cloudflare_url: String::new(),
        dockerhub_url: String::new(),
        backoff: sb_config::cloudflare::backoff,
    })
}

/// The outcome of the check, as this run uses it.
fn loaded(checked: Result<Checked, FileError>) -> Loaded {
    match checked {
        Ok(Checked { report, tree, .. }) if report.issues.is_empty() => Loaded {
            motd: tree.as_deref().map(Motd::from_tree),
            line: None,
        },
        Ok(Checked { report, .. }) => {
            for issue in &report.issues {
                tracing::warn!(issue = %issue, "motd.yml issue");
            }
            Loaded {
                motd: None,
                line: Some(issues_line(report.issues.len())),
            }
        }
        Err(FileError::Skipped(_)) => {
            tracing::info!("motd.yml not found; its sections are off");
            Loaded::default()
        }
        // `read_file` loads no schema, so the error is a read's.
        Err(err) => {
            tracing::warn!(error = %err, "motd.yml not read");
            Loaded {
                motd: None,
                line: Some(UNREADABLE.to_string()),
            }
        }
    }
}

/// sb-go's section order in the example (`motd/config.go`, `sectionOrder`).
const ORDER: [&str; 13] = [
    "colors",
    "emby",
    "jellyfin",
    "lidarr",
    "nzbget",
    "plex",
    "qbittorrent",
    "radarr",
    "readarr",
    "rtorrent",
    "sabnzbd",
    "sonarr",
    "systemd",
];

/// The example's colour block: each slot's built-in colour
/// ([`Slot::built_in`]) in sb-go's layout and quoting, under its group
/// in motd.yml's order, so a generated file looks as no file does
/// (motd Difference 36; sb-go wrote its charmtone defaults,
/// `motd/config.go:157-185`).
fn colours_block(out: &mut String) {
    out.push_str("colors:\n");
    let mut group = "";
    for slot in Slot::ALL {
        let (this, key) = slot.key();
        if this != group {
            group = this;
            let _ = writeln!(out, "  {group}:");
        }
        let RgbColor(r, g, b) = slot.built_in();
        let _ = writeln!(out, "    {key}: \"#{r:02X}{g:02X}{b:02X}\"");
    }
}

/// `--generate-config`: sb-go's `GenerateExampleConfig` on
/// `<root>/schema/motd.schema.yml`, loaded strictly by sb-config
/// (decision 18): each section in sb-go's order, its description as
/// comments, the schema's examples, one example instance per
/// `instances` list; the colours are motd's built-in ones (Difference
/// 36).
///
/// # Errors
///
/// The schema doesn't load: sb-config's error, naming the file and the
/// cause.
pub fn generate(root: &Path) -> Result<String, SchemaError> {
    let path = root
        .join("schema")
        .join(FILE.schema.unwrap_or("motd.schema.yml"));
    let shown = sb_config::issue::escape_controls(&path.display().to_string());
    let rules = schema::load(&path, &shown)?;
    Ok(example(&rules))
}

/// The example for `rules` (`GenerateExampleConfig`, `generateSection`,
/// `generateInstanceExample`).
fn example(rules: &schema::Rules) -> String {
    let mut out = String::from(
        "# Saltbox MOTD Configuration\n\
         # All sections are disabled by default. Set enabled: true and fill in the values to use.\n",
    );
    for name in ORDER {
        let Some(rule) = rules.get(name) else {
            continue;
        };
        out.push('\n');
        comment(&mut out, rule);
        if name == "colors" {
            colours_block(&mut out);
            continue;
        }
        let _ = writeln!(out, "{name}:");
        let Some(properties) = &rule.properties else {
            continue;
        };
        for field in [
            "enabled",
            "instances",
            "additional_services",
            "display_names",
        ] {
            let Some(property) = properties.get(field) else {
                continue;
            };
            if field == "instances"
                && property.kind == Some(Kind::Array)
                && let Some(items) = &property.items
            {
                out.push_str("  instances:\n");
                instance_example(&mut out, items, "    ");
            } else if let Some(value) = &property.example {
                let _ = writeln!(out, "  {field}: {}", go_value(value));
            }
        }
    }
    out
}

/// The description, trimmed, one `# ` line per line, when there is one.
fn comment(out: &mut String, rule: &Rule) {
    if let Some(description) = rule.description.as_deref().filter(|d| !d.is_empty()) {
        // YAML has already made every line break `\n`, so `lines` splits
        // as sb-go's `strings.SplitSeq(.., "\n")` does, but for nothing
        // left after the trim, which is one empty line in Go.
        let description = description.trim();
        if description.is_empty() {
            out.push_str("# \n");
        }
        for line in description.lines() {
            let _ = writeln!(out, "# {line}");
        }
    }
}

/// One example instance: `- ` and each field with an example, in sb-go's
/// order, the first on the dash's line.
fn instance_example(out: &mut String, items: &Rule, indent: &str) {
    let Some(properties) = &items.properties else {
        return;
    };
    let _ = write!(out, "{indent}- ");
    let mut first = true;
    let fields = [
        "name", "url", "apikey", "token", "user", "password", "timeout", "enabled",
    ];
    for field in fields {
        let Some(value) = properties.get(field).and_then(|rule| rule.example.as_ref()) else {
            continue;
        };
        if !first {
            let _ = write!(out, "{indent}  ");
        }
        first = false;
        let _ = writeln!(out, "{field}: {}", go_value(value));
    }
}

/// sb-go's `formatValue`: strings as `strconv.Quote`, booleans and
/// numbers as `%v`, anything else as `json.Marshal`.
fn go_value(value: &serde_json::Value) -> String {
    match value {
        serde_json::Value::String(text) => go_quote(text),
        serde_json::Value::Bool(flag) => flag.to_string(),
        serde_json::Value::Number(number) => match number.as_f64() {
            Some(float) if number.is_f64() => go_float(float),
            _ => number.to_string(),
        },
        other => go_json(other),
    }
}

/// Go's `json.Marshal`: `serde_json`'s compact form, every object's keys
/// sorted as Go sorts a map's (`Value::sort_all_objects`: sb's
/// `serde_json` keeps insertion order, ADR-034;
/// <https://docs.rs/serde_json/1.0.154/serde_json/enum.Value.html#method.sort_all_objects>),
/// with Go's floats through `serde_json`'s `Formatter`
/// hook (<https://docs.rs/serde_json/1.0.154/serde_json/ser/trait.Formatter.html>),
/// and Go's HTML-safe escapes of `<`, `>` and `&` and its escapes of
/// `U+2028` and `U+2029`, which appear only inside strings.
fn go_json(value: &serde_json::Value) -> String {
    use serde::Serialize as _;
    let mut sorted = value.clone();
    sorted.sort_all_objects();
    let mut out = Vec::new();
    let mut serializer = serde_json::Serializer::with_formatter(&mut out, GoFloats);
    if sorted.serialize(&mut serializer).is_err() {
        return String::new();
    }
    String::from_utf8(out)
        .unwrap_or_default()
        .replace('<', "\\u003c")
        .replace('>', "\\u003e")
        .replace('&', "\\u0026")
        .replace('\u{2028}', "\\u2028")
        .replace('\u{2029}', "\\u2029")
}

/// `serde_json`'s compact writer with Go's `encoding/json` floats.
struct GoFloats;

impl serde_json::ser::Formatter for GoFloats {
    fn write_f64<W: ?Sized + std::io::Write>(
        &mut self,
        writer: &mut W,
        value: f64,
    ) -> std::io::Result<()> {
        writer.write_all(go_json_float(value).as_bytes())
    }
}

/// A float as Go's `encoding/json` writes it (`floatEncoder`): the
/// shortest digits, plain (`1`, `100000000000000000000`), or in exponent
/// form below 1e-6 or from 1e21 on, the exponent with a sign and no
/// leading zero (`1e+21`, `1e-7`); checked against Go 1.27's output.
fn go_json_float(float: f64) -> String {
    let abs = float.abs();
    if abs != 0.0 && !(1e-6..1e21).contains(&abs) {
        let scientific = format!("{float:e}");
        match scientific.split_once('e') {
            Some((mantissa, exponent)) if !exponent.starts_with('-') => {
                format!("{mantissa}e+{exponent}")
            }
            _ => scientific,
        }
    } else {
        float.to_string()
    }
}

/// Go's `strconv.Quote`: `\a`-style escapes, `\xNN` for other ASCII
/// controls, `\uNNNN` and `\UNNNNNNNN` for what Go doesn't print, checked
/// against Go 1.27's output.
fn go_quote(text: &str) -> String {
    let mut out = String::from('"');
    for c in text.chars() {
        let code = u32::from(c);
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\u{7}' => out.push_str("\\a"),
            '\u{8}' => out.push_str("\\b"),
            '\u{c}' => out.push_str("\\f"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\u{b}' => out.push_str("\\v"),
            ' '..='~' => out.push(c),
            _ if c.is_ascii() => {
                let _ = write!(out, "\\x{code:02x}");
            }
            _ if go_prints(c) => out.push(c),
            _ if let Ok(code) = u16::try_from(code) => {
                let _ = write!(out, "\\u{code:04x}");
            }
            _ => {
                let _ = write!(out, "\\U{code:08x}");
            }
        }
    }
    out.push('"');
    out
}

/// Whether Go's `unicode.IsPrint` takes a non-ASCII character: its
/// general category is a letter, mark, number, punctuation or symbol
/// (<https://pkg.go.dev/unicode#IsPrint>), read from ICU4X's data
/// (<https://docs.rs/icu_properties/2.4.0/icu_properties/props/struct.GeneralCategoryGroup.html>).
/// ICU4X's Unicode can be newer than Go's: a character assigned since
/// Go's tables were made is written as it is, where Go escapes it.
fn go_prints(c: char) -> bool {
    use icu_properties::CodePointMapData;
    use icu_properties::props::{GeneralCategory, GeneralCategoryGroup};
    const PRINTED: GeneralCategoryGroup = GeneralCategoryGroup::Letter
        .union(GeneralCategoryGroup::Mark)
        .union(GeneralCategoryGroup::Number)
        .union(GeneralCategoryGroup::Punctuation)
        .union(GeneralCategoryGroup::Symbol);
    PRINTED.contains(CodePointMapData::<GeneralCategory>::new().get(c))
}

#[cfg(test)]
mod tests;
