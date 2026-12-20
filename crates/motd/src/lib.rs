//! `sb motd` (motd spec): the banner, then one aligned `Key:  value` line
//! per selected section, collected in parallel. Built so far: the
//! selection rules, the runner, the layout, the system sections, Disk
//! Usage, Package Status, GPU, User Sessions, Last login, Docker and
//! Traefik, motd.yml with its colours, its `Config:` line and
//! `--generate-config`, Services, the media servers, downloaders and
//! download queues, the banner and `--share` (module build M36-M47).

pub mod banner;
pub mod config;
mod disk;
mod docker;
pub mod gpu;
mod layout;
pub mod logins;
mod out;
mod packages;
mod providers;
pub mod redact;
pub mod run;
mod services;
mod system;
mod text;
mod wtmp;

use std::sync::Arc;

use anstyle::Color;
use sb_cli_core::theme::Theme;
use sb_host::systemd::Systemd;
use tokio_util::sync::CancellationToken;

use crate::config::Slot;

/// Docker's address, Traefik's base URL and the proxy every HTTP request
/// takes (Traefik's and the providers').
#[doc(inline)]
pub use docker::Settings as DockerSettings;
#[doc(inline)]
pub use out::{Json, Out};

/// One of sb-go's 24 sections, in its fixed display order
/// (`cmd/motd.go:202-339`, `displayMotd`'s `sources`), and sb's
/// Certificates line after Traefik's (decision 27), which `--traefik`
/// shows: it has no flag of its own, so it isn't in [`Section::ALL`].
///
/// Its `--json` name is serde's `snake_case` of the variant
/// (<https://serde.rs/container-attrs.html#rename_all>).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Section {
    Distribution,
    Kernel,
    Uptime,
    LoadAverages,
    Processes,
    Cpu,
    Gpu,
    Memory,
    Packages,
    Reboot,
    Sessions,
    LastLogin,
    Disk,
    Services,
    Docker,
    Traefik,
    Certificates,
    Queues,
    Sabnzbd,
    Nzbget,
    Qbittorrent,
    Rtorrent,
    Plex,
    Emby,
    Jellyfin,
}

impl Section {
    /// Every section with a flag, in display order: sb-go's 24.
    pub const ALL: [Section; 24] = [
        Section::Distribution,
        Section::Kernel,
        Section::Uptime,
        Section::LoadAverages,
        Section::Processes,
        Section::Cpu,
        Section::Gpu,
        Section::Memory,
        Section::Packages,
        Section::Reboot,
        Section::Sessions,
        Section::LastLogin,
        Section::Disk,
        Section::Services,
        Section::Docker,
        Section::Traefik,
        Section::Queues,
        Section::Sabnzbd,
        Section::Nzbget,
        Section::Qbittorrent,
        Section::Rtorrent,
        Section::Plex,
        Section::Emby,
        Section::Jellyfin,
    ];

