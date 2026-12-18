use super::*;

/// The search's matcher compares by identity, and its debug output
/// shows nothing of what it holds.
#[test]
fn matchers_are_compared_by_identity() {
    let matcher = Matcher::new(|_: &[u8]| 1);
    assert_eq!(matcher, matcher.clone());
    assert_ne!(matcher, Matcher::new(|_: &[u8]| 1));
    assert_eq!(format!("{matcher:?}"), "Matcher");
}

/// A line holds at most the record cap of its message and the origin
/// cap of its origin, and counts the message bytes it cut (M73's
/// security pass): a field many entries share is stored once in a
/// journal file and charged once by a page's output limit, but each
/// line holds its own copy.
#[test]
fn a_line_holds_at_most_its_caps() {
    let message = vec![b'm'; 1 << 20];
    let origin = vec![b'o'; 1000];
    let big = Line::new(None, &origin, &message, crate::testing::position(1));
    assert_eq!(big.message.len(), crate::line::RECORD_CAP);
    assert_eq!(big.cut, (1 << 20) - crate::line::RECORD_CAP);
    assert_eq!(big.origin.len(), crate::line::ORIGIN_CAP);
    let at = vec![b'm'; crate::line::RECORD_CAP];
    let small = Line::new(None, b"app[7]", &at, crate::testing::position(2));
    assert_eq!((small.message.len(), small.cut), (at.len(), 0));
    assert_eq!(small.origin, b"app[7]");
}

#[test]
fn generations_follow_each_other() {
    let first = Generation::default();
    assert_ne!(first, first.next());
    assert!(first < first.next());
    assert_eq!(first.next(), first.next());
}

#[test]
fn notices_say_what_happened() {
    let cant = Notice::CantFollow("inotify watch limit reached".into());
    assert_eq!(
        cant.to_string(),
        "can't follow: inotify watch limit reached; f retries"
    );
    let one = Notice::ReadErrors {
        first: "/j/x.journal: bad".into(),
        others: 0,
    };
    assert_eq!(one.to_string(), "read error: /j/x.journal: bad");
    let more = Notice::ReadErrors {
        first: "/j/x.journal: bad".into(),
        others: 3,
    };
    assert_eq!(
        more.to_string(),
        "read error: /j/x.journal: bad (and 3 more)"
    );
    let failed = Notice::ReadFailed("connection refused".into());
    assert_eq!(
        failed.to_string(),
        "couldn't read the log: connection refused"
    );
    assert_eq!(
        Notice::Stopped.to_string(),
        "container stopped; waiting for it to start again"
    );
    assert_eq!(Notice::Started.to_string(), "container started");
    // Errors and the follow's own notices.
    let all = [cant, more, failed, Notice::Stopped, Notice::Started];
    let errors: Vec<bool> = all.iter().map(Notice::is_error).collect();
    assert_eq!(errors, [true, true, true, false, false]);
    let follows: Vec<bool> = all.iter().map(Notice::of_follow).collect();
    assert_eq!(follows, [true, false, false, true, true]);
}

#[tokio::test]
async fn an_outbox_tags_its_events_and_wakes_the_screen() {
    let (tx, mut rx) = mpsc::unbounded_channel();
    let wake = Arc::new(Notify::new());
    let generation = Generation::default().next();
    let outbox = Outbox::new(tx, Arc::clone(&wake), generation);
    assert!(outbox.send(Event::Followed(Vec::new())));
    assert!(outbox.send(Event::Followed(Vec::new())));
    // Two sends, one stored permit: the wait ends at once.
    tokio::time::timeout(std::time::Duration::from_secs(5), wake.notified())
        .await
        .expect("woken");
    let got = rx.try_recv().expect("an event");
    assert_eq!(got.generation, generation);
    assert_eq!(got.event, Event::Followed(Vec::new()));
    drop(rx);
    assert!(!outbox.send(Event::Followed(Vec::new())), "viewer gone");
}

#[tokio::test]
async fn dropping_the_handle_ends_the_task() {
    let (tx, _rx) = mpsc::unbounded_channel();
    let outbox = Outbox::new(tx, Arc::new(Notify::new()), Generation::default());
    let (done_tx, done_rx) = tokio::sync::oneshot::channel::<()>();
    let handle = SourceHandle::spawn(outbox, |mut requests, _outbox| async move {
        // Held until the task is dropped.
        let _done = done_tx;
        while requests.recv().await.is_some() {}
        std::future::pending::<()>().await;
    });
    assert_eq!(handle.generation(), Generation::default());
    handle.send(Request::Tail);
    drop(handle);
    // The sender inside the aborted task is dropped with it.
    let ended = tokio::time::timeout(std::time::Duration::from_secs(5), done_rx).await;
    std::assert_matches!(ended.expect("ended in time"), Err(_));
}
