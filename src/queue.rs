//! Durable requests use the same session, ticket, and receipt as direct calls.
use super::{Channel, Error, Harness, Key, Result, Ticket, changed, transaction, validate};
use rusqlite::{Connection, OptionalExtension, params};
use serde::Serialize;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum State {
    Queued,
    Opening,
    /// Dispatch authorized. Delivery can still be uncertain.
    Sent,
    Done {
        output: String,
    },
    Abandoned,
    Cancelled,
}

impl State {
    fn read(phase: &str, output: Option<String>) -> Result<Self> {
        match (phase, output) {
            ("queued", None) => Ok(Self::Queued),
            ("opening", None) => Ok(Self::Opening),
            ("sent", None) => Ok(Self::Sent),
            ("done", Some(output)) => Ok(Self::Done { output }),
            ("abandoned", None) => Ok(Self::Abandoned),
            ("cancelled", None) => Ok(Self::Cancelled),
            _ => Err(Error::DatabaseFormat),
        }
    }
}

#[derive(Debug, Serialize)]
pub struct Claim {
    pub ticket: Ticket,
    pub resume: Option<String>,
    pub request: String,
    pub input: String,
}

/// A recovery inventory, intentionally excluding inputs and tickets.
#[derive(Debug, Serialize)]
pub struct Unfinished {
    pub name: String,
    pub runtime: String,
    pub request: String,
    pub state: State,
    pub durable: bool,
}

fn session(db: &Connection, key: &Key, runtime: &str) -> Result<Option<(i64, Option<String>)>> {
    validate(&key.params())?;
    validate(&[runtime])?;
    let row: Option<(i64,String,Option<String>)> = db.query_row(
        "SELECT id,runtime,thread FROM sessions WHERE workspace=? AND principal=? AND channel=? AND name=?",
        key.params(),|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?))).optional()?;
    match row {
        Some((id, owner, resume)) if owner == runtime => Ok(Some((id, resume))),
        Some(_) => Err(Error::RuntimeMismatch),
        None => Ok(None),
    }
}

pub(super) fn ensure_session(
    db: &Connection,
    key: &Key,
    runtime: &str,
    request: &str,
    input: &str,
) -> Result<(i64, Option<String>)> {
    validate(&[request])?;
    if input.trim().is_empty() {
        return Err(Error::Invalid);
    }
    if let Some(existing) = session(db, key, runtime)? {
        return Ok(existing);
    }
    let id = db.query_row("INSERT INTO sessions(workspace,principal,channel,name,runtime) VALUES (?,?,?,?,?) RETURNING id",
        params![key.workspace,key.principal,key.channel.name(),key.name,runtime],|r|r.get(0))?;
    Ok((id, None))
}

pub(super) fn prior(db: &Connection, id: i64, request: &str, input: &str) -> Result<Option<State>> {
    let row: Option<(String, String, Option<String>)> = db
        .query_row(
            "SELECT input,phase,output FROM turns WHERE session=? AND request=?",
            params![id, request],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()?;
    match row {
        Some((original, phase, output)) if original == input => {
            Ok(Some(State::read(&phase, output)?))
        }
        Some(_) => Err(Error::Conflict),
        None => Ok(None),
    }
}

impl Harness {
    /// Persist an independent request or report its existing state, without executing it.
    pub fn enqueue(
        &mut self,
        key: &Key,
        runtime: &str,
        request: &str,
        input: &str,
    ) -> Result<State> {
        let tx = transaction(&mut self.0)?;
        let (id, _) = ensure_session(&tx, key, runtime, request, input)?;
        if let Some(state) = prior(&tx, id, request, input)? {
            return Ok(state);
        }
        tx.execute(
            "INSERT INTO turns(session,request,input,phase,durable) VALUES (?,?,?,'queued',1)",
            params![id, request, input],
        )?;
        tx.commit()?;
        Ok(State::Queued)
    }

    /// Atomically claim one request. Never transfer a live or ambiguous claim by timeout.
    pub fn claim_next(&mut self, key: &Key, runtime: &str) -> Result<Option<Claim>> {
        let tx = transaction(&mut self.0)?;
        let Some((id, resume)) = session(&tx, key, runtime)? else {
            return Ok(None);
        };
        if tx
            .prepare("SELECT 1 FROM turns WHERE session=? AND phase IN ('opening','sent')")?
            .exists([id])?
        {
            return Err(Error::Pending);
        }
        let claim = tx.query_row(
            "UPDATE turns SET phase='opening',ticket=lower(hex(randomblob(16)))
             WHERE seq=(SELECT seq FROM turns WHERE session=? AND phase='queued' ORDER BY seq LIMIT 1)
             RETURNING ticket,request,input",
            [id],|r|Ok(Claim{ticket:Ticket(r.get(0)?),request:r.get(1)?,input:r.get(2)?,resume})).optional()?;
        tx.commit()?;
        Ok(claim)
    }

    pub fn status(&self, key: &Key, request: &str) -> Result<Option<State>> {
        validate(&key.params())?;
        validate(&[request])?;
        let row: Option<(String, Option<String>)> = self
            .0
            .query_row(
                "SELECT phase,output FROM turns t JOIN sessions s ON s.id=t.session
             WHERE workspace=? AND principal=? AND channel=? AND name=? AND request=?",
                params![
                    key.workspace,
                    key.principal,
                    key.channel.name(),
                    key.name,
                    request
                ],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        row.map(|(phase, output)| State::read(&phase, output))
            .transpose()
    }

    /// All active or queued turns in the authenticated scope, including direct calls.
    pub fn unfinished(
        &self,
        workspace: &str,
        principal: &str,
        channel: Channel,
    ) -> Result<Vec<Unfinished>> {
        validate(&[workspace, principal])?;
        let mut stmt = self.0.prepare(
            "SELECT name,runtime,request,phase,durable FROM sessions s JOIN turns t ON s.id=t.session
             WHERE workspace=? AND principal=? AND channel=? AND phase IN ('queued','opening','sent') ORDER BY seq")?;
        let mut rows = stmt.query([workspace, principal, channel.name()])?;
        let mut result = Vec::new();
        while let Some(row) = rows.next()? {
            result.push(Unfinished {
                name: row.get(0)?,
                runtime: row.get(1)?,
                request: row.get(2)?,
                state: State::read(&row.get::<_, String>(3)?, None)?,
                durable: row.get(4)?,
            });
        }
        Ok(result)
    }

    /// Cancel only if no worker has claimed this request.
    pub fn cancel_queued(&mut self, key: &Key, request: &str) -> Result<()> {
        validate(&key.params())?;
        validate(&[request])?;
        changed(self.0.execute(
            "UPDATE turns SET phase='cancelled' WHERE session=(
              SELECT id FROM sessions WHERE workspace=? AND principal=? AND channel=? AND name=?
             ) AND request=? AND phase='queued'",
            params![
                key.workspace,
                key.principal,
                key.channel.name(),
                key.name,
                request
            ],
        )?)
    }

    /// Only after the worker and engine have confirmed termination and closed resources.
    pub fn confirm_cancel(&mut self, ticket: &Ticket) -> Result<()> {
        changed(self.0.execute(
            "UPDATE turns SET phase='cancelled' WHERE ticket=? AND phase IN ('opening','sent')",
            [&ticket.0],
        )?)
    }
}