    /// Its key on screen, colon included (sb-go's `InfoSource.Key`).
    #[must_use]
    pub fn key(self) -> &'static str {
        match self {
            Section::Distribution => "Distribution:",
            Section::Kernel => "Kernel:",
            Section::Uptime => "Uptime:",
            Section::LoadAverages => "Load Averages:",
            Section::Processes => "Processes:",
            Section::Cpu => "CPU:",
            Section::Gpu => "GPU:",
            Section::Memory => "Memory Usage:",
            Section::Packages => "Package Status:",
            Section::Reboot => "Reboot Status:",
            Section::Sessions => "User Sessions:",
            Section::LastLogin => "Last login:",
            Section::Disk => "Disk Usage:",
            Section::Services => "Services:",
            Section::Docker => "Docker:",
            Section::Traefik => "Traefik:",
            Section::Certificates => "Certificates:",
            Section::Queues => "Download Queues:",
            Section::Sabnzbd => "SABnzbd:",
            Section::Nzbget => "NZBGet:",
            Section::Qbittorrent => "qBittorrent:",
            Section::Rtorrent => "rTorrent:",
            Section::Plex => "Plex:",
            Section::Emby => "Emby:",
            Section::Jellyfin => "Jellyfin:",
        }
    }

    /// The motd.yml apps its provider asks: the Arr apps for Download
    /// Queues, its own for every other provider, none for the rest.
    #[must_use]
    pub(crate) fn apps(self) -> &'static [config::App] {
        use config::App;
        match self {
            Section::Queues => &[App::Sonarr, App::Radarr, App::Lidarr, App::Readarr],
            Section::Sabnzbd => &[App::Sabnzbd],
            Section::Nzbget => &[App::Nzbget],
            Section::Qbittorrent => &[App::Qbittorrent],
            Section::Rtorrent => &[App::Rtorrent],
            Section::Plex => &[App::Plex],
            Section::Emby => &[App::Emby],
            Section::Jellyfin => &[App::Jellyfin],
            Section::Distribution
            | Section::Kernel
            | Section::Uptime
            | Section::LoadAverages
            | Section::Processes
            | Section::Cpu
            | Section::Gpu
            | Section::Memory
            | Section::Packages
            | Section::Reboot
            | Section::Sessions
            | Section::LastLogin
            | Section::Disk
            | Section::Services
            | Section::Docker
            | Section::Traefik
            | Section::Certificates => &[],
        }
    }

    /// The flag that selects it (`cmd/motd.go:68-100`), which is also its
    /// name in the run log; the Certificates line's run-log name, which
    /// `--traefik` selects.
    #[must_use]
    pub fn flag(self) -> &'static str {
        match self {
            Section::Distribution => "distro",
            Section::Kernel => "kernel",
            Section::Uptime => "uptime",
            Section::LoadAverages => "cpu",
            Section::Processes => "processes",
            Section::Cpu => "cpu-info",
            Section::Gpu => "gpu",
            Section::Memory => "memory",
            Section::Packages => "apt",
            Section::Reboot => "reboot",
            Section::Sessions => "sessions",
            Section::LastLogin => "login",
            Section::Disk => "disk",
            Section::Services => "systemd",
            Section::Docker => "docker",
            Section::Traefik => "traefik",
            Section::Certificates => "certificates",
            Section::Queues => "queues",
            Section::Sabnzbd => "sabnzbd",
            Section::Nzbget => "nzbget",
            Section::Qbittorrent => "qbittorrent",
            Section::Rtorrent => "rtorrent",
            Section::Plex => "plex",
            Section::Emby => "emby",
            Section::Jellyfin => "jellyfin",
        }
    }
}

/// What `sb motd`'s flags ask for (`--generate-config` is sb's own,
/// before any of this).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Options {
    /// `--all`: every section.
    pub all: bool,
    /// The section flags given, in any order, repeats allowed.
    pub sections: Vec<Section>,
    /// The banner flags (none drawn by default).
    pub banner: banner::Banner,
    /// `--share`: addresses and known hosts masked (decision 7).
    pub share: bool,
}

impl Options {
    /// The sections to show, in display order: all of them with `--all`,
    /// and the Certificates line with Traefik's.
    ///
    /// # Errors
    ///
    /// [`Error::NothingSelected`] when no section is chosen (sb-go's
    /// check, `cmd/motd.go:154-160`).
    pub fn chosen(&self) -> Result<Vec<Section>, Error> {
        let mut chosen = if self.all {
            Section::ALL.to_vec()
        } else {
            self.sections.clone()
        };
        if chosen.contains(&Section::Traefik) {
            chosen.push(Section::Certificates);
        }
        chosen.sort_unstable();
        chosen.dedup();
        if chosen.is_empty() {
            return Err(Error::NothingSelected);
        }
        Ok(chosen)
    }
}

