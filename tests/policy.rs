#![cfg(feature = "sqlite")]
use agent_harness::{
    Allowance, Channel, Error, Harness, Key, Step, StepAction, Task, WorkflowPolicy,
};

fn key() -> Key {
    Key::new(
        "private-work",
        "private-user",
        Channel::Topic,
        "private-topic",
    )
}
fn policy() -> WorkflowPolicy {
    WorkflowPolicy {
        max_steps: 8,
        max_dispatches: 6,
        max_attempts: 3,
        timeout_ms: 5000,
        backoff_ms: 10000,
        max_backoff_ms: 15000,
        tokens: Some(Allowance {
            total: 300,
            per_attempt: 100,
        }),
        cost_micros: None,
    }
}
fn task(id: &str) -> Task {
    Task {
        id: id.into(),
        input: "private-input".into(),
        depends_on: vec![],
    }
}
fn plan() -> [Step; 1] {
    [Step {
        id: "private-step".into(),
        input: "private-input".into(),
    }]
}

#[test]
fn deferred_retry_survives_restart_and_does_not_block_other_branches() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("db");
    let mut db = Harness::open(&path).unwrap();
    let k = key();
    let tasks = [task("a"), task("b")];
    db.start_graph_with_policy(&k, "r", &tasks, 2, policy())
        .unwrap();
    let a = db.claim_step(&k, "r").unwrap().unwrap();
    db.update_step(&k, "r", &a.ticket, StepAction::Dispatch)
        .unwrap();
    db.update_step(&k, "r", &a.ticket, StepAction::RetryAfterNoEffect)
        .unwrap();
    drop(db);
    let mut db = Harness::open(&path).unwrap();
    let b = db
        .run_step(&k, "r", |_, step, _| {
            assert_eq!(step.id, "b");
            Ok("saved".into())
        })
        .unwrap()
        .unwrap();
    assert_eq!(b.id, "b");
    assert!(matches!(
        db.claim_step(&k, "r"),
        Err(Error::RetryDeferred { .. })
    ));
    let usage = db.workflow_usage(&k, "r").unwrap();
    assert_eq!(usage.dispatches, 2);
    assert_eq!(usage.reserved_tokens, Some(200));
    assert_eq!(usage.policy, Some(policy()));
    assert!(matches!(
        db.start_graph(&k, "r", &tasks, 2),
        Err(Error::PlanConflict)
    ));
}

#[test]
fn timeout_signals_stop_and_drains_before_releasing_the_worker() {
    use std::{
        sync::atomic::{AtomicBool, Ordering},
        thread,
        time::{Duration, Instant},
    };
    let mut db = Harness::open(":memory:").unwrap();
    let k = key();
    let p = WorkflowPolicy {
        timeout_ms: 100,
        ..policy()
    };
    db.start_workflow_with_policy(&k, "r", &plan(), p).unwrap();
    let stopped = AtomicBool::new(false);
    let result = db.run_controlled(&k, "r", 1, |_, _, attempt| {
        let start = Instant::now();
        while !attempt.cancel.is_cancelled() {
            assert!(start.elapsed() < Duration::from_secs(4));
            thread::sleep(Duration::from_millis(1));
        }
        stopped.store(true, Ordering::SeqCst);
        Err(Error::Cancelled)
    });
    assert!(matches!(result, Err(Error::Timeout)));
    assert!(stopped.load(Ordering::SeqCst));
    assert!(db.pending_step(&k, "r").unwrap().unwrap().dispatched);
    assert!(matches!(db.claim_step(&k, "r"), Err(Error::Pending)));
}

#[test]
fn last_reservation_is_exclusive_and_unused_opening_is_reusable() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("db");
    let k = key();
    let mut db = Harness::open(&path).unwrap();
    let p = WorkflowPolicy {
        cost_micros: Some(Allowance {
            total: 15,
            per_attempt: 10,
        }),
        ..policy()
    };
    db.start_graph_with_policy(&k, "r", &[task("a"), task("b")], 2, p)
        .unwrap();
    let mut other = Harness::open(&path).unwrap();
    let first = db.claim_step(&k, "r").unwrap().unwrap();
    assert!(matches!(other.claim_step(&k, "r"), Err(Error::Pending)));
    db.update_step(&k, "r", &first.ticket, StepAction::Release)
        .unwrap();
    assert_eq!(other.workflow_usage(&k, "r").unwrap().dispatches, 0);
    other
        .run_controlled(&k, "r", 2, |_, _, ctx| {
            assert_eq!(ctx.number, 1);
            Ok("ok".into())
        })
        .unwrap();
    assert!(matches!(
        db.claim_step(&k, "r"),
        Err(Error::BudgetExhausted)
    ));
    assert_eq!(
        db.workflow_usage(&k, "r").unwrap().reserved_cost_micros,
        Some(10)
    );
}

