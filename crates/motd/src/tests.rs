use super::*;
use anstyle::RgbColor;
use sb_cli_core::theme::{Palette, Profile, Role};
use sb_host::bus::Bus;
use sb_host::bus::testing::{FakeBus, Unit, World};

/// A section read off the runtime leaves its one thread to the other
/// jobs: this read waits for another job to run, and sees it run.
#[tokio::test]
async fn a_read_off_the_runtime_lets_the_other_jobs_run() {
    let (ran, seen) = std::sync::mpsc::channel();
    let read: run::Job = Box::pin(off_the_runtime(move || {
        let other_ran = seen.recv_timeout(std::time::Duration::from_secs(5)).is_ok();
        Out::error(format!("the other job ran first: {other_ran}"))
    }));
    let other: run::Job = Box::pin(async move {
        ran.send(()).expect("the read waits");
        Out::error("other".to_owned())
    });
    let results = run::collect(
        vec![(Section::Cpu, read), (Section::Memory, other)],
        run::CAP,
        &CancellationToken::new(),
        &redact::Secrets::default(),
    )
    .await;
    assert_eq!(results[0].1.text, "the other job ran first: true");
}

#[tokio::test]
async fn a_panic_off_the_runtime_reaches_the_runner() {
    let job: run::Job = Box::pin(off_the_runtime(|| panic!("bad read")));
    let results = run::collect(
        vec![(Section::Cpu, job)],
        run::CAP,
        &CancellationToken::new(),
        &redact::Secrets::default(),
    )
    .await;
    assert_eq!(results[0].1.text, "Error: panic occurred (bad read)");
}

#[test]
fn nothing_selected_is_sb_gos_error() {
    let err = Options::default().chosen().unwrap_err();
    assert_eq!(
        err.to_string(),
        "no information selected to display (use --all or specific flags)"
    );
}

#[test]
fn all_selects_every_section_in_display_order() {
    let options = Options {
        all: true,
        sections: vec![Section::Kernel],
        ..Options::default()
    };
    let mut lines = Section::ALL.to_vec();
    let traefik = lines.iter().position(|&s| s == Section::Traefik).unwrap();
    lines.insert(traefik + 1, Section::Certificates);
    assert_eq!(options.chosen().unwrap(), lines);
}

/// `--traefik` shows the Certificates line too, right after its own
/// (decision 27): no flag of its own.
#[test]
fn traefik_brings_the_certificates_line() {
    let options = Options {
        all: false,
        sections: vec![Section::Jellyfin, Section::Traefik],
        ..Options::default()
    };
    assert_eq!(
        options.chosen().unwrap(),
        [Section::Traefik, Section::Certificates, Section::Jellyfin]
    );
    assert!(!Section::ALL.contains(&Section::Certificates));
}

#[test]
fn chosen_sections_come_in_display_order_once() {
    let options = Options {
        all: false,
        sections: vec![Section::Kernel, Section::Distribution, Section::Kernel],
        ..Options::default()
    };
    assert_eq!(
        options.chosen().unwrap(),
        [Section::Distribution, Section::Kernel]
    );
}

/// The order of `ALL` is the enum's order, which `chosen` sorts by.
#[test]
fn all_is_in_enum_order() {
    let mut sorted = Section::ALL;
    sorted.sort_unstable();
    assert_eq!(sorted, Section::ALL);
}

#[test]
fn keys_and_flags_are_sb_gos() {
    let keys: Vec<&str> = Section::ALL.iter().map(|s| s.key()).collect();
    assert_eq!(
        keys,
        [
            "Distribution:",
            "Kernel:",
            "Uptime:",
            "Load Averages:",
            "Processes:",
            "CPU:",
            "GPU:",
            "Memory Usage:",
            "Package Status:",
            "Reboot Status:",
            "User Sessions:",
            "Last login:",
            "Disk Usage:",
            "Services:",
            "Docker:",
            "Traefik:",
            "Download Queues:",
            "SABnzbd:",
            "NZBGet:",
            "qBittorrent:",
            "rTorrent:",
            "Plex:",
            "Emby:",
            "Jellyfin:",
        ]
    );
    let flags: Vec<&str> = Section::ALL.iter().map(|s| s.flag()).collect();
    assert_eq!(
        flags,
        [
            "distro",
            "kernel",
            "uptime",
            "cpu",
            "processes",
            "cpu-info",
            "gpu",
            "memory",
            "apt",
            "reboot",
            "sessions",
            "login",
            "disk",
            "systemd",
            "docker",
            "traefik",
            "queues",
            "sabnzbd",
            "nzbget",
            "qbittorrent",
            "rtorrent",
            "plex",
            "emby",
            "jellyfin",
        ]
    );
}