/// Why `sb motd` stops before showing anything (exit 1, sb-go's texts).
#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum Error {
    #[error("no information selected to display (use --all or specific flags)")]
    NothingSelected,
    /// `--type` isn't a boxes design; [`Error::listing`] has the designs.
    #[error("invalid banner type specified: {kind}")]
    InvalidType { kind: String },
    /// `--font` isn't a font; [`Error::listing`] has the fonts, sorted
    /// (Difference 15).
    #[error("invalid font specified: {font}")]
    InvalidFont { font: String, fonts: Vec<String> },
    /// `--banner-file` can't be read.
    #[error("could not read banner file '{path}': {cause}")]
    BannerFile { path: String, cause: String },
}

impl Error {
    /// The list sb-go prints after the message, in its columns: the boxes
    /// designs after an unknown type, the fonts after an unknown font
    /// (`cmd/motd.go:166-206`). The error's message is one line, as
    /// cli-core's error block shows it, and the list follows it.
    #[must_use]
    pub fn listing(&self) -> Option<String> {
        match self {
            Self::InvalidType { .. } => Some(format!(
                "Available types:\n{}",
                banner::columns(&banner::TYPES)
            )),
            Self::InvalidFont { fonts, .. } => Some(format!(
                "Available fonts (from /usr/share/figlet):\n{}",
                banner::columns(fonts)
            )),
            Self::NothingSelected | Self::BannerFile { .. } => None,
        }
    }
}

/// What `sb motd` shows: the banner and the sections' lines for stdout,
/// and the banner's warnings for stderr (sb-go's `Warning:` lines).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Report {
    pub text: String,
    pub warnings: Vec<String>,
}

/// How the output is coloured: the theme and whether stdout takes colour
/// (term-ui's `colour_on`, which honours the `CLICOLOR_FORCE` Saltbox's
/// 01-motd exports; motd decision 19).
#[derive(Clone, Copy, Debug)]
pub struct Colours<'a> {
    pub theme: &'a Theme,
    pub on: bool,
}

/// The colours the keys and values are painted in, owned so that each
/// section's task can hold its own: motd.yml's nine colours, each
/// resolved for the run's colour profile with cli-core's
/// `Profile::resolve`, and the slot's built-in colour, resolved the same
/// way, for a colour motd.yml doesn't set (motd decision 5; Difference
/// 4). The theme supplies the profile and the bar's Faint track only.
/// sb-go's `DefaultStyle` sets no colour, and neither does sb.
#[derive(Clone, Debug)]
pub struct Paint {
    theme: Theme,
    on: bool,
    colours: [Option<Color>; 9],
}

impl Paint {
    /// The built-in colours in `theme`'s profile, drawn only when `on`.
    #[must_use]
    pub fn new(theme: &Theme, on: bool) -> Self {
        Self::with(theme, on, &config::SlotColours::default())
    }

    /// motd.yml's `colours` over the built-in ones, in `theme`'s profile,
    /// drawn only when `on`.
    #[must_use]
    pub fn with(theme: &Theme, on: bool, colours: &config::SlotColours) -> Self {
        Self {
            theme: theme.clone(),
            on,
            colours: Slot::ALL.map(|slot| {
                theme
                    .profile()
                    .resolve(colours.get(slot).unwrap_or(slot.built_in()))
            }),
        }
    }

    /// No colour at all.
    #[must_use]
    pub fn plain() -> Self {
        Self::new(&Theme::plain(), false)
    }

    fn colour(&self, slot: Slot) -> Option<Color> {
        self.colours[slot.index()]
    }

    fn paint(&self, slot: Slot, text: &str) -> String {
        sb_term_ui::style::paint_colour(self.colour(slot), self.on, text)
    }

    /// `text` in the label colour (`text.label`), the keys'.
    #[must_use]
    pub fn label(&self, text: &str) -> String {
        self.paint(Slot::Label, text)
    }

    /// `text` in the value colour (`text.value`).
    #[must_use]
    pub fn value(&self, text: &str) -> String {
        self.paint(Slot::Value, text)
    }

    /// `text` in the app name colour (`text.app_name`).
    #[must_use]
    pub fn app_name(&self, text: &str) -> String {
        self.paint(Slot::AppName, text)
    }