#[test]
fn backoff_doubles_caps_and_stops_after_last_permitted_attempt() {
    let p = policy();
    assert_eq!(p.retry_delay(1).as_millis(), 10000);
    assert_eq!(p.retry_delay(2).as_millis(), 15000);
    assert_eq!(p.retry_delay(u32::MAX).as_millis(), 15000);
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("db");
    let mut db = Harness::open(&path).unwrap();
    let k = key();
    db.start_workflow_with_policy(&k, "r", &plan(), p).unwrap();
    let mut effects = Vec::new();
    for attempt in 1..=3 {
        let claim = db.claim_step(&k, "r").unwrap().unwrap();
        assert_eq!(claim.attempt, attempt);
        effects.push(claim.effect_id);
        db.update_step(&k, "r", &claim.ticket, StepAction::Dispatch)
            .unwrap();
        db.update_step(&k, "r", &claim.ticket, StepAction::RetryAfterNoEffect)
            .unwrap();
        if attempt < 3 {
            assert!(matches!(
                db.claim_step(&k, "r"),
                Err(Error::RetryDeferred { .. })
            ));
            // Move only this temporary ledger's retry deadline into the past.
            rusqlite::Connection::open(&path)
                .unwrap()
                .execute("UPDATE workflow_steps SET ready_at=1", [])
                .unwrap();
        }
    }
    assert!(effects.iter().all(|id| *id == effects[0]));
    assert!(matches!(
        db.claim_step(&k, "r"),
        Err(Error::BudgetExhausted)
    ));
    assert_eq!(
        db.workflow_usage(&k, "r").unwrap().reserved_tokens,
        Some(300)
    );
    db.cancel_workflow(&k, "r").unwrap();
}

#[test]
fn invalid_policies_and_over_budget_expansions_roll_back() {
    let mut db = Harness::open(":memory:").unwrap();
    let k = key();
    for bad in [
        WorkflowPolicy {
            max_attempts: 0,
            ..policy()
        },
        WorkflowPolicy {
            timeout_ms: 0,
            ..policy()
        },
        WorkflowPolicy {
            max_backoff_ms: 1,
            ..policy()
        },
        WorkflowPolicy {
            tokens: Some(Allowance {
                total: 8,
                per_attempt: 0,
            }),
            ..policy()
        },
    ] {
        assert!(matches!(
            db.start_graph_with_policy(&k, "r", &[task("a")], 1, bad),
            Err(Error::Invalid)
        ));
    }
    assert!(matches!(db.workflow(&k, "r"), Err(Error::WorkflowMissing)));
    let p = WorkflowPolicy {
        max_steps: 2,
        ..policy()
    };
    db.start_graph_with_policy(&k, "r", &[task("a")], 1, p)
        .unwrap();
    let claim = db.claim_step(&k, "r").unwrap().unwrap();
    db.update_step(&k, "r", &claim.ticket, StepAction::Dispatch)
        .unwrap();
    let expand = |tasks| StepAction::Expand {
        output: "ok".into(),
        tasks,
    };
    assert!(matches!(
        db.update_step(&k, "r", &claim.ticket, expand(vec![task("b"), task("c")])),
        Err(Error::BudgetExhausted)
    ));
    assert_eq!(db.workflow_usage(&k, "r").unwrap().steps, 1);
    db.update_step(&k, "r", &claim.ticket, expand(vec![task("b")]))
        .unwrap();
    assert_eq!(db.workflow_usage(&k, "r").unwrap().steps, 2);
}

#[test]
fn late_success_is_saved_and_never_redelivered() {
    let mut db = Harness::open(":memory:").unwrap();
    let k = key();
    let p = WorkflowPolicy {
        timeout_ms: 100,
        ..policy()
    };
    db.start_workflow_with_policy(&k, "r", &plan(), p).unwrap();
    let answer = db.run_step(&k, "r", |_, _, _| {
        std::thread::sleep(std::time::Duration::from_millis(130));
        Ok("receipt".into())
    });
    assert!(matches!(answer, Err(Error::Timeout)));
    assert!(db.claim_step(&k, "r").unwrap().is_none());
    assert_eq!(
        db.workflow(&k, "r").unwrap()[0].state,
        agent_harness::State::Done {
            output: "receipt".into()
        }
    );
}

