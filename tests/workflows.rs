#![cfg(feature = "sqlite")]
use agent_harness::{Channel, Error, Harness, Key, State, Step, StepAction};
use tempfile::tempdir;

fn key() -> Key {
    Key::new("org", "user", Channel::Topic, "docs")
}
fn plan() -> Vec<Step> {
    ["extract", "review", "publish"]
        .into_iter()
        .map(|id| Step {
            id: id.into(),
            input: format!("{id}:v1"),
        })
        .collect()
}

#[test]
fn restart_skips_committed_steps_and_blocks_uncertain_effects() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("db");
    let k = key();
    let mut db = Harness::open(&path).unwrap();
    db.start_workflow(&k, "run", &plan()).unwrap();
    let output = db
        .run_step(&k, "run", |_, step, _| {
            assert_eq!(step.id, "extract");
            Ok("saved".into())
        })
        .unwrap();
    assert_eq!(output.unwrap().output, "saved");
    drop(db);

    let mut db = Harness::open(&path).unwrap();
    db.start_workflow(&k, "run", &plan()).unwrap();
    let claim = db.claim_step(&k, "run").unwrap().unwrap();
    assert_eq!(claim.step.id, "review");
    db.update_step(&k, "run", &claim.ticket, StepAction::Dispatch)
        .unwrap();
    drop(db);

    let mut db = Harness::open(&path).unwrap();
    assert!(matches!(db.claim_step(&k, "run"), Err(Error::Pending)));
    let pending = db.pending_step(&k, "run").unwrap().unwrap();
    assert!(pending.dispatched);
    assert_eq!(pending.effect_id, claim.effect_id);
    assert!(matches!(
        db.update_step(&k, "run", &pending.ticket, StepAction::Release),
        Err(Error::Stale)
    ));
    db.update_step(
        &k,
        "run",
        &pending.ticket,
        StepAction::Complete {
            output: "verified".into(),
        },
    )
    .unwrap();
    db.run_step(&k, "run", |_, step, _| {
        assert_eq!(step.id, "publish");
        Ok("published".into())
    })
    .unwrap();
    assert!(db.claim_step(&k, "run").unwrap().is_none());
    assert_eq!(
        db.workflow(&k, "run")
            .unwrap()
            .into_iter()
            .map(|c| c.state)
            .collect::<Vec<_>>(),
        ["saved", "verified", "published"].map(|s| State::Done { output: s.into() })
    );
    assert!(db.history(&k).unwrap().is_empty());
}

#[test]
fn plan_is_immutable_validated_and_scoped() {
    let mut db = Harness::open(":memory:").unwrap();
    let k = key();
    let other = Key::new("org", "another", Channel::Topic, "docs");
    let mut duplicate = plan();
    duplicate[1].id = "extract".into();
    assert!(matches!(
        db.start_workflow(&k, "run", &duplicate),
        Err(Error::Invalid)
    ));
    assert!(matches!(
        db.start_workflow(&k, "run", &[]),
        Err(Error::Invalid)
    ));
    assert!(matches!(
        db.workflow(&k, "run"),
        Err(Error::WorkflowMissing)
    ));
    db.start_workflow(&k, "run", &plan()).unwrap();
    let mut changed = plan();
    changed[0].input = "extract:v2".into();
    let mut reordered = plan();
    reordered.swap(1, 2);
    for different in [changed, reordered, plan()[..2].to_vec()] {
        assert!(matches!(
            db.start_workflow(&k, "run", &different),
            Err(Error::PlanConflict)
        ));
    }
    assert!(matches!(
        db.workflow(&other, "run"),
        Err(Error::WorkflowMissing)
    ));
    assert!(
        db.unfinished_workflows("org", "another", Channel::Topic)
            .unwrap()
            .is_empty()
    );
    assert!(
        db.unfinished_workflows("org", "user", Channel::Main)
            .unwrap()
            .is_empty()
    );
    db.start_workflow(&other, "run", &plan()).unwrap();
    db.start_workflow(&k, "second", &plan()).unwrap();
    let first = db.claim_step(&k, "run").unwrap().unwrap();
    for (owner, run) in [(&other, "run"), (&k, "second")] {
        assert!(matches!(
            db.update_step(owner, run, &first.ticket, StepAction::Dispatch),
            Err(Error::Stale)
        ));
    }
    let runs = db
        .unfinished_workflows("org", "user", Channel::Topic)
        .unwrap();
    assert_eq!(runs.len(), 2);
    assert_eq!(runs[0].name, "docs");
    assert_eq!(runs[0].run, "run");
}