    /// `text` in the warning colour (`status.warning`).
    #[must_use]
    pub fn warning(&self, text: &str) -> String {
        self.paint(Slot::Warning, text)
    }

    /// `text` in the success colour (`status.success`).
    #[must_use]
    pub fn success(&self, text: &str) -> String {
        self.paint(Slot::Success, text)
    }

    /// `text` in the error colour (`status.error`).
    #[must_use]
    pub fn error(&self, text: &str) -> String {
        self.paint(Slot::Error, text)
    }

    /// term-ui's usage bar, `percent` of `width` cells filled in the
    /// level's `progress_bar` colour, the rest in the theme's Faint.
    #[must_use]
    pub fn bar(&self, level: Level, percent: u8, width: usize) -> String {
        let slot = match level {
            Level::Low => Slot::Low,
            Level::High => Slot::High,
            Level::Critical => Slot::Critical,
        };
        sb_term_ui::style::bar_colour(
            &self.theme,
            self.colour(slot),
            self.on,
            f64::from(percent) / 100.0,
            width,
        )
    }
}

/// motd.yml's three `progress_bar` levels (motd decision 5); Disk
/// Usage's `--json` `level` is serde's `lowercase` of the name.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Level {
    Low,
    High,
    Critical,
}

/// `sb motd`'s output for `options`: after the selection, the banner's
/// type and font checked and its file read (sb-go's order, `cmd/motd.go`),
/// then motd.yml read and checked once by `load` (sb's run:
/// [`config::load_here`]); the banner drawn while the chosen sections are
/// collected in parallel under the runner's cap (decision 25), and laid
/// out under it, the `Config:` line first when motd.yml has issues
/// (decision 3). The run log gets the sections chosen and each one's time
/// and outcome (criterion 12).
///
/// # Errors
///
/// [`Error::NothingSelected`] when no section is chosen, then the
/// banner's [`Error::InvalidType`], [`Error::InvalidFont`] and
/// [`Error::BannerFile`].
pub async fn report(
    options: &Options,
    colours: Colours<'_>,
    load: impl FnOnce() -> config::Loaded,
) -> Result<Report, Error> {
    let bus = sb_host::bus::Bus::shared();
    let sources = Sources {
        docker: DockerSettings::from_env(),
        systemd: Systemd::new().with_bus(bus.clone()),
        logins: logins::Sources::from_env_with_bus(bus),
        banner: banner::Tools::system(),
    };
    report_from(options, colours, sources, load).await
}

/// [`report`] with its sources given, not read from the environment (the
/// tests' fakes and stand-ins).
///
/// # Errors
///
/// As [`report`].
pub async fn report_from(
    options: &Options,
    colours: Colours<'_>,
    sources: Sources,
    load: impl FnOnce() -> config::Loaded,
) -> Result<Report, Error> {
    let chosen = options.chosen()?;
    banner::check(&options.banner, &sources.banner)?;
    let file = banner::read_file(&options.banner)?;
    let tools = sources.banner.clone();
    let colour = colours.on;
    // Biased: the banner's blocking task starts before `report_with`
    // reads motd.yml (see there).
    let (drawn, lines) = tokio::join!(
        biased;
        banner::draw(&options.banner, file, &tools, colour),
        report_with(chosen, colours, sources, load, options.share),
    );
    Ok(Report {
        text: drawn.text + &lines?,
        warnings: drawn.warnings,
    })
}

/// Where the sections that ask a daemon look: Docker's and Traefik's
/// settings, with the run's proxy, and systemd's bus; and where the
/// banner's ports read their fonts and box design. The tests point them at
/// fakes and temporary directories. No
/// `Default`: the bus is always chosen, so no test lists the host's
/// services by accident.
#[derive(Debug)]
pub struct Sources {
    pub docker: DockerSettings,
    pub systemd: Systemd,
    pub logins: logins::Sources,
    pub banner: banner::Tools,
}

/// The `Config:` line's key (Difference 2).
const CONFIG_KEY: &str = "Config:";

