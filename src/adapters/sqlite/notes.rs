use super::{SqliteStore, transaction};
use crate::{
    Channel, Error, Key, Result,
    memory::{Memory, MemoryQuery, SERVER},
    ports::MemoryStore,
};
use rusqlite::{Connection, OptionalExtension, params};

fn access_params<'a>(key: &'a Key, first: &'a str, second: &'a str) -> [&'a str; 6] {
    let [w, p, c, n] = key.parts();
    [w, p, c, n, first, second]
}

fn allowed(db: &Connection, key: &Key, server: &str, tool: &str) -> Result<bool> {
    Ok(db
        .prepare(
            "SELECT 1 FROM tool_access WHERE workspace=? AND principal=?
            AND channel=? AND name=? AND server=? AND tool=?",
        )?
        .exists(access_params(key, server, tool))?)
}

impl MemoryStore for SqliteStore {
    fn set_tool_access(&mut self, key: &Key, server: &str, tool: &str, allow: bool) -> Result<()> {
        let sql = if allow {
            "INSERT INTO tool_access VALUES (?,?,?,?,?,?) ON CONFLICT DO NOTHING"
        } else {
            "DELETE FROM tool_access WHERE workspace=? AND principal=? AND channel=? AND name=? AND server=? AND tool=?"
        };
        self.0.execute(sql, access_params(key, server, tool))?;
        Ok(())
    }

    fn tool_allowed(&self, key: &Key, server: &str, tool: &str) -> Result<bool> {
        allowed(&self.0, key, server, tool)
    }

    fn set_memory_access(&mut self, reader: &Key, source: &Key, allow: bool) -> Result<()> {
        let sql = if allow {
            "INSERT INTO memory_access VALUES (?,?,?,?,?,?) ON CONFLICT DO NOTHING"
        } else {
            "DELETE FROM memory_access WHERE workspace=? AND principal=? AND channel=? AND name=?
                AND source_channel=? AND source_name=?"
        };
        self.0.execute(
            sql,
            access_params(reader, source.channel.name(), &source.name),
        )?;
        Ok(())
    }

    fn remember(&mut self, source: &Key, request: &str, text: &str) -> Result<String> {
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

    fn forget(&mut self, source: &Key, id: &str) -> Result<bool> {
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

    fn read_notes(&self, reader: &Key, filter: MemoryQuery<'_>) -> Result<Vec<Memory>> {
        let (id, query, limit) = match filter {
            MemoryQuery::Get(id) => (Some(id), None, 1),
            MemoryQuery::Search { query, limit } => (None, Some(query), limit),
        };
        // Use one SQLite snapshot for both permissions and content.
        let tx = self.0.unchecked_transaction()?;
        let tool = filter.tool();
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
