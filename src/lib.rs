#![doc = include_str!("../README.md")]
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use serde::{Deserialize, Serialize};
use std::{path::Path, time::Duration};

#[cfg(feature = "acp")]
pub mod acp;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Channel {
    Main,
    Topic,
}

impl Channel {
    fn name(self) -> &'static str {
        match self {
            Self::Main => "main",
            Self::Topic => "topic",
        }
    }
}

/// Application-assigned logical identity, never inferred from the message text.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Key {
    workspace: String,
    principal: String,
    channel: Channel,
    name: String,
}

impl Key {
    pub fn new(workspace: &str, principal: &str, channel: Channel, name: &str) -> Self {
        Self {
            workspace: workspace.into(),
            principal: principal.into(),
            channel,
            name: name.into(),
        }
    }
    fn params(&self) -> [&str; 4] {
        [
            &self.workspace,
            &self.principal,
            self.channel.name(),
            &self.name,
        ]
    }
}

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("identifier or text is empty, malformed, or too long")]
    Invalid,
    #[error("not a supported harness database")]
    DatabaseFormat,
    #[error("request id was used with a different input")]
    Conflict,
    #[error("an unresolved turn exists for this conversation")]
    Pending,
    #[error("this request was abandoned and cannot be replayed")]
    Abandoned,
    #[error("the session belongs to a different runtime profile")]
    RuntimeMismatch,
    #[error("native thread changed or already belongs to another conversation")]
    ThreadMismatch,
    #[error("stale ticket or illegal turn transition")]
    Stale,
    #[error("storage failure: {0}")]
    Storage(#[from] rusqlite::Error),
}
pub type Result<T> = std::result::Result<T, Error>;

/// Unpredictable host-only capability. Do not expose tickets to a remote caller or a model.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Ticket(String);

impl std::fmt::Debug for Ticket {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Ticket(REDACTED)")
    }
}

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum Start {
    Ready {
        ticket: Ticket,
        resume: Option<String>,
    },
    Replay {
        output: String,
    },
}

#[derive(Debug, Serialize)]
pub struct Pending {
    pub request: String,
    pub ticket: Ticket,
    /// True once the caller has been cleared to send. Delivery may be unknown.
    pub dispatched: bool,
}

#[derive(Debug, Serialize)]
pub struct Turn {
    pub request: String,
    pub input: String,
    pub output: String,
}

fn validate(ids: &[&str]) -> Result<()> {
    if ids
        .iter()
        .any(|s| s.is_empty() || s.trim() != *s || s.len() > 512 || s.contains('\0'))
    {
        return Err(Error::Invalid);
    }
    Ok(())
}

pub struct Harness(Connection);

fn transaction(db: &mut Connection) -> Result<rusqlite::Transaction<'_>> {
    Ok(db.transaction_with_behavior(TransactionBehavior::Immediate)?)
}

fn changed(count: usize) -> Result<()> {
    if count == 1 {
        Ok(())
    } else {
        Err(Error::Stale)
    }
}

impl Harness {
    /// Open a dedicated SQLite database. Refuse unrelated schemas and future versions.
    pub fn open(path: impl AsRef<Path>) -> Result<Self> {
        let mut db = Connection::open(path)?;
        db.busy_timeout(Duration::from_secs(5))?;
        db.pragma_update(None, "foreign_keys", true)?;
        let tx = transaction(&mut db)?;
        let id: i32 = tx.pragma_query_value(None, "application_id", |r| r.get(0))?;
        let version: i32 = tx.pragma_query_value(None, "user_version", |r| r.get(0))?;
        match (id, version) {
            (0, 0)
                if !tx
                    .prepare("SELECT 1 FROM sqlite_schema WHERE name NOT GLOB 'sqlite_*'")?
                    .exists([])? =>
            {
                tx.execute_batch(include_str!("schema.sql"))?
            }
            (0x41474831, 1) => (),
            _ => return Err(Error::DatabaseFormat),
        }
        tx.commit()?;
        Ok(Self(db))
    }

