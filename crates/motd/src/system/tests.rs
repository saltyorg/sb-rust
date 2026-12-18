use super::*;

// The lines, as the screen gets them.
fn distribution(os_release: Option<&str>) -> String {
    distribution_out(os_release).text
}

fn kernel(release: &[u8]) -> String {
    kernel_out(release).text
}

fn uptime(uptime: Option<Duration>, form: Procps, paint: &Paint) -> String {
    uptime_out(uptime, form, paint).text
}

fn load_averages(load: Option<&LoadAverage>, paint: &Paint) -> String {
    load_averages_out(load, paint).text
}

fn processes(count: Option<usize>, paint: &Paint) -> String {
    processes_out(count, paint).text
}

fn cpu(info: Option<&[u8]>, paint: &Paint) -> String {
    cpu_out(info, paint).text
}

fn memory(info: Option<&Meminfo>, paint: &Paint) -> String {
    memory_out(info, paint).text
}

use procfs::FromRead;

/// A procfs type read from a fixture under `tests/fixtures`.
fn fixture<T: FromRead>(name: &str) -> T {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(name);
    T::from_file(&path).unwrap_or_else(|err| panic!("{name}: {err}"))
}

/// A fixture under `tests/fixtures`, as bytes.
fn text(name: &str) -> Vec<u8> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(name);
    std::fs::read(&path).unwrap_or_else(|err| panic!("{name}: {err}"))
}

fn painted() -> (Paint, sb_cli_core::theme::Theme) {
    let theme = sb_cli_core::theme::Theme::resolve(
        &sb_cli_core::theme::Palette::default(),
        sb_cli_core::theme::Profile::TrueColor,
    );
    (Paint::new(&theme, true), theme)
}

fn secs(text: &str) -> Duration {
    Uptime::from_read(format!("{text} 0.00\n").as_bytes())
        .unwrap()
        .uptime_duration()
}

/// Each uptime with procps 3.3.17's and 4.0.4's `uptime -p` text, as
/// their own code prints it: copied from proc/whattime.c and
/// library/uptime.c into a C program fed these values.
const UPTIME_FORMS: [(&str, &str, &str); 27] = [
    ("0.50", "up 0 minutes", "up 0 minutes"),
    ("59.99", "up 0 minutes", "up 0 minutes"),
    ("60.00", "up 1 minute", "up "),
    ("60.50", "up 1 minute", "up 1 minute"),
    ("61.00", "up 1 minute", "up 1 minute"),
    ("119.99", "up 1 minute", "up 1 minute"),
    ("120.00", "up 2 minutes", "up 2 minutes"),
    ("3599.99", "up 59 minutes", "up 59 minutes"),
    ("3600.00", "up 1 hour", "up 60 minutes"),
    ("3600.50", "up 1 hour", "up 1 hour, 0 minutes"),
    ("3661.00", "up 1 hour, 1 minute", "up 1 hour, 1 minute"),
    ("7200.00", "up 2 hours", "up 2 hours, 0 minutes"),
    ("7230.00", "up 2 hours", "up 2 hours, 0 minutes"),
    ("86400.00", "up 1 day", "up 24 hours, 0 minutes"),
    ("86400.50", "up 1 day", "up 1 day, 0 minutes"),
    (
        "90061.00",
        "up 1 day, 1 hour, 1 minute",
        "up 1 day, 1 hour, 1 minute",
    ),
    ("604800.00", "up 1 week", "up 7 days, 0 minutes"),
    ("604800.50", "up 1 week", "up 1 week, 0 minutes"),
    (
        "1483506.00",
        "up 2 weeks, 3 days, 4 hours, 5 minutes",
        "up 2 weeks, 3 days, 4 hours, 5 minutes",
    ),
    ("31449700.00", "up 1 minute", "up 52 weeks, 1 minute"),
    (
        "31536000.00",
        "up 1 year, 1 day",
        "up 52 weeks, 24 hours, 0 minutes",
    ),
    ("31536000.50", "up 1 year, 1 day", "up 1 year, 0 minutes"),
    (
        "34560000.00",
        "up 1 year, 5 weeks, 1 day",
        "up 1 year, 5 weeks, 0 minutes",
    ),
    (
        "315360000.00",
        "up 1 decade, 1 week, 3 days",
        "up 10 years, 0 minutes",
    ),
    (
        "315360061.25",
        "up 1 decade, 1 week, 3 days, 1 minute",
        "up 1 decade, 1 minute",
    ),
    (
        "352000000.00",
        "up 1 decade, 1 year, 10 weeks, 1 hour, 46 minutes",
        "up 1 decade, 1 year, 8 weeks, 3 days, 1 hour, 46 minutes",
    ),
    (
        "1234567.89",
        "up 2 weeks, 6 hours, 56 minutes",
        "up 2 weeks, 6 hours, 56 minutes",
    ),
];

