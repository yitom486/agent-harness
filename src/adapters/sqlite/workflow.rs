use super::{SqliteStore, changed, ledger::decode_state, transaction};
use crate::{
    Channel, Checkpoint, Error, Key, PendingStep, Result, Step, StepAction, StepClaim, Ticket,
    UnfinishedWorkflow, ports::WorkflowStore,
};
use rusqlite::{Connection, OptionalExtension, params};

fn scope<'a>(key: &'a Key, run: &'a str) -> [&'a str; 5] {
    let [workspace, principal, channel, name] = key.parts();
    [workspace, principal, channel, name, run]
}

fn workflow_id(db: &Connection, key: &Key, run: &str) -> Result<i64> {
    db.query_row(
        "SELECT id FROM workflows WHERE workspace=? AND principal=? AND channel=? AND name=? AND run=?",
        scope(key, run),
        |row| row.get(0),
    ).optional()?.ok_or(Error::WorkflowMissing)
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

impl WorkflowStore for SqliteStore {
    fn start_workflow(&mut self, key: &Key, run: &str, steps: &[Step]) -> Result<()> {
        let tx = transaction(&mut self.0)?;
        let inserted = tx.execute(
            "INSERT INTO workflows(workspace,principal,channel,name,run) VALUES (?,?,?,?,?)
             ON CONFLICT(workspace,principal,channel,name,run) DO NOTHING",
            scope(key, run),
        )?;
        let id = workflow_id(&tx, key, run)?;
        if inserted == 0 {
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
        let next: Option<(i64, String)> = tx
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
        let claim = tx.query_row(
            "UPDATE workflow_steps SET phase='opening',ticket=lower(hex(randomblob(16)))
             WHERE workflow=? AND position=? AND phase='queued' RETURNING step,input,effect_id,ticket",
            params![id, position],
            |r| Ok(StepClaim {
                step: Step { id: r.get(0)?, input: r.get(1)? },
                effect_id: r.get(2)?,
                ticket: Ticket(r.get(3)?),
            }),
        )?;
        tx.commit()?;
        Ok(Some(claim))
    }

    fn pending_step(&self, key: &Key, run: &str) -> Result<Option<PendingStep>> {
        let id = workflow_id(&self.0, key, run)?;
        Ok(self
            .0
            .query_row(
                "SELECT step,effect_id,ticket,phase='sent' FROM workflow_steps
             WHERE workflow=? AND phase IN ('opening','sent')",
                [id],
                |r| {
                    Ok(PendingStep {
                        id: r.get(0)?,
                        effect_id: r.get(1)?,
                        ticket: Ticket(r.get(2)?),
                        dispatched: r.get(3)?,
                    })
                },
            )
            .optional()?)
    }

    fn update_step(
        &mut self,
        key: &Key,
        run: &str,
        ticket: &Ticket,
        action: StepAction,
    ) -> Result<()> {
        let (from, to, output) = match action {
            StepAction::Release => ("opening", "queued", None),
            StepAction::Dispatch => ("opening", "sent", None),
            StepAction::Complete { output } => ("sent", "done", Some(output)),
            StepAction::RetryAfterNoEffect => ("sent", "queued", None),
            StepAction::Abandon => ("sent", "abandoned", None),
        };
        let tx = transaction(&mut self.0)?;
        let id = workflow_id(&tx, key, run)?;
        changed(tx.execute(
            "UPDATE workflow_steps SET phase=?1,output=?2,
             ticket=CASE WHEN ?1='sent' THEN ticket ELSE NULL END
             WHERE workflow=?3 AND ticket=?4 AND phase=?5",
            params![to, output, id, ticket.as_str(), from],
        )?)?;
        if to == "abandoned" {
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
