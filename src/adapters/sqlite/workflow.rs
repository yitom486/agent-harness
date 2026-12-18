mod graph;
mod limits;
use super::{SqliteStore, changed, ledger::decode_state, transaction};
use crate::{
    Channel, Checkpoint, Error, Key, PendingStep, Result, Step, StepAction, StepClaim, Task,
    Ticket, UnfinishedWorkflow, WorkflowPolicy, WorkflowUsage, ports::WorkflowStore,
};
use rusqlite::{Connection, OptionalExtension, params};

fn scope<'a>(key: &'a Key, run: &'a str) -> [&'a str; 5] {
    let [workspace, principal, channel, name] = key.parts();
    [workspace, principal, channel, name, run]
}

fn workflow_id(db: &Connection, key: &Key, run: &str) -> Result<i64> {
    let sql = "SELECT id,trace_id FROM workflows
               WHERE workspace=? AND principal=? AND channel=? AND name=? AND run=?";
    db.query_row(sql, scope(key, run), |row| {
        let span = tracing::Span::current();
        if span.metadata().is_some_and(|m| {
            m.name() == "workflow.operation" && m.target() == "agent_harness::workflow"
        }) {
            span.record("trace_id", row.get::<_, String>(1)?);
        }
        row.get(0)
    })
    .optional()?
    .ok_or(Error::WorkflowMissing)
}

fn verify_plan(db: &Connection, id: i64, steps: &[Step]) -> Result<()> {
    let mut query =
        db.prepare("SELECT step,input FROM workflow_steps WHERE workflow=? ORDER BY position")?;
    let mut rows = query.query([id])?;
    for step in steps {
        let row = rows.next()?.ok_or(Error::PlanConflict)?;
        if row.get_ref(0)?.as_str().ok() != Some(step.id.as_str())
            || row.get_ref(1)?.as_str().ok() != Some(step.input.as_str())
        {
            return Err(Error::PlanConflict);
        }
    }
    if rows.next()?.is_some() {
        return Err(Error::PlanConflict);
    }
    Ok(())
}

fn cancel_remaining(db: &Connection, id: i64) -> Result<usize> {
    Ok(db.execute(
        "UPDATE workflow_steps SET phase='cancelled' WHERE workflow=? AND phase='queued'",
        [id],
    )?)
}

fn register(db: &Connection, key: &Key, run: &str) -> Result<(i64, usize)> {
    let inserted = db.execute(
        "INSERT INTO workflows(workspace,principal,channel,name,run,trace_id) VALUES (?,?,?,?,?,lower(hex(randomblob(16))))
             ON CONFLICT(workspace,principal,channel,name,run) DO NOTHING",
        scope(key, run),
    )?;
    let id = workflow_id(db, key, run)?;

    Ok((id, inserted))
}