/// [`report`] with the sections chosen, their sources and motd.yml's
/// reader given, not read from the environment (the tests' fakes).
/// motd.yml is read here, at the first poll, so `report_from`'s
/// `tokio::join!` has started the banner's blocking task first: it is `biased`,
/// polling its futures in the order written, where by default it rotates
/// which one goes first
/// (<https://docs.rs/tokio/1.54.1/tokio/macro.join.html#fairness>).
async fn report_with(
    chosen: Vec<Section>,
    colours: Colours<'_>,
    sources: Sources,
    load: impl FnOnce() -> config::Loaded,
    share: bool,
) -> Result<String, Error> {
    let gathered = gather(chosen, Some(colours), sources, load, share).await;
    let paint = gathered.paint;
    let config = gathered
        .config
        .map(|line| (CONFIG_KEY, paint.warning(&line)));
    let share = gathered.share;
    let lines: Vec<(&str, String)> = config
        .into_iter()
        .chain(gathered.results.into_iter().map(|(section, out)| {
            // Traefik's routers name hosts sb wasn't given (a rule's).
            let traefik = section == Section::Traefik;
            let value = out.text;
            match &share {
                Some(share) => (section.key(), share.mask(&value, traefik)),
                None => (section.key(), value),
            }
        }))
        .collect();
    Ok(layout::render(&lines, |key| paint.label(key)))
}

/// What the chosen sections gave, with what drawing and masking them
/// needs.
struct Gathered {
    paint: Paint,
    /// The `Config:` line's text, when motd.yml has issues.
    config: Option<String>,
    results: Vec<(Section, Out)>,
    share: Option<redact::Share>,
}

/// The chosen sections collected in parallel under the runner's cap,
/// motd.yml read once by `load`, at the first poll (see [`report_with`]),
/// painted with `colours` and motd.yml's colours, or plain without them
/// (`--json`). The run log gets the sections chosen.
async fn gather(
    chosen: Vec<Section>,
    colours: Option<Colours<'_>>,
    sources: Sources,
    load: impl FnOnce() -> config::Loaded,
    share: bool,
) -> Gathered {
    let loaded = load();
    let names: Vec<&str> = chosen.iter().map(|s| s.flag()).collect();
    tracing::info!(sections = names.join(","), "motd sections chosen");
    let motd_colours = loaded.motd.as_ref().map_or_default(|motd| motd.colours);
    let paint = match colours {
        Some(colours) => Paint::with(colours.theme, colours.on, &motd_colours),
        None => Paint::plain(),
    };
    let secrets = loaded.motd.as_ref().map_or_default(redact::Secrets::of);
    let share = share.then(|| {
        redact::Share::of(
            loaded.motd.as_ref(),
            &sources.docker.traefik_base,
            sources.docker.docker_host.as_deref(),
        )
    });
    let (systemd_settings, apps) = match loaded.motd {
        Some(motd) => (motd.systemd.map(Arc::new), motd.apps),
        None => (None, std::collections::BTreeMap::new()),
    };
    // Plain http instances with no proxy verify no certificate: their
    // client loads no root certificates, as Traefik's.
    let roots = docker::needs_roots(asked_urls(&chosen, &apps), &sources.docker.proxy, |name| {
        std::env::var_os(name)
    });
    let shared = if roots {
        providers::Shared::new
    } else {
        providers::Shared::without_roots
    };
    let providers = shared(
        sources.docker.proxy.clone(),
        tokio::time::Instant::now() + run::CAP,
        secrets.clone(),
    );
    let containers = docker::Containers::new(sources.docker);
    if asks_a_provider(&chosen, &apps) {
        providers.start();
    }
    let context = Context {
        paint,
        containers,
        systemd: Arc::new(sources.systemd),
        logins: Arc::new(sources.logins),
        systemd_settings,
        apps: Arc::new(apps),
        providers,
        token: CancellationToken::new(),
        share: share.is_some(),
    };
    let jobs = chosen
        .into_iter()
        .map(|section| (section, job(section, &context)))
        .collect();
    let results = run::collect(jobs, run::CAP, &context.token, &secrets).await;
    Gathered {
        paint: context.paint,
        config: loaded.line,
        results,
        share,
    }
}

