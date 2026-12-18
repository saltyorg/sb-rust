//! Credential hiding (motd spec, "Secrets"; decision 12): every
//! credential motd.yml configures (`token`, `apikey`, `password`) is taken
//! out of any text motd shows or logs, in each form a text may carry it,
//! and `[REDACTED]` (term-ui's form; Difference 5) put in its place:
//! - raw;
//! - percent-encoded as a query parameter and as a path, each with
//!   upper- and lowercase escapes;
//! - escaped as Rust's `Debug` writes a string, which is how serde's
//!   errors quote a value they can't take (`invalid type: string "…"`).
//!
//! `--share`'s filter ([`Share`], decision 7; module build M47) masks IP
//! addresses and the host names sb knows of in the values shown.
//!
//! Library-backed: each occurrence is found and replaced by sb-config's
//! `secret::hide` (whole words only for a value under 8 characters, so a
//! short one doesn't eat other words), and the encoded forms are the
//! `url` crate's, through reqwest's `Url`: its query serializer
//! (`form_urlencoded`, what a query parameter is sent as, `SABnzbd`'s key
//! included) and its path encoder
//! (<https://docs.rs/url/2.5.8/url/struct.Url.html#method.query_pairs_mut>,
//! <https://docs.rs/url/2.5.8/url/struct.Url.html#method.set_path>).
//! Why not `form_urlencoded::byte_serialize` itself: it would be a new
//! direct dependency for the same bytes. Why not url's path set: it is
//! private (url 2.5.8 `src/parser.rs`). `set_path` also drops `.`
//! segments, tabs and newlines, so such a credential gets an extra form
//! no request carries: only more is hidden. Why not one pass of
//! aho-corasick, as sb-exec's `Mask` does: `Mask` has no whole-word rule
//! for short values, and two different credentials overlapping in one
//! text doesn't happen (each service only ever sees its own); a
//! credential that holds another is hidden whole by going longest first.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::sync::LazyLock;

use regex::Regex;
use reqwest::Url;

use crate::config::Motd;

/// The run's credentials, each in every form a text may carry it,
/// longest first, so a credential that holds another is hidden whole.
#[derive(Clone, Default)]
pub struct Secrets(Vec<String>);

/// Shows how many forms are held, never one of them.
impl std::fmt::Debug for Secrets {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_tuple("Secrets").field(&self.0.len()).finish()
    }
}

impl Secrets {
    /// Every instance's `apikey`, `token` and `password` in `motd`,
    /// whatever app it belongs to and whether it is enabled.
    #[must_use]
    pub fn of(motd: &Motd) -> Self {
        Self::from_values(motd.apps.values().flat_map(|section| {
            section.instances.iter().flat_map(|instance| {
                [&instance.apikey, &instance.token, &instance.password]
                    .into_iter()
                    .flatten()
                    .map(String::as_str)
            })
        }))
    }

    /// `values` and their encoded forms, empty ones left out.
    #[must_use]
    pub fn from_values<'a>(values: impl IntoIterator<Item = &'a str>) -> Self {
        let mut forms: Vec<String> = values
            .into_iter()
            .filter(|value| !value.is_empty())
            .flat_map(|value| {
                let (query, path) = (query_form(value), path_form(value));
                [
                    value.to_string(),
                    lower_escapes(&query),
                    query,
                    lower_escapes(&path),
                    path,
                    debug_form(value),
                ]
            })
            .collect();
        forms.sort_by(|a, b| b.len().cmp(&a.len()).then_with(|| a.cmp(b)));
        forms.dedup();
        Self(forms)
    }

    /// `text` with every form of every credential replaced by
    /// `[REDACTED]`.
    #[must_use]
    pub fn hide(&self, text: &str) -> String {
        self.0.iter().fold(text.to_string(), |text, form| {
            sb_config::secret::hide(&text, form)
        })
    }
}

/// `value` as a query parameter carries it (`application/x-www-form-
/// urlencoded`: a space as `+`, Go's `url.QueryEscape`).
fn query_form(value: &str) -> String {
    let mut url = base();
    url.query_pairs_mut().append_pair("k", value);
    url.query()
        .and_then(|query| query.strip_prefix("k="))
        .unwrap_or(value)
        .to_string()
}

/// `value` as a path carries it (a space as `%20`, near Go's
/// `url.PathEscape`; a `/` stays, as in a path).
fn path_form(value: &str) -> String {
    let mut url = base();
    url.set_path(&format!("/{value}"));
    url.path().strip_prefix('/').unwrap_or(value).to_string()
}