#[test]
fn uptime_takes_procps_form_on_each_release() {
    for (uptime, v3, v4) in UPTIME_FORMS {
        assert_eq!(
            uptime_pretty(secs(uptime), Procps::V3),
            v3,
            "3.3.17 {uptime}"
        );
        assert_eq!(
            uptime_pretty(secs(uptime), Procps::V4),
            v4,
            "4.0.4 {uptime}"
        );
    }
}

#[test]
fn the_form_follows_the_release() {
    assert_eq!(Procps::for_release(Some("22.04")), Procps::V3);
    assert_eq!(Procps::for_release(Some("20.04")), Procps::V3);
    assert_eq!(Procps::for_release(Some("24.04")), Procps::V4);
    assert_eq!(Procps::for_release(Some("26.04")), Procps::V4);
    assert_eq!(Procps::for_release(Some("23.10")), Procps::V4);
    assert_eq!(Procps::for_release(Some("garbage")), Procps::V4);
    assert_eq!(Procps::for_release(None), Procps::V4);
}

/// sb-go drops `up ` and paints the rest (a bare `up` stays).
#[test]
fn uptime_is_procps_text_without_up_in_the_value_colour() {
    let plain = Paint::plain();
    assert_eq!(
        uptime(Some(secs("1483506.00")), Procps::V3, &plain),
        "2 weeks, 3 days, 4 hours, 5 minutes"
    );
    assert_eq!(uptime(Some(secs("60.00")), Procps::V4, &plain), "up");
    assert_eq!(uptime(None, Procps::V4, &plain), "Not available");
    let (paint, _) = painted();
    assert_eq!(
        uptime(Some(secs("120.00")), Procps::V4, &paint),
        paint.value("2 minutes")
    );
    assert_eq!(uptime(None, Procps::V4, &paint), "Not available");
}

#[test]
fn load_averages_are_sb_gos_line_with_two_decimals() {
    let load = LoadAverage::from_read(&b"0.07 1.50 12.34 2/1234 5678\n"[..]).unwrap();
    assert_eq!(
        load_averages(Some(&load), &Paint::plain()),
        "1 min: 0.07 | 5 min: 1.50 | 15 min: 12.34"
    );
    let (paint, _) = painted();
    assert_eq!(
        load_averages(Some(&load), &paint),
        format!(
            "1 min: {} | 5 min: {} | 15 min: {}",
            paint.value("0.07"),
            paint.value("1.50"),
            paint.value("12.34")
        )
    );
    assert_eq!(load_averages(None, &paint), "Not available");
}

#[test]
fn processes_count_procs_numeric_entries() {
    let dir = tempfile::tempdir().unwrap();
    for name in ["1", "42", "31337", "self", "sys", "12abc"] {
        std::fs::create_dir(dir.path().join(name)).unwrap();
    }
    std::fs::write(dir.path().join("loadavg"), "").unwrap();
    assert_eq!(count_processes(dir.path()), Some(3));
    assert_eq!(count_processes(&dir.path().join("missing")), None);
    assert_eq!(count_processes(&dir.path().join("loadavg")), None);
    // procfs's iterator's count, which this replaces: every name an
    // `i32` reads (a sign too), a file as well as a directory.
    for name in ["+5", "-1", "2147483648", "0", "007"] {
        std::fs::create_dir(dir.path().join(name)).unwrap();
    }
    std::fs::write(dir.path().join("77"), "").unwrap();
    let procfs = procfs::process::all_processes_with_root(dir.path())
        .unwrap()
        .count();
    assert_eq!(procfs, 8);
    assert_eq!(count_processes(dir.path()), Some(procfs));
    assert_eq!(processes(Some(3), &Paint::plain()), "3 running processes");
    let (paint, _) = painted();
    assert_eq!(
        processes(Some(3), &paint),
        format!("{} running processes", paint.value("3"))
    );
    assert_eq!(processes(None, &paint), "Not available");
}

