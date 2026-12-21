use super::*;

/// Free-space readers: closures as `fn` pointers, which is what
/// [`Bench`] holds.
const PLENTY: fn(&Path) -> Result<u64, DiskError> = |_| Ok(disk::MIN_FREE);
const SHORT: fn(&Path) -> Result<u64, DiskError> = |_| Ok(disk::MIN_FREE - 1);

fn unreadable(path: &Path) -> Result<u64, DiskError> {
    Err(DiskError::Unreadable {
        path: path.to_path_buf(),
        cause: io::Error::other("no"),
    })
}

/// A bench on `dir` with tiny runs and `free_space`, sources of this
/// host but a missing systemd-detect-virt: its tests check the
/// layout, which every host's figures fill; the figures' readers have
/// their fixtures' tests.
fn small(dir: &Path, free_space: fn(&Path) -> Result<u64, DiskError>) -> Bench {
    Bench {
        endpoints: None,
        speedtest: Err("not in this test".to_owned()),
        dir: dir.to_path_buf(),
        size: Size {
            blocks: 2,
            block: 4096,
        },
        free_space,
        sources: system::Sources {
            detect_virt: dir.join("no-detect-virt"),
            zpool: dir.join("no-zpool"),
            ..system::Sources::default()
        },
        screen: None,
    }
}

async fn output(bench: &Bench, shutdown: &Shutdown) -> (anyhow::Result<()>, String) {
    let mut out = Out::new(Vec::new(), Theme::plain(), false, width_now);
    let result = run(bench, shutdown, None, &mut out).await;
    (result, String::from_utf8(out.into_inner()).expect("utf-8"))
}

std::thread_local! {
    /// The terminal's width as this test thread sets it, which
    /// [`width_now`] reads.
    static WIDTH: std::cell::Cell<usize> = const { std::cell::Cell::new(PIPED_WIDTH) };
}

fn width_now() -> usize {
    WIDTH.get()
}

/// Each section reads the terminal's width as it is written, as `sb
/// list` reads its width after its steps: before the layout is
/// fixed (`Out::lay_out`, which `run` calls before the first section)
/// its rules are that width; after, the width caps them.
#[test]
fn each_section_takes_the_width_it_is_written_at() {
    WIDTH.set(40);
    let mut out = Out::new(Vec::new(), Theme::plain(), false, width_now);
    let disk = disk::Outcome::Runs(vec![Some(800.0)]);
    out.section(&heading("Disk write"), &disk::table(&disk), Fit::Rules)
        .expect("first");
    WIDTH.set(90);
    out.section(&heading("Disk write"), &disk::table(&disk), Fit::Rules)
        .expect("second");
    WIDTH.set(120);
    out.footer("1 sec", "now").expect("footer");
    let text = String::from_utf8(out.into_inner()).expect("utf-8");
    let rules: Vec<usize> = text
        .lines()
        .filter(|line| !line.is_empty() && line.chars().all(|c| c == '-'))
        .map(str::len)
        .collect();
    assert_eq!(rules, [40, 90, 120], "{text}");
    // Laid out, a terminal narrowed during the run caps the rules.
    let mut out = Out::new(Vec::new(), Theme::plain(), false, width_now);
    let table = disk::table(&disk);
    out.lay_out(&[&table]);
    WIDTH.set(120);
    out.section(&heading("Disk write"), &table, Fit::Rules)
        .expect("wide");
    WIDTH.set(20);
    out.footer("1 sec", "now").expect("narrow");
    WIDTH.set(PIPED_WIDTH);
    let text = String::from_utf8(out.into_inner()).expect("utf-8");
    assert_eq!(rules_and_lines(&text).0, [37, 20], "{text}");
}

/// The rules end two columns past the report's widest line, one
/// length for every section and the footer, plain as in colour,
/// never past the terminal (the maintainer, 2026-11-22).
#[test]
fn the_rules_end_two_columns_past_the_widest_line() {
    for width in [120, 80] {
        let text = example(true, Theme::plain(), false, width);
        let (rules, lines) = rules_and_lines(&text);
        let widest = lines.iter().map(|line| line_width(line)).max();
        let expected = (widest.expect("lines") + 2).min(width);
        assert_eq!(rules, [expected; 4], "{width}\n{text}");
    }
    // A terminal narrower than the report: the rules end with it.
    let text = example(true, Theme::plain(), false, 50);
    assert_eq!(rules_and_lines(&text).0, [50; 4], "{text}");
}

/// The sections print as they end, so the rules' length is fixed at
/// the first, from what is known then: why a Speedtest's download
/// failed, found later, wraps under the rules.
#[test]
fn a_reason_found_after_the_first_section_wraps_under_the_rules() {
    for width in [120, 80] {
        let text = example(false, Theme::plain(), false, width);
        let (rules, lines) = rules_and_lines(&text);
        // The Speedtest's node table, foreseen, is the widest: 60.
        assert_eq!(rules, [62; 4], "{text}");
        assert!(lines.iter().all(|line| line_width(line) <= 60), "{text}");
    }
}

/// `run`'s own layout: a Speedtest that can't run, known at the start,
/// has its reason as the widest line, and the rules end two columns
/// past it.
#[tokio::test]
async fn a_run_ends_its_rules_past_its_widest_line() {
    let _spawns = super::SPAWNS.lock().await;
    let dir = tempfile::tempdir().expect("dir");
    let why = "w".repeat(140);
    let bench = Bench {
        speedtest: Err(why.clone()),
        ..small(dir.path(), SHORT)
    };
    WIDTH.set(180);
    let (result, text) = output(&bench, &Shutdown::new()).await;
    WIDTH.set(PIPED_WIDTH);
    result.expect("run");
    let (rules, lines) = rules_and_lines(&text);
    let widest = lines
        .iter()
        .map(|line| line_width(line))
        .max()
        .expect("lines");
    assert!(lines.iter().any(|line| line.contains(&why)), "{text}");
    assert_eq!(rules, [widest + 2; 4], "{text}");
}

/// `text`'s rules' lengths, and its other lines.
fn rules_and_lines(text: &str) -> (Vec<usize>, Vec<&str>) {
    let (rules, lines): (Vec<&str>, Vec<&str>) = text
        .lines()
        .partition(|line| !line.is_empty() && line.chars().all(|c| c == '-'));
    (rules.iter().map(|rule| line_width(rule)).collect(), lines)
}