/// `sb motd --json`'s document for `options` (motd spec, `--json`;
/// decision 28): the chosen sections, no banner (its flags aren't read),
/// no colour, `--share`'s masking over every text in them. motd.yml's
/// `Config:` line is the report's warning, for stderr.
///
/// # Errors
///
/// [`Error::NothingSelected`] when no section is chosen.
pub async fn report_json(
    options: &Options,
    load: impl FnOnce() -> config::Loaded,
) -> Result<Report, Error> {
    let bus = sb_host::bus::Bus::shared();
    let sources = Sources {
        docker: DockerSettings::from_env(),
        systemd: Systemd::new().with_bus(bus.clone()),
        logins: logins::Sources::from_env_with_bus(bus),
        banner: banner::Tools::system(),
    };
    report_json_from(options, sources, load).await
}

/// [`report_json`] with its sources given (the tests' fakes).
///
/// # Errors
///
/// As [`report_json`].
pub async fn report_json_from(
    options: &Options,
    sources: Sources,
    load: impl FnOnce() -> config::Loaded,
) -> Result<Report, Error> {
    let chosen = options.chosen()?;
    let gathered = gather(chosen, None, sources, load, options.share).await;
    Ok(Report {
        text: document(&gathered.results, gathered.share.as_ref()),
        warnings: gathered.config.into_iter().collect(),
    })
}

/// The document: schema 1 and each section in display order with its
/// state (`shown` with a `value` or `instances`, `empty`, or `error`).
/// The document's and each section's keys in this order; a value's keys
/// in the order the section writes them (`serde_json`'s `preserve_order`,
/// ADR-034). Fields are only ever added.
fn document(results: &[(Section, Out)], share: Option<&redact::Share>) -> String {
    #[derive(serde::Serialize)]
    struct Document {
        schema: u32,
        sections: Vec<SectionJson>,
    }
    #[derive(serde::Serialize)]
    struct SectionJson {
        section: Section,
        state: &'static str,
        #[serde(skip_serializing_if = "Option::is_none")]
        value: Option<serde_json::Value>,
        #[serde(skip_serializing_if = "Option::is_none")]
        instances: Option<Vec<InstanceJson>>,
        #[serde(skip_serializing_if = "Option::is_none")]
        error: Option<String>,
    }
    #[derive(serde::Serialize)]
    struct InstanceJson {
        name: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        value: Option<serde_json::Value>,
        #[serde(skip_serializing_if = "Option::is_none")]
        error: Option<String>,
    }
    let sections = results
        .iter()
        .map(|(section, out)| {
            let traefik = *section == Section::Traefik;
            let masked = |text: &str| {
                share.map_or_else(|| text.to_owned(), |share| share.mask(text, traefik))
            };
            let value = |value: &serde_json::Value| {
                let mut value = value.clone();
                if let Some(share) = share {
                    mask_strings(&mut value, share, traefik);
                }
                value
            };
            let mut json = SectionJson {
                section: *section,
                state: "shown",
                value: None,
                instances: None,
                error: None,
            };
            match &out.json {
                Json::Value(shown) => json.value = Some(value(shown)),
                Json::Instances(instances) => {
                    json.instances = Some(
                        instances
                            .iter()
                            .map(|(name, answer)| InstanceJson {
                                // As on screen, where a failed instance's
                                // line holds `Error: `: its name is masked
                                // as a host may be.
                                name: share.map_or_else(
                                    || name.clone(),
                                    |share| share.mask(name, traefik || answer.is_err()),
                                ),
                                value: answer.as_ref().ok().map(value),
                                error: answer.as_ref().err().map(|error| masked(error)),
                            })
                            .collect(),
                    );
                }
                Json::Empty => json.state = "empty",
                Json::Error(error) => {
                    json.state = "error";
                    json.error = Some(masked(error));
                }
            }
            json
        })
        .collect();
    sb_cli_core::json::line(&Document {
        schema: 1,
        sections,
    })
}

