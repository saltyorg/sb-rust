use super::*;

/// A fixture from tests/fixtures/deadsnakes (dpkg-query rows and
/// apt-cache policies in 22.04's formats, from sb-go's tests).
fn fixture(name: &str) -> String {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/deadsnakes")
        .join(name);
    std::fs::read_to_string(path).expect("fixture")
}

fn row(binary: &str, source: &str, status: &str, version: &str) -> PackageRow {
    PackageRow {
        binary: binary.to_owned(),
        source: source.to_owned(),
        status: status.to_owned(),
        version: version.to_owned(),
    }
}

/// The fixture's rows as sb-host's `package_list` reads them.
fn rows(text: &str) -> Vec<PackageRow> {
    text.lines()
        .map(|line| {
            let fields: Vec<&str> = line.split('\t').collect();
            row(fields[0], fields[1], fields[2].trim_end(), fields[3])
        })
        .collect()
}

/// sb-go's `TestParseInstalledLegacyPythonPackages`, plus a removed
/// (`un`) row without a version and an unrelated package.
#[test]
fn the_candidates_are_sb_gos() {
    let found = candidates(&rows(&fixture("dpkg-query.txt"))).expect("parse");
    let want = [
        "2to3.12",
        "idle-python3.12",
        "libpython3.12-stdlib:amd64",
        "libpython3.12t64:amd64",
        "python3.12",
        "python3.12-distutils",
    ];
    assert_eq!(
        found,
        want.map(|name| (name.to_owned(), "3.12.12-1+jammy1".to_owned()))
    );
}

/// sb-go's two refusals, with its line numbers.
#[test]
fn a_row_without_a_name_or_an_installed_version_is_refused() {
    let good = row("python3.13", "python3.13", "ii", "3.13.7-1");
    let nameless = row(" ", "python3.12", "ii", "3.12.12-1+jammy1");
    let error = candidates(&[good.clone(), nameless]).expect_err("refused");
    assert_eq!(
        error.to_string(),
        "parse installed packages: line 2: package name is empty"
    );
    let versionless = row("python3.12", "python3.12", "ii", " ");
    let error = candidates(&[versionless]).expect_err("refused");
    assert_eq!(
        error.to_string(),
        "parse installed packages: line 1: installed package version is empty"
    );
    let removed = row("python3.12", "python3.12", "rc", "");
    assert_eq!(candidates(&[good, removed]).expect("parse"), []);
}

/// sb-go's `TestLegacyDeadsnakesPackageMatchingIsIndependentOfManagedPython`,
/// and the edges of each prefix.
#[test]
fn the_package_rule_is_sb_gos() {
    let cases = [
        ("python3.12", "python3.12", true),
        ("python3.12-tk", "python3-stdlib-extensions", true),
        ("libpython3.12t64:amd64", "python3.12", true),
        ("idle-python3.12", "python3.12", true),
        ("2to3.12", "python3.12", true),
        ("python3.13", "python3.13", false),
        ("libpython3.13-stdlib:amd64", "python3.13", false),
        ("unrelated", "unrelated", false),
        ("python3.12:amd64", "other", true),
        ("python3.12x", "other", false),
        ("libpython3.12-dev:arm64", "other", true),
        ("idle-python3.12", "other", true),
        ("idle-python3.12-x", "other", true),
        ("idle-python3.12x", "other", false),
        ("xpython3.12", "other", false),
    ];
    for (binary, source, want) in cases {
        assert_eq!(legacy(binary, source), want, "{binary} {source}");
    }
}

/// The origins under the installed version, for each 22.04 fixture
/// (sb-go's `TestPolicyVersion*`).
#[test]
fn the_origins_are_read_under_the_installed_version_only() {
    let version = "3.12.12-1+jammy1";
    let cases = [
        ("policy-ppa.txt", true, false),
        ("policy-old-host.txt", true, false),
        ("policy-ambiguous.txt", true, true),
        ("policy-other-version.txt", false, true),
        ("policy-snapshot.txt", false, true),
        ("policy-vanished.txt", false, false),
    ];
    for (name, deadsnakes, other) in cases {
        assert_eq!(
            origins(&fixture(name), version),
            Some(Origins { deadsnakes, other }),
            "{name}"
        );
    }
    assert_eq!(
        origins(&fixture("policy-ppa.txt"), "3.12.10-1+jammy1"),
        None
    );
    assert_eq!(origins("", version), None);
}

/// sb-go lowercases the origin; a line that isn't a priority and an
/// origin is passed over.
#[test]
fn an_origin_is_matched_whatever_its_case() {
    let policy = " *** 1.0 500\n        500 HTTPS://PPA.LaunchpadContent.NET/DeadSnakes/PPA/ubuntu jammy/main\n  \n        \
                  not-a-number https://example.invalid\n        500\n";
    assert_eq!(
        origins(policy, "1.0"),
        Some(Origins {
            deadsnakes: true,
            other: false
        })
    );
}

/// sb-go's `TestLegacyDeadsnakesVersionSuffix`.
#[test]
fn the_version_suffix_is_sb_gos() {
    let cases = [
        ("3.12.12-1+jammy1", true),
        ("3.12.10-1+focal2", true),
        ("3.12.12-1ubuntu0.1", false),
        ("3.12.12-1+jammy", false),
        ("3.12.12-1+jammy1custom", false),
        ("99.0-1", false),
        ("1+jammy1+jammy22", true),
    ];
    for (version, want) in cases {
        assert_eq!(legacy_suffix(version), want, "{version}");
    }
}

/// The PPA alone, or no source left with the suffix; any other origin
/// keeps the package; an undescribed version is sb-go's error.
#[test]
fn a_package_is_deadsnakes_only_from_the_ppa_alone() {
    let version = "3.12.12-1+jammy1";
    let cases = [
        ("policy-ppa.txt", true),
        ("policy-old-host.txt", true),
        ("policy-vanished.txt", true),
        ("policy-ambiguous.txt", false),
        ("policy-other-version.txt", false),
        ("policy-snapshot.txt", false),
    ];
    for (name, want) in cases {
        let got = from_deadsnakes(&fixture(name), "python3.12", version).expect("policy");
        assert_eq!(got, want, "{name}");
    }
    let vanished = " *** 99.0-1 100\n        100 /var/lib/dpkg/status\n";
    assert!(!from_deadsnakes(vanished, "python3.12-tk", "99.0-1").expect("policy"));
    let error = from_deadsnakes(&fixture("policy-ppa.txt"), "python3.12", "3.12.0-1")
        .expect_err("undescribed");
    assert_eq!(
        error.to_string(),
        "apt policy for python3.12 does not describe installed version 3.12.0-1"
    );
}

/// Paths joined with ", ", each escaped: a name with a control
/// character can't forge a line (only root can make one there).
#[test]
fn leftover_files_are_named_escaped() {
    let left = RepositoriesError::Remain(vec![
        PathBuf::from("/etc/apt/sources.list.d/a.list"),
        PathBuf::from("/etc/apt/sources.list.d/evil\nname.list"),
    ]);
    assert_eq!(
        left.to_string(),
        "deadsnakes repository files remain after cleanup: \
         /etc/apt/sources.list.d/a.list, /etc/apt/sources.list.d/evil\\nname.list"
    );
}