/// `text`'s words, one space between: a reason as written, wherever
/// it wraps (within the rules, `Fit::Rules`).
fn words(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// `line`'s width as the rules' length is measured.
fn line_width(line: &str) -> usize {
    console::measure_text_width(line)
}

#[test]
fn the_command_tests_the_given_directory_with_the_real_sizes() {
    let bench = Bench::for_sb("/some/dir", "sb/test");
    assert_eq!(bench.dir, Path::new("/some/dir"));
    assert_eq!(bench.size, Size::default());
    assert_eq!(bench.sources.cpuinfo, system::Sources::default().cpuinfo);
    // This test build has the `testing` feature and no test variable:
    // nothing is asked.
    assert!(bench.endpoints.is_none());
    let why = bench.speedtest.expect_err("no speedtest");
    assert!(why.contains("never reaches the real services"), "{why}");
}

#[tokio::test]
async fn a_run_prints_both_tables_then_the_time() {
    let _spawns = super::SPAWNS.lock().await;
    let dir = tempfile::tempdir().expect("dir");
    let (result, text) = output(&small(dir.path(), PLENTY), &Shutdown::new()).await;
    result.expect("run");
    let at = |needle: &str| {
        text.find(needle)
            .unwrap_or_else(|| panic!("{needle}\n{text}"))
    };
    assert!(at("System") < at("CPU Model"));
    assert!(at("Virtualization") < at("Disk write"));
    assert!(at("1st run") < at("2nd run") && at("2nd run") < at("3rd run"));
    assert!(at("3rd run") < at("\nAverage ") && at("\nAverage ") < at("\nFinished in "));
    assert!(
        text.contains("\nVirtualization       Dedicated\n"),
        "{text}"
    );
    assert_eq!(text.matches(" MB/s\n").count(), 4, "{text}");
    let last = text.lines().last().expect("a line");
    assert!(last.starts_with("Timestamp            20"), "{text}");
    // Its shape: the exact text is `finished_in`'s test (a busy disk
    // can make the run take seconds).
    let finished = text
        .lines()
        .find_map(|line| line.strip_prefix("Finished in          "))
        .expect("finished line");
    assert!(finished.ends_with(" sec"), "{text}");
    assert!(finished.starts_with(|c: char| c.is_ascii_digit()), "{text}");
    assert!(std::fs::read_dir(dir.path()).expect("dir").next().is_none());
}

#[tokio::test]
async fn under_two_gib_free_skips_the_disk_test() {
    let _spawns = super::SPAWNS.lock().await;
    let dir = tempfile::tempdir().expect("dir");
    let (result, text) = output(&small(dir.path(), SHORT), &Shutdown::new()).await;
    result.expect("run");
    assert!(words(&text).contains(disk::NO_SPACE), "{text}");
    assert!(!text.contains("1st run"), "{text}");
    assert!(text.contains("\nFinished in "), "{text}");
}

#[tokio::test]
async fn unknown_free_space_skips_the_disk_test() {
    let _spawns = super::SPAWNS.lock().await;
    let dir = tempfile::tempdir().expect("dir");
    let (result, text) = output(&small(dir.path(), unreadable), &Shutdown::new()).await;
    result.expect("run");
    assert!(words(&text).contains(disk::NO_FREE_SPACE), "{text}");
}

#[tokio::test]
async fn a_directory_that_cannot_be_written_skips_the_disk_test() {
    let _spawns = super::SPAWNS.lock().await;
    let dir = tempfile::tempdir().expect("dir");
    let file = dir.path().join("file");
    std::fs::write(&file, "").expect("file");
    let (result, text) = output(&small(&file, PLENTY), &Shutdown::new()).await;
    result.expect("run");
    assert!(words(&text).contains(disk::NO_WRITE), "{text}");
    assert!(!text.contains("1st run"), "{text}");
}

/// The run [`interrupting`] interrupts.
static INTERRUPTED: std::sync::OnceLock<Shutdown> = std::sync::OnceLock::new();

/// Plenty of space, read as Ctrl-C arrives: the disk test's first
/// block then finds its step cancelled.
fn interrupting(path: &Path) -> Result<u64, DiskError> {
    INTERRUPTED.get().expect("set").signalled(2);
    PLENTY(path)
}

#[tokio::test]
async fn an_interrupt_stops_the_disk_test_and_removes_its_file() {
    let _spawns = super::SPAWNS.lock().await;
    let dir = tempfile::tempdir().expect("dir");
    let shutdown = INTERRUPTED.get_or_init(Shutdown::new);
    let (result, text) = output(&small(dir.path(), interrupting), shutdown).await;
    assert!(result.is_err(), "{text}");
    assert!(text.contains("CPU Model"), "{text}");
    assert!(!text.contains("Disk write"), "{text}");
    assert!(!text.contains("Finished in"), "{text}");
    assert!(!text.contains("Speedtest"), "{text}");
    assert!(std::fs::read_dir(dir.path()).expect("dir").next().is_none());
}

#[tokio::test]
async fn an_interrupt_before_the_start_prints_nothing() {
    let _spawns = super::SPAWNS.lock().await;
    let dir = tempfile::tempdir().expect("dir");
    let shutdown = Shutdown::new();
    shutdown.signalled(2);
    let (result, text) = output(&small(dir.path(), PLENTY), &shutdown).await;
    assert!(result.is_err(), "{text}");
    assert!(text.is_empty(), "{text}");
}

/// A gzipped tar holding `program` as `speedtest`, its pin on `fake`.
fn served(fake: &sb_release::testing::Fake, dir: &Path, program: &[u8]) -> Pin {
    let path = dir.join("speedtest.tgz");
    let file = std::fs::File::create(&path).expect("create");
    let gz = flate2::write::GzEncoder::new(file, flate2::Compression::fast());
    let mut builder = tar::Builder::new(gz);
    let mut header = tar::Header::new_gnu();
    header.set_size(u64::try_from(program.len()).expect("size"));
    header.set_mode(0o755);
    header.set_cksum();
    builder
        .append_data(&mut header, "speedtest", program)
        .expect("append");
    builder.into_inner().expect("tar").finish().expect("gz");
    let bytes = std::fs::read(&path).expect("read");
    fake.script(
        "/app/speedtest.tgz",
        sb_release::testing::Answer::new(200, bytes.clone()),
    );
    Pin {
        url: format!("{}/app/speedtest.tgz", fake.url()),
        size: u64::try_from(bytes.len()).expect("size"),
        sha256: hex::encode(sb_release::sha256_file(&path).expect("digest")),
    }
}

#[tokio::test]
async fn the_speedtest_runs_each_node_with_the_verified_program() {
    let _spawns = super::SPAWNS.lock().await;
    let dir = tempfile::tempdir().expect("dir");
    let fake = sb_release::testing::Fake::start().expect("fake");
    std::fs::create_dir(dir.path().join("tmp")).expect("tmp");
    // The stand-in sb: an ELF for this machine that answers no JSON.
    let pin = served(&fake, dir.path(), &sb_release::testing::stand_in("1.0.0"));
    let bench = Bench {
        speedtest: Ok(Speedtest {
            releases: fake.releases("sb/test").expect("releases"),
            pin,
            arch: Arch::current().expect("arch"),
            parent: dir.path().join("tmp"),
        }),
        ..small(dir.path(), SHORT)
    };
    let (result, text) = output(&bench, &Shutdown::new()).await;
    result.expect("run");
    assert!(at_most_once(&text, SPEEDTEST_HEADINGS), "{text}");
    assert_eq!(
        text.matches("Failed to parse results").count(),
        speedtest::NODES.len(),
        "{text}"
    );
    assert!(
        text.find("Tokyo, JP") > text.find("Speedtest.net"),
        "{text}"
    );
    assert!(
        text.find(SPEEDTEST_HEADINGS) < text.find("\nFinished in "),
        "{text}"
    );
    let seen = fake.seen();
    assert_eq!(seen.len(), 1, "{seen:?}");
    // The private directory went with the section.
    assert_eq!(entries(&dir.path().join("tmp")), Vec::<PathBuf>::new());
}

fn entries(dir: &Path) -> Vec<PathBuf> {
    std::fs::read_dir(dir)
        .expect("read dir")
        .map(|entry| entry.expect("entry").path())
        .collect()
}

/// Ctrl-C, `after` from now.
fn interrupt_after(shutdown: &Shutdown, after: Duration) {
    let shutdown = shutdown.clone();
    tokio::spawn(async move {
        tokio::time::sleep(after).await;
        shutdown.signalled(2);
    });
}

#[tokio::test]
async fn the_speedtest_s_directory_is_private_and_goes_with_it() {
    use std::os::unix::fs::PermissionsExt as _;
    let _spawns = super::SPAWNS.lock().await;
    let dir = tempfile::tempdir().expect("dir");
    let tmp = dir.path().join("tmp");
    std::fs::create_dir(&tmp).expect("tmp");
    let fake = sb_release::testing::Fake::start().expect("fake");
    let pin = served(&fake, dir.path(), &sb_release::testing::stand_in("1.0.0"));
    let releases = fake.releases("sb/test").expect("releases");
    let shutdown = Shutdown::new();
    let mut runner = Runner::start("sb test", &shutdown, None, Options::default());
    let prepared = runner
        .step(Labels::new("Preparing", "Prepared"), async |step| {
            speedtest::prepare(&releases, &pin, Arch::current()?, &tmp, &shutdown, step).await
        })
        .await
        .expect("prepared");
    runner.finish();
    let mode = std::fs::metadata(prepared.home())
        .expect("meta")
        .permissions()
        .mode();
    assert_eq!(mode & 0o777, 0o700);
    assert!(prepared.home().starts_with(&tmp));
    // Only the program is left in it; the archive went once read.
    assert_eq!(
        entries(prepared.home()),
        vec![prepared.program().to_path_buf()]
    );
    drop(prepared);
    assert_eq!(entries(&tmp), Vec::<PathBuf>::new());
}

/// A forced exit (a second signal) skips the private directory's
/// drop: its hook removes the directory and what the CLI put in it.
#[test]
fn the_forced_exit_hook_removes_the_speedtest_s_directory() {
    let parent = tempfile::tempdir().expect("dir");
    let dir = tempfile::tempdir_in(parent.path()).expect("private");
    std::fs::write(dir.path().join("speedtest"), b"program").expect("program");
    let config = dir.path().join(".config/ookla");
    std::fs::create_dir_all(&config).expect("home");
    std::fs::write(config.join("speedtest-cli.json"), b"{}").expect("config");
    let hook = speedtest::remove_on_forced_exit(dir.path().to_path_buf());
    hook();
    assert_eq!(entries(parent.path()), Vec::<PathBuf>::new());
    // Run again, the directory already gone: nothing to do.
    hook();
}

#[tokio::test]
async fn an_interrupted_download_ends_the_run_without_the_section() {
    let _spawns = super::SPAWNS.lock().await;
    let dir = tempfile::tempdir().expect("dir");
    let tmp = dir.path().join("tmp");
    std::fs::create_dir(&tmp).expect("tmp");
    let fake = sb_release::testing::Fake::start().expect("fake");
    let mut pin = served(&fake, dir.path(), &sb_release::testing::stand_in("1.0.0"));
    // A slow answer, so Ctrl-C lands while it downloads.
    let slow = sb_release::testing::Fake::start().expect("fake");
    let bytes = std::fs::read(dir.path().join("speedtest.tgz")).expect("archive");
    slow.script(
        "/app/speedtest.tgz",
        sb_release::testing::Answer::new(200, bytes).trickled(16, Duration::from_secs(1)),
    );
    pin.url = format!("{}/app/speedtest.tgz", slow.url());
    let bench = Bench {
        speedtest: Ok(Speedtest {
            releases: slow.releases("sb/test").expect("releases"),
            pin,
            arch: Arch::current().expect("arch"),
            parent: tmp.clone(),
        }),
        ..small(dir.path(), SHORT)
    };
    let shutdown = Shutdown::new();
    // Ctrl-C once the download has begun: the slow fake has the
    // archive's request (30 s at most, else the test fails saying so).
    let ((result, text), ()) = tokio::join!(output(&bench, &shutdown), async {
        tokio::time::timeout(Duration::from_secs(30), async {
            while !slow
                .seen()
                .iter()
                .any(|seen| seen.target == "/app/speedtest.tgz")
            {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap_or_else(|_| {
            panic!(
                "the download of /app/speedtest.tgz never began: {:?}",
                slow.seen()
            )
        });
        shutdown.signalled(2);
    });
    assert!(result.is_err(), "{text}");
    assert!(text.contains("Disk write"), "{text}");
    assert!(!text.contains("Speedtest"), "{text}");
    assert!(!text.contains("Finished in"), "{text}");
    assert_eq!(entries(&tmp), Vec::<PathBuf>::new());
}

#[tokio::test]
async fn an_interrupted_node_ends_the_run_and_removes_the_directory() {
    let _spawns = super::SPAWNS.lock().await;
    let parent = tempfile::tempdir().expect("dir");
    let dir = tempfile::tempdir_in(parent.path()).expect("private");
    let program = dir.path().join("speedtest");
    sb_cli_core::testing::write_program(&program, "#!/bin/sh\nsleep 30\n");
    let prepared = speedtest::Prepared::of(dir, program);
    let shutdown = Shutdown::new();
    let mut runner = Runner::start("sb test", &shutdown, None, Options::default());
    interrupt_after(&shutdown, Duration::from_millis(300));
    let started = Instant::now();
    let outcome = run_nodes(
        &mut runner,
        &prepared,
        &speedtest::NODES[..2],
        Duration::from_secs(60),
        &Mutex::default(),
    )
    .await;
    runner.finish();
    assert!(outcome.is_err(), "{outcome:?}");
    assert!(started.elapsed() < Duration::from_secs(20));
    drop(prepared);
    assert_eq!(entries(parent.path()), Vec::<PathBuf>::new());
}

/// Speedtest's headings line, there only when the nodes ran.
const SPEEDTEST_HEADINGS: &str = "Upload      Download    Latency";

fn at_most_once(text: &str, needle: &str) -> bool {
    text.matches(needle).count() == 1
}

#[tokio::test]
async fn a_speedtest_that_fails_its_checks_is_one_row() {
    let _spawns = super::SPAWNS.lock().await;
    let dir = tempfile::tempdir().expect("dir");
    let fake = sb_release::testing::Fake::start().expect("fake");
    std::fs::create_dir(dir.path().join("tmp")).expect("tmp");
    let pin = served(&fake, dir.path(), b"#!/bin/sh\necho {}\n");
    let speedtest = |pin: Pin| Speedtest {
        releases: fake.releases("sb/test").expect("releases"),
        pin,
        arch: Arch::current().expect("arch"),
        parent: dir.path().join("tmp"),
    };
    // Not an ELF: refused before it runs.
    let bench = Bench {
        speedtest: Ok(speedtest(pin.clone())),
        ..small(dir.path(), SHORT)
    };
    let (result, text) = output(&bench, &Shutdown::new()).await;
    result.expect("run");
    assert!(
        text.contains("\nSkipped              Speedtest unavailable: "),
        "{text}"
    );
    assert!(!text.contains(SPEEDTEST_HEADINGS), "{text}");
    // Refused after its download: nothing left of it.
    assert_eq!(entries(&dir.path().join("tmp")), Vec::<PathBuf>::new());
    // Another digest: refused as it downloads.
    let other = sb_release::testing::Fake::start().expect("fake");
    other.script(
        "/app/speedtest.tgz",
        sb_release::testing::Answer::new(200, b"other".to_vec()),
    );
    let bench = Bench {
        speedtest: Ok(Speedtest {
            releases: other.releases("sb/test").expect("releases"),
            pin: Pin {
                url: format!("{}/app/speedtest.tgz", other.url()),
                size: 5,
                sha256: "00".repeat(32),
            },
            arch: Arch::current().expect("arch"),
            parent: dir.path().join("tmp"),
        }),
        ..small(dir.path(), SHORT)
    };
    let (result, text) = output(&bench, &Shutdown::new()).await;
    result.expect("run");
    assert!(text.contains("Speedtest unavailable: "), "{text}");
    assert!(text.contains("digest"), "{text}");
    // Nothing to run with: the reason.
    let (result, text) = output(&small(dir.path(), SHORT), &Shutdown::new()).await;
    result.expect("run");
    assert!(
        text.contains("Speedtest unavailable: not in this test"),
        "{text}"
    );
    assert!(text.contains("\nFinished in "), "{text}");
}

#[test]
fn the_total_time_is_seconds_then_minutes() {
    assert_eq!(finished_in(Duration::from_millis(59_900)), "59 sec");
    assert_eq!(finished_in(Duration::from_secs(60)), "60 sec");
    assert_eq!(finished_in(Duration::from_secs(61)), "1 min 1 sec");
    assert_eq!(finished_in(Duration::from_secs(185)), "3 min 5 sec");
}

#[test]
fn free_space_decides_whether_the_test_runs() {
    let dir = Path::new("/");
    assert_eq!(short_of_space(dir, PLENTY), None);
    assert_eq!(short_of_space(dir, SHORT), Some(disk::NO_SPACE));
    assert_eq!(short_of_space(dir, unreadable), Some(disk::NO_FREE_SPACE));
}

/// The design example's System values (invented values,
/// ops decision 43), with the network rows of a run with network or
/// without.
fn example_facts(network: bool) -> system::Facts {
    use network::{Isp, Online};
    use system::{Cpu, Facts, Usage};
    let isp = if network {
        Isp {
            org: Some("AS64500 Example Hosting Ltd".to_owned()),
            city: Some("Lisbon".to_owned()),
            country: Some("PT".to_owned()),
            region: Some("Lisbon".to_owned()),
        }
    } else {
        Isp::default()
    };
    Facts {
        cpu: Cpu {
            model: "Example CPU 16-Core Processor".to_owned(),
            cores: 16,
            mhz: Some("3000.000".to_owned()),
            cache: Some("1024 KB".to_owned()),
            aes: true,
            virt: true,
        },
        disk: Some(Usage {
            total: (40 << 40) / 10,
            used: (15 << 40) / 10,
        }),
        ram: Usage {
            total: (1000 << 30) / 10,
            used: (250 << 30) / 10,
        },
        swap: Usage {
            total: 4 << 30,
            used: (10 << 30) / 10,
        },
        uptime: Some(12 * 86_400 + 3 * 3_600 + 30 * 60),
        load: Some((0.50, 0.40, 0.30)),
        os: Some("Ubuntu 24.04.5 LTS".to_owned()),
        arch: "x86_64".to_owned(),
        kernel: Some("6.8.0-90-generic".to_owned()),
        congestion: Some("bbr".to_owned()),
        virtualization: "Dedicated".to_owned(),
        online: Online {
            v4: network,
            v6: false,
        },
        isp,
        ca_missing: false,
    }
}

/// The example's Speedtest: ten nodes measured, one failed.
fn example_nodes() -> speedtest::Outcome {
    use speedtest::Measured;
    // One entry per node: `zip` would drop a node left without one.
    let speeds: [Option<(&str, &str, &str)>; speedtest::NODES.len()] = [
        Some(("900.00", "950.00", "1.00")),
        Some(("800.00", "850.00", "150.00")),
        Some(("700.00", "750.00", "120.00")),
        None,
        Some(("500.00", "550.00", "20.00")),
        Some(("400.00", "450.00", "10.00")),
        Some(("250.00", "300.00", "160.00")),
        Some(("300.00", "350.00", "200.00")),
        Some(("200.00", "250.00", "250.00")),
        Some(("100.00", "150.00", "220.00")),
        Some(("600.00", "640.00", "270.00")),
    ];
    let nodes = speedtest::NODES.iter().zip(speeds).map(|(&node, speed)| {
        let measured = speed.map_or(Measured::Failed, |(up, down, latency)| Measured::Speeds {
            upload: format!("{up} Mbps"),
            download: format!("{down} Mbps"),
            latency: format!("{latency} ms"),
        });
        (node, measured)
    });
    speedtest::Outcome::Nodes(nodes.collect())
}

/// The example's whole report, through the sections `run` writes,
/// with the network or without (the example's offline run: its own
/// disk rates and Speedtest unavailable).
fn example(network: bool, theme: Theme, colour: bool, width: usize) -> String {
    WIDTH.set(width);
    let mut out = Out::new(Vec::new(), theme, colour, width_now);
    let (finished, timestamp) = if network {
        ("4 min 10 sec", "2026-01-15 10:00:00 UTC")
    } else {
        ("10 sec", "2026-01-15 10:05:00 UTC")
    };
    // As `run` lays it out: the Speedtest set up (the offline run's
    // failed in its download).
    let system = system::table(&example_facts(network));
    let [disk, speedtest, footer] = later_tables(None, timestamp);
    out.lay_out(&[&system, &disk, &speedtest, &footer]);
    out.section(&heading("System"), &system, Fit::Rules)
        .expect("system");
    let rates = if network {
        [800.0, 820.0, 840.0]
    } else {
        [700.00, 710.00, 720.00]
    };
    let disk = disk::Outcome::Runs(rates.map(Some).to_vec());
    out.section(&heading("Disk write"), &disk::table(&disk), Fit::Rules)
        .expect("disk");
    let speedtest = if network {
        example_nodes()
    } else {
        speedtest::Outcome::Unavailable(
            "download release asset \"ookla-speedtest-1.3.0-linux-x86_64.tgz\": error \
             sending request: client error (Connect): dns error: error resolving DNS: \
             failed to lookup address information: Temporary failure in name resolution"
                .to_owned(),
        )
    };
    out.section(
        &speedtest::heading(&speedtest),
        &speedtest::table(&speedtest),
        Fit::speedtest(&speedtest),
    )
    .expect("speedtest");
    out.footer(finished, timestamp).expect("footer");
    String::from_utf8(out.into_inner()).expect("utf-8")
}

fn truecolor() -> Theme {
    use sb_cli_core::theme::{Palette, Profile};
    Theme::resolve(&Palette::default(), Profile::TrueColor)
}

/// The ruled layout, as the maintainer chose it (ops decision 43):
/// plain and coloured at 80 columns, and the offline run's (120 columns
/// is identical and asserted below).
#[test]
fn the_report_is_the_ruled_layout() {
    let cases = [
        (
            "ruled-plain-80",
            example(true, Theme::plain(), false, 80),
            example(true, Theme::plain(), false, 120),
        ),
        (
            "ruled-colour-80",
            example(true, truecolor(), true, 80).replace('\x1b', "␛"),
            example(true, truecolor(), true, 120).replace('\x1b', "␛"),
        ),
        (
            "ruled-offline-plain-80",
            example(false, Theme::plain(), false, 80),
            example(false, Theme::plain(), false, 120),
        ),
        (
            "ruled-offline-colour-80",
            example(false, truecolor(), true, 80).replace('\x1b', "␛"),
            example(false, truecolor(), true, 120).replace('\x1b', "␛"),
        ),
    ];
    for (name, narrow, wide) in cases {
        insta::assert_snapshot!(name, narrow);
        assert_eq!(
            wide, narrow,
            "{name}: 120-column output should match 80-column"
        );
    }
}

/// Every line fits the width and none ends in a space; plain is the
/// colour form without its codes; a wider terminal changes nothing
/// (the rules end past the widest line, not at the terminal's edge).
#[test]
fn the_report_fits_and_a_wider_terminal_changes_nothing() {
    // term-ui's own parser drops the codes (anstyle-parse's); its text
    // has no final newline.
    let strip = |text: &str| {
        sb_term_ui::DisplayText::from_bytes(text.as_bytes(), false)
            .as_str()
            .replace('─', "-")
    };
    for network in [true, false] {
        for width in [80, 120] {
            let text = example(network, truecolor(), true, width);
            let plain = example(network, Theme::plain(), false, width);
            assert_eq!(strip(&text), plain.trim_end_matches('\n'));
            for line in plain.lines() {
                assert!(line.chars().count() <= width, "{line:?}");
                assert!(!line.ends_with(' '), "{line:?}");
            }
        }
    }
    // Without a cell to wrap, a wider terminal changes nothing.
    let narrow = example(true, Theme::plain(), false, 80);
    let wide = example(true, Theme::plain(), false, 120);
    assert_eq!(wide, narrow);
}

/// Over 1 Gbps and over 1000 MB/s (common on Saltbox servers), Disk
/// write's rates and Speedtest's Upload column still end in the same
/// column (decision 43, amended: 14 wide).
#[test]
fn four_digit_rates_keep_the_columns_flush() {
    let disk = disk::table(&disk::Outcome::Runs(vec![Some(1234.5); 3])).render(
        &Theme::plain(),
        false,
        Some(80),
    );
    let nodes = speedtest::table(&speedtest::Outcome::Nodes(vec![(
        speedtest::NODES[0],
        speedtest::Measured::Speeds {
            upload: "1234.56 Mbps".to_owned(),
            download: "9876.54 Mbps".to_owned(),
            latency: "0.46 ms".to_owned(),
        },
    )]))
    .render(&Theme::plain(), false, Some(80));
    let end = |text: &str, needle: &str| {
        let line = text
            .lines()
            .find(|line| line.contains(needle))
            .unwrap_or_else(|| panic!("{needle}\n{text}"));
        line.find(needle).map(|at| at + needle.len())
    };
    assert_eq!(end(&disk, "1234.5 MB/s"), Some(LABEL + RATE), "{disk}");
    assert_eq!(end(&nodes, "1234.56 Mbps"), Some(LABEL + RATE), "{nodes}");
    assert_eq!(end(&nodes, "Upload"), Some(LABEL + RATE), "{nodes}");
}

/// The roles of the failure and skip cells: a failed node, a failed
/// disk run and a run that couldn't parse in Problem; a node whose
/// server is gone or limited and every `Skipped` reason in Warn; `Average` Muted
/// and bold, in the printed section and the live block.
#[test]
fn failures_take_problem_and_skips_take_warn() {
    use sb_term_ui::style::paint;
    let theme = truecolor();
    let render = |table: &Table| table.render(&theme, true, Some(80));
    let failed = render(&speedtest::table(&speedtest::Outcome::Nodes(vec![
        (speedtest::NODES[1], speedtest::Measured::Failed),
        (speedtest::NODES[2], speedtest::Measured::Unparsed),
        (speedtest::NODES[3], speedtest::Measured::Gone),
        (speedtest::NODES[4], speedtest::Measured::Limited),
    ])));
    for text in ["Test failed", "Failed to parse results"] {
        assert!(
            failed.contains(&paint(&theme, Role::Problem, true, text)),
            "{failed:?}"
        );
    }
    for text in ["Server gone", "Rate limit"] {
        assert!(
            failed.contains(&paint(&theme, Role::Warn, true, text)),
            "{failed:?}"
        );
    }
    let runs = render(&disk::table(&disk::Outcome::Runs(vec![
        Some(1.0),
        None,
        None,
    ])));
    assert!(
        runs.contains(&paint(&theme, Role::Problem, true, disk::FAILED)),
        "{runs:?}"
    );
    // `Average` Muted as every label, and bold; the runs' labels
    // Muted (the count rules out bold on them, as bold Muted text
    // contains the Muted text); the value bold in the terminal's
    // colour.
    let bold = theme.style(Role::Muted).bold();
    let average = format!("{bold}Average{bold:#}");
    assert!(runs.contains(&average), "{runs:?}");
    assert!(
        runs.contains(&paint(&theme, Role::Muted, true, "1st run")),
        "{runs:?}"
    );
    assert_eq!(runs.matches(&bold.to_string()).count(), 1, "{runs:?}");
    // The live block draws `Average` the same way.
    let live = render(&disk::live_table(&[Some(1.0)], Cell::new("running")));
    assert!(live.contains(&average), "{live:?}");
    // The padding outside the codes, as tabled pads (decision 43).
    assert!(runs.contains("    \x1b[1m1.0 MB/s\x1b[0m"), "{runs:?}");
    for why in [disk::NO_SPACE, disk::NO_FREE_SPACE, disk::NO_WRITE] {
        let text = render(&disk::table(&disk::Outcome::Skipped(why)));
        assert!(
            text.contains(&paint(&theme, Role::Warn, true, why)),
            "{text:?}"
        );
        assert!(
            text.contains(&paint(&theme, Role::Muted, true, "Skipped")),
            "{text:?}"
        );
    }
    let unavailable = render(&speedtest::table(&speedtest::Outcome::Unavailable(
        "no network".to_owned(),
    )));
    assert!(
        unavailable.contains(&paint(
            &theme,
            Role::Warn,
            true,
            "Speedtest unavailable: no network"
        )),
        "{unavailable:?}"
    );
    // A missing CA bundle: release's error, in cli-core's words with
    // the fix, in Warn (decision 44).
    let missing = render(&speedtest::table(&speedtest::Outcome::Unavailable(
        sb_release::Error::MissingCa.to_string(),
    )));
    let said = format!("Speedtest unavailable: {}", sb_cli_core::tls::MISSING_CA);
    assert!(
        sb_term_ui::DisplayText::from_bytes(missing.as_bytes(), false)
            .as_str()
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
            .contains(&said),
        "{missing:?}"
    );
    assert!(
        missing.contains(&theme.style(Role::Warn).to_string()),
        "{missing:?}"
    );
    // No node count without nodes.
    let plain = Theme::plain();
    assert_eq!(
        speedtest::heading(&speedtest::Outcome::Unavailable(String::new()))
            .render(&plain, false, 3),
        "Speedtest\n---\n"
    );
}

/// A frame of the live block at `width`, colour off, the spinner
/// standing still; `interrupted` as given.
fn frame(width: usize, interrupted: bool) -> BlockFrame {
    BlockFrame {
        width,
        rows: 40,
        colour: false,
        spinner: "⠋",
        interrupted,
    }
}

/// The design example's layout at a terminal `width` wide, as `run`
/// fixes it before System prints.
fn example_layout(width: usize) -> Layout {
    WIDTH.set(width);
    let out = Out::new(Vec::new(), Theme::plain(), false, width_now);
    let system = system::table(&example_facts(true));
    let [disk, speedtest, footer] = later_tables(None, "2026-01-15 10:00:00 UTC");
    out.layout_of(&[&system, &disk, &speedtest, &footer])
}

/// The live block's frames at 80 and 120 columns with the design
/// example's values (fake timings: each state a measurement can be
/// in), as the maintainer saw them in the bench-live prototype: the
/// System rows with the network pending, the disk runs filling in,
/// Preparing, the nodes filling in, and an interrupted section.
#[test]
fn the_live_frames_fill_in_as_results_arrive() {
    let nodes: Vec<speedtest::Measured> = match example_nodes() {
        speedtest::Outcome::Nodes(nodes) => nodes.into_iter().map(|(_, m)| m).collect(),
        speedtest::Outcome::Unavailable(_) => Vec::new(),
    };
    let states = [
        (
            "system",
            Live::System(Box::new(example_facts(false))),
            false,
        ),
        ("disk-0", Live::Disk(Vec::new()), false),
        ("disk-2", Live::Disk(vec![Some(800.0), None]), false),
        ("preparing", Live::Preparing, false),
        ("nodes-0", Live::Nodes(Vec::new()), false),
        ("nodes-7", Live::Nodes(nodes[..7].to_vec()), false),
        (
            "nodes-7-interrupted",
            Live::Nodes(nodes[..7].to_vec()),
            true,
        ),
        ("disk-1-interrupted", Live::Disk(vec![Some(800.0)]), true),
    ];
    for (name, live, interrupted) in &states {
        let narrow = live.text(
            &frame(80, *interrupted),
            &Theme::plain(),
            example_layout(80),
        );
        let wide = live.text(
            &frame(120, *interrupted),
            &Theme::plain(),
            example_layout(120),
        );
        insta::assert_snapshot!(format!("live-{name}-80"), narrow);
        assert_eq!(
            wide, narrow,
            "live-{name}: 120-column output should match 80-column"
        );
    }
    assert_eq!(
        Live::Nothing.text(&frame(80, false), &Theme::plain(), Layout::default()),
        ""
    );
}

/// The cell being measured: the spinner and its word in Accent,
/// right-aligned in its column as its value will be; `interrupted`
/// in Warn.
#[test]
fn the_cell_being_measured_takes_accent_then_warn() {
    use sb_term_ui::style::paint;
    let theme = truecolor();
    let coloured = |interrupted| BlockFrame {
        colour: true,
        ..frame(80, interrupted)
    };
    let layout = example_layout(80);
    let text = Live::Disk(vec![Some(800.0)]).text(&coloured(false), &theme, layout);
    assert!(
        text.contains(&paint(&theme, Role::Accent, true, "⠋ running")),
        "{text:?}"
    );
    let text = Live::Disk(vec![Some(800.0)]).text(&coloured(true), &theme, layout);
    assert!(
        text.contains(&paint(&theme, Role::Warn, true, "interrupted")),
        "{text:?}"
    );
    let plain = Live::Disk(vec![Some(800.0)]).text(&frame(80, false), &Theme::plain(), layout);
    // The column a cell ends in, in characters.
    let end = |needle: &str| {
        let line = plain.lines().find(|l| l.contains(needle)).expect(needle);
        line.find(needle)
            .map(|at| line[..at].chars().count() + needle.chars().count())
    };
    assert_eq!(end("800.0 MB/s"), Some(LABEL + RATE), "{plain}");
    assert_eq!(end("⠋ running"), Some(LABEL + RATE), "{plain}");
}

/// Each section's live frame is laid out as it is printed, its rule
/// as long: with every node measured, Speedtest's live frame is the
/// printed section byte for byte; the disk runs and System's host
/// rows are the printed rows; each with the blank line `Out` writes
/// before it. System's is drawn in the layout known before its
/// network rows, which is the printed one when they aren't the widest.
#[test]
fn a_live_section_is_its_printed_layout() {
    for width in [80, 120] {
        for colour in [false, true] {
            let theme = if colour { truecolor() } else { Theme::plain() };
            let at = BlockFrame {
                colour,
                ..frame(width, false)
            };
            WIDTH.set(width);
            let facts = example_facts(true);
            let system = system::table(&facts);
            let [disk, speedtest, footer] = later_tables(None, "2026-01-15 10:00:00 UTC");
            let mut out = Out::new(Vec::new(), theme.clone(), colour, width_now);
            let pending = system::live_table(&facts, Cell::new(PENDING));
            let before = out.layout_of(&[&pending, &disk, &speedtest, &footer]);
            out.lay_out(&[&system, &disk, &speedtest, &footer]);
            assert_eq!(before, out.layout());
            let layout = out.layout();
            let printed = |heading: &Heading, table: &Table, fit: Fit, first: bool| {
                let mut out = Out::new(Vec::new(), theme.clone(), colour, width_now);
                out.widest = layout.widest;
                if !first {
                    out.sections = 1;
                }
                out.section(heading, table, fit).expect("section");
                String::from_utf8(out.into_inner()).expect("utf-8")
            };
            let outcome = example_nodes();
            let speedtest::Outcome::Nodes(nodes) = &outcome else {
                panic!("nodes");
            };
            let done = nodes.iter().map(|(_, m)| m.clone()).collect();
            assert_eq!(
                format!("{}\n", Live::Nodes(done).text(&at, &theme, layout)),
                printed(
                    &speedtest::heading(&outcome),
                    &speedtest::table(&outcome),
                    Fit::speedtest(&outcome),
                    false
                )
            );
            // A node that couldn't parse widens its Upload column past
            // the rules: the live table keeps the terminal's width too.
            let mut unparsed = nodes.clone();
            unparsed[1].1 = speedtest::Measured::Unparsed;
            let wide = speedtest::Outcome::Nodes(unparsed.clone());
            let done = unparsed.iter().map(|(_, m)| m.clone()).collect();
            assert_eq!(
                format!("{}\n", Live::Nodes(done).text(&at, &theme, layout)),
                printed(
                    &speedtest::heading(&wide),
                    &speedtest::table(&wide),
                    Fit::speedtest(&wide),
                    false
                )
            );
            let rates = vec![Some(800.0), Some(820.0), Some(840.0)];
            let live = Live::Disk(rates.clone()).text(&at, &theme, layout);
            let final_text = printed(
                &heading("Disk write"),
                &disk::table(&disk::Outcome::Runs(rates)),
                Fit::Rules,
                false,
            );
            let lines = |text: &str| text.lines().take(6).map(str::to_owned).collect::<Vec<_>>();
            assert_eq!(lines(&live), lines(&final_text));
            let live = Live::System(Box::new(facts.clone())).text(&at, &theme, before);
            let final_text = printed(&heading("System"), &system, Fit::Rules, true);
            let host = |text: &str| {
                text.lines()
                    .take_while(|line| !line.contains("IPv4/IPv6"))
                    .map(str::to_owned)
                    .collect::<Vec<_>>()
            };
            assert_eq!(host(&live), host(&final_text));
            assert!(host(&live).len() > 10, "{live}");
        }
    }
}

/// stdout and a test screen at once: what a run writes on stdout, and
/// the terminal it would land on, the live block drawn there too.
struct Tee(Vec<u8>, sb_term_ui::Screen);

impl Write for Tee {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.0.extend_from_slice(buf);
        self.1.write_all(buf)?;
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// `bench` with its live block on a screen 40 x `width`: stdout's
/// text, the screen's history, and the run's result.
async fn live_output(
    bench: Bench,
    shutdown: &Shutdown,
    width: u16,
) -> (anyhow::Result<()>, String, Vec<String>) {
    let screen = sb_term_ui::Screen::new(40, width);
    let bench = Bench {
        screen: Some(screen.clone()),
        ..bench
    };
    WIDTH.set(usize::from(width));
    let mut out = Out::new(
        Tee(Vec::new(), screen.clone()),
        Theme::plain(),
        false,
        width_now,
    );
    let result = run(&bench, shutdown, None, &mut out).await;
    let Tee(stdout, _) = out.into_inner();
    (
        result,
        String::from_utf8(stdout).expect("utf-8"),
        screen.history(),
    )
}

/// On a terminal the live block draws each section in progress on
/// stderr; stdout gets the same sections as a plain run, and nothing
/// of the block; the screen ends with the report, each heading once
/// and no spinner left.
#[tokio::test]
async fn a_live_run_prints_what_a_plain_run_prints() {
    let _spawns = super::SPAWNS.lock().await;
    let dir = tempfile::tempdir().expect("dir");
    for width in [80, 120] {
        let (result, stdout, screen) =
            live_output(small(dir.path(), PLENTY), &Shutdown::new(), width).await;
        result.expect("run");
        WIDTH.set(usize::from(width));
        let mut out = Out::new(Vec::new(), Theme::plain(), false, width_now);
        run(&small(dir.path(), PLENTY), &Shutdown::new(), None, &mut out)
            .await
            .expect("plain run");
        let plain = String::from_utf8(out.into_inner()).expect("utf-8");
        // The measurements and times differ run to run.
        let steady = |text: &str| {
            text.lines()
                .filter(|line| {
                    ![
                        "MB/s",
                        "Finished in",
                        "Timestamp",
                        "Load Average",
                        "Uptime",
                        "Total",
                        "CPU Cores",
                    ]
                    .iter()
                    .any(|varies| line.contains(varies))
                })
                .map(str::to_owned)
                .collect::<Vec<_>>()
        };
        assert_eq!(steady(&stdout), steady(&plain));
        for word in ["⠋", "running", "checking", "\x1b"] {
            assert!(!stdout.contains(word), "{word}: {stdout}");
        }
        let report: Vec<&String> = screen.iter().filter(|l| !l.is_empty()).collect();
        let stdout_lines: Vec<&str> = stdout.lines().filter(|l| !l.is_empty()).collect();
        assert_eq!(report, stdout_lines, "{screen:#?}");
    }
}

/// The run [`interrupting_live`] interrupts.
static INTERRUPTED_LIVE: std::sync::OnceLock<Shutdown> = std::sync::OnceLock::new();

fn interrupting_live(path: &Path) -> Result<u64, DiskError> {
    INTERRUPTED_LIVE.get().expect("set").signalled(2);
    PLENTY(path)
}

/// Ctrl-C during the disk test: System is printed, and the Disk write
/// section stays on the screen with its first run `interrupted`;
/// stdout gets System alone, as before.
#[tokio::test]
async fn ctrl_c_leaves_the_section_in_progress_marked_interrupted() {
    let _spawns = super::SPAWNS.lock().await;
    let dir = tempfile::tempdir().expect("dir");
    let shutdown = INTERRUPTED_LIVE.get_or_init(Shutdown::new);
    let (result, stdout, screen) =
        live_output(small(dir.path(), interrupting_live), shutdown, 80).await;
    assert!(result.is_err(), "{stdout}");
    assert!(
        stdout.contains("CPU Model") && !stdout.contains("Disk write"),
        "{stdout}"
    );
    let at = screen
        .iter()
        .position(|line| line == "Disk write")
        .unwrap_or_else(|| panic!("{screen:#?}"));
    // The kept section's rule is the report's, as long as System's
    // printed one (the Speedtest's short reason keeps both well
    // under the screen's width).
    let rule = stdout.lines().nth(1).expect("System's rule");
    assert!(rule.starts_with("---") && rule.len() < 80, "{stdout}");
    assert_eq!(screen[at + 1], rule, "{screen:#?}");
    assert_eq!(
        screen[at + 2],
        format!("1st run{}interrupted", " ".repeat(LABEL + RATE - 7 - 11)),
        "{screen:#?}"
    );
    assert_eq!(screen.iter().filter(|l| l.as_str() == "System").count(), 1);
    assert!(
        !screen.iter().any(|l| l.contains("sb bench")),
        "{screen:#?}"
    );
    assert!(std::fs::read_dir(dir.path()).expect("dir").next().is_none());
}

/// Ctrl-C during a node: the nodes measured so far stay with the one
/// being tested `interrupted`, the nodes after it muted.
#[tokio::test]
async fn ctrl_c_during_a_node_leaves_the_nodes_on_the_screen() {
    let _spawns = super::SPAWNS.lock().await;
    let parent = tempfile::tempdir().expect("dir");
    let dir = tempfile::tempdir_in(parent.path()).expect("private");
    let program = dir.path().join("speedtest");
    sb_cli_core::testing::write_program(&program, "#!/bin/sh\nsleep 30\n");
    let prepared = speedtest::Prepared::of(dir, program);
    let screen = sb_term_ui::Screen::new(30, 80);
    let shutdown = Shutdown::new();
    let live: Shared = Arc::new(Mutex::new(LiveState {
        section: Live::Nodes(Vec::new()),
        layout: Layout::default(),
    }));
    let mut runner = Runner::start_block(
        "sb bench",
        &shutdown,
        None,
        Options::default(),
        block(&live).on(screen.clone()),
    );
    interrupt_after(&shutdown, Duration::from_millis(300));
    let outcome = run_nodes(
        &mut runner,
        &prepared,
        &speedtest::NODES[..2],
        Duration::from_secs(60),
        &live,
    )
    .await;
    assert!(outcome.is_err());
    drop(runner);
    // The blank line before the section, as `Out` writes it.
    let rows = screen.rows();
    assert_eq!(rows[..2], ["", "Speedtest  11 nodes"], "{rows:#?}");
    assert!(
        rows[4].starts_with("Speedtest.net") && rows[4].ends_with("interrupted"),
        "{rows:#?}"
    );
    assert_eq!(rows[5], "Los Angeles, US", "{rows:#?}");
    drop(prepared);
}