#[test]
fn labels_are_painted_only_with_colour_on() {
    let theme = Theme::resolve(&Palette::default(), Profile::TrueColor);
    let on = Paint::new(&theme, true);
    assert!(on.label("Kernel:").starts_with("\x1b["));
    assert!(on.label("Kernel:").contains("Kernel:"));
    let off = Paint::new(&theme, false);
    assert_eq!(off.label("Kernel:"), "Kernel:");
    assert_eq!(
        on.label("Kernel:"),
        sb_term_ui::style::paint_colour(
            Some(Color::Rgb(RgbColor(0x58, 0xA6, 0xFF))),
            true,
            "Kernel:"
        )
    );
}

/// The built sections show, in order; the rest show nothing yet.
/// Reboot Status shows only when the host needs a reboot. The sections
/// read this host (its /proc, /sys, os-release, uname, loginctl and
/// last) on purpose, as a smoke run of the real sources: only each
/// section's key and order are compared, which every host gives; the
/// values are the fixtures' tests'.
#[tokio::test]
async fn the_report_shows_the_built_sections_in_order() {
    // Reboot Status starts a child: no stand-in script may be open
    // for writing in this process meanwhile.
    let _spawns = packages::tests::SPAWNS.lock().await;
    let theme = Theme::plain();
    let options = Options {
        all: true,
        sections: Vec::new(),
        ..Options::default()
    };
    let colours = Colours {
        theme: &theme,
        on: false,
    };
    // Docker at a socket that isn't there: the host's daemon is never
    // asked.
    let dir = tempfile::tempdir().unwrap();
    let settings = docker::Settings {
        docker_host: Some(format!("unix://{}", dir.path().join("none.sock").display())),
        ..docker::Settings::default()
    };
    // systemd on a fake bus: the host's services are never listed.
    let bus = FakeBus::start(World {
        units: vec![Unit::new("docker.service", "active", "running")],
        ..World::default()
    });
    let sources = Sources {
        docker: settings,
        systemd: Systemd::new().with_bus(bus.bus()),
        logins: no_logins(),
        banner: banner::Tools::system(),
    };
    let text = report_with(
        options.chosen().unwrap(),
        colours,
        sources,
        config::Loaded::default,
        false,
    )
    .await
    .unwrap();
    let keys: Vec<&str> = text
        .lines()
        .filter(|line| !line.starts_with(' ') && !line.is_empty())
        .map(|line| line.split("  ").next().unwrap())
        .collect();
    let keys: Vec<&str> = keys
        .into_iter()
        .filter(|key| !["GPU:", "Reboot Status:"].contains(key))
        .collect();
    assert_eq!(
        keys,
        [
            "Distribution:",
            "Kernel:",
            "Uptime:",
            "Load Averages:",
            "Processes:",
            "CPU:",
            "Memory Usage:",
            "Package Status:",
            "User Sessions:",
            "Last login:",
            "Disk Usage:",
            "Services:",
            "Docker:",
            "Traefik:",
        ]
    );
    assert!(
        text.lines()
            .any(|line| line.starts_with("Services:")
                && line.ends_with(" Docker   active/running")),
        "{text}"
    );
    assert!(text.ends_with("\n\n"));
}

/// Without motd.yml, every HTTP section is hidden: no instance to ask.
#[tokio::test]
async fn without_motd_yml_the_http_sections_show_nothing() {
    let theme = Theme::plain();
    let colours = Colours {
        theme: &theme,
        on: false,
    };
    let http = vec![
        Section::Queues,
        Section::Sabnzbd,
        Section::Nzbget,
        Section::Qbittorrent,
        Section::Rtorrent,
        Section::Plex,
        Section::Emby,
        Section::Jellyfin,
    ];
    let text = report_with(http, colours, kernel_only(), config::Loaded::default, false)
        .await
        .unwrap();
    assert_eq!(text, "\n");
}

