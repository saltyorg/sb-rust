use std::os::unix::fs::PermissionsExt as _;

use sb_cli_core::theme::Theme;

use super::*;

#[test]
fn the_pins_are_ookla_s_1_3_0_archives() {
    let amd64 = Pin::for_arch(Arch::Amd64);
    // The URL as a literal, so a version bumped alone (Renovate's,
    // ADR-043) fails here until the size and digest follow.
    assert_eq!(
        amd64.url,
        "https://install.speedtest.net/app/cli/ookla-speedtest-1.3.0-linux-x86_64.tgz"
    );
    assert_eq!(amd64.size, 1_013_225);
    assert_eq!(
        amd64.sha256,
        "e0ab79b62393c1d8950ac35cbf49385544b7bc515b6d2c354475dbccca055a7d"
    );
    let arm64 = Pin::for_arch(Arch::Arm64);
    assert!(
        arm64
            .url
            .ends_with("ookla-speedtest-1.3.0-linux-aarch64.tgz")
    );
    assert_eq!(arm64.size, 1_031_946);
    assert_eq!(
        arm64.sha256,
        "ef97c6f3c3717744e71ea986452599251c2f66105b84186fe7a364ebcb2279a6"
    );
    for pin in [amd64, arm64] {
        let asset = pin.asset().expect("asset");
        assert_eq!(asset.size(), pin.size);
        assert_eq!(hex::encode(asset.sha256()), pin.sha256);
    }
}

#[test]
fn a_bad_pin_is_refused() {
    let bad = |url: &str, sha256: &str| Pin {
        url: url.to_owned(),
        size: 1,
        sha256: sha256.to_owned(),
    };
    let sha = "00".repeat(32);
    assert!(bad("not a url", &sha).asset().is_err());
    assert!(bad("http://example.invalid/x.tgz", &sha).asset().is_err());
    assert!(bad("https://example.invalid/x.tgz", "zz").asset().is_err());
}

/// bench.sh's nodes less the ones Ookla retired (ops decision 48):
/// Los Angeles on Frontier's server, Montreal on Beanfield's, Suzhou and
/// Ningbo dropped, the order kept; and Johannesburg on Openserve's server, an addition
/// to bench.sh's (ops decision 50), between Amsterdam and Hong Kong.
#[test]
fn the_nodes_are_bench_sh_s_live_ones() {
    assert_eq!(
        NODES[0],
        Node {
            name: "Speedtest.net",
            id: None
        }
    );
    let ids: Vec<_> = NODES.iter().filter_map(|node| node.id).collect();
    assert_eq!(
        ids,
        [
            "14236", "22288", "16045", "61933", "41423", "48611", "32155", "13623", "65092",
            "48463"
        ]
    );
    let names: Vec<_> = NODES.iter().map(|node| node.name).collect();
    assert_eq!(
        names,
        [
            "Speedtest.net",
            "Los Angeles, US",
            "Dallas, US",
            "Montreal, CA",
            "Paris, FR",
            "Amsterdam, NL",
            "Johannesburg, ZA",
            "Hong Kong, CN",
            "Singapore, SG",
            "Taipei, CN",
            "Tokyo, JP"
        ]
    );
    assert_eq!(
        live_heading().render(&Theme::plain(), false, 4),
        "Speedtest  11 nodes\n----\n"
    );
}

/// An archive entry: its name, bytes and kind.
type Entry<'a> = (&'a str, &'a [u8], tar::EntryType);