/// The expected values are sb-go's: its `GetCpuInfo` and
/// `GetMemoryInfo`, copied into a Go program reading these fixtures,
/// styles removed.
#[test]
fn cpu_matches_sb_go_on_the_fixtures() {
    let plain = Paint::plain();
    let shown = |name| cpu(Some(&text(name)), &plain);
    assert_eq!(
        shown("cpuinfo-smt"),
        "AMD Ryzen 5 3600 (6 cores, 12 threads)"
    );
    assert_eq!(
        shown("cpuinfo-two-sockets"),
        "Intel(R) Xeon(R) CPU E5-2680 v4 @ 2.40GHz (4 cores, 8 threads)\n\
         Intel(R) Xeon(R) CPU E5-2680 v4 @ 2.40GHz (4 cores, 8 threads)"
    );
    assert_eq!(
        shown("cpuinfo-vm"),
        "QEMU Virtual CPU version 2.5+ (4 cores)"
    );
    assert_eq!(
        shown("cpuinfo-core-ids"),
        "Synthetic CPU (2 cores, 4 threads)"
    );
    assert_eq!(shown("cpuinfo-no-model"), "Not available");
    assert_eq!(cpu(None, &plain), "Not available");
}

#[test]
fn cpu_counts_are_in_the_value_colour() {
    let (paint, _) = painted();
    assert_eq!(
        cpu(Some(&text("cpuinfo-smt")), &paint),
        format!(
            "AMD Ryzen 5 3600 ({} cores, {} threads)",
            paint.value("6"),
            paint.value("12")
        )
    );
    assert_eq!(
        cpu(Some(&text("cpuinfo-vm")), &paint),
        format!("QEMU Virtual CPU version 2.5+ ({} cores)", paint.value("4"))
    );
}

/// One socket without SMT, a two-socket box without it, a `cpu cores`
/// that isn't a positive number, and a model to make safe.
#[test]
fn cpu_topology_edges() {
    let plain = Paint::plain();
    let block = |n: usize, socket: &str, extra: &str| {
        format!(
            "processor\t: {n}\nmodel name\t: Chip \x1b[2J4-Core X\nphysical id\t: {socket}\n{extra}\n\n"
        )
    };
    let read = String::into_bytes;
    let two = read(format!(
        "{}{}",
        block(0, "0", "cpu cores\t: 2"),
        block(1, "0", "cpu cores\t: 2")
    ));
    assert_eq!(cpu(Some(&two), &plain), "Chip 4-Core X (2 cores)");
    let sockets = read(format!(
        "{}{}",
        block(0, "0", "cpu cores\t: 1"),
        block(1, "1", "cpu cores\t: 1")
    ));
    assert_eq!(
        cpu(Some(&sockets), &plain),
        "Chip 4-Core X (1 cores)\nChip 4-Core X (1 cores)"
    );
    let odd = read(format!(
        "{}{}",
        block(0, "0", "cpu cores\t: -2"),
        block(1, "0", "cpu cores\t: x")
    ));
    assert_eq!(cpu(Some(&odd), &plain), "Chip 4-Core X (2 cores)");
    let zero = read(format!(
        "{}{}",
        block(0, "0", "cpu cores\t: 0"),
        block(1, "0", "cpu cores\t: 0")
    ));
    assert_eq!(cpu(Some(&zero), &plain), "Chip 4-Core X (2 cores)");
    // A positive `cpu cores` wins over the core ids.
    let given = read(format!(
        "{}{}",
        block(0, "0", "cpu cores\t: 4\ncore id\t: 0"),
        block(1, "0", "cpu cores\t: 4\ncore id\t: 0")
    ));
    assert_eq!(cpu(Some(&given), &plain), "Chip 4-Core X (4 cores)");
}

/// The fields the CPU line read through procfs's `CpuInfo` before the
/// scan: its answer for each.
fn reference(info: &procfs::CpuInfo) -> Topology<'_> {
    let field = |cpu: usize, key: &str| info.get_field(cpu, key);
    let cpus = 0..info.num_cores();
    Topology {
        threads: cpus
            .clone()
            .filter(|&cpu| field(cpu, "processor").is_some())
            .count(),
        sockets: cpus
            .clone()
            .filter_map(|cpu| field(cpu, "physical id"))
            .collect(),
        pairs: cpus
            .clone()
            .filter_map(|cpu| Some((field(cpu, "physical id")?, field(cpu, "core id")?)))
            .collect(),
        model: cpus.clone().rev().find_map(|cpu| info.model_name(cpu)),
        cores: cpus
            .rev()
            .find_map(|cpu| field(cpu, "cpu cores")?.parse::<i64>().ok()),
    }
}