/// An unset slot takes motd's built-in GitHub Dark Colorblind colour
/// (decision 5, amended 2026-11-19), not sb's palette role; the bar's
/// empty track stays in the theme's Faint.
#[test]
fn paint_colours_values_and_warnings_only_with_colour_on() {
    let theme = Theme::resolve(&Palette::default(), Profile::TrueColor);
    let on = Paint::new(&theme, true);
    let rgb = |r, g, b| Some(Color::Rgb(RgbColor(r, g, b)));
    let painted = |colour, text| sb_term_ui::style::paint_colour(colour, true, text);
    assert_eq!(on.label("k"), painted(rgb(0x58, 0xA6, 0xFF), "k"));
    assert_eq!(on.value("1"), painted(rgb(0x58, 0xA6, 0xFF), "1"));
    assert_eq!(on.app_name("a"), painted(rgb(0xBC, 0x8C, 0xFF), "a"));
    assert_eq!(on.warning("w"), painted(rgb(0xD2, 0x99, 0x22), "w"));
    assert_eq!(on.success("s"), painted(rgb(0x58, 0xA6, 0xFF), "s"));
    assert_eq!(on.error("e"), painted(rgb(0xEC, 0x8E, 0x2C), "e"));
    for (level, colour) in [
        (Level::Low, rgb(0x58, 0xA6, 0xFF)),
        (Level::High, rgb(0xD2, 0x99, 0x22)),
        (Level::Critical, rgb(0xEC, 0x8E, 0x2C)),
    ] {
        assert_eq!(
            on.bar(level, 30, 10),
            sb_term_ui::style::bar_colour(&theme, colour, true, 0.3, 10)
        );
    }
    // The empty track is the theme's Faint.
    assert!(
        on.bar(Level::Low, 50, 4)
            .ends_with(&sb_term_ui::style::paint(&theme, Role::Faint, true, "░░"))
    );
    assert!(on.value("1").starts_with("\x1b["));
    assert_ne!(on.value("x"), on.warning("x"));
    let off = Paint::new(&theme, false);
    assert_eq!((off.value("1"), off.warning("w")), ("1".into(), "w".into()));
    assert_eq!(Paint::plain().value("1"), "1");
}

/// A theme file's role colours don't reach motd's slots: the theme
/// file has no motd entry (motd decision 5, amended 2026-11-19, step
/// 2), so an unset slot keeps motd's built-in colour. Its Faint still
/// draws the bar's empty track.
#[test]
fn theme_roles_do_not_reach_the_slots() {
    let mut palette = Palette::default();
    for role in Role::ALL {
        palette.set(role, RgbColor(0x01, 0x02, 0x03));
    }
    let theme = Theme::resolve(&palette, Profile::TrueColor);
    let paint = Paint::new(&theme, true);
    let rgb = |r, g, b| Some(Color::Rgb(RgbColor(r, g, b)));
    let painted = |colour, text| sb_term_ui::style::paint_colour(colour, true, text);
    assert_eq!(paint.label("k"), painted(rgb(0x58, 0xA6, 0xFF), "k"));
    assert_eq!(paint.app_name("a"), painted(rgb(0xBC, 0x8C, 0xFF), "a"));
    assert_eq!(paint.warning("w"), painted(rgb(0xD2, 0x99, 0x22), "w"));
    assert_eq!(paint.error("e"), painted(rgb(0xEC, 0x8E, 0x2C), "e"));
    assert_eq!(
        paint.bar(Level::High, 50, 4),
        format!(
            "{}{}",
            painted(rgb(0xD2, 0x99, 0x22), "██"),
            painted(rgb(0x01, 0x02, 0x03), "░░")
        )
    );
}

/// The built-in colours are mapped down as motd.yml's are, with
/// cli-core's `Profile::resolve` (no ADR-006 pick): the nearest xterm
/// colour under `ansi256`, the nearest VGA colour under `ansi`, which
/// keeps the three levels apart; `ascii` and colour off paint nothing.
#[test]
fn built_in_colours_follow_the_profile() {
    use anstyle::{Ansi256Color, AnsiColor};
    let ansi256 = Paint::new(&Theme::resolve(&Palette::default(), Profile::Ansi256), true);
    let ansi = Paint::new(&Theme::resolve(&Palette::default(), Profile::Ansi), true);
    let painted = |colour: Color, text| sb_term_ui::style::paint_colour(Some(colour), true, text);
    for (paint, label, app_name, warning, error) in [
        (
            &ansi256,
            Color::Ansi256(Ansi256Color(75)),
            Color::Ansi256(Ansi256Color(141)),
            Color::Ansi256(Ansi256Color(172)),
            Color::Ansi256(Ansi256Color(208)),
        ),
        (
            &ansi,
            Color::Ansi(AnsiColor::BrightBlue),
            Color::Ansi(AnsiColor::BrightMagenta),
            Color::Ansi(AnsiColor::Yellow),
            Color::Ansi(AnsiColor::BrightRed),
        ),
    ] {
        assert_eq!(paint.label("k"), painted(label, "k"));
        assert_eq!(paint.value("v"), painted(label, "v"));
        assert_eq!(paint.success("s"), painted(label, "s"));
        assert_eq!(paint.app_name("a"), painted(app_name, "a"));
        assert_eq!(paint.warning("w"), painted(warning, "w"));
        assert_eq!(paint.error("e"), painted(error, "e"));
        assert!(
            paint
                .bar(Level::Critical, 100, 1)
                .starts_with(&painted(error, "█"))
        );
    }
    let ascii = Paint::new(&Theme::resolve(&Palette::default(), Profile::Ascii), true);
    assert_eq!(ascii.label("k"), "k");
    assert_eq!(ascii.bar(Level::High, 50, 2), "█░");
    let off = Paint::new(
        &Theme::resolve(&Palette::default(), Profile::TrueColor),
        false,
    );
    assert_eq!(off.error("e"), "e");
    assert_eq!(off.bar(Level::Critical, 50, 2), "█░");
}