#[test]
fn retry_preserves_effect_id_but_revokes_ticket_and_abandon_stops_suffix() {
    let mut db = Harness::open(":memory:").unwrap();
    let k = key();
    db.start_workflow(&k, "r", &plan()).unwrap();
    let first = db.claim_step(&k, "r").unwrap().unwrap();
    assert!(matches!(db.cancel_workflow(&k, "r"), Err(Error::Pending)));
    assert!(matches!(
        db.update_step(
            &k,
            "r",
            &first.ticket,
            StepAction::Complete {
                output: "early".into()
            }
        ),
        Err(Error::Stale)
    ));
    db.update_step(&k, "r", &first.ticket, StepAction::Release)
        .unwrap();
    let second = db.claim_step(&k, "r").unwrap().unwrap();
    assert_eq!(first.effect_id, second.effect_id);
    assert_ne!(first.ticket, second.ticket);
    assert!(matches!(
        db.update_step(&k, "r", &first.ticket, StepAction::Dispatch),
        Err(Error::Stale)
    ));
    db.update_step(&k, "r", &second.ticket, StepAction::Dispatch)
        .unwrap();
    assert!(matches!(db.cancel_workflow(&k, "r"), Err(Error::Pending)));
    db.update_step(&k, "r", &second.ticket, StepAction::RetryAfterNoEffect)
        .unwrap();
    let third = db.claim_step(&k, "r").unwrap().unwrap();
    assert_eq!(first.effect_id, third.effect_id);
    assert_ne!(second.ticket, third.ticket);
    db.update_step(&k, "r", &third.ticket, StepAction::Dispatch)
        .unwrap();
    assert!(matches!(
        db.update_step(
            &k,
            "r",
            &second.ticket,
            StepAction::Complete {
                output: "late".into()
            }
        ),
        Err(Error::Stale)
    ));
    db.update_step(&k, "r", &third.ticket, StepAction::Abandon)
        .unwrap();
    assert!(matches!(db.claim_step(&k, "r"), Err(Error::Abandoned)));
    let steps = db.workflow(&k, "r").unwrap();
    assert_eq!(steps[0].state, State::Abandoned);
    assert!(steps[1..].iter().all(|s| s.state == State::Cancelled));
    assert!(
        db.unfinished_workflows("org", "user", Channel::Topic)
            .unwrap()
            .is_empty()
    );
}

#[test]
fn competing_workers_do_not_both_execute() {
    use std::sync::{Arc, Barrier};
    let dir = tempdir().unwrap();
    let path = dir.path().join("db");
    Harness::open(&path)
        .unwrap()
        .start_workflow(&key(), "r", &plan())
        .unwrap();
    let barrier = Arc::new(Barrier::new(4));
    let workers: Vec<_> = (0..4)
        .map(|_| {
            let mut db = Harness::open(&path).unwrap();
            let barrier = barrier.clone();
            std::thread::spawn(move || {
                barrier.wait();
                match db.claim_step(&key(), "r") {
                    Ok(Some(claim)) => {
                        assert_eq!(claim.step.id, "extract");
                        1
                    }
                    Err(Error::Pending) => 0,
                    other => panic!("{other:?}"),
                }
            })
        })
        .collect();
    assert_eq!(
        workers
            .into_iter()
            .map(|w| w.join().unwrap())
            .sum::<usize>(),
        1
    );
}

#[test]
fn abrupt_exit_after_external_effect_requires_reconciliation() {
    const ENV: &str = "HARNESS_TEST_STEP_CRASH_DIR";
    if let Some(dir) = std::env::var_os(ENV) {
        let dir = std::path::PathBuf::from(dir);
        let mut db = Harness::open(dir.join("db")).unwrap();
        db.run_step(&key(), "r", |_, _, _| Ok("checkpoint".into()))
            .unwrap();
        db.run_step(&key(), "r", |_, _, effect_id| {
            std::fs::write(dir.join("receipt"), effect_id).unwrap();
            std::process::exit(42)
        })
        .unwrap();
        panic!("expected child exit");
    }
    let dir = tempdir().unwrap();
    let path = dir.path().join("db");
    Harness::open(&path)
        .unwrap()
        .start_workflow(&key(), "r", &plan())
        .unwrap();
    let output = std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "abrupt_exit_after_external_effect_requires_reconciliation",
        ])
        .env(ENV, dir.path())
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(42), "{output:?}");
    let mut db = Harness::open(&path).unwrap();
    assert!(matches!(
        db.run_step(&key(), "r", |_, _, _| panic!("duplicate effect")),
        Err(Error::Pending)
    ));
    let pending = db.pending_step(&key(), "r").unwrap().unwrap();
    assert_eq!(pending.id, "review");
    assert_eq!(
        pending.effect_id,
        std::fs::read_to_string(dir.path().join("receipt")).unwrap()
    );
    db.update_step(
        &key(),
        "r",
        &pending.ticket,
        StepAction::Complete {
            output: "verified".into(),
        },
    )
    .unwrap();
    db.cancel_workflow(&key(), "r").unwrap();
    let steps = db.workflow(&key(), "r").unwrap();
    assert_eq!(
        steps[0].state,
        State::Done {
            output: "checkpoint".into()
        }
    );
    assert_eq!(steps[2].state, State::Cancelled);
    assert!(matches!(db.claim_step(&key(), "r"), Err(Error::Cancelled)));
}

