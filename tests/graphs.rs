#![cfg(feature = "sqlite")]
use agent_harness::{Channel, Error, Harness, Key, State, StepAction, Task};
use tempfile::tempdir;

fn key() -> Key {
    Key::new("team", "owner", Channel::Topic, "batch")
}
fn task(id: &str, needs: &[&str]) -> Task {
    Task {
        id: id.into(),
        input: format!("input:{id}"),
        depends_on: needs.iter().map(|s| s.to_string()).collect(),
    }
}
fn finish(db: &mut Harness, ticket: &agent_harness::Ticket) {
    db.update_step(&key(), "r", ticket, StepAction::Dispatch)
        .unwrap();
    db.update_step(
        &key(),
        "r",
        ticket,
        StepAction::Complete {
            output: "ok".into(),
        },
    )
    .unwrap();
}
#[test]
fn expanded_plan_waits_for_every_branch_across_restart() {
    let root = tempdir().unwrap();
    let path = root.path().join("db");
    let k = key();
    let plan = [task("join", &["plan"]), task("plan", &[])];
    let mut db = Harness::open(&path).unwrap();
    db.start_graph(&k, "r", &plan, 2).unwrap();
    let first = db.claim_step(&k, "r").unwrap().unwrap();
    assert_eq!(first.step.id, "plan");
    db.update_step(&k, "r", &first.ticket, StepAction::Dispatch)
        .unwrap();
    db.update_step(
        &k,
        "r",
        &first.ticket,
        StepAction::Expand {
            output: "split".into(),
            tasks: vec![task("a", &[]), task("b", &[]), task("check", &["a"])],
        },
    )
    .unwrap();
    let a = db.claim_step(&k, "r").unwrap().unwrap();
    let b = db.claim_step(&k, "r").unwrap().unwrap();
    assert_eq!((&*a.step.id, &*b.step.id), ("a", "b"));
    drop(db);
    let mut db = Harness::open(&path).unwrap();
    db.start_graph(&k, "r", &plan, 2).unwrap();
    assert_eq!(db.pending_steps(&k, "r").unwrap().len(), 2);
    assert!(db.pending_step(&k, "r").is_err());
    finish(&mut db, &a.ticket);
    let check = db.claim_step(&k, "r").unwrap().unwrap();
    assert_eq!(check.step.id, "check");
    finish(&mut db, &check.ticket);
    assert!(matches!(db.claim_step(&k, "r"), Err(Error::Pending)));
    finish(&mut db, &b.ticket);
    let join = db.claim_step(&k, "r").unwrap().unwrap();
    assert_eq!(join.step.id, "join");
    finish(&mut db, &join.ticket);
    assert!(db.claim_step(&k, "r").unwrap().is_none());
    assert!(
        db.workflow(&k, "r")
            .unwrap()
            .iter()
            .all(|step| matches!(step.state, State::Done { .. }))
    );
}

#[test]
fn invalid_graphs_and_failed_expansion_leave_no_partial_work() {
    let mut db = Harness::open(":memory:").unwrap();
    let k = key();
    for bad in [
        vec![task("x", &["missing"])],
        vec![task("x", &["x"])],
        vec![task("x", &["y"]), task("y", &["x"])],
        vec![task("x", &[]), task("y", &["x", "x"])],
    ] {
        assert!(matches!(
            db.start_graph(&k, "r", &bad, 1),
            Err(Error::InvalidDependencies)
        ));
    }
    let plan = [task("x", &[]), task("join", &["x"])];
    assert!(matches!(
        db.start_graph(&k, "r", &plan, 0),
        Err(Error::Invalid)
    ));
    assert!(matches!(db.workflow(&k, "r"), Err(Error::WorkflowMissing)));
    db.start_graph(&k, "r", &plan, 2).unwrap();
    assert!(matches!(
        db.start_graph(&k, "r", &plan, 1),
        Err(Error::PlanConflict)
    ));
    assert!(matches!(
        db.start_graph(&k, "r", &[task("x", &[]), task("join", &[])], 2),
        Err(Error::PlanConflict)
    ));
    let c = db.claim_step(&k, "r").unwrap().unwrap();
    db.update_step(&k, "r", &c.ticket, StepAction::Dispatch)
        .unwrap();
    for tasks in [
        vec![task("p", &["join"])],
        vec![task("p", &[]), task("join", &[])],
        vec![task("a", &["b"]), task("b", &["a"])],
    ] {
        assert!(
            db.update_step(
                &k,
                "r",
                &c.ticket,
                StepAction::Expand {
                    output: "ok".into(),
                    tasks
                }
            )
            .is_err()
        );
        let state = db.workflow(&k, "r").unwrap();
        assert_eq!(state.len(), 2);
        assert_eq!(state[0].state, State::Sent);
        assert_eq!(state[1].state, State::Queued);
    }
    db.update_step(
        &k,
        "r",
        &c.ticket,
        StepAction::Expand {
            output: "ok".into(),
            tasks: vec![task("p", &[])],
        },
    )
    .unwrap();
    assert!(matches!(
        db.update_step(
            &k,
            "r",
            &c.ticket,
            StepAction::Expand {
                output: "ok".into(),
                tasks: vec![task("extra", &[])]
            }
        ),
        Err(Error::Stale)
    ));
}