/// motd.yml's colours over motd's built-in ones, each resolved for
/// the profile; a slot it doesn't set keeps its built-in colour
/// (decision 5); colour off or `ascii` paints nothing.
#[test]
fn motd_yml_colours_are_resolved_for_the_profile() {
    let root = sb_config::tree::Node {
        line: 1,
        column: 1,
        data: sb_config::tree::Data::Mapping(Vec::new()),
        source: None,
    };
    assert_eq!(
        config::Motd::from_tree(&root).colours,
        config::SlotColours::default()
    );
    let file = "colors:\n  text:\n    label: '#ff79d0'\n    app_name: '#bf976f'\n  status:\n    warning: '#f5ef34'\n    success: '#12c78f'\n  progress_bar:\n    low: '#a8cc8c'\n    high: '#dbab79'\n";
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir(dir.path().join("schema")).unwrap();
    std::fs::copy(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../config/tests/fixtures/saltbox-schemas/motd.schema.yml"),
        dir.path().join("schema/motd.schema.yml"),
    )
    .unwrap();
    std::fs::write(dir.path().join("motd.yml"), file).unwrap();
    let settings = sb_config::run::Settings {
        root: dir.path().to_path_buf(),
        sandbox_var: None,
        zoneinfo: Vec::new(),
        http: sb_config::http::Http::new(
            &sb_config::http::Proxy::Off,
            std::time::Duration::from_secs(1),
        )
        .unwrap(),
        cloudflare_url: String::new(),
        dockerhub_url: String::new(),
        backoff: sb_config::cloudflare::backoff,
    };
    let motd = config::load(&settings).motd.expect("a model");
    let theme = Theme::resolve(&Palette::default(), Profile::TrueColor);
    let paint = Paint::with(&theme, true, &motd.colours);
    let rgb = |r, g, b| Some(Color::Rgb(RgbColor(r, g, b)));
    let painted = |colour| sb_term_ui::style::paint_colour(colour, true, "x");
    assert_eq!(paint.label("x"), painted(rgb(0xFF, 0x79, 0xD0)));
    assert_eq!(paint.app_name("x"), painted(rgb(0xBF, 0x97, 0x6F)));
    assert_eq!(paint.warning("x"), painted(rgb(0xF5, 0xEF, 0x34)));
    assert_eq!(paint.success("x"), painted(rgb(0x12, 0xC7, 0x8F)));
    // Not in the file: motd's built-in colour.
    assert_eq!(paint.value("x"), painted(rgb(0x58, 0xA6, 0xFF)));
    assert_eq!(paint.error("x"), painted(rgb(0xEC, 0x8E, 0x2C)));
    assert_eq!(
        paint.bar(Level::Low, 50, 4),
        sb_term_ui::style::bar_colour(&theme, rgb(0xA8, 0xCC, 0x8C), true, 0.5, 4)
    );
    assert_eq!(
        paint.bar(Level::High, 50, 4),
        sb_term_ui::style::bar_colour(&theme, rgb(0xDB, 0xAB, 0x79), true, 0.5, 4)
    );
    assert_eq!(
        paint.bar(Level::Critical, 50, 4),
        sb_term_ui::style::bar_colour(&theme, rgb(0xEC, 0x8E, 0x2C), true, 0.5, 4)
    );
    // Under ansi256 the file's colour is converted (cli-core's
    // `Profile::resolve`).
    let ansi256 = Theme::resolve(&Palette::default(), Profile::Ansi256);
    assert_eq!(
        Paint::with(&ansi256, true, &motd.colours).label("x"),
        painted(Profile::Ansi256.resolve(RgbColor(0xFF, 0x79, 0xD0)))
    );
    assert_eq!(
        Paint::with(&Theme::plain(), true, &motd.colours).label("x"),
        "x"
    );
    assert_eq!(Paint::with(&theme, false, &motd.colours).label("x"), "x");
}

