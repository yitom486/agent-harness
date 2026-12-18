//! Called under the same immediate transaction as the state change.
use crate::{Allowance, Error, Result, Ticket, WorkflowPolicy, WorkflowUsage};
use rusqlite::{Connection, OptionalExtension, params};
use std::time::{SystemTime, UNIX_EPOCH};

pub(super) fn now_ms() -> Result<i64> {
    let elapsed = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|e| Error::Backend(Box::new(e)))?;
    i64::try_from(elapsed.as_millis()).map_err(|_| Error::Invalid)
}

pub(super) fn read(db: &Connection, id: i64) -> Result<Option<WorkflowPolicy>> {
    let sql = "SELECT max_steps,max_dispatches,max_attempts,timeout_ms,backoff_ms,
                      max_backoff_ms,tokens,tokens_per_attempt,cost,cost_per_attempt
               FROM workflow_limits WHERE workflow=?";
    Ok(db
        .query_row(sql, [id], |r| {
            let allowance = |i: usize| -> rusqlite::Result<Option<Allowance>> {
                r.get::<_, Option<u32>>(i)?
                    .map(|total| {
                        Ok(Allowance {
                            total,
                            per_attempt: r.get(i + 1)?,
                        })
                    })
                    .transpose()
            };
            Ok(WorkflowPolicy {
                max_steps: r.get(0)?,
                max_dispatches: r.get(1)?,
                max_attempts: r.get(2)?,
                timeout_ms: r.get(3)?,
                backoff_ms: r.get(4)?,
                max_backoff_ms: r.get(5)?,
                tokens: allowance(6)?,
                cost_micros: allowance(8)?,
            })
        })
        .optional()?)
}

pub(super) fn register(
    db: &Connection,
    id: i64,
    inserted: usize,
    policy: Option<WorkflowPolicy>,
) -> Result<()> {
    if inserted == 0 {
        if read(db, id)? != policy {
            return Err(Error::PlanConflict);
        }
    } else if let Some(p) = policy {
        db.execute(
            "INSERT INTO workflow_limits VALUES (?,?,?,?,?,?,?,?,?,?,?)",
            params![
                id,
                p.max_steps,
                p.max_dispatches,
                p.max_attempts,
                p.timeout_ms,
                p.backoff_ms,
                p.max_backoff_ms,
                p.tokens.map(|a| a.total),
                p.tokens.map(|a| a.per_attempt),
                p.cost_micros.map(|a| a.total),
                p.cost_micros.map(|a| a.per_attempt)
            ],
        )?;
    }
    Ok(())
}

pub(super) fn usage(db: &Connection, id: i64) -> Result<WorkflowUsage> {
    let policy = read(db, id)?;
    Ok(db.query_row(
        "SELECT trace_id, dispatches,(SELECT count(*) FROM workflow_steps WHERE workflow=?1),
            (SELECT min(ready_at) FROM workflow_steps WHERE workflow=?1
             AND phase='queued' AND ready_at>?2 AND attempts<?3)
         FROM workflows WHERE id=?1",
        params![id, now_ms()?, policy.map(|p| p.max_attempts)],
        |r| {
            let dispatches = r.get::<_, i64>(1)? as u64;
            let reserved = |a: Allowance| dispatches * u64::from(a.per_attempt);
            Ok(WorkflowUsage {
                policy,
                trace_id: r.get(0)?,
                next_retry_at_ms: r.get(3)?,
                dispatches,
                steps: r.get::<_, i64>(2)? as u64,
                reserved_tokens: policy.and_then(|p| p.tokens).map(reserved),
                reserved_cost_micros: policy.and_then(|p| p.cost_micros).map(reserved),
            })
        },
    )?)
}

pub(super) fn reserve(
    db: &Connection,
    id: i64,
    pos: i64,
    policy: Option<WorkflowPolicy>,
    now: i64,
) -> Result<()> {
    let Some(p) = policy else { return Ok(()) };
    let (attempts, ready_at, spent, opening): (u32, i64, u32, u32) = db.query_row(
        "SELECT attempts,ready_at,(SELECT dispatches FROM workflows WHERE id=?1),
                (SELECT count(*) FROM workflow_steps WHERE workflow=?1 AND phase='opening')
         FROM workflow_steps WHERE workflow=?1 AND position=?2",
        params![id, pos],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
    )?;
    if attempts >= u32::from(p.max_attempts) || spent >= p.dispatch_limit() {
        return Err(Error::BudgetExhausted);
    }
    if opening >= p.dispatch_limit() - spent {
        return Err(Error::Pending);
    }
    if ready_at > now {
        return Err(Error::RetryDeferred { until_ms: ready_at });
    }
    Ok(())
}

pub(super) fn dispatch(db: &Connection, id: i64, ticket: &Ticket) -> Result<()> {
    super::changed(db.execute(
        "UPDATE workflow_steps SET attempts=attempts+1,ready_at=0
         WHERE workflow=? AND ticket=? AND phase='opening'",
        params![id, ticket.as_str()],
    )?)?;
    super::changed(db.execute(
        "UPDATE workflows SET dispatches=dispatches+1 WHERE id=?",
        [id],
    )?)
}

pub(super) fn retry(db: &Connection, id: i64, ticket: &Ticket) -> Result<()> {
    let Some(policy) = read(db, id)? else {
        return Ok(());
    };
    let attempt: u32 = db
        .query_row(
            "SELECT attempts FROM workflow_steps WHERE workflow=? AND ticket=? AND phase='sent'",
            params![id, ticket.as_str()],
            |r| r.get(0),
        )
        .optional()?
        .ok_or(Error::Stale)?;
    let delay = policy.retry_delay(attempt).as_millis() as i64;
    let ready = now_ms()?.saturating_add(delay);
    super::changed(db.execute(
        "UPDATE workflow_steps SET ready_at=? WHERE workflow=? AND ticket=? AND phase='sent'",
        params![ready, id, ticket.as_str()],
    )?)?;
    tracing::Span::current().record("retry_ms", delay);
    Ok(())
}
