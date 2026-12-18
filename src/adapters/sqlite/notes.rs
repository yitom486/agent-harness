mod search;
use super::{SqliteStore, transaction};
use crate::{
    Error, Key, Result,
    memory::{Author, FORGET, Memory, MemoryQuery, SERVER, UPDATE, WRITE},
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

    fn remember(
        &mut self,
        source: &Key,
        request: &str,
        text: &str,
        author: Author,
    ) -> Result<String> {
        let tx = transaction(&mut self.0)?;
        let turn = source_turn(&tx, source, request, author, WRITE)?;
        let args = params![turn, text, author_label(author)];
        tx.execute(
            "INSERT INTO memories(turn,updated_turn,body,author,created_ms,updated_ms)
             VALUES (?1,?1,?2,?3,CAST(unixepoch('subsec')*1000 AS INTEGER),CAST(unixepoch('subsec')*1000 AS INTEGER))
             ON CONFLICT(turn,body,author) DO NOTHING",
            args,
        )?;
        let id = tx.query_row(
            "SELECT id FROM memories WHERE turn=? AND body=? AND author=?",
            args,
            |r| r.get(0),
        )?;
        tx.commit()?;
        Ok(id)
    }

    fn revise(
        &mut self,
        source: &Key,
        request: &str,
        id: &str,
        revision: u32,
        text: &str,
        author: Author,
    ) -> Result<Option<u32>> {
        let tx = transaction(&mut self.0)?;
        let turn = source_turn(&tx, source, request, author, UPDATE)?;
        // A read grant on a topic never authorizes changes to that topic.
        let sql = "UPDATE memories SET body=?1,updated_turn=?2,author=?3,
                     updated_ms=CAST(unixepoch('subsec')*1000 AS INTEGER),revision=revision+1
                 WHERE id=?4 AND revision=?5 AND updated_turn<=?2
                   AND (?3='host' OR author='agent')
                   AND turn IN (SELECT seq FROM turns WHERE session=(SELECT session FROM turns WHERE seq=?2))
                 RETURNING revision";
        let result = tx
            .query_row(
                sql,
                params![text, turn, author_label(author), id, revision],
                |r| r.get(0),
            )
            .optional()?;
        tx.commit()?;
        Ok(result)
    }

    fn forget(
        &mut self,
        source: &Key,
        id: &str,
        revision: Option<u32>,
        agent_request: Option<&str>,
    ) -> Result<bool> {
        let tx = transaction(&mut self.0)?;
        let turn = agent_request
            .map(|request| source_turn(&tx, source, request, Author::Agent, FORGET))
            .transpose()?;
        let deleted = tx.execute(
            "DELETE FROM memories WHERE id=?1 AND (?2 IS NULL OR revision=?2)
             AND (?3 IS NULL OR (author='agent' AND updated_turn<=?3 AND ?2 IS NOT NULL))
             AND turn IN (SELECT t.seq FROM turns t JOIN sessions s ON s.id=t.session
                WHERE workspace=?4 AND principal=?5 AND channel=?6 AND name=?7)",
            params![
                id,
                revision,
                turn,
                source.workspace,
                source.principal,
                source.channel.name(),
                source.name
            ],
        )?;
        tx.commit()?;
        Ok(deleted == 1)
    }

    fn read_notes(&self, reader: &Key, filter: MemoryQuery<'_>) -> Result<Vec<Memory>> {
        let tx = self.0.unchecked_transaction()?;
        if !allowed(&tx, reader, SERVER, filter.tool())? {
            return Err(Error::Denied);
        }
        search::read(&tx, reader, filter)
    }
}

fn author_label(author: Author) -> &'static str {
    match author {
        Author::Host => "host",
        Author::Agent => "agent",
    }
}

fn source_turn(
    db: &Connection,
    source: &Key,
    request: &str,
    author: Author,
    tool: &str,
) -> Result<i64> {
    if author == Author::Agent && !allowed(db, source, SERVER, tool)? {
        return Err(Error::Denied);
    }
    let sql = "SELECT t.seq FROM turns t JOIN sessions s ON s.id=t.session
             WHERE workspace=? AND principal=? AND channel=? AND name=? AND request=? AND phase='done'";
    db.query_row(
        sql,
        params![
            source.workspace,
            source.principal,
            source.channel.name(),
            source.name,
            request
        ],
        |r| r.get(0),
    )
    .optional()?
    .ok_or(Error::MissingSource)
}