/// Logins nowhere: a bus and files that aren't there.
fn no_logins() -> logins::Sources {
    logins::Sources {
        logind: sb_host::logind::Logind::new().with_bus(Bus::at("unix:path=/nonexistent/bus")),
        wtmp: "/nonexistent/wtmp".into(),
        localtime: "/nonexistent/localtime".into(),
        journal: None,
    }
}

/// Sources for a report of Kernel alone: no daemon is asked, and
/// the bus is a socket that isn't there.
fn kernel_only() -> Sources {
    Sources {
        docker: docker::Settings::default(),
        systemd: Systemd::new().with_bus(Bus::at("unix:path=/nonexistent/bus")),
        logins: no_logins(),
        banner: banner::Tools::system(),
    }
}

/// `--share` (criterion 7): a provider error echoing a configured
/// host, one sb wasn't given, an IPv4 and a bracketed IPv6 with its
/// port shows them masked; without it they show as given.
#[tokio::test]
async fn share_masks_hosts_and_addresses_in_every_line() {
    use sb_config::testing::{Answer as Reply, Fake};
    let fake = Fake::start().unwrap();
    fake.script(
        "/status/sessions",
        Reply::json(
            200,
            r#"{"MediaContainer":{"size":"via PLEX.example.org at 192.0.2.7 and [2001:db8::7]:443 for backup.other.net"}}"#,
        ),
    );
    let instance = |url: String, enabled: bool| config::Instance {
        name: "Plex".into(),
        url,
        apikey: None,
        token: Some("t0ken-for-share".into()),
        user: None,
        password: None,
        timeout: None,
        enabled,
    };
    let loaded = || config::Loaded {
        motd: Some(config::Motd {
            apps: [(
                config::App::Plex,
                config::AppSection {
                    enabled: true,
                    instances: vec![
                        instance(fake.url().to_string(), true),
                        instance("https://plex.example.org".into(), false),
                    ],
                },
            )]
            .into(),
            ..config::Motd::default()
        }),
        line: None,
    };
    let theme = Theme::plain();
    let colours = Colours {
        theme: &theme,
        on: false,
    };
    let shared = report_with(vec![Section::Plex], colours, kernel_only(), loaded, true)
        .await
        .unwrap();
    assert!(
        shared.contains("via [HOST] at xxx.xxx.xxx.xxx and [xxxx:xxxx:xxxx:xxxx]:443 for [HOST]"),
        "{shared}"
    );
    let plain = report_with(vec![Section::Plex], colours, kernel_only(), loaded, false)
        .await
        .unwrap();
    assert!(
        plain.contains("via PLEX.example.org at 192.0.2.7 and [2001:db8::7]:443"),
        "{plain}"
    );
}

/// A file with issues: the `Config:` line first, its key padded with
/// the others, its text in the warning colour; the sections still show.
#[tokio::test]
async fn the_config_line_comes_first() {
    let theme = Theme::plain();
    let colours = Colours {
        theme: &theme,
        on: false,
    };
    let loaded = config::Loaded {
        motd: None,
        line: Some("motd.yml has 2 issues; run sb validate-config".to_string()),
    };
    let text = report_with(
        vec![Section::Kernel],
        colours,
        kernel_only(),
        || loaded,
        false,
    )
    .await
    .unwrap();
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(
        lines[0],
        "Config:  motd.yml has 2 issues; run sb validate-config"
    );
    assert!(lines[1].starts_with("Kernel:  "), "{text}");
    let theme = Theme::resolve(&Palette::default(), Profile::TrueColor);
    let colours = Colours {
        theme: &theme,
        on: true,
    };
    let loaded = config::Loaded {
        motd: None,
        line: Some("x".to_string()),
    };
    let text = report_with(
        vec![Section::Kernel],
        colours,
        kernel_only(),
        || loaded,
        false,
    )
    .await
    .unwrap();
    let paint = Paint::new(&theme, true);
    assert!(
        text.starts_with(&format!(
            "{}  {}\n",
            paint.label("Config:"),
            paint.warning("x")
        )),
        "{text:?}"
    );
}

