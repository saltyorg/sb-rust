use super::*;

fn headers(pairs: &[(&'static str, &str)]) -> HeaderMap {
    let mut map = HeaderMap::new();
    for (name, value) in pairs {
        map.insert(*name, value.parse().expect("value"));
    }
    map
}

fn now() -> Timestamp {
    Timestamp::from_second(1_700_000_000).expect("now")
}

#[test]
fn the_backoff_doubles_from_one_second() {
    let waits: Vec<_> = (1..=3).map(|attempt| wait(attempt, None, now())).collect();
    assert_eq!(
        waits,
        [1, 2, 4].map(|s| Ok(Duration::from_secs(s))).to_vec()
    );
    // Without the headers it asks about, a response keeps the backoff.
    assert_eq!(
        wait(2, Some(&headers(&[("x-other", "1")])), now()),
        Ok(Duration::from_secs(2))
    );
    assert_eq!(wait(u32::MAX, None, now()).map_err(|_| ()), Err(()));
}

#[test]
fn retry_after_seconds_are_waited() {
    let asked = headers(&[("retry-after", " 7 ")]);
    assert_eq!(wait(1, Some(&asked), now()), Ok(Duration::from_secs(7)));
    let zero = headers(&[("retry-after", "0")]);
    assert_eq!(wait(3, Some(&zero), now()), Ok(Duration::ZERO));
    let negative = headers(&[("retry-after", "-5")]);
    assert_eq!(wait(1, Some(&negative), now()), Ok(Duration::from_secs(1)));
}

#[test]
fn a_retry_after_date_is_waited_for() {
    let at = Timestamp::from_second(1_700_000_030).expect("at");
    let date = jiff::fmt::rfc2822::DateTimePrinter::new()
        .timestamp_to_rfc9110_string(&at)
        .expect("date");
    let asked = headers(&[("retry-after", &date)]);
    assert_eq!(wait(1, Some(&asked), now()), Ok(Duration::from_secs(30)));
    // A date already past keeps the backoff.
    let past = headers(&[("retry-after", "Thu, 01 Jan 1970 00:00:01 GMT")]);
    assert_eq!(wait(2, Some(&past), now()), Ok(Duration::from_secs(2)));
    let garbage = headers(&[("retry-after", "soon")]);
    assert_eq!(wait(1, Some(&garbage), now()), Ok(Duration::from_secs(1)));
}

#[test]
fn a_spent_rate_limit_waits_for_its_reset() {
    let spent = headers(&[
        ("x-ratelimit-remaining", "0"),
        ("x-ratelimit-reset", "1700000020"),
    ]);
    assert_eq!(wait(1, Some(&spent), now()), Ok(Duration::from_secs(20)));
    // Requests left: the reset is no reason to wait.
    let left = headers(&[
        ("x-ratelimit-remaining", "5"),
        ("x-ratelimit-reset", "1700000020"),
    ]);
    assert_eq!(wait(1, Some(&left), now()), Ok(Duration::from_secs(1)));
    // Retry-After comes first.
    let both = headers(&[
        ("retry-after", "3"),
        ("x-ratelimit-remaining", "0"),
        ("x-ratelimit-reset", "1700000020"),
    ]);
    assert_eq!(wait(1, Some(&both), now()), Ok(Duration::from_secs(3)));
}

#[test]
fn a_wait_over_a_minute_gives_up() {
    let at_limit = headers(&[("retry-after", "60")]);
    assert_eq!(wait(1, Some(&at_limit), now()), Ok(MAX_WAIT));
    let over = headers(&[("retry-after", "61")]);
    assert_eq!(wait(1, Some(&over), now()), Err(Duration::from_secs(61)));
    let two_hours = headers(&[
        ("x-ratelimit-remaining", "0"),
        ("x-ratelimit-reset", "1700007200"),
    ]);
    let err = wait(1, Some(&two_hours), now()).expect_err("too long");
    assert_eq!(too_long(err), "retry wait 7200s exceeds the 60s limit");
    assert_eq!(
        too_long(Duration::from_millis(60_001)),
        "retry wait 61s exceeds the 60s limit"
    );
}

#[test]
fn retryable_statuses_are_sb_gos() {
    for code in [403, 429, 500, 502, 503, 599] {
        assert!(
            retryable(StatusCode::from_u16(code).expect("code")),
            "{code}"
        );
    }
    for code in [200, 301, 400, 401, 404, 410, 499] {
        assert!(
            !retryable(StatusCode::from_u16(code).expect("code")),
            "{code}"
        );
    }
}