/// The scan reads what procfs's `CpuInfo` reads, on the fixtures and
/// on every text of up to four lines of the pieces that matter: a
/// `processor` line with and without its colon, the fields the line
/// reads (repeated, unreadable), other fields, empty and blank lines,
/// CRLF, a line that isn't UTF-8, with and without a last newline.
#[test]
fn the_scan_reads_what_procfs_reads() {
    use procfs::FromRead as _;
    let pieces: [&[u8]; 13] = [
        b"processor\t: 0",
        b"processor",
        b"physical id\t: 0",
        b"physical id : 1",
        b"core id\t: 1",
        b"model name\t: A 4-Core",
        b"model name: B",
        b"cpu cores\t: 2",
        b"cpu cores\t: x",
        b"flags\t: a:b",
        b"",
        b"  ",
        b"core id\t: 2\r\xff",
    ];
    let mut texts: Vec<Vec<u8>> = [
        "cpuinfo-smt",
        "cpuinfo-two-sockets",
        "cpuinfo-vm",
        "cpuinfo-core-ids",
        "cpuinfo-no-model",
    ]
    .map(text)
    .to_vec();
    let mut last: Vec<Vec<Vec<u8>>> = vec![Vec::new()];
    for _ in 0..4 {
        last = last
            .iter()
            .flat_map(|lines| {
                pieces.iter().map(move |piece| {
                    let mut lines = lines.clone();
                    lines.push(piece.to_vec());
                    lines
                })
            })
            .collect();
        for lines in &last {
            let joined = lines.join(&b"\n"[..]);
            texts.push([&joined[..], b"\n"].concat());
            texts.push(lines.join(&b"\r\n"[..]));
            texts.push(joined);
        }
    }
    texts.push(b"\r".to_vec());
    texts.push(Vec::new());
    for text in &texts {
        let procfs = procfs::CpuInfo::from_read(&text[..]).expect("procfs reads it");
        assert_eq!(
            Topology::scan(text),
            reference(&procfs),
            "{:?}",
            String::from_utf8_lossy(text)
        );
    }
}

#[test]
fn the_model_loses_sb_gos_core_tail_only() {
    assert_eq!(
        model_name("AMD Ryzen 9 5950X 16-Core Processor"),
        "AMD Ryzen 9 5950X"
    );
    assert_eq!(
        model_name("AMD EPYC 7302P 16-Core  Processor"),
        "AMD EPYC 7302P"
    );
    assert_eq!(
        model_name("Intel(R) Core(TM) i7-8700 CPU @ 3.20GHz"),
        "Intel(R) Core(TM) i7-8700 CPU @ 3.20GHz"
    );
    // Go's \s and \d are ASCII: a full-width digit is no match.
    assert_eq!(model_name("Chip \u{FF16}-Core"), "Chip \u{FF16}-Core");
    assert_eq!(model_name("Chip\t12-Core"), "Chip");
    // Nor is a vertical tab Go's `\s`; it is then dropped as a control.
    assert_eq!(model_name("Chip\x0b12-Core"), "Chip12-Core");
    assert_eq!(model_name("X-Core 8-Core"), "X-Core");
}

/// The match by hand is regex's of sb-go's pattern on every short
/// text of the characters that matter, and on longer ones.
#[test]
fn the_core_tail_is_the_patterns_match() {
    let pattern = regex::Regex::new(r"[\t\n\f\r ]+[0-9]+-Core.*").expect("compiles");
    let alphabet = [" ", "\t", "\x0b", "1", "-Core", "C", "\u{FF16}", "\n"];
    // Every text of up to five parts.
    let mut texts = vec![String::new()];
    let mut last = texts.clone();
    for _ in 0..5 {
        last = last
            .iter()
            .flat_map(|text| alphabet.iter().map(move |part| format!("{text}{part}")))
            .collect();
        texts.extend(last.iter().cloned());
    }
    texts.extend(
        [
            "AMD Ryzen 9 5950X 16-Core Processor",
            "AMD EPYC 7302P 16-Core  Processor",
            "Chip 12 13-Core",
            "Chip  \t 8-Core x 4-Core",
        ]
        .map(String::from),
    );
    for text in &texts {
        assert_eq!(
            core_tail(text),
            pattern.find(text).map(|found| found.start()),
            "{text:?}"
        );
    }
}