/// motd.yml's `systemd` part reaches Services: its addition and
/// display name show; a file with issues keeps the defaults alone
/// (decision 3).
#[tokio::test]
async fn services_take_motd_ymls_additions() {
    let bus = FakeBus::start(World {
        units: vec![
            Unit::new("docker.service", "failed", "failed"),
            Unit::new("rclone_vfs.service", "inactive", "dead"),
        ],
        ..World::default()
    });
    let theme = Theme::plain();
    let colours = Colours {
        theme: &theme,
        on: false,
    };
    let motd = config::Motd {
        systemd: Some(config::Systemd {
            enabled: true,
            additional_services: vec!["rclone_vfs".to_string()],
            display_names: [("rclone_vfs".to_string(), "Rclone".to_string())].into(),
        }),
        ..config::Motd::default()
    };
    let sources = || Sources {
        docker: docker::Settings::default(),
        systemd: Systemd::new().with_bus(bus.bus()),
        logins: no_logins(),
        banner: banner::Tools::system(),
    };
    let loaded = config::Loaded {
        motd: Some(motd),
        line: None,
    };
    let text = report_with(
        vec![Section::Services],
        colours,
        sources(),
        || loaded,
        false,
    )
    .await
    .unwrap();
    assert_eq!(
        text,
        "Services:  Docker   failed\n           Rclone   inactive\n\n"
    );
    let loaded = config::Loaded {
        motd: None,
        line: Some("x".to_string()),
    };
    let text = report_with(
        vec![Section::Services],
        colours,
        sources(),
        || loaded,
        false,
    )
    .await
    .unwrap();
    assert_eq!(text, "Config:    x\nServices:  Docker   failed\n\n");
}

/// The banner comes first and adds no time (decision 25): drawn on the
/// blocking pool beside a unit listing that takes 2 s, the run ends
/// well under 4 s with the banner before the sections. (In process the
/// banner takes about a millisecond, so the overlap itself can't be
/// seen, only that the banner costs the run nothing.)
#[tokio::test]
async fn the_banner_comes_first_and_adds_no_time() {
    let dir = tempfile::tempdir().unwrap();
    let bus = FakeBus::start(World {
        units: vec![Unit::new("docker.service", "failed", "failed")],
        slow: [(
            "ListUnitsByPatterns".to_string(),
            std::time::Duration::from_secs(2),
        )]
        .into(),
        ..World::default()
    });
    let theme = Theme::plain();
    let colours = Colours {
        theme: &theme,
        on: false,
    };
    let options = Options {
        sections: vec![Section::Services],
        banner: banner::Banner {
            title: "T".into(),
            kind: "none".into(),
            font: "term".into(),
            ..banner::Banner::default()
        },
        ..Options::default()
    };
    let sources = Sources {
        docker: docker::Settings::default(),
        systemd: Systemd::new().with_bus(bus.bus()),
        logins: no_logins(),
        banner: banner::Tools {
            fonts: sb_toilet::FontPaths {
                dir: dir.path().join("figlet"),
                cwd: dir.path().to_path_buf(),
            },
            boxes: sb_boxes::Lookup {
                boxes: None,
                home: None,
                xdg_config_home: None,
                global_file: dir.path().join("boxes-config"),
                global_dirs: Vec::new(),
            },
        },
    };
    let started = std::time::Instant::now();
    let report = report_from(&options, colours, sources, config::Loaded::default)
        .await
        .unwrap();
    let elapsed = started.elapsed();
    assert_eq!(report.text, "T\n\nServices:  Docker   failed\n\n");
    assert!(
        elapsed < std::time::Duration::from_millis(3500),
        "{elapsed:?}"
    );
}

