use super::*;
use crate::http::Proxy;
use crate::testing::{Answer, Fake};

/// `Debug` shows the client and the base URL; the backoff, a closure,
/// is left out.
#[test]
fn a_checks_debug_leaves_the_backoff_out() {
    let http = Http::new(&Proxy::Off, Duration::from_secs(5)).expect("client");
    let backoff = |_: u32| Duration::ZERO;
    let check = Check {
        http: &http,
        base_url: "https://api.example.com/client/v4/",
        backoff: &backoff,
    };
    let shown = format!("{check:?}");
    assert!(shown.starts_with("Check { http: Http"), "{shown}");
    assert!(
        shown.ends_with(", base_url: \"https://api.example.com/client/v4/\", .. }"),
        "{shown}"
    );
}

const ZONES: &str =
    r#"{"success":true,"errors":[],"result":[{"id":"z1","name":"example.com","status":"active"}]}"#;
const NO_ZONES: &str = r#"{"success":true,"errors":[],"result":[]}"#;
const SSL_FULL: &str = r#"{"success":true,"errors":[],"result":{"id":"ssl","value":"full"}}"#;
const DENIED: &str = r#"{"success":false,"errors":[{"code":9109,"message":"Unauthorized to access requested resource"}]}"#;

fn token() -> Credentials {
    Credentials::Token("not-a-real-token".into())
}

fn global() -> Credentials {
    Credentials::Global {
        key: "not-a-real-key".into(),
        email: "seed@example.com".into(),
    }
}

fn no_wait(_: u32) -> Duration {
    Duration::ZERO
}

async fn run(fake: &Fake, credentials: &Credentials, domain: &str) -> Result<(), String> {
    let http = Http::new(&Proxy::Off, Duration::from_secs(5)).expect("client");
    let base = format!("{}/client/v4/", fake.url());
    check(
        &Check {
            http: &http,
            base_url: &base,
            backoff: &no_wait,
        },
        credentials,
        domain,
    )
    .await
}

fn healthy(fake: &Fake) {
    fake.script("/client/v4/zones", Answer::json(200, ZONES));
    fake.script(
        "/client/v4/zones/z1/settings/ssl",
        Answer::json(200, SSL_FULL),
    );
}

#[tokio::test]
async fn a_scoped_token_with_a_good_zone_passes() {
    let fake = Fake::start().expect("fake");
    healthy(&fake);
    assert_eq!(run(&fake, &token(), "app.example.com").await, Ok(()));
    let seen = fake.seen();
    let targets: Vec<&str> = seen.iter().map(|s| s.target.as_str()).collect();
    assert_eq!(
        targets,
        [
            "/client/v4/zones?name=example.com",
            "/client/v4/zones/z1/settings/ssl"
        ]
    );
    assert_eq!(
        seen[0].header("authorization"),
        Some("Bearer not-a-real-token")
    );
    assert_eq!(seen[0].header("x-auth-key"), None);
}