fn next_ordered(db: &Connection, id: i64) -> Result<Option<i64>> {
    let next: Option<(i64, String)> = db
        .query_row(
            "SELECT position,phase FROM workflow_steps
             WHERE workflow=? AND phase != 'done' ORDER BY position LIMIT 1",
            [id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    let Some((position, phase)) = next else {
        return Ok(None);
    };
    match phase.as_str() {
        "queued" => (),
        "opening" | "sent" => return Err(Error::Pending),
        "abandoned" => return Err(Error::Abandoned),
        "cancelled" => return Err(Error::Cancelled),
        _ => return Err(Error::DatabaseFormat),
    }

    Ok(Some(position))
}

impl WorkflowStore for SqliteStore {
    fn start_graph(
        &mut self,
        key: &Key,
        run: &str,
        tasks: &[Task],
        parallelism: u16,
        policy: Option<WorkflowPolicy>,
    ) -> Result<()> {
        let tx = transaction(&mut self.0)?;
        let (id, inserted) = register(&tx, key, run)?;
        limits::register(&tx, id, inserted, policy)?;
        if inserted == 0 {
            graph::verify(&tx, id, tasks, parallelism)?;
        } else {
            graph::initialize(&tx, id, tasks, parallelism)?;
        }
        tx.commit()?;
        Ok(())
    }

    fn start_workflow(
        &mut self,
        key: &Key,
        run: &str,
        steps: &[Step],
        policy: Option<WorkflowPolicy>,
    ) -> Result<()> {
        let tx = transaction(&mut self.0)?;
        let (id, inserted) = register(&tx, key, run)?;
        limits::register(&tx, id, inserted, policy)?;
        if inserted == 0 {
            if graph::limit(&tx, id)?.is_some() {
                return Err(Error::PlanConflict);
            }
            verify_plan(&tx, id, steps)?;
        } else {
            let mut insert = tx.prepare(
                "INSERT INTO workflow_steps(workflow,position,step,input) VALUES (?,?,?,?)",
            )?;
            for (position, step) in (0_i64..).zip(steps) {
                insert.execute(params![id, position, step.id, step.input])?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    fn workflow_usage(&self, key: &Key, run: &str) -> Result<WorkflowUsage> {
        limits::usage(&self.0, workflow_id(&self.0, key, run)?)
    }

    fn workflow(&self, key: &Key, run: &str) -> Result<Vec<Checkpoint>> {
        let id = workflow_id(&self.0, key, run)?;
        let mut stmt = self.0.prepare(
            "SELECT step,phase,output FROM workflow_steps WHERE workflow=? ORDER BY position",
        )?;
        let mut rows = stmt.query([id])?;
        let mut result = Vec::new();
        while let Some(row) = rows.next()? {
            result.push(Checkpoint {
                id: row.get(0)?,
                state: decode_state(&row.get::<_, String>(1)?, row.get(2)?)?,
            });
        }
        Ok(result)
    }

    fn unfinished_workflows(
        &self,
        workspace: &str,
        principal: &str,
        channel: Channel,
    ) -> Result<Vec<UnfinishedWorkflow>> {
        let mut stmt = self.0.prepare(
            "SELECT name,run FROM workflows w WHERE workspace=? AND principal=? AND channel=?
             AND EXISTS (SELECT 1 FROM workflow_steps s WHERE s.workflow=w.id
                         AND s.phase IN ('queued','opening','sent')) ORDER BY w.id",
        )?;
        Ok(stmt
            .query_map([workspace, principal, channel.name()], |r| {
                Ok(UnfinishedWorkflow {
                    name: r.get(0)?,
                    run: r.get(1)?,
                })
            })?
            .collect::<rusqlite::Result<_>>()?)
    }

    fn claim_step(&mut self, key: &Key, run: &str) -> Result<Option<StepClaim>> {
        let tx = transaction(&mut self.0)?;
        let id = workflow_id(&tx, key, run)?;
        let policy = limits::read(&tx, id)?;
        let now = limits::now_ms()?;
        let position = match graph::limit(&tx, id)? {
            Some(limit) => graph::ready(&tx, id, limit, now, policy.map(|p| p.max_attempts))?,
            None => next_ordered(&tx, id)?,
        };
        let Some(position) = position else {
            return Ok(None);
        };
        limits::reserve(&tx, id, position, policy, now)?;
        let trace_id: String =
            tx.query_row("SELECT trace_id FROM workflows WHERE id=?", [id], |r| {
                r.get(0)
            })?;
        let claim = tx.query_row(
            "UPDATE workflow_steps SET phase='opening',ticket=lower(hex(randomblob(16)))
             WHERE workflow=? AND position=? AND phase='queued' RETURNING step,input,effect_id,ticket,attempts+1",
            params![id, position],
            |r| Ok(StepClaim {
                step: Step { id: r.get(0)?, input: r.get(1)? },
                attempt: r.get(4)?,
                policy,
                trace_id,
                position,
                effect_id: r.get(2)?,
                ticket: Ticket(r.get(3)?),
            }),
        )?;
        tx.commit()?;
        Ok(Some(claim))
    }

    fn pending_steps(&self, key: &Key, run: &str) -> Result<Vec<PendingStep>> {
        let id = workflow_id(&self.0, key, run)?;
        let mut query = self.0.prepare(
            "SELECT step,effect_id,ticket,phase='sent' FROM workflow_steps
             WHERE workflow=? AND phase IN ('opening','sent') ORDER BY position",
        )?;
        Ok(query
            .query_map([id], |r| {
                Ok(PendingStep {
                    id: r.get(0)?,
                    effect_id: r.get(1)?,
                    ticket: Ticket(r.get(2)?),
                    dispatched: r.get(3)?,
                })
            })?
            .collect::<rusqlite::Result<_>>()?)
    }

    fn update_step(
        &mut self,
        key: &Key,
        run: &str,
        ticket: &Ticket,
        action: StepAction,
    ) -> Result<()> {
        let tx = transaction(&mut self.0)?;
        let id = workflow_id(&tx, key, run)?;
        let (from, to, output) = match action {
            StepAction::Release => ("opening", "queued", None),
            StepAction::Dispatch => {
                limits::dispatch(&tx, id, ticket)?;
                ("opening", "sent", None)
            }
            StepAction::Complete { output } => ("sent", "done", Some(output)),
            StepAction::Expand { output, tasks } => {
                let parent: String = tx.query_row(
                    "SELECT step FROM workflow_steps WHERE workflow=? AND ticket=? AND phase='sent'",
                    params![id, ticket.as_str()],
                    |r| r.get(0),
                ).optional()?.ok_or(Error::Stale)?;
                if graph::stopped(&tx, id)? {
                    return Err(Error::Abandoned);
                }
                let usage = limits::usage(&tx, id)?;
                if let Some(p) = usage.policy {
                    p.validate((usage.steps as usize).saturating_add(tasks.len()))?;
                }
                graph::expand(&tx, id, &parent, &tasks)?;
                ("sent", "done", Some(output))
            }
            StepAction::RetryAfterNoEffect if graph::stopped(&tx, id)? => {
                ("sent", "cancelled", None)
            }
            StepAction::RetryAfterNoEffect => {
                limits::retry(&tx, id, ticket)?;
                ("sent", "queued", None)
            }
            StepAction::Abandon => ("sent", "abandoned", None),
        };
        changed(tx.execute(
            "UPDATE workflow_steps SET phase=?1,output=?2,
             ticket=CASE WHEN ?1='sent' THEN ticket ELSE NULL END
             WHERE workflow=?3 AND ticket=?4 AND phase=?5",
            params![to, output, id, ticket.as_str(), from],
        )?)?;
        if to == "abandoned" {
            // Revoke unsent siblings atomically. Already dispatched work still needs evidence.
            tx.execute(
                "UPDATE workflow_steps SET phase='cancelled',ticket=NULL
                        WHERE workflow=? AND phase='opening'",
                [id],
            )?;
            cancel_remaining(&tx, id)?;
        }
        tx.commit()?;
        Ok(())
    }

    fn cancel_workflow(&mut self, key: &Key, run: &str) -> Result<()> {
        let tx = transaction(&mut self.0)?;
        let id = workflow_id(&tx, key, run)?;
        if tx
            .prepare(
                "SELECT 1 FROM workflow_steps WHERE workflow=? AND phase IN ('opening','sent')",
            )?
            .exists([id])?
        {
            return Err(Error::Pending);
        }
        if cancel_remaining(&tx, id)? == 0 {
            return Err(Error::Stale);
        }
        tx.commit()?;
        Ok(())
    }
}