/// The providers' client is started early only when a chosen section
/// asks an app with an instance on and a URL.
#[test]
fn the_client_starts_for_a_chosen_configured_provider() {
    use providers::tests::{instance, section};
    let on = || section(vec![instance("x", "http://x")]);
    let apps = |pairs: Vec<(config::App, config::AppSection)>| {
        pairs
            .into_iter()
            .collect::<std::collections::BTreeMap<_, _>>()
    };
    let plex = apps(vec![(config::App::Plex, on())]);
    assert!(asks_a_provider(&[Section::Plex], &plex));
    assert!(asks_a_provider(&[Section::Services, Section::Plex], &plex));
    assert!(!asks_a_provider(
        &[Section::Services, Section::Docker],
        &plex
    ));
    assert!(!asks_a_provider(&[Section::Emby], &plex));
    let sonarr = apps(vec![(config::App::Sonarr, on())]);
    assert!(asks_a_provider(&[Section::Queues], &sonarr));
    assert!(!asks_a_provider(&[Section::Plex], &sonarr));
    let readarr = apps(vec![(config::App::Readarr, on())]);
    assert!(asks_a_provider(&[Section::Queues], &readarr));
    let off = apps(vec![(
        config::App::Plex,
        config::AppSection {
            enabled: false,
            ..on()
        },
    )]);
    assert!(!asks_a_provider(&[Section::Plex], &off));
    let mut quiet = instance("x", "http://x");
    quiet.enabled = false;
    let no_url = instance("x", "");
    let unusable = apps(vec![(config::App::Plex, section(vec![quiet, no_url]))]);
    assert!(!asks_a_provider(&[Section::Plex], &unusable));
    for (section, app) in [
        (Section::Emby, config::App::Emby),
        (Section::Jellyfin, config::App::Jellyfin),
        (Section::Sabnzbd, config::App::Sabnzbd),
        (Section::Nzbget, config::App::Nzbget),
        (Section::Qbittorrent, config::App::Qbittorrent),
        (Section::Rtorrent, config::App::Rtorrent),
        (Section::Queues, config::App::Radarr),
        (Section::Queues, config::App::Lidarr),
    ] {
        assert!(
            asks_a_provider(&[section], &apps(vec![(app, on())])),
            "{section:?}"
        );
    }
}

/// The URLs a run may ask: the chosen sections' apps, on, their
/// instances on with a URL; what decides the client's roots.
#[test]
fn the_asked_urls_are_the_chosen_instances_on() {
    use providers::tests::{instance, section};
    let mut quiet = instance("q", "https://quiet");
    quiet.enabled = false;
    let apps: std::collections::BTreeMap<_, _> = [
        (
            config::App::Plex,
            section(vec![
                instance("a", "http://a"),
                quiet,
                instance("e", ""),
                instance("b", "http://b"),
            ]),
        ),
        (
            config::App::Sonarr,
            section(vec![instance("s", "https://s")]),
        ),
        (
            config::App::Emby,
            config::AppSection {
                enabled: false,
                ..section(vec![instance("o", "https://off")])
            },
        ),
    ]
    .into_iter()
    .collect();
    let urls = |chosen: &'static [Section]| asked_urls(chosen, &apps).collect::<Vec<_>>();
    assert_eq!(urls(&[Section::Plex]), ["http://a", "http://b"]);
    assert_eq!(
        urls(&[Section::Queues, Section::Emby, Section::Plex]),
        ["https://s", "http://a", "http://b"]
    );
    assert_eq!(urls(&[Section::Emby, Section::Services]), [] as [&str; 0]);
    let none = |_: &str| None::<String>;
    let off = sb_config::http::Proxy::Off;
    assert!(!docker::needs_roots(urls(&[Section::Plex]), &off, none));
    assert!(docker::needs_roots(
        urls(&[Section::Plex, Section::Queues]),
        &off,
        none
    ));
}

#[tokio::test]
async fn the_report_refuses_an_empty_selection() {
    let theme = Theme::plain();
    let colours = Colours {
        theme: &theme,
        on: false,
    };
    assert_eq!(
        report(&Options::default(), colours, || unreachable!()).await,
        Err(Error::NothingSelected)
    );
}

// --- `--json` (motd spec, `--json`; decision 28) ---

/// Results of each kind: a value, an empty line, an error and a
/// provider's instances.
fn each_kind() -> Vec<(Section, Out)> {
    vec![
        (
            Section::Kernel,
            Out::value("6.8.0".into(), serde_json::json!({ "release": "6.8.0" })),
        ),
        (
            Section::Reboot,
            Out::value(String::new(), serde_json::json!({})),
        ),
        (Section::Disk, Out::error("Not available".into())),
        (
            Section::Plex,
            Out {
                text: "unused".into(),
                json: Json::Instances(vec![
                    ("4K".into(), Err("Error: x at 192.0.2.7".into())),
                    ("Plex".into(), Ok(serde_json::json!({ "active": 0 }))),
                ]),
            },
        ),
    ]
}

/// The document as the spec writes it: schema first, each section in
/// order with its state, keys in this order, one line.
#[test]
fn the_document_is_the_specs() {
    assert_eq!(
        document(&each_kind(), None),
        concat!(
            r#"{"schema":1,"sections":["#,
            r#"{"section":"kernel","state":"shown","value":{"release":"6.8.0"}},"#,
            r#"{"section":"reboot","state":"empty"},"#,
            r#"{"section":"disk","state":"error","error":"Not available"},"#,
            r#"{"section":"plex","state":"shown","instances":["#,
            r#"{"name":"4K","error":"Error: x at 192.0.2.7"},"#,
            r#"{"name":"Plex","value":{"active":0}}]}]}"#,
            "\n"
        )
    );
}

