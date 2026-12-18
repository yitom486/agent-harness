//! Inject failures into a temporary database. No model calls or external services.
#![cfg(feature = "sqlite")]

use agent_harness::{Channel, Error, Harness, Key, State, Step, StepAction};
use rusqlite::Connection;
use tempfile::tempdir;

fn key() -> Key {
    Key::new("team", "owner", Channel::Topic, "batch")
}

fn plan() -> Vec<Step> {
    (0..3)
        .map(|i| Step {
            id: i.to_string(),
            input: format!("input {i}"),
        })
        .collect()
}

fn states(db: &Harness) -> Vec<State> {
    db.workflow(&key(), "r")
        .unwrap()
        .into_iter()
        .map(|c| c.state)
        .collect()
}

// A deferred constraint fails at COMMIT, after the phase update succeeded.
fn fail_commit(conn: &Connection, phase: &str) {
    conn.execute_batch(
        "CREATE TABLE fault (
        missing INTEGER REFERENCES workflows(id) DEFERRABLE INITIALLY DEFERRED
    );
    CREATE TABLE fault_phase (phase TEXT);
    CREATE TRIGGER inject AFTER UPDATE OF phase ON workflow_steps
    WHEN NEW.phase=(SELECT phase FROM fault_phase)
    BEGIN INSERT INTO fault VALUES (-1); END;",
    )
    .unwrap();
    conn.execute("INSERT INTO fault_phase VALUES (?)", [phase])
        .unwrap();
}

fn assert_commit_rejected(result: agent_harness::Result<Option<agent_harness::StepResult>>) {
    let Err(Error::Storage(rusqlite::Error::SqliteFailure(err, _))) = result else {
        panic!("expected a deferred constraint failure, got {result:?}")
    };
    assert_eq!(
        err.extended_code.get(),
        rusqlite::ffi::SQLITE_CONSTRAINT_FOREIGNKEY
    );
}

#[test]
fn failed_dispatch_commit_never_calls_the_tool() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("db");
    let mut db = Harness::open(&path).unwrap();
    db.start_workflow(&key(), "r", &plan()).unwrap();
    let conn = Connection::open(&path).unwrap();
    fail_commit(&conn, "sent");
    assert_commit_rejected(db.run_step(&key(), "r", |_, _, _| panic!("dispatch did not commit")));
    drop(db);

    let mut db = Harness::open(&path).unwrap();
    assert_eq!(states(&db), [State::Opening, State::Queued, State::Queued]);
    let pending = db.pending_step(&key(), "r").unwrap().unwrap();
    assert!(!pending.dispatched);
    conn.execute_batch("DROP TRIGGER inject").unwrap();
    db.update_step(&key(), "r", &pending.ticket, StepAction::Release)
        .unwrap();
    let next = db.claim_step(&key(), "r").unwrap().unwrap();
    assert_eq!(next.effect_id, pending.effect_id);
    assert_ne!(next.ticket, pending.ticket);
}

#[test]
fn failed_result_commit_requires_receipt_without_redelivery() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("db");
    let mut db = Harness::open(&path).unwrap();
    db.start_workflow(&key(), "r", &plan()).unwrap();
    let conn = Connection::open(&path).unwrap();
    fail_commit(&conn, "done");
    let mut receipt = None;
    assert_commit_rejected(db.run_step(&key(), "r", |_, _, id| {
        receipt = Some(id.to_owned());
        Ok("written".into())
    }));
    drop(db);

    let mut db = Harness::open(&path).unwrap();
    assert_eq!(states(&db), [State::Sent, State::Queued, State::Queued]);
    assert!(matches!(
        db.run_step(&key(), "r", |_, _, _| panic!("duplicate")),
        Err(Error::Pending)
    ));
    let pending = db.pending_step(&key(), "r").unwrap().unwrap();
    assert!(pending.dispatched);
    assert_eq!(pending.effect_id, receipt.unwrap());
    conn.execute_batch("DROP TRIGGER inject").unwrap();
    db.update_step(
        &key(),
        "r",
        &pending.ticket,
        StepAction::Complete {
            output: "written".into(),
        },
    )
    .unwrap();
    assert_eq!(db.claim_step(&key(), "r").unwrap().unwrap().step.id, "1");
}

#[test]
fn failed_suffix_cancellation_restores_the_entire_active_step() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("db");
    let mut db = Harness::open(&path).unwrap();
    db.start_workflow(&key(), "r", &plan()).unwrap();
    let claim = db.claim_step(&key(), "r").unwrap().unwrap();
    db.update_step(&key(), "r", &claim.ticket, StepAction::Dispatch)
        .unwrap();
    let conn = Connection::open(&path).unwrap();
    // FAIL leaves earlier writes intact until the enclosing transaction rolls back.
    conn.execute_batch(
        "CREATE TRIGGER interrupt AFTER UPDATE ON workflow_steps
        WHEN NEW.phase='cancelled'
        BEGIN SELECT RAISE(FAIL,'cancel interrupted'); END;",
    )
    .unwrap();
    assert!(matches!(
        db.update_step(&key(), "r", &claim.ticket, StepAction::Abandon),
        Err(Error::Storage(_))
    ));
    drop(db);

    let mut db = Harness::open(&path).unwrap();
    assert_eq!(states(&db), [State::Sent, State::Queued, State::Queued]);
    assert_eq!(
        db.pending_step(&key(), "r").unwrap().unwrap().ticket,
        claim.ticket
    );
    conn.execute_batch("DROP TRIGGER interrupt").unwrap();
    db.update_step(&key(), "r", &claim.ticket, StepAction::Abandon)
        .unwrap();
    assert_eq!(
        states(&db),
        [State::Abandoned, State::Cancelled, State::Cancelled]
    );
}
