use super::*;

/// Each section's line, as the screen gets it.
fn texts(results: Vec<(Section, Out)>) -> Vec<(Section, String)> {
    results
        .into_iter()
        .map(|(section, out)| (section, out.text))
        .collect()
}

fn job(value: &'static str, after: Duration) -> Job {
    Box::pin(async move {
        tokio::time::sleep(after).await;
        Out::from(value.to_string())
    })
}

#[tokio::test(start_paused = true)]
async fn results_come_in_display_order_whatever_order_they_end_in() {
    let jobs = vec![
        (Section::Kernel, job("k", Duration::from_secs(1))),
        (Section::Distribution, job("d", Duration::from_secs(2))),
        (Section::Uptime, job("", Duration::ZERO)),
    ];
    let results = texts(collect(jobs, CAP, &CancellationToken::new(), &Secrets::default()).await);
    assert_eq!(
        results,
        [
            (Section::Distribution, "d".to_string()),
            (Section::Kernel, "k".to_string()),
            (Section::Uptime, String::new()),
        ]
    );
}

#[tokio::test(start_paused = true)]
async fn a_section_past_the_cap_shows_sb_gos_line_and_the_rest_still_show() {
    let start = Instant::now();
    let jobs = vec![
        (Section::Distribution, job("d", Duration::from_secs(29))),
        (Section::Kernel, job("never", Duration::from_secs(3600))),
        (Section::Uptime, job("u", Duration::from_secs(1))),
    ];
    let results = texts(collect(jobs, CAP, &CancellationToken::new(), &Secrets::default()).await);
    assert_eq!(
        results,
        [
            (Section::Distribution, "d".to_string()),
            (
                Section::Kernel,
                "Error: provider timed out after 30s".to_string()
            ),
            (Section::Uptime, "u".to_string()),
        ]
    );
    // The whole run took the cap, not the slow section's hour.
    assert_eq!(start.elapsed(), CAP);
}

/// The cap reaches a section through the run's token: cancelled when
/// a job runs past it, so the job's own calls see it (Services), and
/// left alone when every job ends in time.
#[tokio::test(start_paused = true)]
async fn the_cap_cancels_the_runs_token() {
    let token = CancellationToken::new();
    let seen = token.clone();
    let watcher: Job = Box::pin(async move {
        seen.cancelled().await;
        Out::from("never shown".to_string())
    });
    let jobs = vec![
        (Section::Services, watcher),
        (Section::Kernel, job("k", Duration::from_secs(1))),
    ];
    let results = texts(collect(jobs, CAP, &token, &Secrets::default()).await);
    assert!(token.is_cancelled());
    assert_eq!(results[0].1, "k");
    assert_eq!(results[1].1, "Error: provider timed out after 30s");
    let token = CancellationToken::new();
    collect(
        vec![(Section::Kernel, job("k", Duration::from_secs(29)))],
        CAP,
        &token,
        &Secrets::default(),
    )
    .await;
    assert!(!token.is_cancelled());
}

#[tokio::test(start_paused = true)]
async fn two_slow_sections_share_one_deadline() {
    let start = Instant::now();
    let jobs = vec![
        (Section::Distribution, job("x", Duration::from_secs(3600))),
        (Section::Kernel, job("y", Duration::from_secs(3600))),
    ];
    let results = texts(collect(jobs, CAP, &CancellationToken::new(), &Secrets::default()).await);
    assert!(results.iter().all(|(_, v)| v.contains("timed out")));
    assert_eq!(start.elapsed(), CAP);
}

#[tokio::test]
async fn a_panic_shows_its_message_and_the_rest_still_show() {
    let jobs: Vec<(Section, Job)> = vec![
        (
            Section::Distribution,
            Box::pin(async { panic!("bad \x1b]0;title\x07thing\nsecond line") }),
        ),
        (
            Section::Kernel,
            Box::pin(async { std::panic::panic_any(format!("owned {}", 7)) }),
        ),
        (
            Section::Uptime,
            Box::pin(async { Out::from("u".to_string()) }),
        ),
        (
            Section::Processes,
            Box::pin(async { std::panic::panic_any(7_u8) }),
        ),
    ];
    let results = texts(collect(jobs, CAP, &CancellationToken::new(), &Secrets::default()).await);
    assert_eq!(
        results,
        [
            (
                Section::Distribution,
                "Error: panic occurred (bad thing)".to_string()
            ),
            (
                Section::Kernel,
                "Error: panic occurred (owned 7)".to_string()
            ),
            (Section::Uptime, "u".to_string()),
            (
                Section::Processes,
                "Error: panic occurred (Box<dyn Any>)".to_string()
            ),
        ]
    );
}

/// A panic's message never shows a credential, even one split by a
/// control character the message's drawing drops.
#[tokio::test]
async fn a_panic_hides_the_credentials() {
    let jobs: Vec<(Section, Job)> = vec![(
        Section::Plex,
        Box::pin(async { panic!("token run-canary-42 and run-\x07canary-42") }),
    )];
    let secrets = Secrets::from_values(["run-canary-42"]);
    let results = texts(collect(jobs, CAP, &CancellationToken::new(), &secrets).await);
    assert_eq!(
        results[0].1,
        "Error: panic occurred (token [REDACTED] and [REDACTED])"
    );
}

#[test]
fn the_cap_is_sb_gos_thirty_seconds() {
    assert_eq!(CAP, Duration::from_secs(30));
    assert_eq!(timed_out(CAP), "Error: provider timed out after 30s");
}