/// Schema 1's keys stay: a field may be added, never removed or
/// renamed (motd spec, `--json`).
#[test]
fn the_document_keeps_schema_1s_keys() {
    let document: serde_json::Value = serde_json::from_str(&document(&each_kind(), None)).unwrap();
    let keys = |value: &serde_json::Value| -> Vec<String> {
        value.as_object().unwrap().keys().cloned().collect()
    };
    assert_eq!(keys(&document), ["schema", "sections"]);
    assert_eq!(document["schema"], 1);
    let sections = document["sections"].as_array().unwrap();
    let expected: [&[&str]; 4] = [
        &["section", "state", "value"],
        &["section", "state"],
        &["section", "state", "error"],
        &["section", "state", "instances"],
    ];
    for (section, expected) in sections.iter().zip(expected) {
        assert_eq!(keys(section), expected, "{section}");
    }
    for instance in sections[3]["instances"].as_array().unwrap() {
        assert!(keys(instance).contains(&"name".to_string()), "{instance}");
    }
}

/// `--share` masks every text: values, instance names and errors.
#[test]
fn share_masks_every_text_in_the_document() {
    let mut results = each_kind();
    results[0].1 = Out::value(
        "x".into(),
        serde_json::json!({ "nested": ["from 192.0.2.7"], "n": 1, "at 198.51.100.4": 2 }),
    );
    if let Json::Instances(instances) = &mut results[3].1.json {
        instances[0].0 = "nas.home.lan".into();
        instances[1].0 = "media.home.lan".into();
    }
    let shared = document(&results, Some(&redact::Share::default()));
    assert!(!shared.contains("192.0.2.7"), "{shared}");
    assert!(shared.contains(r#""at xxx.xxx.xxx.xxx":2"#), "{shared}");
    // A failed instance's name is masked as its line on screen is; an
    // answering one's is kept.
    assert!(shared.contains(r#"{"name":"[HOST]","error":"#), "{shared}");
    assert!(
        shared.contains(r#"{"name":"media.home.lan","value":"#),
        "{shared}"
    );
    assert!(
        shared.contains(r#""nested":["from xxx.xxx.xxx.xxx"]"#),
        "{shared}"
    );
    assert!(shared.contains("Error: x at xxx.xxx.xxx.xxx"), "{shared}");
    assert!(shared.contains(r#""n":1"#), "{shared}");
}

/// Every section has its own `--json` name, in snake case.
#[test]
fn each_section_has_its_own_json_name() {
    let mut every = Section::ALL.to_vec();
    every.push(Section::Certificates);
    let id = |section: &Section| {
        serde_json::to_value(section)
            .unwrap()
            .as_str()
            .unwrap()
            .to_owned()
    };
    let ids: std::collections::BTreeSet<String> = every.iter().map(id).collect();
    assert_eq!(ids.len(), 25);
    for id in ids {
        assert!(
            id.bytes().all(|b| b.is_ascii_lowercase() || b == b'_'),
            "{id}"
        );
    }
    assert_eq!(id(&Section::LoadAverages), "load_averages");
    assert_eq!(id(&Section::LastLogin), "last_login");
    assert_eq!(id(&Section::Qbittorrent), "qbittorrent");
}

/// The report: the chosen sections without a banner, motd.yml's
/// issues as its warning; none chosen is the same error.
#[tokio::test]
async fn the_json_report_has_the_sections_and_the_config_warning() {
    let options = Options {
        sections: vec![Section::Kernel],
        ..Options::default()
    };
    let loaded = || config::Loaded {
        motd: None,
        line: Some("motd.yml has 1 issue".into()),
    };
    let report = report_json_from(&options, kernel_only(), loaded)
        .await
        .unwrap();
    assert_eq!(report.warnings, ["motd.yml has 1 issue"]);
    let document: serde_json::Value = serde_json::from_str(&report.text).unwrap();
    assert_eq!(document["sections"][0]["section"], "kernel");
    assert_eq!(document["sections"][0]["state"], "shown");
    assert!(document["sections"][0]["value"]["release"].is_string());
    assert_eq!(document["sections"].as_array().unwrap().len(), 1);
    let none = report_json_from(&Options::default(), kernel_only(), config::Loaded::default).await;
    assert!(matches!(none, Err(Error::NothingSelected)));
}