/// `form` with its `%XX` escapes in lowercase hex, as some servers echo
/// them.
fn lower_escapes(form: &str) -> String {
    let mut out = String::with_capacity(form.len());
    let mut rest = form;
    while let Some(at) = rest.find('%') {
        out.push_str(&rest[..at]);
        let escape = rest.get(at..at + 3).unwrap_or(&rest[at..]);
        out.push_str(&escape.to_ascii_lowercase());
        rest = &rest[at + escape.len()..];
    }
    out.push_str(rest);
    out
}

/// `value` as Rust's `Debug` writes a string, without its quotes: `"`
/// and `\` escaped, control characters as `\u{..}` (serde's errors
/// quote a value so).
fn debug_form(value: &str) -> String {
    let quoted = format!("{value:?}");
    quoted
        .strip_prefix('"')
        .and_then(|inner| inner.strip_suffix('"'))
        .unwrap_or(&quoted)
        .to_string()
}

/// A URL to encode with.
fn base() -> Url {
    Url::parse("http://encode.invalid/").expect("a valid URL")
}

/// sb-go's mask for an IPv4 address (`obscureIP`).
const IPV4_MASK: &str = "xxx.xxx.xxx.xxx";

/// sb-go's mask for an IPv6 address.
const IPV6_MASK: &str = "xxxx:xxxx:xxxx:xxxx";

/// A host name's mask (decision 7).
const HOST_MASK: &str = "[HOST]";

/// The escapes sb's own colours write: anstyle renders a style as SGR,
/// `ESC [ <params> m`
/// (<https://docs.rs/anstyle/1.0.14/anstyle/struct.Style.html#method.render>).
/// Text from outside sb went through `DisplayText`, so no other escape is
/// in a value. The masks run on the text between them, so a colour code
/// next to an address doesn't hide its word boundary.
/// Why not anstream's `strip_str`: it drops the codes, which `mask` keeps
/// in place; anstyle-parse would track offsets through a `Perform` for a
/// grammar this closed. Colons too, as term-ui's `is_sgr` takes them.
static SGR: LazyLock<Regex> =
    LazyLock::new(|| Regex::new("\\x1b\\[[0-9;:]*m").expect("the SGR pattern compiles"));

/// sb-go's IPv4 candidates (`obscureIPsInText`), each then confirmed by
/// std's parser (motd spec, Tech Stack), so `192.0.2.300` stays.
static IPV4: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\b\d{1,3}(?:\.\d{1,3}){3}\b").expect("valid"));

/// IPv6 candidates: a run of hex digits, colons and dots (an IPv4 tail),
/// with a zone after `%`, each confirmed by std's parser once a colon or
/// dot at either end is let go (`2001:db8::1: refused`, `addr:2001:db8::1`)
/// and no letter or digit touches it. Brackets and a port
/// (`[2001:db8::1]:443`) fall outside the run. Why not sb-go's
/// `\b[0-9a-fA-F:]{3,}\b`: a `\b` can't start before a colon, so `::1`
/// was never masked.
static IPV6: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"[0-9A-Fa-f:.]*:[0-9A-Fa-f:.]*:[0-9A-Fa-f:.]*(?:%[0-9A-Za-z_.-]+)?").expect("valid")
});

/// Host-name candidates for error text and Traefik's routers: dotted
/// labels ending in an alphabetic top label, a leading `*.` included
/// (a certificate's `*.example.org`). Why not psl's known suffixes: an
/// internal `radarr.home.lan` would show; sb's own dotted words are
/// left out by name instead.
static NAME: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?:\*\.)?(?:[A-Za-z0-9](?:[A-Za-z0-9-]*[A-Za-z0-9])?\.)+[A-Za-z]{2,63}")
        .expect("valid")
});

/// sb's own dotted words in its error texts: rTorrent's method and the
/// file and unit kinds a path or unit name ends in. They aren't hosts.
const NOT_NAMES: [&str; 1] = ["system.hostname"];
const NOT_TOP_LABELS: [&str; 12] = [
    "service", "timer", "mount", "socket", "target", "slice", "scope", "sock", "yml", "yaml",
    "json", "log",
];

/// `--share`'s filter (decision 7): IP addresses in every value read as
/// sb-go's masks, and host names as `[HOST]`: the hosts sb knows of
/// (motd.yml's instances, Traefik's base, `DOCKER_HOST`) and every name
/// under their domain everywhere, and any host name in an error line or
/// Traefik's routers, whose texts name hosts sb wasn't given (a
/// certificate's names, a router's rule). It runs over the rendered
/// values, never over the run log.
#[derive(Clone, Default)]
pub struct Share {
    /// The known hosts and their domains, whole names in any case,
    /// longest first; `None` when there are none.
    hosts: Option<Regex>,
    /// The known hosts' pattern couldn't be built (its size limit): every
    /// host-shaped name is masked instead, so the filter fails closed.
    every_name: bool,
}

