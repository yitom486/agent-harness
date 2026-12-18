//! Host-managed notes. Only explicit, non-transitive grants can cross conversations.
use crate::{Channel, Error, Harness, Key, Result, transaction, validate};
use rusqlite::{Connection, OptionalExtension, params};
use serde::Serialize;

pub const SERVER: &str = "agent-harness-memory";
pub const SEARCH: &str = "memory_search";
pub const GET: &str = "memory_get";

#[derive(Debug, Serialize)]
pub struct Memory {
    pub id: String,
    pub text: String,
    pub channel: Channel,
    pub name: String,
    pub request: String,
}

fn access_params<'a>(key: &'a Key, first: &'a str, second: &'a str) -> Result<[&'a str; 6]> {
    let [w, p, c, n] = key.params();
    let args = [w, p, c, n, first, second];
    validate(&args)?;
    Ok(args)
}

fn allowed(db: &Connection, key: &Key, server: &str, tool: &str) -> Result<bool> {
    Ok(db
        .prepare(
            "SELECT 1 FROM tool_access WHERE workspace=? AND principal=?
            AND channel=? AND name=? AND server=? AND tool=?",
        )?
        .exists(access_params(key, server, tool)?)?)
}

impl Harness {
    /// Host-only. Tool identity is the exact (server, tool) pair.
    pub fn set_tool_access(
        &mut self,
        key: &Key,
        server: &str,
        tool: &str,
        allow: bool,
    ) -> Result<()> {
        let sql = if allow {
            "INSERT INTO tool_access VALUES (?,?,?,?,?,?) ON CONFLICT DO NOTHING"
        } else {
            "DELETE FROM tool_access WHERE workspace=? AND principal=? AND channel=? AND name=? AND server=? AND tool=?"
        };
        self.0.execute(sql, access_params(key, server, tool)?)?;
        Ok(())
    }

    /// Hosts dispatching other tools must check this at execution time.
    pub fn tool_allowed(&self, key: &Key, server: &str, tool: &str) -> Result<bool> {
        allowed(&self.0, key, server, tool)
    }

    /// Host-only. Own notes are always in scope, subject to the separate tool gate.
    pub fn set_memory_access(&mut self, reader: &Key, source: &Key, allow: bool) -> Result<()> {
        if reader.workspace != source.workspace || reader.principal != source.principal {
            return Err(Error::Denied);
        }
        if reader.channel == source.channel && reader.name == source.name {
            return Err(Error::Invalid);
        }
        let sql = if allow {
            "INSERT INTO memory_access VALUES (?,?,?,?,?,?) ON CONFLICT DO NOTHING"
        } else {
            "DELETE FROM memory_access WHERE workspace=? AND principal=? AND channel=? AND name=?
                AND source_channel=? AND source_name=?"
        };
        self.0.execute(
            sql,
            access_params(reader, source.channel.name(), &source.name)?,
        )?;
        Ok(())
    }

    /// Host-only. Persist a curated note with an immutable link to a completed turn.
    pub fn remember(&mut self, source: &Key, request: &str, text: &str) -> Result<String> {
        validate(&source.params())?;
        validate(&[request])?;
        if text.trim().is_empty() || text.len() > 4096 || text.contains('\0') {
            return Err(Error::Invalid);
        }
        let tx = transaction(&mut self.0)?;
        let turn: i64 = tx.query_row(
            "SELECT t.seq FROM turns t JOIN sessions s ON s.id=t.session
             WHERE workspace=? AND principal=? AND channel=? AND name=? AND request=? AND phase='done'",
            params![source.workspace, source.principal, source.channel.name(), source.name, request],
            |r| r.get(0),
        ).optional()?.ok_or(Error::MissingSource)?;
        tx.execute(
            "INSERT INTO memories(turn,body) VALUES (?,?) ON CONFLICT(turn,body) DO NOTHING",
            params![turn, text],
        )?;
        let id = tx.query_row(
            "SELECT id FROM memories WHERE turn=? AND body=?",
            params![turn, text],
            |r| r.get(0),
        )?;
        tx.commit()?;
        Ok(id)
    }

    /// Host-only. Remove the note without deleting the original conversation.
    pub fn forget(&mut self, source: &Key, id: &str) -> Result<bool> {
        validate(&source.params())?;
        validate(&[id])?;
        Ok(self.0.execute(
            "DELETE FROM memories WHERE id=? AND turn IN (
              SELECT t.seq FROM turns t JOIN sessions s ON s.id=t.session
              WHERE workspace=? AND principal=? AND channel=? AND name=?)",
            params![
                id,
                source.workspace,
                source.principal,
                source.channel.name(),
                source.name
            ],
        )? == 1)
    }

    pub fn search_memory(&self, reader: &Key, query: &str, limit: u8) -> Result<Vec<Memory>> {
        validate(&[query])?;
        if !(1..=20).contains(&limit) {
            return Err(Error::Invalid);
        }
        self.read_notes(reader, None, Some(query), limit)
    }

    pub fn get_memory(&self, reader: &Key, id: &str) -> Result<Option<Memory>> {
        validate(&[id])?;
        Ok(self.read_notes(reader, Some(id), None, 1)?.pop())
    }

    fn read_notes(
        &self,
        reader: &Key,
        id: Option<&str>,
        query: Option<&str>,
        limit: u8,
    ) -> Result<Vec<Memory>> {
        // Use one SQLite snapshot for both permissions and content.
        let tx = self.0.unchecked_transaction()?;
        let tool = if id.is_some() { GET } else { SEARCH };
        if !allowed(&tx, reader, SERVER, tool)? {
            return Err(Error::Denied);
        }
        let mut stmt = tx.prepare(
            "SELECT m.id,m.body,s.channel,s.name,t.request
             FROM memories m JOIN turns t ON t.seq=m.turn JOIN sessions s ON s.id=t.session
             WHERE s.workspace=?1 AND s.principal=?2 AND t.phase='done'
               AND ((s.channel=?3 AND s.name=?4) OR EXISTS (
                 SELECT 1 FROM memory_access a WHERE a.workspace=?1 AND a.principal=?2
                   AND a.channel=?3 AND a.name=?4 AND a.source_channel=s.channel AND a.source_name=s.name))
               AND (?5 IS NULL OR m.id=?5)
               AND (?6 IS NULL OR instr(lower(m.body),lower(?6))>0)
             ORDER BY m.seq DESC LIMIT ?7")?;
        let mut rows = stmt.query(params![
            reader.workspace,
            reader.principal,
            reader.channel.name(),
            reader.name,
            id,
            query,
            limit
        ])?;
        let mut notes = Vec::new();
        while let Some(row) = rows.next()? {
            let channel = match row.get::<_, String>(2)?.as_str() {
                "main" => Channel::Main,
                "topic" => Channel::Topic,
                _ => return Err(Error::DatabaseFormat),
            };
            notes.push(Memory {
                id: row.get(0)?,
                text: row.get(1)?,
                channel,
                name: row.get(3)?,
                request: row.get(4)?,
            });
        }
        Ok(notes)
    }
}