/// A global key's `GET /user` goes with the zone lookup, the SSL
/// lookup after both (the two at once arrive in either order).
#[tokio::test]
async fn a_global_key_checks_the_user_with_the_zone() {
    let fake = Fake::start().expect("fake");
    fake.script(
        "/client/v4/user",
        Answer::json(200, r#"{"success":true,"result":{"id":"u"}}"#),
    );
    healthy(&fake);
    assert_eq!(run(&fake, &global(), "example.com").await, Ok(()));
    let seen = fake.seen();
    let mut first: Vec<&str> = seen[..2].iter().map(|s| s.target.as_str()).collect();
    first.sort_unstable();
    assert_eq!(
        first,
        ["/client/v4/user", "/client/v4/zones?name=example.com"]
    );
    let user = seen
        .iter()
        .find(|s| s.target == "/client/v4/user")
        .expect("user");
    assert_eq!(user.header("x-auth-key"), Some("not-a-real-key"));
    assert_eq!(user.header("x-auth-email"), Some("seed@example.com"));
    assert_eq!(user.header("authorization"), None);
    assert_eq!(seen.len(), 3);
    assert_eq!(seen[2].target, "/client/v4/zones/z1/settings/ssl");
}

/// A refused key is the failure, whatever the zone lookup sent beside
/// it found; the SSL lookup isn't made.
#[tokio::test]
async fn a_refused_global_key_says_so() {
    let fake = Fake::start().expect("fake");
    fake.script("/client/v4/user", Answer::json(403, r#"{"success":false,"errors":[{"code":9103,"message":"Unknown X-Auth-Key or X-Auth-Email"}]}"#));
    healthy(&fake);
    assert_eq!(
        run(&fake, &global(), "example.com").await,
        Err("cloudflare Global API key verification failed: HTTP 403 Forbidden: Unknown X-Auth-Key or X-Auth-Email (9103)".into())
    );
    let seen = fake.seen();
    assert!(
        seen.iter()
            .all(|s| s.target == "/client/v4/user"
                || s.target == "/client/v4/zones?name=example.com"),
        "{seen:?}"
    );
    assert_eq!(
        seen[..]
            .iter()
            .filter(|s| s.target == "/client/v4/user")
            .count(),
        1
    );
}

/// A global key with a domain that has no zone: the key's answer
/// first, then the domain's refusal, and no zone lookup (sb-go's
/// order).
#[tokio::test]
async fn a_global_key_with_no_zone_is_checked_first() {
    let fake = Fake::start().expect("fake");
    fake.script("/client/v4/user", Answer::json(403, DENIED));
    assert_eq!(
        run(&fake, &global(), "").await,
        Err("cloudflare Global API key verification failed: HTTP 403 Forbidden: Unauthorized to access requested resource (9109)".into())
    );
    let fake = Fake::start().expect("fake");
    fake.script("/client/v4/user", Answer::json(200, "{}"));
    healthy(&fake);
    assert_eq!(
        run(&fake, &global(), "").await,
        Err("empty domain name".into())
    );
    let seen = fake.seen();
    let targets: Vec<&str> = seen.iter().map(|s| s.target.as_str()).collect();
    assert_eq!(targets, ["/client/v4/user"]);
}

/// `check` with a global key while `/user`'s answer is held until the
/// zone lookup has been sent too, then let go: the zone's answer comes
/// first. Whether both were in flight at once, and the outcome.
async fn user_answering_last(fake: &Fake) -> (bool, Result<(), String>) {
    let both_sent = async {
        let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
        let sent = loop {
            let seen = fake.seen();
            if seen.iter().any(|s| s.target == "/client/v4/user")
                && seen
                    .iter()
                    .any(|s| s.target.starts_with("/client/v4/zones?"))
            {
                break true;
            }
            if tokio::time::Instant::now() > deadline {
                break false;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        };
        fake.release();
        sent
    };
    let credentials = global();
    tokio::join!(both_sent, run(fake, &credentials, "example.com"))
}

/// The key's failure is the one reported, though the zone lookup's
/// failure came back first (sb-go's order: the key, then the zone).
#[tokio::test]
async fn a_refused_key_answering_last_is_still_the_failure() {
    let fake = Fake::start().expect("fake");
    fake.script(
        "/client/v4/user",
        Answer::json(403, r#"{"success":false,"errors":[{"code":9103,"message":"Unknown X-Auth-Key or X-Auth-Email"}]}"#).held(),
    );
    fake.script("/client/v4/zones", Answer::json(403, DENIED));
    let (both_sent, result) = user_answering_last(&fake).await;
    assert!(both_sent, "{:?}", fake.seen());
    assert_eq!(
        result,
        Err("cloudflare Global API key verification failed: HTTP 403 Forbidden: Unknown X-Auth-Key or X-Auth-Email (9103)".into())
    );
}

/// A key that passes, answering last: the zone lookup's failure is
/// then the one reported, and with a zone that passes the SSL lookup
/// follows only after the key's answer.
#[tokio::test]
async fn a_key_answering_last_lets_the_zone_answer_count() {
    let fake = Fake::start().expect("fake");
    fake.script("/client/v4/user", Answer::json(200, "{}").held());
    fake.script("/client/v4/zones", Answer::json(200, NO_ZONES));
    let (both_sent, result) = user_answering_last(&fake).await;
    assert!(both_sent, "{:?}", fake.seen());
    let err = result.expect_err("no zone");
    assert!(
        err.starts_with("Cloudflare zone lookup failed: zone example.com was not returned for these credentials\n  Fix the Global API Key configuration:"),
        "{err}"
    );
    let fake = Fake::start().expect("fake");
    fake.script("/client/v4/user", Answer::json(200, "{}").held());
    healthy(&fake);
    let (both_sent, result) = user_answering_last(&fake).await;
    assert!(both_sent, "{:?}", fake.seen());
    assert_eq!(result, Ok(()));
    let seen = fake.seen();
    assert_eq!(seen.len(), 3);
    assert_eq!(seen[2].target, "/client/v4/zones/z1/settings/ssl");
}

#[tokio::test]
async fn a_zone_lookup_failure_gives_the_tokens_guidance() {
    let fake = Fake::start().expect("fake");
    fake.script("/client/v4/zones", Answer::json(403, DENIED));
    assert_eq!(
        run(&fake, &token(), "example.com").await,
        Err("Cloudflare zone lookup failed: HTTP 403 Forbidden: Unauthorized to access requested resource (9109)\n  Fix the scoped token in the Cloudflare dashboard:\n  1. For an account-owned token, select the account and open Manage Account → Account API Tokens.\n     For a user-owned token, open My Profile → API Tokens.\n  2. Find the token used by Saltbox and select Edit.\n  3. Add or correct DNS and Zones → Zone → Read.\n  4. Under Zone Resources, select Include → Specific zone → example.com.\n  5. Save the token and rerun the command.\n  Full instructions: https://docs.saltbox.dev/reference/domain/#alternative-scoped-api-token".into())
    );
}

#[tokio::test]
async fn a_missing_zone_gives_the_global_keys_guidance() {
    let fake = Fake::start().expect("fake");
    fake.script("/client/v4/user", Answer::json(200, "{}"));
    fake.script("/client/v4/zones", Answer::json(200, NO_ZONES));
    assert_eq!(
        run(&fake, &global(), "example.com").await,
        Err("Cloudflare zone lookup failed: zone example.com was not returned for these credentials\n  Fix the Global API Key configuration:\n  1. Open User Profile → API Tokens in the Cloudflare dashboard.\n  2. In API Keys, find Global API Key and select View.\n  3. Confirm cloudflare.api in accounts.yml contains that key.\n  4. Confirm cloudflare.email contains the email for the same Cloudflare user.\n  5. Confirm that user has access to the example.com zone.\n  6. Save accounts.yml and rerun the command.\n  Full instructions: https://docs.saltbox.dev/reference/domain/#preferred-global-api-key".into())
    );
}

#[tokio::test]
async fn an_ssl_lookup_failure_names_the_zone_settings() {
    let fake = Fake::start().expect("fake");
    fake.script("/client/v4/zones", Answer::json(200, ZONES));
    fake.script(
        "/client/v4/zones/z1/settings/ssl",
        Answer::json(403, DENIED),
    );
    let err = run(&fake, &token(), "example.com")
        .await
        .expect_err("fails");
    assert!(
        err.starts_with("Cloudflare SSL/TLS mode lookup failed: HTTP 403 Forbidden: Unauthorized"),
        "{err}"
    );
    assert!(
        err.contains("  3. Add or correct DNS and Zones → Zone Settings → Read.\n"),
        "{err}"
    );
}

/// Flexible or off isn't compatible with Saltbox (sb-go's text, run
/// together as sb-go writes it).
#[tokio::test]
async fn flexible_or_off_ssl_is_refused() {
    for mode in ["flexible", "off"] {
        let fake = Fake::start().expect("fake");
        fake.script("/client/v4/zones", Answer::json(200, ZONES));
        fake.script(
            "/client/v4/zones/z1/settings/ssl",
            Answer::json(
                200,
                format!(r#"{{"success":true,"result":{{"id":"ssl","value":"{mode}"}}}}"#),
            ),
        );
        assert_eq!(
            run(&fake, &token(), "example.com").await,
            Err(format!(
                "incompatible SSL/TLS mode detected: '{mode}'\n  This SSL/TLS mode is not compatible with Saltbox.  Please update your Cloudflare settings:  1. Log in to your Cloudflare dashboard  2. Go to the SSL/TLS section for domain 'example.com'  3. Change the encryption mode to 'Full' or 'Full (strict)'  4. Save your changes"
            )),
            "{mode}"
        );
    }
}

/// The zone is the registrable domain, the private section included.
#[tokio::test]
async fn the_zone_is_the_registrable_domain() {
    for (domain, zone) in [
        ("a.b.example.co.uk", "example.co.uk"),
        ("me.github.io", "me.github.io"),
    ] {
        let fake = Fake::start().expect("fake");
        healthy(&fake);
        let _ = run(&fake, &token(), domain).await;
        assert_eq!(
            fake.seen()[0].target,
            format!("/client/v4/zones?name={zone}"),
            "{domain}"
        );
    }
}

/// A 429's named delay reaches the retry: `Retry-After-Ms` is waited,
/// and the backoff isn't asked.
#[tokio::test]
async fn a_named_delay_is_taken_from_the_answer() {
    let fake = Fake::start().expect("fake");
    fake.script(
        "/client/v4/zones",
        Answer::json(429, "{}").header("retry-after-ms", "1"),
    );
    healthy(&fake);
    let asked = std::sync::atomic::AtomicUsize::new(0);
    let backoff = |_: u32| {
        asked.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        Duration::ZERO
    };
    let http = Http::new(&Proxy::Off, Duration::from_secs(5)).expect("client");
    let base = format!("{}/client/v4/", fake.url());
    let check = Check {
        http: &http,
        base_url: &base,
        backoff: &backoff,
    };
    assert_eq!(super::check(&check, &token(), "example.com").await, Ok(()));
    assert_eq!(fake.seen().len(), 3, "the retry, then the SSL setting");
    assert_eq!(asked.load(std::sync::atomic::Ordering::SeqCst), 0);
}

/// cloudflare-go's retries: two more attempts on 408, 409, 429 and 5xx.
#[tokio::test]
async fn retries_take_two_more_attempts() {
    let fake = Fake::start().expect("fake");
    fake.script("/client/v4/zones", Answer::json(503, "{}"));
    fake.script("/client/v4/zones", Answer::json(429, "{}"));
    fake.script("/client/v4/zones", Answer::json(200, ZONES));
    fake.script(
        "/client/v4/zones/z1/settings/ssl",
        Answer::json(200, SSL_FULL),
    );
    assert_eq!(run(&fake, &token(), "example.com").await, Ok(()));
    assert_eq!(fake.seen().len(), 4);
    let fake = Fake::start().expect("fake");
    fake.script("/client/v4/zones", Answer::json(500, "{}"));
    let err = run(&fake, &token(), "example.com")
        .await
        .expect_err("fails");
    assert!(
        err.starts_with("Cloudflare zone lookup failed: HTTP 500 Internal Server Error\n"),
        "{err}"
    );
    assert_eq!(fake.seen().len(), 3);
    for status in [408, 409] {
        let fake = Fake::start().expect("fake");
        fake.script("/client/v4/zones", Answer::json(status, "{}"));
        let _ = run(&fake, &token(), "example.com").await;
        assert_eq!(fake.seen().len(), 3, "{status}");
    }
}

#[tokio::test]
async fn other_failures_are_not_retried() {
    let fake = Fake::start().expect("fake");
    fake.script("/client/v4/zones", Answer::json(404, "{}"));
    let _ = run(&fake, &token(), "example.com").await;
    assert_eq!(fake.seen().len(), 1);
}

/// `x-should-retry` wins over the status, either way.
#[tokio::test]
async fn x_should_retry_decides() {
    let fake = Fake::start().expect("fake");
    fake.script(
        "/client/v4/zones",
        Answer::json(503, "{}").header("x-should-retry", "false"),
    );
    let _ = run(&fake, &token(), "example.com").await;
    assert_eq!(fake.seen().len(), 1);
    let fake = Fake::start().expect("fake");
    fake.script(
        "/client/v4/zones",
        Answer::json(400, "{}").header("x-should-retry", "true"),
    );
    let _ = run(&fake, &token(), "example.com").await;
    assert_eq!(fake.seen().len(), 3);
}

/// A timed-out attempt is a connection error: retried, then the
/// guidance follows the transport error. The retries are counted on
/// the client's side, by the backoff it asks before each one: the
/// fake counts an attempt only once its request reaches the handler,
/// which a loaded host can delay past the attempt's timeout.
#[tokio::test]
async fn a_hung_lookup_times_out_after_its_retries() {
    let counts = std::sync::Mutex::new(Vec::new());
    let record = |count: u32| {
        counts.lock().expect("lock").push(count);
        Duration::ZERO
    };
    let fake = Fake::start().expect("fake");
    fake.script("/client/v4/zones", Answer::json(200, ZONES).held());
    let http = Http::new(&Proxy::Off, Duration::from_millis(200)).expect("client");
    let base = format!("{}/client/v4/", fake.url());
    let err = check(
        &Check {
            http: &http,
            base_url: &base,
            backoff: &record,
        },
        &token(),
        "example.com",
    )
    .await
    .expect_err("fails");
    assert!(err.starts_with("Cloudflare zone lookup failed: "), "{err}");
    assert!(err.contains("timed out"), "{err}");
    assert!(err.contains("\n  Fix the scoped token"), "{err}");
    assert_eq!(*counts.lock().expect("lock"), [0, 1]);
}

/// The key and token never appear in a result, even when echoed.
#[tokio::test]
async fn credentials_are_never_shown() {
    let fake = Fake::start().expect("fake");
    fake.script(
        "/client/v4/user",
        Answer::json(
            403,
            r#"{"errors":[{"code":1,"message":"bad key not-a-real-key"}]}"#,
        ),
    );
    let err = run(&fake, &global(), "example.com")
        .await
        .expect_err("fails");
    assert!(!err.contains("not-a-real-key"), "{err}");
    assert!(err.contains("[REDACTED]"), "{err}");
    let fake = Fake::start().expect("fake");
    fake.script(
        "/client/v4/zones",
        Answer::json(
            403,
            r#"{"errors":[{"code":1,"message":"token not-a-real-token"}]}"#,
        ),
    );
    let err = run(&fake, &token(), "example.com")
        .await
        .expect_err("fails");
    assert!(!err.contains("not-a-real-token"), "{err}");
    assert_eq!(format!("{:?}", token()), "Credentials::Token");
}

#[test]
fn the_retry_delay_follows_cloudflare_go() {
    let headers = |pairs: &[(&str, &str)]| {
        let mut map = reqwest::header::HeaderMap::new();
        for (name, value) in pairs {
            map.insert(
                reqwest::header::HeaderName::from_bytes(name.as_bytes()).expect("name"),
                reqwest::header::HeaderValue::from_str(value).expect("value"),
            );
        }
        map
    };
    let fixed = |_: u32| Duration::from_secs(99);
    assert_eq!(
        retry_delay(Some(&headers(&[("retry-after-ms", "250")])), 0, &fixed),
        Duration::from_millis(250)
    );
    assert_eq!(
        retry_delay(Some(&headers(&[("retry-after", "1.5")])), 0, &fixed),
        Duration::from_millis(1500)
    );
    assert_eq!(
        retry_delay(
            Some(&headers(&[("retry-after-ms", "100"), ("retry-after", "9")])),
            0,
            &fixed
        ),
        Duration::from_millis(100)
    );
    assert_eq!(
        retry_delay(Some(&headers(&[("retry-after", "-3")])), 0, &fixed),
        Duration::ZERO
    );
    assert_eq!(
        retry_delay(
            Some(&headers(&[(
                "retry-after",
                "Mon, 01 Jan 2001 00:00:00 GMT"
            )])),
            0,
            &fixed
        ),
        Duration::ZERO
    );
    assert_eq!(
        retry_delay(Some(&headers(&[("retry-after", "soon")])), 1, &fixed),
        Duration::from_secs(99)
    );
    assert_eq!(retry_delay(None, 1, &fixed), Duration::from_secs(99));
}

#[test]
fn the_backoff_doubles_to_eight_seconds_less_jitter() {
    for (count, full) in [(0, 500), (1, 1000), (2, 2000), (4, 8000), (10, 8000)] {
        let delay = backoff(count);
        let full = Duration::from_millis(full);
        assert!(delay <= full && delay > full * 3 / 4, "{count}: {delay:?}");
    }
}

/// cloudflare-go's `WithBaseURL` adds a trailing slash to a path that
/// lacks one, so its last segment stays.
#[test]
fn the_base_url_gets_a_trailing_slash() {
    assert_eq!(
        base_url("http://127.0.0.1:9/client/v4"),
        "http://127.0.0.1:9/client/v4/"
    );
    assert_eq!(
        base_url("http://127.0.0.1:9/client/v4/"),
        "http://127.0.0.1:9/client/v4/"
    );
    assert_eq!(base_url("http://127.0.0.1:9"), "http://127.0.0.1:9");
    assert_eq!(base_url("not a url"), "not a url");
}

#[tokio::test]
async fn a_base_url_without_its_slash_still_reaches_v4() {
    let fake = Fake::start().expect("fake");
    healthy(&fake);
    let http = Http::new(&Proxy::Off, Duration::from_secs(5)).expect("client");
    let base = base_url(&format!("{}/client/v4", fake.url()));
    let result = check(
        &Check {
            http: &http,
            base_url: &base,
            backoff: &no_wait,
        },
        &token(),
        "example.com",
    )
    .await;
    assert_eq!(result, Ok(()));
}

/// x/net's `EffectiveTLDPlusOne`: empty labels and addresses refused
/// before any request, in its words.
#[tokio::test]
async fn a_domain_without_a_zone_is_refused() {
    let fake = Fake::start().expect("fake");
    assert_eq!(
        run(&fake, &token(), "").await,
        Err("empty domain name".into())
    );
    for (domain, reason) in [
        ("co.uk", "cannot derive eTLD+1 for domain \"co.uk\""),
        ("192.0.2.4", "cannot derive eTLD+1 for domain \"192.0.2.4\""),
        ("::1", "cannot derive eTLD+1 for domain \"::1\""),
        ("example.com.", "empty label in domain \"example.com.\""),
        (".example.com", "empty label in domain \".example.com\""),
        ("a..example.com", "empty label in domain \"a..example.com\""),
    ] {
        assert_eq!(
            run(&fake, &token(), domain).await,
            Err(format!(
                "invalid domain format: {domain}: publicsuffix: {reason}"
            )),
            "{domain}"
        );
    }
    assert_eq!(fake.seen(), [] as [crate::testing::Seen; 0]);
}

/// The domain and zone are echoed escaped (the file is group-writable).
#[tokio::test]
async fn the_domain_is_echoed_escaped() {
    let fake = Fake::start().expect("fake");
    fake.script("/client/v4/zones", Answer::json(200, NO_ZONES));
    let err = run(&fake, &token(), "a.exa\u{1b}[31mmple.com")
        .await
        .expect_err("fails");
    assert!(!err.contains('\u{1b}'), "{err}");
    assert!(
        err.contains("zone exa\\u{1b}[31mmple.com was not returned"),
        "{err}"
    );
    let err = run(&fake, &token(), "\u{7}").await.expect_err("fails");
    assert!(!err.contains('\u{7}'), "{err}");
}

/// A success that isn't JSON doesn't pass: cloudflare-go fails to
/// decode it.
#[tokio::test]
async fn a_success_that_is_not_json_fails() {
    let fake = Fake::start().expect("fake");
    fake.script("/client/v4/zones", Answer::json(200, ZONES));
    fake.script(
        "/client/v4/zones/z1/settings/ssl",
        Answer::new(200, "<html>ok</html>"),
    );
    let err = run(&fake, &token(), "example.com")
        .await
        .expect_err("fails");
    assert!(
        err.starts_with("Cloudflare SSL/TLS mode lookup failed: the answer isn't JSON\n"),
        "{err}"
    );
}

/// The backoff hears each retry's count (0, then 1); a named delay
/// replaces it.
#[tokio::test]
async fn the_backoff_is_asked_per_retry() {
    let counts = std::sync::Mutex::new(Vec::new());
    let record = |count: u32| {
        counts.lock().expect("lock").push(count);
        Duration::ZERO
    };
    let fake = Fake::start().expect("fake");
    fake.script("/client/v4/zones", Answer::json(503, "{}"));
    let http = Http::new(&Proxy::Off, Duration::from_secs(5)).expect("client");
    let base = format!("{}/client/v4/", fake.url());
    let _ = check(
        &Check {
            http: &http,
            base_url: &base,
            backoff: &record,
        },
        &token(),
        "example.com",
    )
    .await;
    assert_eq!(*counts.lock().expect("lock"), [0, 1]);
    // A minute's backoff isn't waited for when the answer names 1 ms.
    let fake = Fake::start().expect("fake");
    fake.script(
        "/client/v4/zones",
        Answer::json(503, "{}").header("retry-after-ms", "1"),
    );
    let base = format!("{}/client/v4/", fake.url());
    let minute = |_: u32| Duration::from_secs(60);
    let started = std::time::Instant::now();
    let _ = check(
        &Check {
            http: &http,
            base_url: &base,
            backoff: &minute,
        },
        &token(),
        "example.com",
    )
    .await;
    assert!(started.elapsed() < Duration::from_secs(10));
    assert_eq!(fake.seen().len(), 3);
}

/// A loopback address nothing listens on, with the socket that holds its
/// port: bound and never listening, so a connect to it is refused
/// (connect(2), `ECONNREFUSED`: "no one listening on the remote
/// address", <https://man7.org/linux/man-pages/man2/connect.2.html>) and,
/// while the caller keeps the socket, no other test's server can be given
/// the port, as a port bound and freed again could be. tokio's `TcpSocket`
/// binds without listening
/// (<https://docs.rs/tokio/1.54.1/tokio/net/struct.TcpSocket.html#method.bind>);
/// std's `TcpListener::bind` always listens. The port stays held because
/// the socket has no `SO_REUSEADDR` (tokio's `TcpSocket` leaves it off),
/// and Linux lets a second socket share the address only when both set it
/// (socket(7), <https://man7.org/linux/man-pages/man7/socket.7.html>);
/// the assertion below checks it.
fn refused() -> (tokio::net::TcpSocket, std::net::SocketAddr) {
    let socket = tokio::net::TcpSocket::new_v4().expect("socket");
    socket
        .bind(std::net::SocketAddr::from((
            std::net::Ipv4Addr::LOCALHOST,
            0,
        )))
        .expect("bind");
    let addr = socket.local_addr().expect("addr");
    // The port is held: nothing else can bind it while the socket lives.
    let second = std::net::TcpListener::bind(addr).map(|_| ());
    assert_eq!(
        second.map_err(|e| e.kind()),
        Err(std::io::ErrorKind::AddrInUse),
        "{addr} not held"
    );
    (socket, addr)
}

/// A refused connection is a transport error, followed by the guidance.
#[tokio::test]
async fn a_refused_connection_gives_the_guidance() {
    let (_held, addr) = refused();
    let base = format!("http://{addr}/client/v4/");
    let http = Http::new(&Proxy::Off, Duration::from_secs(5)).expect("client");
    let err = check(
        &Check {
            http: &http,
            base_url: &base,
            backoff: &no_wait,
        },
        &token(),
        "example.com",
    )
    .await
    .expect_err("fails");
    assert!(err.starts_with("Cloudflare zone lookup failed: "), "{err}");
    assert!(err.contains("\n  Fix the scoped token"), "{err}");
}

/// Go's float handling of a named delay: `inf` (and a value past
/// Go's Duration) is 0 on amd64; `1e400` doesn't parse, so the backoff
/// decides; a future date waits until then.
#[test]
fn extreme_named_delays_follow_go() {
    let headers = |value: &str| {
        let mut map = HeaderMap::new();
        map.insert(
            "retry-after",
            reqwest::header::HeaderValue::from_str(value).expect("value"),
        );
        map
    };
    let fixed = |_: u32| Duration::from_secs(7);
    assert_eq!(
        retry_delay(Some(&headers("inf")), 0, &fixed),
        Duration::ZERO
    );
    assert_eq!(
        retry_delay(Some(&headers("1e300")), 0, &fixed),
        Duration::ZERO
    );
    assert_eq!(
        retry_delay(Some(&headers("1e400")), 0, &fixed),
        Duration::from_secs(7)
    );
    let later = jiff::Timestamp::now() + jiff::SignedDuration::from_secs(30);
    let date = jiff::fmt::rfc2822::DateTimePrinter::new()
        .timestamp_to_rfc9110_string(&later)
        .expect("date");
    let delay = retry_delay(Some(&headers(&date)), 0, &fixed);
    assert!(
        delay > Duration::from_secs(25) && delay <= Duration::from_secs(30),
        "{delay:?}"
    );
}

/// A delay the server names waits at most a minute (maintainer,
/// 2026-11-05; config spec, differences): cloudflare-go waits as long
/// as it says, so one answer could hold the step for an hour.
#[test]
fn a_named_delay_waits_at_most_a_minute() {
    let headers = |name: &str, value: &str| {
        let mut map = HeaderMap::new();
        map.insert(
            reqwest::header::HeaderName::from_bytes(name.as_bytes()).expect("name"),
            reqwest::header::HeaderValue::from_str(value).expect("value"),
        );
        map
    };
    let fixed = |_: u32| Duration::from_secs(7);
    let minute = Duration::from_secs(60);
    for (name, value) in [("retry-after", "3600"), ("retry-after-ms", "3600000")] {
        assert_eq!(
            retry_delay(Some(&headers(name, value)), 0, &fixed),
            minute,
            "{name}"
        );
    }
    let later = jiff::Timestamp::now() + jiff::SignedDuration::from_hours(2);
    let date = jiff::fmt::rfc2822::DateTimePrinter::new()
        .timestamp_to_rfc9110_string(&later)
        .expect("date");
    assert_eq!(
        retry_delay(Some(&headers("retry-after", &date)), 0, &fixed),
        minute
    );
    // Under the cap, the named delay itself; at and just past it, the
    // cap.
    for (value, waited) in [("59", 59.0), ("60", 60.0), ("60.5", 60.0)] {
        assert_eq!(
            retry_delay(Some(&headers("retry-after", value)), 0, &fixed),
            Duration::from_secs_f64(waited),
            "{value}"
        );
    }
}

/// A status with no reason phrase still reads cleanly.
#[tokio::test]
async fn an_unknown_status_reads_cleanly() {
    let fake = Fake::start().expect("fake");
    fake.script("/client/v4/zones", Answer::json(499, DENIED));
    let err = run(&fake, &token(), "example.com")
        .await
        .expect_err("fails");
    assert!(
        err.starts_with("Cloudflare zone lookup failed: HTTP 499: Unauthorized"),
        "{err}"
    );
}

/// A credential no header can hold is refused before any request.
#[tokio::test]
async fn a_credential_no_header_can_hold_is_refused() {
    let fake = Fake::start().expect("fake");
    let bad = Credentials::Global {
        key: "k\nx".into(),
        email: "e@example.com".into(),
    };
    assert_eq!(
        run(&fake, &bad, "example.com").await,
        Err("cloudflare Global API key verification failed: cloudflare.api isn't a valid header value".into())
    );
    let bad = Credentials::Token("t\u{7f}".into());
    let err = run(&fake, &bad, "example.com").await.expect_err("fails");
    assert!(
        err.starts_with(
            "Cloudflare zone lookup failed: cloudflare.scoped_token isn't a valid header value"
        ),
        "{err}"
    );
    assert_eq!(fake.seen(), [] as [crate::testing::Seen; 0]);
    assert_eq!(format!("{:?}", global()), "Credentials::Global");
}

/// A value past Go's Duration (about 292 years) doesn't wait; one just
/// under it waits the cap (a minute).
#[test]
fn a_delay_past_go_s_duration_does_not_wait() {
    let mut map = HeaderMap::new();
    map.insert(
        "retry-after",
        reqwest::header::HeaderValue::from_static("1e10"),
    );
    assert_eq!(
        retry_delay(Some(&map), 0, &|_: u32| Duration::from_secs(7)),
        Duration::ZERO
    );
    map.insert(
        "retry-after",
        reqwest::header::HeaderValue::from_static("9e9"),
    );
    assert_eq!(
        retry_delay(Some(&map), 0, &|_: u32| Duration::from_secs(7)),
        MAX_NAMED_DELAY
    );
}

/// An error without a code is shown as its message.
#[tokio::test]
async fn an_error_without_a_code_shows_its_message() {
    let fake = Fake::start().expect("fake");
    fake.script(
        "/client/v4/zones",
        Answer::json(400, r#"{"errors":[{"message":"bad request"}]}"#),
    );
    let err = run(&fake, &token(), "example.com")
        .await
        .expect_err("fails");
    assert!(
        err.starts_with("Cloudflare zone lookup failed: HTTP 400 Bad Request: bad request\n"),
        "{err}"
    );
}