#[test]
fn upgrading_v3_preserves_memory_and_active_turns() {
    use agent_harness::memory::{GET, SERVER};
    let dir = tempdir().unwrap();
    let path = dir.path().join("db");
    let old = rusqlite::Connection::open(&path).unwrap();
    for sql in [
        include_str!("../src/migrations/001.sql"),
        include_str!("../src/migrations/002.sql"),
        include_str!("../src/migrations/003.sql"),
    ] {
        old.execute_batch(sql).unwrap();
    }
    old.execute_batch("INSERT INTO sessions VALUES (1,'org','user','topic','docs','rt','native');
      INSERT INTO turns(seq,session,request,input,phase,output) VALUES (1,1,'a','first','done','reply');
      INSERT INTO turns(session,request,input,phase) VALUES (1,'b','second','sent');
      INSERT INTO memories(id,turn,body) VALUES ('note',1,'saved');").unwrap();
    old.execute(
        "INSERT INTO tool_access VALUES ('org','user','topic','docs',?,?)",
        [SERVER, GET],
    )
    .unwrap();
    drop(old);
    let mut db = Harness::open(&path).unwrap();
    db.start_workflow(&key(), "r", &plan()).unwrap();
    assert_eq!(
        db.get_memory(&key(), "note").unwrap().unwrap().text,
        "saved"
    );
    assert_eq!(db.history(&key()).unwrap()[0].output, "reply");
    assert_eq!(db.status(&key(), "b").unwrap(), Some(State::Sent));
}

#[test]
fn invalid_reply_or_callback_error_does_not_unlock_dependencies() {
    let mut db = Harness::open(":memory:").unwrap();
    let k = key();
    db.start_workflow(&k, "r", &plan()).unwrap();
    for fail in [true, false] {
        let result = db.run_step(&k, "r", |db, step, _| {
            assert_eq!(step.id, "extract");
            // The host can read its ledger without holding a write transaction.
            assert_eq!(db.workflow(&k, "r")?[0].state, State::Sent);
            if fail {
                Err(Error::Denied)
            } else {
                Ok("   ".into())
            }
        });
        if fail {
            assert!(matches!(result, Err(Error::Denied)));
        } else {
            assert!(matches!(result, Err(Error::Invalid)));
        }
        assert!(matches!(db.claim_step(&k, "r"), Err(Error::Pending)));
        let pending = db.pending_step(&k, "r").unwrap().unwrap();
        assert!(pending.dispatched);
        db.update_step(&k, "r", &pending.ticket, StepAction::RetryAfterNoEffect)
            .unwrap();
    }
}

#[test]
fn partial_plan_insert_rolls_back_every_step() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("db");
    let mut db = Harness::open(&path).unwrap();
    let conn = rusqlite::Connection::open(&path).unwrap();
    conn.execute_batch(
        "CREATE TRIGGER fail_second BEFORE INSERT ON workflow_steps
        WHEN NEW.position=1 BEGIN SELECT RAISE(ABORT,'injected failure'); END;",
    )
    .unwrap();
    assert!(matches!(
        db.start_workflow(&key(), "r", &plan()),
        Err(Error::Storage(_))
    ));
    assert!(matches!(
        db.workflow(&key(), "r"),
        Err(Error::WorkflowMissing)
    ));
    conn.execute_batch("DROP TRIGGER fail_second").unwrap();
    db.start_workflow(&key(), "r", &plan()).unwrap();
    assert_eq!(db.workflow(&key(), "r").unwrap().len(), 3);
}