#[test]
fn memory_matches_sb_go_on_the_fixtures() {
    let plain = Paint::plain();
    assert_eq!(
        memory(Some(&fixture::<Meminfo>("meminfo")), &plain),
        "5.5G used, 1.2G free, 6.5G cached, 10.0G available, 15.5G total"
    );
    assert_eq!(
        memory(Some(&fixture::<Meminfo>("meminfo-no-available")), &plain),
        "7.9G used, 1.2G free, 6.5G cached, 7.7G available, 15.5G total"
    );
    assert_eq!(memory(None, &plain), "Not available");
}

#[test]
fn memory_values_are_in_the_value_colour() {
    let (paint, _) = painted();
    let shown = memory(Some(&fixture::<Meminfo>("meminfo")), &paint);
    assert_eq!(
        shown,
        format!(
            "{} used, {} free, {} cached, {} available, {} total",
            paint.value("5.5G"),
            paint.value("1.2G"),
            paint.value("6.5G"),
            paint.value("10.0G"),
            paint.value("15.5G")
        )
    );
}

/// Go's `%.1f` of the exact quotient: ties go to the even digit.
#[test]
fn gibibytes_round_as_go_prints_them() {
    const KIB: u64 = 1024;
    assert_eq!(gibibytes(0), "0.0G");
    assert_eq!(gibibytes(262_144 * KIB), "0.2G"); // 0.25
    assert_eq!(gibibytes(786_432 * KIB), "0.8G"); // 0.75
    assert_eq!(gibibytes(262_145 * KIB), "0.3G"); // just over 0.25
    assert_eq!(gibibytes(1_572_864 * KIB), "1.5G");
    assert_eq!(gibibytes(1_625_292 * KIB), "1.5G"); // 1.5499992
    assert_eq!(gibibytes(1_625_293 * KIB), "1.6G"); // 1.5500002
    assert_eq!(gibibytes(16_303_296 * KIB), "15.5G");
    assert_eq!(gibibytes(1_048_576 * 1_048_576 * KIB), "1048576.0G");
}

/// A `MemAvailable` above `MemTotal` (never seen) can't wrap round.
#[test]
fn used_memory_never_wraps() {
    let text = std::fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/meminfo"),
    )
    .unwrap()
    .replace("MemAvailable:   10485760", "MemAvailable:   99999999");
    let info = Meminfo::from_read(text.as_bytes()).unwrap();
    assert!(memory(Some(&info), &Paint::plain()).starts_with("0.0G used"));
}

/// A smoke test: the host's own /proc parses and each section shows
/// (read-only); the values are the fixtures' tests.
#[test]
fn the_host_sections_read_its_proc() {
    let plain = Paint::plain();
    assert_eq!(
        load_averages_here(&plain).text.split(" | ").count(),
        3,
        "{}",
        load_averages_here(&plain).text
    );
    assert!(processes_here(&plain).text.ends_with(" running processes"));
    let memory = memory_here(&plain).text;
    assert!(
        memory.contains("G used, ") && memory.ends_with("G total"),
        "{memory}"
    );
    assert_eq!(
        Topology::scan(&std::fs::read("/proc/cpuinfo").unwrap()),
        reference(&procfs::CpuInfo::current().unwrap())
    );
    assert_eq!(
        cpu_here(&plain).text,
        cpu(Some(&std::fs::read("/proc/cpuinfo").unwrap()), &plain)
    );
    // procps' parts, each `N unit`, or the bare `up` of 4.0.4's
    // exact minute.
    let uptime = uptime_here(&plain).text;
    let units = [
        "decade", "decades", "year", "years", "week", "weeks", "day", "days", "hour", "hours",
        "minute", "minutes",
    ];
    assert!(
        uptime == "up"
            || uptime.split(", ").all(|part| part
                .split_once(' ')
                .is_some_and(|(n, unit)| n.parse::<u64>().is_ok() && units.contains(&unit))),
        "{uptime}"
    );
}