/// Shows how much it masks, never a host.
impl std::fmt::Debug for Share {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Share")
            .field("hosts", &self.hosts.is_some())
            .field("every_name", &self.every_name)
            .finish()
    }
}

impl Share {
    /// The filter for `urls`' hosts. Only a name with a dot is masked: a
    /// single label (a container on Saltbox's network, `localhost`)
    /// names nothing outside the host, and masking it would hide the
    /// containers' own names in Docker's line. Every name under a host's
    /// registrable domain is masked with it (Saltbox serves its apps as
    /// one domain's subdomains, and a certificate error lists the
    /// others). An IP host is masked as any address is. Why not url's
    /// `Host` for the address check: url isn't a direct dependency, and
    /// reqwest's `Url::host_str` with std's parser answers the same.
    #[must_use]
    pub fn new<'a>(urls: impl IntoIterator<Item = &'a str>) -> Self {
        let names: Vec<String> = urls
            .into_iter()
            .filter_map(|url| {
                let url = Url::parse(url).ok()?;
                let name = url.host_str()?.trim_end_matches('.');
                let bare = name.trim_start_matches('[').trim_end_matches(']');
                (name.contains('.') && bare.parse::<IpAddr>().is_err())
                    .then(|| name.to_ascii_lowercase())
            })
            .filter(|name| !name.is_empty())
            .collect();
        let mut patterns: Vec<String> = names
            .iter()
            .map(|name| {
                // The registrable domain, as sb-config's Cloudflare check
                // takes it (`registrable_domain`, psl's list):
                // `mine.co.uk` stays whole, an unlisted `home.lan` is its
                // own domain.
                let domain = sb_config::cloudflare::registrable_domain(name).unwrap_or(name);
                format!(r"(?:\*\.|\b(?:[a-z0-9-]+\.)*){}\b", regex::escape(domain))
            })
            .collect();
        patterns.sort_by(|a, b| b.len().cmp(&a.len()).then_with(|| a.cmp(b)));
        patterns.dedup();
        if patterns.is_empty() {
            return Self::default();
        }
        match Regex::new(&format!("(?i){}", patterns.join("|"))) {
            Ok(hosts) => Self {
                hosts: Some(hosts),
                every_name: false,
            },
            Err(_) => Self {
                hosts: None,
                every_name: true,
            },
        }
    }

    /// The hosts of `motd`'s instances, Traefik's base and `DOCKER_HOST`.
    #[must_use]
    pub fn of(motd: Option<&Motd>, traefik_base: &str, docker_host: Option<&str>) -> Self {
        let instances = motd.into_iter().flat_map(|motd| {
            motd.apps
                .values()
                .flat_map(|section| section.instances.iter().map(|i| i.url.as_str()))
        });
        Self::new(
            instances
                .chain(std::iter::once(traefik_base))
                .chain(docker_host),
        )
    }

    /// `value` with its addresses and hosts masked, the colour codes kept
    /// as they are. Every host-shaped name is masked in a line holding an
    /// `Error: `, and in all of `value` when `names` (Traefik's routers).
    #[must_use]
    pub fn mask(&self, value: &str, names: bool) -> String {
        value
            .split('\n')
            .map(|line| {
                let names = names || self.every_name || line.contains("Error: ");
                if !line.contains('\x1b') {
                    return self.mask_text(line, names);
                }
                let mut out = String::with_capacity(line.len());
                let mut rest = 0;
                for code in SGR.find_iter(line) {
                    out.push_str(&self.mask_text(&line[rest..code.start()], names));
                    out.push_str(code.as_str());
                    rest = code.end();
                }
                out.push_str(&self.mask_text(&line[rest..], names));
                out
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    /// Text without colour codes: hosts, then IPv6 (an IPv4 tail with
    /// it), then IPv4.
    fn mask_text(&self, text: &str, names: bool) -> String {
        let mut text = match &self.hosts {
            Some(hosts) => hosts.replace_all(text, HOST_MASK).into_owned(),
            None => text.to_string(),
        };
        if names && text.contains('.') {
            text = mask_names(&text);
        }
        let out = if text.contains(':') {
            let mut out = String::with_capacity(text.len());
            let mut rest = 0;
            for found in IPV6.find_iter(&text) {
                out.push_str(&text[rest..found.start()]);
                out.push_str(&ipv6_masked(&text, found.start(), found.end()));
                rest = found.end();
            }
            out.push_str(&text[rest..]);
            out
        } else {
            text
        };
        if !out.contains('.') {
            return out;
        }
        IPV4.replace_all(&out, |found: &regex::Captures<'_>| {
            let candidate = &found[0];
            if candidate.parse::<Ipv4Addr>().is_ok() {
                IPV4_MASK.to_string()
            } else {
                candidate.to_string()
            }
        })
        .into_owned()
    }
}

/// Last login's source for `--share` (sb-go's `obscureIP`, with a name as
/// `[HOST]`): `local` stays, an address (a zone after `%` allowed) reads
/// as its mask, anything else is a host name.
#[must_use]
pub fn mask_source(from: &str) -> String {
    let address = from.split_once('%').map_or(from, |(address, _)| address);
    match address.parse::<IpAddr>() {
        _ if from == "local" || from.is_empty() => from.to_string(),
        Ok(IpAddr::V4(_)) => IPV4_MASK.to_string(),
        Ok(IpAddr::V6(_)) => IPV6_MASK.to_string(),
        Err(_) => HOST_MASK.to_string(),
    }
}

/// Every host-shaped name in `text` as `[HOST]`, but a path's part (after
/// a single `/`), a call (before a `(`, as `api.Get(`), and sb's own
/// words. A name after `//` is a URL's authority (RFC 3986, section 3.2:
/// <https://www.rfc-editor.org/rfc/rfc3986#section-3.2>), after a scheme
/// or alone, unless the `//` is inside a path (its run of text starts
/// with `/`, as `/srv//name`); one after `@` is a mail domain or the
/// host after a URL's user: both are masked.
/// Why not reqwest's `Url` for the authority: the text is an error line,
/// not a URL, and a name after `//` is masked whatever follows it.
fn mask_names(text: &str) -> String {
    NAME.replace_all(text, |found: &regex::Captures<'_>| {
        let whole = found.get(0).expect("the match");
        let name = whole.as_str();
        let preceding = &text[..whole.start()];
        let authority = preceding.strip_suffix("//").is_some_and(|run| {
            !run.rsplit(|c: char| c.is_whitespace() || "\"'(<[=".contains(c))
                .next()
                .is_some_and(|run| run.starts_with('/'))
        });
        let before = preceding.chars().next_back().filter(|_| !authority);
        let after = text[whole.end()..].chars().next();
        let joined = |c: Option<char>, extra: &[char]| {
            c.is_some_and(|c| c.is_ascii_alphanumeric() || c == '_' || extra.contains(&c))
        };
        let top = name
            .rsplit('.')
            .next()
            .unwrap_or_default()
            .to_ascii_lowercase();
        if joined(before, &['/', '-', '.'])
            || joined(after, &['(', '-'])
            || NOT_NAMES.contains(&name)
            || NOT_TOP_LABELS.contains(&top.as_str())
        {
            name.to_string()
        } else {
            HOST_MASK.to_string()
        }
    })
    .into_owned()
}