    /// Reserve a turn, or return a completed receipt without contacting the engine.
    pub fn begin(&mut self, key: &Key, runtime: &str, request: &str, input: &str) -> Result<Start> {
        validate(&key.params())?;
        validate(&[runtime, request])?;
        if input.trim().is_empty() {
            return Err(Error::Invalid);
        }
        let tx = transaction(&mut self.0)?;
        tx.execute(
            "INSERT INTO sessions(workspace,principal,channel,name,runtime) VALUES (?,?,?,?,?)
            ON CONFLICT(workspace,principal,channel,name) DO NOTHING",
            params![
                key.workspace,
                key.principal,
                key.channel.name(),
                key.name,
                runtime
            ],
        )?;
        let (id, owner, resume): (i64, String, Option<String>) = tx.query_row(
            "SELECT id,runtime,thread FROM sessions WHERE workspace=? AND principal=? AND channel=? AND name=?",
            key.params(),
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )?;
        if owner != runtime {
            return Err(Error::RuntimeMismatch);
        }
        let prior = tx
            .query_row(
                "SELECT input,phase,output FROM turns WHERE session=? AND request=?",
                params![id, request],
                |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, Option<String>>(2)?,
                    ))
                },
            )
            .optional()?;
        if let Some((original, phase, output)) = prior {
            if original != input {
                return Err(Error::Conflict);
            }
            return match (phase.as_str(), output) {
                ("done", Some(output)) => Ok(Start::Replay { output }),
                ("abandoned", _) => Err(Error::Abandoned),
                _ => Err(Error::Pending),
            };
        }
        if tx
            .prepare("SELECT 1 FROM turns WHERE session=? AND phase IN ('opening','sent')")?
            .exists([id])?
        {
            return Err(Error::Pending);
        }
        let ticket = tx.query_row("INSERT INTO turns(session,request,input,phase) VALUES (?,?,?,'opening') RETURNING ticket",
            params![id,request,input], |r| r.get(0))?;
        tx.commit()?;
        Ok(Start::Ready {
            ticket: Ticket(ticket),
            resume,
        })
    }

    /// Call immediately before sending. A restored thread must exactly match the original.
    pub fn bind(&mut self, ticket: &Ticket, thread: &str) -> Result<()> {
        validate(&[thread])?;
        let tx = transaction(&mut self.0)?;
        changed(tx.execute(
            "UPDATE turns SET phase='sent' WHERE ticket=? AND phase='opening'",
            [&ticket.0],
        )?)?;
        let n = tx.execute("UPDATE OR IGNORE sessions SET thread=?1 WHERE id=(SELECT session FROM turns WHERE ticket=?2)
            AND (thread IS NULL OR thread=?1)", params![thread,ticket.0])?;
        if n != 1 {
            return Err(Error::ThreadMismatch);
        }
        tx.commit()?;
        Ok(())
    }

    /// An open failure before bind can be retried with the same request id.
    pub fn cancel_open(&mut self, ticket: &Ticket) -> Result<()> {
        let tx = transaction(&mut self.0)?;
        let id: i64 = tx
            .query_row(
                "DELETE FROM turns WHERE ticket=? AND phase='opening' RETURNING session",
                [&ticket.0],
                |r| r.get(0),
            )
            .optional()?
            .ok_or(Error::Stale)?;
        tx.execute("DELETE FROM sessions WHERE id=?1 AND NOT EXISTS (SELECT 1 FROM turns WHERE session=?1)", [id])?;
        tx.commit()?;
        Ok(())
    }

    pub fn complete(&mut self, ticket: &Ticket, output: &str) -> Result<()> {
        if output.trim().is_empty() {
            return Err(Error::Invalid);
        }
        changed(self.0.execute(
            "UPDATE turns SET phase='done',output=? WHERE ticket=? AND phase='sent'",
            params![output, ticket.0],
        )?)
    }

    /// Host must first confirm that the original execution has stopped. Never auto-expire.
    pub fn abandon(&mut self, ticket: &Ticket) -> Result<()> {
        changed(self.0.execute(
            "UPDATE turns SET phase='abandoned' WHERE ticket=? AND phase='sent'",
            [&ticket.0],
        )?)
    }

    pub fn pending(&self, key: &Key) -> Result<Option<Pending>> {
        validate(&key.params())?;
        Ok(self.0.query_row(
            "SELECT request,ticket,phase='sent' FROM turns t JOIN sessions s ON s.id=t.session
             WHERE workspace=? AND principal=? AND channel=? AND name=? AND phase IN ('opening','sent')",
            key.params(), |r| Ok(Pending {
                request: r.get(0)?,
                ticket: Ticket(r.get(1)?),
                dispatched: r.get(2)?,
            })).optional()?)
    }

    pub fn history(&self, key: &Key) -> Result<Vec<Turn>> {
        validate(&key.params())?;
        let mut stmt = self.0.prepare(
            "SELECT request,input,output FROM turns t JOIN sessions s ON s.id=t.session
             WHERE workspace=? AND principal=? AND channel=? AND name=? AND phase='done' ORDER BY seq",
        )?;
        Ok(stmt
            .query_map(key.params(), |r| {
                Ok(Turn {
                    request: r.get(0)?,
                    input: r.get(1)?,
                    output: r.get(2)?,
                })
            })?
            .collect::<rusqlite::Result<_>>()?)
    }

    pub fn list(&self, workspace: &str, principal: &str, channel: Channel) -> Result<Vec<String>> {
        validate(&[workspace, principal])?;
        let mut stmt = self.0.prepare("SELECT s.name FROM sessions s JOIN turns t ON s.id=t.session
            WHERE workspace=? AND principal=? AND channel=? AND t.phase='done' GROUP BY s.id ORDER BY MAX(t.seq) DESC")?;
        Ok(stmt
            .query_map([workspace, principal, channel.name()], |r| r.get(0))?
            .collect::<rusqlite::Result<_>>()?)
    }
}