#[test]
fn traces_follow_scoped_workers_without_user_data_or_tickets() {
    // Parallel test threads run without a subscriber. Register both contexts so
    // tracing does not cache the first unobserved callsite as globally disabled.
    let _quiet = tracing::subscriber::set_default(tracing::subscriber::NoSubscriber::default());
    let output = tempfile::NamedTempFile::new().unwrap();
    let file = output.reopen().unwrap();
    let subscriber = tracing_subscriber::fmt()
        .without_time()
        .with_ansi(false)
        .with_writer(move || file.try_clone().unwrap())
        .finish();
    let (id, secret) = tracing::subscriber::with_default(subscriber, || {
        let mut db = Harness::open(":memory:").unwrap();
        let k = key();
        let run = "private-run";
        db.start_workflow_with_policy(&k, run, &plan(), policy())
            .unwrap();
        let first = db.claim_step(&k, run).unwrap().unwrap();
        db.update_step(&k, run, &first.ticket, StepAction::Release)
            .unwrap();
        let error = db
            .run_controlled(&k, run, 1, |_, _, _| {
                tracing::info!("worker_probe");
                Err(Error::RetryableNoEffect)
            })
            .unwrap_err();
        assert!(matches!(error, Error::RetryableNoEffect));
        assert!(matches!(
            db.claim_step(&k, run),
            Err(Error::RetryDeferred { .. })
        ));
        (
            first.trace_id,
            [first.ticket.as_str().to_owned(), first.effect_id],
        )
    });
    let log = std::fs::read_to_string(output.path()).unwrap();
    let probe = log.lines().find(|l| l.contains("worker_probe")).unwrap();
    assert!(
        probe.contains(&id) && probe.contains("workflow.attempt") && probe.contains("wave"),
        "{probe}"
    );
    for term in [
        "start_workflow",
        "dispatch",
        "retry_ms",
        "deferred",
        "elapsed_ms",
    ] {
        assert!(log.contains(term), "{term}");
    }
    assert!(!log.contains("private-"));
    for value in secret {
        assert!(!log.contains(&value));
    }
}

#[test]
fn upgrade_keeps_sent_receipts_and_counts_known_v5_dispatches() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("db");
    let conn = rusqlite::Connection::open(&path).unwrap();
    for migration in [
        include_str!("../src/migrations/001.sql"),
        include_str!("../src/migrations/002.sql"),
        include_str!("../src/migrations/003.sql"),
        include_str!("../src/migrations/004.sql"),
        include_str!("../src/migrations/005.sql"),
    ] {
        conn.execute_batch(migration).unwrap();
    }
    conn.execute_batch(
        "INSERT INTO workflows VALUES(1,'private-work','private-user','topic','private-topic','r');
    INSERT INTO workflow_graphs VALUES(1,2,3);
    INSERT INTO workflow_steps(workflow,position,step,input,phase,ticket,output)
    VALUES(1,0,'a','first','done',NULL,'saved'),(1,1,'b','second','sent','sent-ticket',NULL),
    (1,2,'c','third','opening','open-ticket',NULL);",
    )
    .unwrap();
    drop(conn);
    let mut db = Harness::open(&path).unwrap();
    let k = key();
    let before = db.workflow_usage(&k, "r").unwrap();
    assert_eq!(before.dispatches, 2);
    assert_eq!(before.policy, None);
    let pending = db.pending_steps(&k, "r").unwrap();
    assert_eq!(pending[0].ticket.as_str(), "sent-ticket");
    db.update_step(
        &k,
        "r",
        &pending[0].ticket,
        StepAction::Complete {
            output: "verified".into(),
        },
    )
    .unwrap();
    db.update_step(&k, "r", &pending[1].ticket, StepAction::Dispatch)
        .unwrap();
    drop(db);
    let after = Harness::open(&path)
        .unwrap()
        .workflow_usage(&k, "r")
        .unwrap();
    assert_eq!(after.dispatches, 3);
    assert_eq!(after.trace_id, before.trace_id);
}

#[test]
fn failed_dispatch_rolls_back_accounting_and_preserves_ticket() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("db");
    let k = key();
    let mut db = Harness::open(&path).unwrap();
    db.start_workflow_with_policy(&k, "r", &plan(), policy())
        .unwrap();
    let claim = db.claim_step(&k, "r").unwrap().unwrap();
    let conn = rusqlite::Connection::open(&path).unwrap();
    conn.execute_batch(
        "CREATE TRIGGER fail_dispatch BEFORE UPDATE OF phase ON workflow_steps
        WHEN NEW.phase='sent' BEGIN SELECT RAISE(ABORT,'reject'); END;",
    )
    .unwrap();
    assert!(matches!(
        db.update_step(&k, "r", &claim.ticket, StepAction::Dispatch),
        Err(Error::Storage(_))
    ));
    assert_eq!(db.workflow_usage(&k, "r").unwrap().dispatches, 0);
    conn.execute_batch("DROP TRIGGER fail_dispatch").unwrap();
    db.update_step(&k, "r", &claim.ticket, StepAction::Dispatch)
        .unwrap();
    assert!(matches!(
        db.update_step(&k, "r", &claim.ticket, StepAction::Dispatch),
        Err(Error::Stale)
    ));
    assert_eq!(
        db.workflow_usage(&k, "r").unwrap().reserved_tokens,
        Some(100)
    );
}