/// A gzipped tar of `entries`.
fn archive(dir: &Path, entries: &[Entry<'_>]) -> PathBuf {
    let path = dir.join("archive.tgz");
    let file = std::fs::File::create(&path).expect("create");
    let gz = flate2::write::GzEncoder::new(file, flate2::Compression::fast());
    let mut builder = tar::Builder::new(gz);
    for (name, bytes, kind) in entries {
        let mut header = tar::Header::new_gnu();
        header.set_entry_type(*kind);
        header.set_size(u64::try_from(bytes.len()).expect("size"));
        header.set_mode(0o755);
        if *kind == tar::EntryType::Symlink {
            header.set_link_name("/etc/passwd").expect("link");
        }
        header.set_cksum();
        builder
            .append_data(&mut header, name, *bytes)
            .expect("append");
    }
    builder.into_inner().expect("tar").finish().expect("gz");
    path
}

#[test]
fn extract_takes_the_one_speedtest_entry() {
    let dir = tempfile::tempdir().expect("dir");
    let path = archive(
        dir.path(),
        &[
            ("speedtest.md", b"docs", tar::EntryType::Regular),
            ("speedtest", b"\x7fELF program", tar::EntryType::Regular),
            ("speedtest.5", b"man", tar::EntryType::Regular),
        ],
    );
    let out = dir.path().join("speedtest");
    extract(&path, &out).expect("extract");
    assert_eq!(std::fs::read(&out).expect("read"), b"\x7fELF program");
    let mode = std::fs::metadata(&out).expect("meta").permissions().mode();
    assert_eq!(mode & 0o777, 0o700);
    // Created exclusively: a file already there fails, and stays.
    let err = extract(&path, &out).expect_err("exists");
    assert!(matches!(err, ExtractError::Write(_)), "{err}");
    assert_eq!(std::fs::read(&out).expect("kept"), b"\x7fELF program");
}

/// The program is written under cli-core's fork lock: never while a
/// child starts, which would inherit its write handle (ETXTBSY when a
/// node runs it).
#[test]
fn the_program_is_not_written_while_a_child_starts() {
    let dir = tempfile::tempdir().expect("dir");
    let path = archive(
        dir.path(),
        &[("speedtest", b"\x7fELF program", tar::EntryType::Regular)],
    );
    let out = dir.path().join("speedtest");
    let into = out.clone();
    sb_cli_core::testing::waits_for_a_fork(move || extract(&path, &into)).expect("extract");
    assert_eq!(std::fs::read(&out).expect("read"), b"\x7fELF program");
}

/// The entry is decompressed before the fork lock is taken: while a
/// child start is held, its bytes are already in a scratch file
/// beside the program, which isn't made until the lock is had.
#[test]
fn the_program_is_decompressed_outside_the_fork_lock() {
    let dir = tempfile::tempdir().expect("dir");
    let path = archive(
        dir.path(),
        &[("speedtest", b"\x7fELF program", tar::EntryType::Regular)],
    );
    let into = dir.path().join("into");
    std::fs::create_dir(&into).expect("into");
    let out = into.join("speedtest");
    let held = sb_cli_core::testing::fork_held();
    let target = out.clone();
    let work = std::thread::spawn(move || extract(&path, &target));
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    let unpacked = loop {
        let found = std::fs::read_dir(&into)
            .expect("list")
            .filter_map(Result::ok)
            .any(|entry| {
                std::fs::read(entry.path()).is_ok_and(|bytes| bytes == b"\x7fELF program")
            });
        if found || std::time::Instant::now() > deadline {
            break found;
        }
        std::thread::sleep(Duration::from_millis(10));
    };
    assert!(
        unpacked,
        "nothing decompressed while a child start was held"
    );
    assert!(!out.exists(), "the program made under a child start");
    assert!(!work.is_finished(), "finished while a child was starting");
    drop(held);
    work.join().expect("work").expect("extract");
    assert_eq!(std::fs::read(&out).expect("read"), b"\x7fELF program");
    let left: Vec<_> = std::fs::read_dir(&into)
        .expect("list")
        .filter_map(Result::ok)
        .map(|entry| entry.file_name())
        .collect();
    assert_eq!(left, ["speedtest"], "the scratch file is removed");
}

#[test]
fn extract_refuses_what_sb_go_refuses() {
    let dir = tempfile::tempdir().expect("dir");
    let cases: [(&[Entry<'_>], &str); 4] = [
        (
            &[("speedtest", b"", tar::EntryType::Symlink)],
            "speedtest archive entry is not a regular file",
        ),
        (
            &[("speedtest", b"", tar::EntryType::Regular)],
            "speedtest archive entry has invalid size 0",
        ),
        (
            &[
                ("speedtest", b"one", tar::EntryType::Regular),
                ("speedtest", b"two", tar::EntryType::Regular),
            ],
            "archive contains duplicate speedtest entries",
        ),
        (
            &[("bin/speedtest", b"x", tar::EntryType::Regular)],
            "archive does not contain speedtest",
        ),
    ];
    for (entries, expected) in cases {
        let path = archive(dir.path(), entries);
        let out = dir.path().join("speedtest");
        let err = extract(&path, &out).expect_err(expected);
        assert_eq!(err.to_string(), expected);
        assert!(!out.exists(), "{expected}");
    }
    let err = extract(&dir.path().join("none.tgz"), &dir.path().join("x")).expect_err("none");
    assert!(err.to_string().starts_with("read archive: "), "{err}");
    std::fs::write(dir.path().join("plain"), "not gzip").expect("write");
    let err = extract(&dir.path().join("plain"), &dir.path().join("x")).expect_err("plain");
    assert!(err.to_string().starts_with("read archive: "), "{err}");
}

/// A gzipped tar whose `speedtest` header claims `size` with no data.
fn claiming(dir: &Path, size: u64) -> PathBuf {
    let path = dir.join("claiming.tgz");
    let file = std::fs::File::create(&path).expect("create");
    let mut gz = flate2::write::GzEncoder::new(file, flate2::Compression::fast());
    let mut header = tar::Header::new_gnu();
    header.set_path("speedtest").expect("path");
    header.set_entry_type(tar::EntryType::Regular);
    header.set_size(size);
    header.set_cksum();
    io::Write::write_all(&mut gz, header.as_bytes()).expect("header");
    gz.finish().expect("gz");
    path
}

#[test]
fn an_entry_of_exactly_64_mib_is_taken_and_a_short_one_removed() {
    let dir = tempfile::tempdir().expect("dir");
    let out = dir.path().join("speedtest");
    // Not refused on its size: read, found short, and removed.
    let err = extract(&claiming(dir.path(), MAX_SIZE), &out).expect_err("short");
    assert!(matches!(err, ExtractError::Write(_)), "{err}");
    assert!(!out.exists());
}

#[test]
fn an_entry_over_64_mib_is_refused_before_it_is_read() {
    let dir = tempfile::tempdir().expect("dir");
    // A header claiming 64 MiB + 1 over no data: refused on its size.
    let path = claiming(dir.path(), MAX_SIZE + 1);
    let err = extract(&path, &dir.path().join("speedtest")).expect_err("big");
    assert_eq!(
        err.to_string(),
        format!("speedtest archive entry has invalid size {}", MAX_SIZE + 1)
    );
}

/// JSON as the CLI 1.3.0 writes it (docs/platform-notes/speedtest.md),
/// synthetic values, the address fields included to show they're
/// never read.
const RESULT: &str = r#"{"type":"result","ping":{"jitter":0.1,"latency":12.345,"low":12.0,"high":13.0},
        "download":{"bandwidth":112500000,"bytes":1,"elapsed":1},
        "upload":{"bandwidth":100000000,"bytes":1,"elapsed":1},
        "interface":{"internalIp":"INTERNAL","externalIp":"EXTERNAL","macAddr":"MAC"},
        "server":{"id":7190,"host":"HOST","ip":"SERVERIP"}}"#;

#[test]
fn parse_shows_mbps_and_ms_with_two_decimals() {
    assert_eq!(
        parse(RESULT),
        Measured::Speeds {
            upload: "800.00 Mbps".to_owned(),
            download: "900.00 Mbps".to_owned(),
            latency: "12.35 ms".to_owned(),
        }
    );
}

#[test]
fn an_answer_without_the_values_is_unparsed() {
    assert_eq!(parse(""), Measured::Unparsed);
    assert_eq!(parse("not json"), Measured::Unparsed);
    assert_eq!(
        parse(r#"{"ping":{"latency":1},"download":{"bandwidth":1}}"#),
        Measured::Unparsed
    );
    assert_eq!(
        parse(r#"{"ping":{"latency":"x"},"download":{"bandwidth":1},"upload":{"bandwidth":1}}"#),
        Measured::Unparsed
    );
}

/// A stand-in `speedtest` script: prints `stdout`, its arguments and
/// `HOME` to files in `dir`, exits `code`.
fn stand_in(dir: &Path, stdout: &str, code: i32, sleep: u32) -> PathBuf {
    let path = dir.join("speedtest");
    let script = format!(
        "#!/bin/sh\necho \"$@\" > '{args}'\necho \"$HOME\" > '{home}'\nsleep {sleep}\n\
         cat <<'EOF'\n{stdout}\nEOF\necho EXTERNAL >&2\nexit {code}\n",
        args = dir.join("args").display(),
        home = dir.join("home").display(),
    );
    sb_cli_core::testing::write_program(&path, script);
    path
}

#[tokio::test]
async fn a_node_runs_with_bench_sh_s_flags_json_and_home() {
    let _spawns = crate::bench::SPAWNS.lock().await;
    let dir = tempfile::tempdir().expect("dir");
    let program = stand_in(dir.path(), RESULT, 0, 0);
    let home = dir.path().join("h");
    let measured = run_node(
        &program,
        &home,
        NODES[1],
        NODE_TIMEOUT,
        &CancellationToken::new(),
    )
    .await
    .expect("ran");
    assert!(matches!(measured, Measured::Speeds { .. }), "{measured:?}");
    let args = std::fs::read_to_string(dir.path().join("args")).expect("args");
    assert_eq!(
        args.trim(),
        "--format=json --progress=no --accept-license --accept-gdpr --server-id=14236"
    );
    let seen_home = std::fs::read_to_string(dir.path().join("home")).expect("home");
    assert_eq!(seen_home.trim(), home.display().to_string());
    // Speedtest.net's own choice: no server id.
    run_node(
        &program,
        &home,
        NODES[0],
        NODE_TIMEOUT,
        &CancellationToken::new(),
    )
    .await
    .expect("ran");
    let args = std::fs::read_to_string(dir.path().join("args")).expect("args");
    assert!(!args.contains("--server-id"), "{args}");
}

#[tokio::test]
async fn a_failing_or_silent_node_is_failed_or_unparsed() {
    let _spawns = crate::bench::SPAWNS.lock().await;
    let dir = tempfile::tempdir().expect("dir");
    let home = dir.path().to_path_buf();
    let token = CancellationToken::new();
    let failed = stand_in(dir.path(), "", 2, 0);
    assert_eq!(
        run_node(&failed, &home, NODES[1], NODE_TIMEOUT, &token)
            .await
            .expect("ran"),
        Measured::Failed
    );
    let silent = stand_in(dir.path(), "{}", 0, 0);
    assert_eq!(
        run_node(&silent, &home, NODES[1], NODE_TIMEOUT, &token)
            .await
            .expect("ran"),
        Measured::Unparsed
    );
    let slow = stand_in(dir.path(), RESULT, 0, 5);
    assert_eq!(
        run_node(&slow, &home, NODES[1], Duration::from_millis(200), &token)
            .await
            .expect("ran"),
        Measured::Failed
    );
    assert_eq!(
        run_node(
            &dir.path().join("none"),
            &home,
            NODES[1],
            NODE_TIMEOUT,
            &token
        )
        .await
        .expect("ran"),
        Measured::Failed
    );
}

/// Speedtest's own error output (docs/platform-notes/speedtest.md,
/// "Failure": exit 2, nothing on stdout, a JSON log line on stderr),
/// and the same log object on stdout with an exit of 0: the first is
/// the row's `Test failed`, the second `Failed to parse results`.
#[tokio::test]
async fn speedtest_s_error_object_is_test_failed_or_unparsed() {
    let _spawns = crate::bench::SPAWNS.lock().await;
    let dir = tempfile::tempdir().expect("dir");
    let token = CancellationToken::new();
    let error = r#"{"type":"log","timestamp":"2026-11-18T00:00:00Z","message":"Configuration - NO-SUCH-HOST","level":"error"}"#;
    let program = |name: &str, stdout: &str, stderr: &str, code: i32| {
        let path = dir.path().join(name);
        let script = format!(
            "#!/bin/sh\ncat <<'EOF'\n{stdout}\nEOF\ncat >&2 <<'EOF'\n{stderr}\nEOF\nexit {code}\n"
        );
        sb_cli_core::testing::write_program(&path, script);
        path
    };
    let failed = program("failed", "", error, 2);
    let failed = run_node(&failed, dir.path(), NODES[1], NODE_TIMEOUT, &token)
        .await
        .expect("ran");
    assert_eq!(failed, Measured::Failed);
    let logged = program("logged", error, "", 0);
    let logged = run_node(&logged, dir.path(), NODES[2], NODE_TIMEOUT, &token)
        .await
        .expect("ran");
    assert_eq!(logged, Measured::Unparsed);
    let text = rendered(&Outcome::Nodes(vec![
        (NODES[1], failed),
        (NODES[2], logged),
    ]));
    // Each node's row: its name, then the text in the Upload column.
    let row = |name: &str| -> Vec<String> {
        text.lines()
            .find(|line| line.starts_with(name))
            .map_or_default(|line| {
                line[name.len()..]
                    .split("  ")
                    .map(str::trim)
                    .filter(|cell| !cell.is_empty())
                    .map(str::to_owned)
                    .collect()
            })
    };
    assert_eq!(row(NODES[1].name), ["Test failed"], "{text}");
    assert_eq!(row(NODES[2].name), ["Failed to parse results"], "{text}");
}

/// A stand-in `speedtest` writing `stderr` to its stderr, nothing to
/// stdout, and exiting `code`.
fn erring(dir: &Path, name: &str, stderr: &str, code: i32) -> PathBuf {
    let path = dir.join(name);
    let script = format!("#!/bin/sh\ncat >&2 <<'EOF'\n{stderr}\nEOF\nexit {code}\n");
    sb_cli_core::testing::write_program(&path, script);
    path
}

/// The CLI 1.3.0's answer to a server id Ookla retired
/// (docs/platform-notes/speedtest.md): exit 2 and this one log line.
const NO_SERVERS: &str = r#"{"type":"log","timestamp":"2026-01-15T10:00:00Z","message":"Configuration - No servers defined (NoServersException)","level":"error"}"#;

/// A node whose server Ookla no longer has is `Server gone`, in Warn
/// (ops decision 48); a failure the CLI logs otherwise, that log line
/// not as an error, or the line for Speedtest.net's own choice stays
/// `Test failed` in Problem.
#[tokio::test]
async fn a_retired_server_is_server_gone_in_warn() {
    let _spawns = crate::bench::SPAWNS.lock().await;
    let dir = tempfile::tempdir().expect("dir");
    let token = CancellationToken::new();
    let run = async |program: PathBuf| {
        run_node(&program, dir.path(), NODES[1], NODE_TIMEOUT, &token)
            .await
            .expect("ran")
    };
    let gone = run(erring(dir.path(), "gone", NO_SERVERS, 2)).await;
    assert_eq!(gone, Measured::Gone);
    // The licence notice and other text around the log line.
    let noisy = format!("licence notice\n{NO_SERVERS}\nmore text");
    assert_eq!(
        run(erring(dir.path(), "noisy", &noisy, 2)).await,
        Measured::Gone
    );
    let other = r#"{"type":"log","timestamp":"2026-11-23T00:00:00Z","message":"Cannot read from socket","level":"error"}"#;
    assert_eq!(
        run(erring(dir.path(), "other", other, 2)).await,
        Measured::Failed
    );
    let info = NO_SERVERS.replace(r#""level":"error""#, r#""level":"info""#);
    assert_eq!(
        run(erring(dir.path(), "info", &info, 2)).await,
        Measured::Failed
    );
    let result = NO_SERVERS.replace(r#""type":"log""#, r#""type":"result""#);
    assert_eq!(
        run(erring(dir.path(), "result", &result, 2)).await,
        Measured::Failed
    );
    // Only the field counts: the word in plain text isn't the log.
    assert_eq!(
        run(erring(dir.path(), "plain", "NoServersException", 2)).await,
        Measured::Failed
    );
    let failed = run(erring(dir.path(), "failed", "", 2)).await;
    assert_eq!(failed, Measured::Failed);
    // Speedtest.net's own choice has no server id to be gone: there,
    // the line means no server was found at all.
    let chosen = erring(dir.path(), "chosen", NO_SERVERS, 2);
    assert_eq!(
        run_node(&chosen, dir.path(), NODES[0], NODE_TIMEOUT, &token)
            .await
            .expect("ran"),
        Measured::Failed
    );

    let outcome = Outcome::Nodes(vec![(NODES[1], gone), (NODES[2], failed)]);
    let text = rendered(&outcome);
    assert!(
        text.ends_with(
            "\nLos Angeles, US         Server gone\nDallas, US              Test failed"
        ),
        "{text}"
    );
    let theme = sb_cli_core::theme::Theme::resolve(
        &sb_cli_core::theme::Palette::default(),
        sb_cli_core::theme::Profile::TrueColor,
    );
    let coloured = table(&outcome).render(&theme, true, None);
    let paint = |role, text| sb_term_ui::style::paint(&theme, role, true, text);
    assert!(
        coloured.contains(&paint(Role::Warn, "Server gone")),
        "{coloured:?}"
    );
    assert!(
        coloured.contains(&paint(Role::Problem, "Test failed")),
        "{coloured:?}"
    );
    // The live section's rows are the printed ones.
    let live = live_table(
        &[
            Measured::Speeds {
                upload: "1.00 Mbps".to_owned(),
                download: "1.00 Mbps".to_owned(),
                latency: "1.00 ms".to_owned(),
            },
            Measured::Gone,
        ],
        Cell::new("testing"),
    )
    .render(&theme, true, None);
    assert!(live.contains(&paint(Role::Warn, "Server gone")), "{live:?}");
}

/// The CLI's stderr when Ookla limits the address's requests, as it is
/// with `--format=json` too: its own line, then the server's text
/// (docs/platform-notes/speedtest.md), with exit 173.
const LIMITED: &str = "[2026-01-15 10:00:00.000] [error] Limit reached:\n\n\
     Too many requests received.";

/// Ookla's limit is `Rate limit` (its Warn is
/// `failures_take_problem_and_skips_take_warn`'s), for Speedtest.net's own
/// choice too; the server's text alone, or the words in another line,
/// stays `Test failed`.
#[tokio::test]
async fn a_limit_on_requests_is_rate_limit() {
    let _spawns = crate::bench::SPAWNS.lock().await;
    let dir = tempfile::tempdir().expect("dir");
    let token = CancellationToken::new();
    let run = async |name: &str, stderr: &str, node| {
        let program = erring(dir.path(), name, stderr, 173);
        run_node(&program, dir.path(), node, NODE_TIMEOUT, &token)
            .await
            .expect("ran")
    };
    for (name, node) in [("chosen", NODES[0]), ("id", NODES[1])] {
        let noisy = format!("licence notice\n{LIMITED}");
        assert_eq!(run(name, &noisy, node).await, Measured::Limited, "{name}");
    }
    for (name, stderr) in [
        ("text", "Too many requests received."),
        ("info", "[2026-01-15 10:00:00.000] [info] Limit reached:"),
        ("within", "no [error] Limit reached: here"),
    ] {
        assert_eq!(
            run(name, stderr, NODES[1]).await,
            Measured::Failed,
            "{name}"
        );
    }

    let outcome = Outcome::Nodes(vec![(NODES[0], Measured::Limited)]);
    let text = rendered(&outcome);
    assert!(
        text.ends_with("\nSpeedtest.net            Rate limit"),
        "{text}"
    );
}

#[tokio::test]
async fn an_interrupted_node_is_an_error() {
    let _spawns = crate::bench::SPAWNS.lock().await;
    let dir = tempfile::tempdir().expect("dir");
    let slow = stand_in(dir.path(), RESULT, 0, 5);
    let token = CancellationToken::new();
    token.cancel();
    let err = run_node(&slow, dir.path(), NODES[1], NODE_TIMEOUT, &token)
        .await
        .expect_err("interrupted");
    assert_eq!(err.to_string(), "interrupted");
}

fn rendered(outcome: &Outcome) -> String {
    table(outcome).render(&Theme::plain(), false, None)
}

#[test]
fn the_table_has_the_ruled_columns_and_bench_sh_s_texts() {
    let text = rendered(&Outcome::Nodes(vec![
        (NODES[0], parse(RESULT)),
        (NODES[1], Measured::Failed),
    ]));
    // Muted headings over right-aligned figures, a failed node's text
    // right-aligned in the Upload column (ops spec, "Layout").
    assert_eq!(
        text,
        "\
Node                         Upload      Download    Latency
Speedtest.net           800.00 Mbps   900.00 Mbps   12.35 ms
Los Angeles, US         Test failed"
    );
    let text = rendered(&Outcome::Nodes(vec![
        (NODES[0], parse(RESULT)),
        (NODES[2], Measured::Unparsed),
    ]));
    // A longer text widens the column, every figure still aligned.
    assert!(
        text.ends_with("\nDallas, US             Failed to parse results"),
        "{text}"
    );
    for never in ["EXTERNAL", "INTERNAL", "MAC", "HOST", "SERVERIP"] {
        assert!(!text.contains(never), "{never}\n{text}");
    }
    let theme = sb_cli_core::theme::Theme::resolve(
        &sb_cli_core::theme::Palette::default(),
        sb_cli_core::theme::Profile::TrueColor,
    );
    let coloured =
        table(&Outcome::Nodes(vec![(NODES[0], parse(RESULT))])).render(&theme, true, None);
    for heading in ["Node", "Upload", "Download", "Latency"] {
        assert!(
            coloured.contains(&sb_term_ui::style::paint(
                &theme,
                Role::Muted,
                true,
                heading
            )),
            "{heading}: {coloured:?}"
        );
    }
    // The node count in the heading, muted.
    let nodes = Outcome::Nodes(vec![
        (NODES[0], parse(RESULT)),
        (NODES[1], Measured::Failed),
    ]);
    assert_eq!(
        heading(&nodes).render(&Theme::plain(), false, 4),
        "Speedtest  2 nodes\n----\n"
    );
    let text = rendered(&Outcome::Unavailable("digest mismatch".to_owned()));
    assert_eq!(
        text,
        "Skipped              Speedtest unavailable: digest mismatch"
    );
}