const NOBLE: &str = "PRETTY_NAME=\"Ubuntu 24.04.1 LTS\"\n\
NAME=\"Ubuntu\"\n\
VERSION_ID=\"24.04\"\n\
VERSION=\"24.04.1 LTS (Noble Numbat)\"\n\
VERSION_CODENAME=noble\n\
ID=ubuntu\n\
ID_LIKE=debian\n\
UBUNTU_CODENAME=noble\n";

#[test]
fn distribution_is_the_pretty_name_and_codename() {
    assert_eq!(distribution(Some(NOBLE)), "Ubuntu 24.04.1 LTS (noble)");
}

#[test]
fn without_a_codename_the_name_stands_alone() {
    assert_eq!(
        distribution(Some("PRETTY_NAME='Debian GNU/Linux'\nVERSION_CODENAME=\n")),
        "Debian GNU/Linux"
    );
}

#[test]
fn without_a_name_or_a_file_it_is_not_available() {
    assert_eq!(distribution(None), "Not available");
    assert_eq!(
        distribution(Some("VERSION_CODENAME=noble\n")),
        "Not available"
    );
    assert_eq!(
        distribution(Some("PRETTY_NAME=\"\"\nVERSION_CODENAME=noble\n")),
        "Not available"
    );
}

#[test]
fn comments_and_odd_lines_are_skipped_and_the_last_assignment_wins() {
    let text = "# PRETTY_NAME=commented\n\
                garbage line\n\
                \n\
                PRETTY_NAME=first\n\
                  PRETTY_NAME=\"Second One\"  \n\
                VERSION_CODENAME=jammy\n";
    assert_eq!(distribution(Some(text)), "Second One (jammy)");
}

