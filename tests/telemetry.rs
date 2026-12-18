#![cfg(feature = "sqlite")]
use agent_harness::{Channel, Harness, Key, Start};

#[test]
fn counts_follow_committed_state_without_crossing_scopes() {
    let mut db = Harness::open(":memory:").unwrap();
    let key = Key::new("a", "bob", Channel::Topic, "test");
    let other = Key::new("a", "alice", Channel::Topic, "test");
    let Start::Ready { ticket, .. } = db.begin(&key, "rt", "1", "private").unwrap() else {
        panic!()
    };
    assert_eq!(db.turn_counts(&key).unwrap().opening, 1);
    db.bind(&ticket, "native").unwrap();
    assert_eq!(db.turn_counts(&key).unwrap().sent, 1);
    db.complete(&ticket, "confidential").unwrap();
    db.enqueue(&key, "rt", "2", "review").unwrap();
    db.enqueue(&key, "rt", "3", "review").unwrap();
    db.cancel_queued(&key, "2").unwrap();
    db.enqueue(&other, "rt", "4", "review").unwrap();
    let stats = db.turn_counts(&key).unwrap();
    assert_eq!(
        (
            stats.done,
            stats.queued,
            stats.cancelled,
            stats.opening,
            stats.sent
        ),
        (1, 1, 1, 0, 0)
    );
    assert_eq!(db.turn_counts(&other).unwrap().done, 0);
}

#[cfg(feature = "acp")]
#[test]
fn traces_categorize_failures_and_exclude_sensitive_fields() {
    use agent_harness::acp::{AcpEngineConfig, CancellationToken};
    let output = tempfile::NamedTempFile::new().unwrap();
    let file = output.reopen().unwrap();
    let subscriber = tracing_subscriber::fmt()
        .without_time()
        .with_ansi(false)
        .with_writer(move || file.try_clone().unwrap())
        .finish();
    tracing::subscriber::with_default(subscriber, || {
        let dir = tempfile::tempdir().unwrap();
        let mut cfg = AcpEngineConfig::new(dir.path());
        cfg.program = dir.path().join("sensitive-executable");
        cfg.engine_runtime = "custom".into();
        let key = Key::new(
            "sensitive-work",
            "sensitive-owner",
            Channel::Topic,
            "sensitive-name",
        );
        let mut h = Harness::open(":memory:").unwrap();
        let token = CancellationToken::default();
        assert!(
            h.ask_acp(
                &key,
                "sensitive-profile",
                "sensitive-id",
                "sensitive-body",
                &cfg,
                &token
            )
            .is_err()
        );
        assert!(
            h.run_next_acp(&key, "sensitive-profile", &cfg, &token)
                .unwrap()
                .is_none()
        );
        h.enqueue_acp(
            &key,
            "sensitive-profile",
            "cached",
            "sensitive-message",
            &cfg,
        )
        .unwrap();
        let runtime = h
            .unfinished("sensitive-work", "sensitive-owner", Channel::Topic)
            .unwrap()
            .remove(0)
            .runtime;
        let claim = h.claim_next(&key, &runtime).unwrap().unwrap();
        h.bind(&claim.ticket, "sensitive-thread").unwrap();
        h.complete(&claim.ticket, "sensitive-answer").unwrap();
        assert_eq!(
            h.ask_acp(
                &key,
                "sensitive-profile",
                "cached",
                "sensitive-message",
                &cfg,
                &token
            )
            .unwrap(),
            "sensitive-answer"
        );
        token.cancel();
        assert!(
            h.run_next_acp(&key, "sensitive-profile", &cfg, &token)
                .is_err()
        );
    });
    let text = std::fs::read_to_string(output.path()).unwrap();
    for expected in [
        "engine_error",
        "empty",
        "replayed",
        "cancelled",
        "elapsed_ms",
        "run_next",
        "ask",
    ] {
        assert!(text.contains(expected), "{text}");
    }
    assert!(!text.contains("sensitive"));
}