/// `text[start..end]` masked if it holds an IPv6 address standing alone,
/// once a colon or dot at either end is let go (an address followed by
/// `: cause`, or glued to `addr:`), its zone kept (sb-go keeps what
/// follows the address).
fn ipv6_masked(text: &str, start: usize, end: usize) -> String {
    let candidate = &text[start..end];
    let (address, zone) = candidate
        .split_once('%')
        .map_or((candidate, ""), |(address, zone)| (address, zone));
    let mut lead = 0;
    let mut tail = address.len();
    if address.starts_with(':') && !address.starts_with("::") {
        lead = 1;
    }
    while tail > lead && address[..tail].ends_with(['.', ':']) && !address[..tail].ends_with("::") {
        tail -= 1;
    }
    let core = &address[lead..tail];
    let touches = |c: Option<char>| c.is_some_and(|c| c.is_ascii_alphanumeric() || c == '_');
    let before = if lead == 0 {
        text[..start].chars().next_back()
    } else {
        None
    };
    let after = if tail == address.len() && zone.is_empty() {
        text[end..].chars().next()
    } else {
        None
    };
    let parsed = core.matches(':').count() >= 2
        && core.chars().any(|c| c.is_ascii_hexdigit())
        && core.parse::<Ipv6Addr>().is_ok();
    if !parsed || touches(before) || touches(after) {
        return candidate.to_string();
    }
    let zone = if zone.is_empty() {
        String::new()
    } else {
        format!("%{zone}")
    };
    format!("{}{IPV6_MASK}{}{zone}", &address[..lead], &address[tail..])
}

#[cfg(test)]
mod tests;