#[test]
fn independent_connections_share_a_limit_and_abandon_fences_unsent_work() {
    use std::sync::{Arc, Barrier};
    let dir = tempdir().unwrap();
    let path = dir.path().join("db");
    let mut db = Harness::open(&path).unwrap();
    let k = key();
    let tasks: Vec<_> = (0..8).map(|n| task(&n.to_string(), &[])).collect();
    db.start_graph(&k, "r", &tasks, 3).unwrap();
    let barrier = Arc::new(Barrier::new(8));
    let workers: Vec<_> = (0..8)
        .map(|_| {
            let mut worker = Harness::open(&path).unwrap();
            let gate = barrier.clone();
            std::thread::spawn(move || {
                gate.wait();
                match worker.claim_step(&key(), "r") {
                    Ok(Some(_)) => 1,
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
        3
    );
    let pending = db.pending_steps(&k, "r").unwrap();
    assert_eq!(pending.len(), 3);
    for p in &pending[..2] {
        db.update_step(&k, "r", &p.ticket, StepAction::Dispatch)
            .unwrap();
    }
    db.update_step(&k, "r", &pending[0].ticket, StepAction::Abandon)
        .unwrap();
    assert!(matches!(
        db.update_step(&k, "r", &pending[2].ticket, StepAction::Dispatch),
        Err(Error::Stale)
    ));
    assert_eq!(
        db.pending_step(&k, "r").unwrap().unwrap().ticket,
        pending[1].ticket
    );
    assert!(matches!(db.claim_step(&k, "r"), Err(Error::Abandoned)));
    db.update_step(&k, "r", &pending[1].ticket, StepAction::RetryAfterNoEffect)
        .unwrap();
    assert!(
        db.unfinished_workflows("team", "owner", Channel::Topic)
            .unwrap()
            .is_empty()
    );
    assert!(
        db.workflow(&k, "r").unwrap()[1..]
            .iter()
            .all(|s| s.state == State::Cancelled)
    );
}

#[test]
fn concurrent_callbacks_checkpoint_siblings_and_reconcile_only_with_evidence() {
    use agent_harness::Evidence;
    use std::sync::{Mutex, mpsc};
    use std::time::Duration;
    let k = key();
    let mut db = Harness::open(":memory:").unwrap();
    db.start_graph(
        &k,
        "r",
        &[task("a", &[]), task("b", &[]), task("c", &["a", "b"])],
        2,
    )
    .unwrap();
    let (tx, rx) = mpsc::channel();
    let rx = Mutex::new(rx);
    let err = db
        .run_ready(&k, "r", 4, |step, _| {
            if step.id == "a" {
                rx.lock()
                    .unwrap()
                    .recv_timeout(Duration::from_secs(5))
                    .unwrap();
                Err(Error::Denied)
            } else {
                assert_eq!(step.id, "b");
                tx.send(()).unwrap();
                Ok("b saved".into())
            }
        })
        .unwrap_err();
    assert!(matches!(err, Error::Denied));
    let state = db.workflow(&k, "r").unwrap();
    assert_eq!(state[0].state, State::Sent);
    assert_eq!(
        state[1].state,
        State::Done {
            output: "b saved".into()
        }
    );
    assert_eq!(state[2].state, State::Queued);
    let original = db.pending_step(&k, "r").unwrap().unwrap();
    assert_eq!(
        db.reconcile_steps(&k, "r", |_| Ok(Evidence::Unknown))
            .unwrap(),
        0
    );
    assert!(matches!(db.claim_step(&k, "r"), Err(Error::Pending)));
    assert_eq!(
        db.reconcile_steps(&k, "r", |p| {
            assert_eq!(p.effect_id, original.effect_id);
            Ok(Evidence::StoppedWithoutEffect)
        })
        .unwrap(),
        1
    );
    let retry = db
        .run_ready(&k, "r", 2, |s, effect| {
            assert_eq!(s.id, "a");
            assert_eq!(effect, original.effect_id);
            Ok("retry".into())
        })
        .unwrap();
    assert_eq!(retry.len(), 1);
    let join = db.claim_step(&k, "r").unwrap().unwrap();
    assert_eq!(join.step.id, "c");
    db.update_step(&k, "r", &join.ticket, StepAction::Dispatch)
        .unwrap();
    db.reconcile_steps(&k, "r", |_| Ok(Evidence::Completed("receipt".into())))
        .unwrap();
    assert!(
        db.run_ready(&k, "r", 2, |_, _| panic!("duplicate"))
            .unwrap()
            .is_empty()
    );
}

#[test]
fn upgrade_keeps_v4_active_ticket_and_sequential_order() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("db");
    let conn = rusqlite::Connection::open(&path).unwrap();
    for sql in [
        include_str!("../src/migrations/001.sql"),
        include_str!("../src/migrations/002.sql"),
        include_str!("../src/migrations/003.sql"),
        include_str!("../src/migrations/004.sql"),
    ] {
        conn.execute_batch(sql).unwrap();
    }
    conn.execute_batch(
        "INSERT INTO workflows VALUES (1,'team','owner','topic','batch','r');
        INSERT INTO workflow_steps(workflow,position,step,input,phase,ticket)
        VALUES (1,0,'a','input:a','sent','old-ticket'),(1,1,'b','input:b','queued',NULL);",
    )
    .unwrap();
    drop(conn);
    let mut db = Harness::open(&path).unwrap();
    let k = key();
    assert!(matches!(
        db.start_graph(&k, "r", &[task("a", &[]), task("b", &[])], 2),
        Err(Error::PlanConflict)
    ));
    assert!(matches!(db.claim_step(&k, "r"), Err(Error::Pending)));
    let old = db.pending_step(&k, "r").unwrap().unwrap();
    assert_eq!(old.ticket.as_str(), "old-ticket");
    assert!(old.dispatched);
    db.update_step(
        &k,
        "r",
        &old.ticket,
        StepAction::Complete {
            output: "ok".into(),
        },
    )
    .unwrap();
    assert_eq!(db.claim_step(&k, "r").unwrap().unwrap().step.id, "b");
}

#[test]
fn nested_expansion_reconciles_without_rerunning_the_planner() {
    use agent_harness::Evidence;
    let mut db = Harness::open(":memory:").unwrap();
    let k = key();
    db.start_graph(&k, "r", &[task("plan", &[]), task("join", &["plan"])], 2)
        .unwrap();
    for (id, child) in [("plan", "inner"), ("inner", "leaf")] {
        let claim = db.claim_step(&k, "r").unwrap().unwrap();
        assert_eq!(claim.step.id, id);
        db.update_step(&k, "r", &claim.ticket, StepAction::Dispatch)
            .unwrap();
        assert_eq!(
            db.reconcile_steps(&k, "r", |p| {
                assert_eq!(p.id, id);
                Ok(Evidence::Expanded {
                    output: "verified".into(),
                    tasks: vec![task(child, &[])],
                })
            })
            .unwrap(),
            1
        );
    }
    let leaf = db.claim_step(&k, "r").unwrap().unwrap();
    assert_eq!(leaf.step.id, "leaf");
    assert!(matches!(db.claim_step(&k, "r"), Err(Error::Pending)));
    finish(&mut db, &leaf.ticket);
    assert_eq!(db.claim_step(&k, "r").unwrap().unwrap().step.id, "join");
}