#[test]
fn double_quotes_take_freedesktops_escapes() {
    assert_eq!(
        unquote(r#""a \"b\" \$c \\d \`e\` \n""#),
        r#"a "b" $c \d `e` \n"#
    );
    assert_eq!(unquote(r#""trailing\""#), r"trailing\");
    assert_eq!(unquote(r"'single \$ kept'"), r"single \$ kept");
    assert_eq!(unquote("bare"), "bare");
    assert_eq!(unquote("\"unbalanced"), "\"unbalanced");
    assert_eq!(unquote("'unbalanced"), "'unbalanced");
}

/// The file's text is drawn safely: escapes go, one line only.
#[test]
fn os_release_text_is_made_safe_to_draw() {
    let text = "PRETTY_NAME=\"Evil\x1b]0;title\x07 OS\"\nVERSION_CODENAME=\"x\x1b[2Jy\"\n";
    assert_eq!(distribution(Some(text)), "Evil OS (xy)");
}

/// A value that is only escapes or spaces counts as absent.
#[test]
fn a_name_or_codename_with_nothing_drawable_is_absent() {
    assert_eq!(
        distribution(Some("PRETTY_NAME=\"\x1b[2J \"\nVERSION_CODENAME=noble\n")),
        "Not available"
    );
    assert_eq!(
        distribution(Some("PRETTY_NAME=Ubuntu\nVERSION_CODENAME=\" \x1b[0m\"\n")),
        "Ubuntu"
    );
}

#[test]
fn kernel_is_the_release_made_safe() {
    assert_eq!(kernel(b"6.8.0-1-generic"), "6.8.0-1-generic");
    assert_eq!(kernel(b"6.8\x1b[31m.0"), "6.8.0");
    assert_eq!(kernel(b""), "Not available");
}

/// The host's own kernel is uname -r's (read-only, no child).
#[test]
fn kernel_here_is_unames_release() {
    let release = rustix::system::uname();
    assert_eq!(
        kernel_here().text,
        String::from_utf8_lossy(release.release().to_bytes())
    );
}

/// The host's Distribution is its own os-release's (read-only).
#[test]
fn distribution_here_reads_the_hosts_os_release() {
    let text = ["/etc/os-release", "/usr/lib/os-release"]
        .iter()
        .find_map(|place| std::fs::read_to_string(place).ok());
    assert_eq!(distribution_here().text, distribution(text.as_deref()));
}

#[test]
fn the_first_os_release_that_exists_is_read() {
    let dir = tempfile::tempdir().unwrap();
    let etc = dir.path().join("etc-os-release");
    let lib = dir.path().join("lib-os-release");
    std::fs::write(&lib, "PRETTY_NAME=lib\n").unwrap();
    assert_eq!(
        read_os_release(&[&etc, &lib]).as_deref(),
        Some("PRETTY_NAME=lib\n")
    );
    std::fs::write(&etc, "PRETTY_NAME=etc\n").unwrap();
    assert_eq!(
        read_os_release(&[&etc, &lib]).as_deref(),
        Some("PRETTY_NAME=etc\n")
    );
}

#[test]
fn a_missing_or_unreadable_os_release_is_none() {
    let dir = tempfile::tempdir().unwrap();
    let missing = dir.path().join("missing");
    assert_eq!(read_os_release(&[&missing]), None);
    // A directory at the path can't be read: the search ends there.
    let lib = dir.path().join("lib");
    std::fs::write(&lib, "PRETTY_NAME=lib\n").unwrap();
    assert_eq!(read_os_release(&[dir.path(), &lib]), None);
}

/// The system sections' `--json` values (motd spec, `--json`): typed,
/// from the same numbers as the lines; `Not available` is an error.
#[test]
fn the_values_are_the_lines_numbers() {
    use crate::Json;
    use serde_json::json;
    let plain = Paint::plain();
    let value = |out: Out| match out.json {
        Json::Value(value) => value,
        other => panic!("not a value: {other:?}"),
    };
    assert_eq!(
        value(memory_out(Some(&fixture::<Meminfo>("meminfo")), &plain)),
        json!({
            "used_bytes": 5_957_156_864_u64,
            "free_bytes": 1_264_197_632_u64,
            "cached_bytes": 6_979_321_856_u64,
            "available_bytes": 10_737_418_240_u64,
            "total_bytes": 16_694_575_104_u64,
        })
    );
    assert_eq!(
        value(cpu_out(Some(&text("cpuinfo-two-sockets")), &plain)),
        json!({"model": "Intel(R) Xeon(R) CPU E5-2680 v4 @ 2.40GHz", "sockets": 2, "cores": 4, "threads": 8})
    );
    // Printed with the keys in the spec's order, not sorted (decision
    // 28, amended 2026-11-30).
    assert_eq!(
        value(memory_out(Some(&fixture::<Meminfo>("meminfo")), &plain)).to_string(),
        concat!(
            r#"{"used_bytes":5957156864,"free_bytes":1264197632,"cached_bytes":6979321856,"#,
            r#""available_bytes":10737418240,"total_bytes":16694575104}"#
        )
    );
    assert_eq!(
        value(cpu_out(Some(&text("cpuinfo-two-sockets")), &plain)).to_string(),
        r#"{"model":"Intel(R) Xeon(R) CPU E5-2680 v4 @ 2.40GHz","sockets":2,"cores":4,"threads":8}"#
    );
    let load = LoadAverage::from_read(&b"0.07 1.50 12.34 2/1234 5678\n"[..]).unwrap();
    // The line's numbers, not an `f32` widened (`0.07000000029802322`).
    assert_eq!(
        value(load_averages_out(Some(&load), &plain)).to_string(),
        r#"{"one":0.07,"five":1.5,"fifteen":12.34}"#
    );
    let busy = LoadAverage::from_read(
        &b"57.65 0.01 100.99 2/1234 5678
"[..],
    )
    .unwrap();
    assert_eq!(
        value(load_averages_out(Some(&busy), &plain)).to_string(),
        r#"{"one":57.65,"five":0.01,"fifteen":100.99}"#
    );
    assert_eq!(
        value(processes_out(Some(412), &plain)),
        json!({"count": 412})
    );
    assert_eq!(
        value(uptime_out(
            Some(Duration::from_secs(90_061)),
            Procps::V4,
            &plain
        )),
        json!({"seconds": 90_061, "text": uptime(Some(Duration::from_secs(90_061)), Procps::V4, &plain)})
    );
    assert_eq!(
        value(kernel_out(b"6.8.0-100-generic")),
        json!({"release": "6.8.0-100-generic"})
    );
    assert_eq!(
        value(distribution_out(Some(NOBLE))),
        json!({"name": "Ubuntu 24.04.1 LTS", "codename": "noble"})
    );
    assert_eq!(
        value(distribution_out(Some("PRETTY_NAME=Debian\n"))),
        json!({"name": "Debian", "codename": null})
    );
    for out in [
        memory_out(None, &plain),
        cpu_out(None, &plain),
        kernel_out(b""),
        distribution_out(None),
    ] {
        assert_eq!(out.json, Json::Error("Not available".to_owned()));
    }
}
