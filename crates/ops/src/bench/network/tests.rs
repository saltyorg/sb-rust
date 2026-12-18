use sb_term_ui::Table;

use super::*;
use crate::testing::NetworkFake;

/// [`super::online`] where its clients build (every test but the one
/// without CA certificates).
async fn online(endpoints: &Endpoints, token: &CancellationToken) -> Online {
    super::online(endpoints, token)
        .await
        .expect("the clients built")
}

/// [`super::isp`] where its client builds.
async fn isp(endpoints: &Endpoints, token: &CancellationToken) -> Isp {
    super::isp(endpoints, token)
        .await
        .expect("the client built")
}

/// Set in this test binary's child that runs without CA certificates:
/// the file it writes when its check ran.
const NO_CA_CHILD: &str = "SB_OPS_TEST_NO_CA_CHILD";

/// Without the system's CA certificates no request is made: both
/// checks say the bundle is missing (ops spec, decision 44), and the
/// row says so with the fix, in Problem, instead of `✗ Offline` and
/// `No ISP detected`. In a child of this test binary with
/// `SSL_CERT_FILE` an empty file, which rustls-native-certs reads
/// instead of the system's store
/// (<https://docs.rs/rustls-native-certs/0.8.5/rustls_native_certs/fn.load_native_certs.html>).
#[tokio::test]
async fn without_ca_certificates_the_checks_say_so() {
    if let Some(ran) = std::env::var_os(NO_CA_CHILD) {
        let fake = NetworkFake::start("ADDRESS\n", r#"{"org":"AS1 Example"}"#).expect("fake");
        let token = CancellationToken::new();
        assert_eq!(
            super::online(&fake.endpoints(), &token).await,
            Err(MissingCa)
        );
        assert_eq!(super::isp(&fake.endpoints(), &token).await, Err(MissingCa));
        assert!(fake.seen().is_empty(), "{:?}", fake.seen());
        std::fs::write(ran, "ran").expect("mark");
        return;
    }
    let dir = tempfile::tempdir().expect("dir");
    let (empty, ran) = (dir.path().join("empty.pem"), dir.path().join("ran"));
    std::fs::write(&empty, "").expect("empty bundle");
    let child = std::process::Command::new(std::env::current_exe().expect("test binary"))
        .args([
            "--exact",
            "bench::network::tests::without_ca_certificates_the_checks_say_so",
        ])
        .env(NO_CA_CHILD, &ran)
        .env("SSL_CERT_FILE", &empty)
        .env_remove("SSL_CERT_DIR")
        .output()
        .expect("child");
    assert!(
        child.status.success(),
        "{}\n{}",
        String::from_utf8_lossy(&child.stdout),
        String::from_utf8_lossy(&child.stderr)
    );
    assert!(ran.exists(), "the child's check didn't run");
}

/// The row for a missing bundle: the IPv4/IPv6 label, the sentence
/// with the fix, in Problem; nothing about being offline.
#[test]
fn the_missing_bundle_is_one_problem_row() {
    use sb_cli_core::theme::{Palette, Profile, Theme};
    let theme = Theme::resolve(&Palette::default(), Profile::TrueColor);
    let mut table = Table::ruled(Vec::<String>::new());
    table.row(missing_ca_row());
    let text = table.render(&theme, true, None);
    let said = format!("Not checked: {}", sb_cli_core::tls::MISSING_CA);
    assert!(
        text.contains(&sb_term_ui::style::paint(
            &theme,
            Role::Problem,
            true,
            &said
        )),
        "{text:?}"
    );
    assert!(text.contains("IPv4/IPv6"), "{text:?}");
    assert!(
        !text.contains("Offline") && !text.contains("No ISP"),
        "{text:?}"
    );
}

fn rendered(rows: Vec<[Cell; 2]>) -> String {
    let mut table = Table::spanning("System");
    for row in rows {
        table.row(row);
    }
    table.render(&sb_cli_core::theme::Theme::plain(), false, None)
}

fn fields(
    org: Option<&str>,
    city: Option<&str>,
    country: Option<&str>,
    region: Option<&str>,
) -> Isp {
    let text = |value: Option<&str>| value.map(str::to_owned);
    Isp {
        org: text(org),
        city: text(city),
        country: text(country),
        region: text(region),
    }
}

#[test]
fn the_rows_follow_bench_sh() {
    let text = rendered(rows(
        Online {
            v4: true,
            v6: false,
        },
        &fields(
            Some("AS1 Example"),
            Some("Falkenstein"),
            Some("DE"),
            Some("Saxony"),
        ),
    ));
    for line in [
        "│ IPv4/IPv6    │ ✓ Online / ✗ Offline │",
        "│ Organization │ AS1 Example          │",
        "│ Location     │ Falkenstein / DE     │",
        "│ Region       │ Saxony               │",
    ] {
        assert!(text.contains(line), "{line}\n{text}");
    }
    assert!(!text.contains("No ISP detected"), "{text}");
}

#[test]
fn without_an_organization_region_says_no_isp() {
    let text = rendered(rows(
        Online::default(),
        &fields(None, Some("x"), None, Some("y")),
    ));
    assert!(text.contains("✗ Offline / ✗ Offline"), "{text}");
    assert!(!text.contains("Organization"), "{text}");
    // Location needs both the city and the country.
    assert!(!text.contains("Location"), "{text}");
    assert!(text.contains("│ Region    │ y "), "{text}");
    assert!(text.contains("│ Region    │ No ISP detected "), "{text}");
}

#[test]
fn the_connectivity_cell_is_coloured_by_both_families() {
    let role = |online| rows(online, &Isp::default())[0][1].clone();
    let colour = |online| {
        let mut table = Table::new(["a", "b"]);
        table.row([Cell::new("x"), role(online)]);
        let theme = sb_cli_core::theme::Theme::resolve(
            &sb_cli_core::theme::Palette::default(),
            sb_cli_core::theme::Profile::TrueColor,
        );
        (table.render(&theme, true, None), theme)
    };
    for (online, role) in [
        (Online { v4: true, v6: true }, Role::Ok),
        (
            Online {
                v4: true,
                v6: false,
            },
            Role::Warn,
        ),
        (
            Online {
                v4: false,
                v6: false,
            },
            Role::Problem,
        ),
    ] {
        let (text, theme) = colour(online);
        let expected = format!("{} / {}", state(online.v4), state(online.v6));
        assert!(
            text.contains(&sb_term_ui::style::paint(&theme, role, true, &expected)),
            "{role:?}: {text:?}"
        );
    }
}

#[test]
fn production_asks_the_real_services_over_https() {
    let endpoints = Endpoints::production("sb/test");
    assert_eq!(endpoints.v4, "https://icanhazip.com");
    assert_eq!(endpoints.v6, "https://icanhazip.com");
    assert_eq!(endpoints.ipinfo, "https://ipinfo.io/json");
    assert!(!endpoints.http);
    assert_eq!(endpoints.user_agent, "sb/test");
}

#[tokio::test]
async fn each_family_asks_its_own_address() {
    let fake = NetworkFake::start("ADDRESS\n", r#"{"org":"AS1 Example"}"#).expect("fake");
    let online = online(&fake.endpoints(), &CancellationToken::new()).await;
    assert_eq!(online, Online { v4: true, v6: true });
    let seen = fake.seen();
    assert!(
        seen.iter().any(|seen| seen.path == "/" && seen.v6),
        "{seen:?}"
    );
    assert!(
        seen.iter().any(|seen| seen.path == "/" && !seen.v6),
        "{seen:?}"
    );
    assert!(
        seen.iter()
            .all(|seen| seen.user_agent.as_deref() == Some("sb/test"))
    );
}

#[tokio::test]
async fn an_empty_answer_or_no_server_is_offline() {
    let fake = NetworkFake::start("\n\n", "{}").expect("fake");
    assert_eq!(
        online(&fake.endpoints(), &CancellationToken::new()).await,
        Online::default()
    );
    let mut endpoints = fake.endpoints();
    drop(fake);
    endpoints.v4 = endpoints.ipinfo.clone();
    assert_eq!(
        online(&endpoints, &CancellationToken::new()).await,
        Online::default()
    );
    assert_eq!(
        isp(&endpoints, &CancellationToken::new()).await,
        Isp::default()
    );
}

#[tokio::test]
async fn https_only_refuses_a_plain_http_service() {
    let fake = NetworkFake::start("ADDRESS\n", r#"{"org":"AS1"}"#).expect("fake");
    let endpoints = Endpoints {
        http: false,
        ..fake.endpoints()
    };
    assert_eq!(
        online(&endpoints, &CancellationToken::new()).await,
        Online::default()
    );
    assert_eq!(fake.seen(), Vec::new());
}

#[tokio::test]
async fn ipinfo_gives_its_four_fields_and_nothing_else() {
    let fake = NetworkFake::start(
        "x",
        r#"{"ip":"ADDRESS","hostname":"h","city":"Falkenstein","region":"Saxony",
                "country":"DE","loc":"1,2","org":"AS1 Example","postal":"1","timezone":"t"}"#,
    )
    .expect("fake");
    assert_eq!(
        isp(&fake.endpoints(), &CancellationToken::new()).await,
        Isp {
            org: Some("AS1 Example".to_owned()),
            city: Some("Falkenstein".to_owned()),
            country: Some("DE".to_owned()),
            region: Some("Saxony".to_owned()),
        }
    );
    // Newlines alone are nothing; spaces are text, as `-n` has it.
    let fake = NetworkFake::start("x", r#"{"org":"\n","city":"c","region":"  "}"#).expect("fake");
    assert_eq!(
        isp(&fake.endpoints(), &CancellationToken::new()).await,
        Isp {
            city: Some("c".to_owned()),
            region: Some("  ".to_owned()),
            ..Isp::default()
        }
    );
    let fake = NetworkFake::start("x", "rate limited").expect("fake");
    assert_eq!(
        isp(&fake.endpoints(), &CancellationToken::new()).await,
        Isp::default()
    );
}

#[tokio::test]
async fn spaces_answer_online_and_a_long_answer_is_refused() {
    let fake = NetworkFake::start("  \n", "{}").expect("fake");
    assert_eq!(
        online(&fake.endpoints(), &CancellationToken::new()).await,
        Online { v4: true, v6: true }
    );
    let long = "x".repeat(MAX_ANSWER + 1);
    let fake = NetworkFake::start(&long, &format!(r#"{{"org":"{long}"}}"#)).expect("fake");
    assert_eq!(
        online(&fake.endpoints(), &CancellationToken::new()).await,
        Online::default()
    );
    assert_eq!(
        isp(&fake.endpoints(), &CancellationToken::new()).await,
        Isp::default()
    );
    let fits = "x".repeat(MAX_ANSWER);
    let fake = NetworkFake::start(&fits, "{}").expect("fake");
    assert_eq!(
        online(&fake.endpoints(), &CancellationToken::new()).await,
        Online { v4: true, v6: true }
    );
}

#[tokio::test]
async fn a_cancelled_check_asks_nothing() {
    let fake = NetworkFake::start("ADDRESS\n", r#"{"org":"AS1"}"#).expect("fake");
    let token = CancellationToken::new();
    token.cancel();
    assert_eq!(online(&fake.endpoints(), &token).await, Online::default());
    assert_eq!(isp(&fake.endpoints(), &token).await, Isp::default());
}