/// `--share`'s masking over every string in `value`, keys included.
fn mask_strings(value: &mut serde_json::Value, share: &redact::Share, traefik: bool) {
    match value {
        serde_json::Value::String(text) => *text = share.mask(text, traefik),
        serde_json::Value::Array(items) => {
            for item in items {
                mask_strings(item, share, traefik);
            }
        }
        serde_json::Value::Object(map) => {
            // The keys too: a queue's statuses are the app's text.
            *map = std::mem::take(map)
                .into_iter()
                .map(|(key, mut item)| {
                    mask_strings(&mut item, share, traefik);
                    (share.mask(&key, traefik), item)
                })
                .collect();
        }
        _ => {}
    }
}

/// Whether a chosen section asks a provider: an app it reads is on in
/// motd.yml with an instance on and a URL ([`asked_urls`]). Each provider
/// also skips an instance without its credentials; this doesn't, so such
/// a file builds a client that goes unused, as every run did before the
/// client was built at its first request.
fn asks_a_provider(
    chosen: &[Section],
    apps: &std::collections::BTreeMap<config::App, config::AppSection>,
) -> bool {
    asked_urls(chosen, apps).next().is_some()
}

/// The URLs of the instances a chosen section may ask: each instance on,
/// with a URL, of an app on in motd.yml that the section reads. Every
/// request a provider makes is one of these with a path after it, and
/// none follows a redirect.
fn asked_urls<'a>(
    chosen: &'a [Section],
    apps: &'a std::collections::BTreeMap<config::App, config::AppSection>,
) -> impl Iterator<Item = &'a str> {
    chosen
        .iter()
        .flat_map(|section| section.apps())
        .filter_map(|app| apps.get(app))
        .filter(|section| section.enabled)
        .flat_map(|section| &section.instances)
        .filter(|instance| instance.enabled && !instance.url.is_empty())
        .map(|instance| instance.url.as_str())
}

/// What the sections' jobs share: the paint, the one container listing,
/// systemd with motd.yml's `systemd` part, motd.yml's apps and the
/// providers' client, deadline and credentials, and the run's token,
/// which the runner cancels at the cap.
struct Context {
    paint: Paint,
    containers: Arc<docker::Containers>,
    systemd: Arc<Systemd>,
    logins: Arc<logins::Sources>,
    systemd_settings: Option<Arc<config::Systemd>>,
    apps: Arc<std::collections::BTreeMap<config::App, config::AppSection>>,
    providers: Arc<providers::Shared>,
    token: CancellationToken,
    /// `--share`: Last login masks its source before painting it.
    share: bool,
}

