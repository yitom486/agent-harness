//! All mutations run inside the caller's immediate transaction.
use crate::{Error, Result, Task};
use rusqlite::{Connection, OptionalExtension, params};
use std::collections::HashSet;

pub(super) fn limit(db: &Connection, id: i64) -> Result<Option<u16>> {
    Ok(db
        .query_row(
            "SELECT parallelism FROM workflow_graphs WHERE workflow=?",
            [id],
            |r| r.get(0),
        )
        .optional()?)
}

pub(super) fn initialize(db: &Connection, id: i64, tasks: &[Task], parallelism: u16) -> Result<()> {
    db.execute(
        "INSERT INTO workflow_graphs(workflow,parallelism,initial_count) VALUES (?,?,?)",
        params![id, parallelism, tasks.len() as i64],
    )?;
    insert_batch(db, id, 0, tasks)
}

fn insert_batch(db: &Connection, id: i64, offset: i64, tasks: &[Task]) -> Result<()> {
    let mut node = db.prepare(
        "INSERT INTO workflow_steps(workflow,position,step,input) VALUES (?,?,?,?)
         ON CONFLICT(workflow,step) DO NOTHING",
    )?;
    for (pos, task) in (offset..).zip(tasks) {
        if node.execute(params![id, pos, task.id, task.input])? == 0 {
            return Err(Error::PlanConflict);
        }
    }
    let mut edge =
        db.prepare("INSERT INTO workflow_edges(workflow,child,prerequisite) VALUES (?,?,?)")?;
    for task in tasks {
        for dep in &task.depends_on {
            edge.execute(params![id, task.id, dep])?;
        }
    }
    Ok(())
}

/// Compare only submitted nodes and edges. Expansion never changes an original edge.
pub(super) fn verify(db: &Connection, id: i64, tasks: &[Task], parallelism: u16) -> Result<()> {
    if limit(db, id)? != Some(parallelism) {
        return Err(Error::PlanConflict);
    }
    let count: i64 = db.query_row(
        "SELECT initial_count FROM workflow_graphs WHERE workflow=?",
        [id],
        |r| r.get(0),
    )?;
    if count != tasks.len() as i64 {
        return Err(Error::PlanConflict);
    }
    let mut nodes = db.prepare(
        "SELECT step,input FROM workflow_steps WHERE workflow=? AND position<? ORDER BY position",
    )?;
    let mut rows = nodes.query(params![id, count])?;
    let mut deps = db.prepare(
        "SELECT e.prerequisite FROM workflow_edges e JOIN workflow_steps s
         ON s.workflow=e.workflow AND s.step=e.prerequisite
         WHERE e.workflow=? AND e.child=? AND s.position<?",
    )?;
    for task in tasks {
        let row = rows.next()?.ok_or(Error::DatabaseFormat)?;
        if row.get::<_, String>(0)? != task.id || row.get::<_, String>(1)? != task.input {
            return Err(Error::PlanConflict);
        }
        let actual = deps
            .query_map(params![id, task.id, count], |r| r.get::<_, String>(0))?
            .collect::<rusqlite::Result<HashSet<_>>>()?;
        if actual.len() != task.depends_on.len()
            || !task.depends_on.iter().all(|s| actual.contains(s))
        {
            return Err(Error::PlanConflict);
        }
    }
    Ok(())
}

pub(super) fn expand(db: &Connection, id: i64, parent: &str, tasks: &[Task]) -> Result<()> {
    if limit(db, id)?.is_none() {
        return Err(Error::PlanConflict);
    }
    let offset: i64 = db.query_row(
        "SELECT MAX(position)+1 FROM workflow_steps WHERE workflow=?",
        [id],
        |r| r.get(0),
    )?;
    insert_batch(db, id, offset, tasks)?;
    // Hook each old successor to every leaf before attaching roots to the parent.
    // Internal dependencies name only nodes in this fresh batch, so no back edge is possible.
    let internal: HashSet<_> = tasks.iter().flat_map(|t| t.depends_on.iter()).collect();
    let mut gate = db.prepare(
        "INSERT INTO workflow_edges(workflow,child,prerequisite)
         SELECT workflow,child,?3 FROM workflow_edges WHERE workflow=?1 AND prerequisite=?2",
    )?;
    for leaf in tasks.iter().filter(|t| !internal.contains(&t.id)) {
        gate.execute(params![id, parent, leaf.id])?;
    }
    let mut link =
        db.prepare("INSERT INTO workflow_edges(workflow,child,prerequisite) VALUES (?,?,?)")?;
    for root in tasks.iter().filter(|t| t.depends_on.is_empty()) {
        link.execute(params![id, root.id, parent])?;
    }
    Ok(())
}

pub(super) fn stopped(db: &Connection, id: i64) -> Result<bool> {
    Ok(db
        .prepare("SELECT 1 FROM workflow_steps WHERE workflow=? AND phase='abandoned'")?
        .exists([id])?)
}

pub(super) fn ready(
    db: &Connection,
    id: i64,
    limit: u16,
    now: i64,
    max_attempts: Option<u16>,
) -> Result<Option<i64>> {
    let active: u16 = db.query_row(
        "SELECT count(*) FROM workflow_steps WHERE workflow=? AND phase IN ('opening','sent')",
        [id],
        |r| r.get(0),
    )?;
    if stopped(db, id)? {
        return Err(Error::Abandoned);
    }
    if active >= limit {
        return Err(Error::Pending);
    }
    const READY: &str = "SELECT s.position FROM workflow_steps s
         WHERE s.workflow=?1 AND s.phase='queued' AND NOT EXISTS (
           SELECT 1 FROM workflow_edges e JOIN workflow_steps p
           ON p.workflow=e.workflow AND p.step=e.prerequisite
           WHERE e.workflow=s.workflow AND e.child=s.step AND p.phase!='done'
         )";
    let next = if let Some(cap) = max_attempts {
        // Never let a sleeping or exhausted task stall independent siblings.
        db.query_row(
            &format!(
                "{READY} ORDER BY s.attempts>=?2,
            CASE WHEN s.ready_at>?3 THEN s.ready_at ELSE 0 END,s.position LIMIT 1"
            ),
            params![id, cap, now],
            |r| r.get(0),
        )
        .optional()?
    } else {
        db.query_row(&format!("{READY} ORDER BY s.position LIMIT 1"), [id], |r| {
            r.get(0)
        })
        .optional()?
    };
    if next.is_none() {
        if active > 0 {
            return Err(Error::Pending);
        }
        if db
            .prepare("SELECT 1 FROM workflow_steps WHERE workflow=? AND phase='cancelled'")?
            .exists([id])?
        {
            return Err(Error::Cancelled);
        }
        if db
            .prepare("SELECT 1 FROM workflow_steps WHERE workflow=? AND phase='queued'")?
            .exists([id])?
        {
            return Err(Error::DatabaseFormat);
        }
    }
    Ok(next)
}