/// The section's collection. The runtime is current-thread, so a job must not block:
/// the cap can only fire at an await. The system sections read one small
/// file each and make no other call; Package Status reads
/// update-notifier's small summary, then awaits its children, as Reboot
/// Status, User Sessions and Last login do. A slow source uses async I/O
/// or tokio's `spawn_blocking`
/// (<https://docs.rs/tokio/1.54.1/tokio/task/fn.spawn_blocking.html>), as
/// Disk Usage and GPU do, and CPU and Processes: the kernel builds
/// /proc/cpuinfo a block per CPU as it is read, and /proc's listing has an
/// entry per process, so on a host with many of either its read held up
/// the sections behind it, the network ones among them (the performance
/// pass, 2026-12-02 and 2026-12-20).
fn job(section: Section, context: &Context) -> run::Job {
    let paint = context.paint.clone();
    // A provider of one app: `providers::<module>::<module>` with its
    // motd.yml section.
    macro_rules! app {
        ($module:ident, $app:ident) => {{
            let (apps, shared) = provider(context);
            Box::pin(async move {
                let section = apps.get(&config::App::$app);
                providers::$module::$module(section, &shared, &paint).await
            })
        }};
    }
    match section {
        Section::Distribution => Box::pin(async { system::distribution_here() }),
        Section::Kernel => Box::pin(async { system::kernel_here() }),
        Section::Uptime => Box::pin(async move { system::uptime_here(&paint) }),
        Section::LoadAverages => Box::pin(async move { system::load_averages_here(&paint) }),
        Section::Processes => Box::pin(off_the_runtime(move || system::processes_here(&paint))),
        Section::Cpu => Box::pin(off_the_runtime(move || system::cpu_here(&paint))),
        Section::Memory => Box::pin(async move { system::memory_here(&paint) }),
        Section::Gpu => Box::pin(gpu::gpu_here_out()),
        Section::Packages => {
            Box::pin(
                async move { packages::packages_out(&packages::Paths::system(), &paint).await },
            )
        }
        Section::Reboot => {
            Box::pin(async move { packages::reboot(&packages::Paths::system(), &paint) })
        }
        Section::Sessions => {
            let logins = Arc::clone(&context.logins);
            Box::pin(async move { logins::sessions_out(&logins.logind, &paint).await })
        }
        Section::LastLogin => {
            let share = context.share;
            let logins = Arc::clone(&context.logins);
            Box::pin(async move { logins::last_login_out(&logins, &paint, share).await })
        }
        Section::Disk => Box::pin(async move { disk::disk_here(&paint).await }),
        Section::Services => {
            let systemd = Arc::clone(&context.systemd);
            let settings = context.systemd_settings.clone();
            let token = context.token.clone();
            Box::pin(async move {
                services::services(&systemd, settings.as_deref(), &paint, &token).await
            })
        }
        Section::Docker => {
            let containers = Arc::clone(&context.containers);
            Box::pin(async move { docker::docker(&containers, &paint).await })
        }
        Section::Traefik => {
            let containers = Arc::clone(&context.containers);
            Box::pin(async move { docker::traefik(&containers, &paint).await })
        }
        Section::Certificates => {
            let containers = Arc::clone(&context.containers);
            Box::pin(async move { docker::certificates(&containers, &paint).await })
        }
        Section::Plex => app!(plex, Plex),
        Section::Emby => app!(emby, Emby),
        Section::Jellyfin => app!(jellyfin, Jellyfin),
        Section::Sabnzbd => app!(sabnzbd, Sabnzbd),
        Section::Nzbget => app!(nzbget, Nzbget),
        Section::Qbittorrent => app!(qbittorrent, Qbittorrent),
        Section::Rtorrent => app!(rtorrent, Rtorrent),
        Section::Queues => {
            let (apps, shared) = provider(context);
            Box::pin(async move { providers::arr::queues(&apps, &shared, &paint).await })
        }
    }
}

/// What a provider section's job holds: motd.yml's apps and the
/// providers' shared part.
type ProviderParts = (
    Arc<std::collections::BTreeMap<config::App, config::AppSection>>,
    Arc<providers::Shared>,
);

fn provider(context: &Context) -> ProviderParts {
    (Arc::clone(&context.apps), Arc::clone(&context.providers))
}

/// `read`'s section, read on tokio's blocking pool
/// (<https://docs.rs/tokio/1.54.1/tokio/task/fn.spawn_blocking.html>), as
/// GPU's is, so the runtime's one thread goes on to the other sections.
/// A panic in `read` reaches the runner, which shows its error line; a
/// read cancelled as the runtime shuts down is `Not available`.
async fn off_the_runtime(read: impl FnOnce() -> Out + Send + 'static) -> Out {
    // The run's span goes along (cli-core's `spawn`).
    match sb_cli_core::spawn::blocking(read).await {
        Ok(out) => out,
        Err(join) => match join.try_into_panic() {
            Ok(payload) => std::panic::resume_unwind(payload),
            Err(_) => Out::error(system::NOT_AVAILABLE.to_string()),
        },
    }
}

#[cfg(test)]
mod tests;
