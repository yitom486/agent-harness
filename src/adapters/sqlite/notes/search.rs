//! Trigrams narrow candidates. Literal verification and the same ACL apply to every mode.
use crate::{
    Channel, Error, Key, Result,
    memory::{Author, Memory, MemoryQuery},
};
use rusqlite::{Connection, ToSql, params_from_iter};

const SELECT: &str = "SELECT m.id,m.body,s.channel,s.name,t.request,u.request,m.author,
                         m.revision,m.created_ms,m.updated_ms
    FROM memories m JOIN turns t ON t.seq=m.turn JOIN sessions s ON s.id=t.session
    JOIN turns u ON u.seq=m.updated_turn AND u.session=t.session AND u.phase='done'
    WHERE s.workspace=?1 AND s.principal=?2 AND t.phase='done'
      AND ((s.channel=?3 AND s.name=?4) OR EXISTS (
        SELECT 1 FROM memory_access a WHERE a.workspace=?1 AND a.principal=?2
         AND a.channel=?3 AND a.name=?4 AND a.source_channel=s.channel AND a.source_name=s.name))";

const RANK: &str = " ORDER BY CASE
    WHEN lower(m.body)=lower(?6) THEN 0
    WHEN instr(lower(m.body),lower(?6))=1 THEN 1
    WHEN instr(lower(m.body),lower(?6))>0 THEN 2
    ELSE 3 END, m.updated_ms DESC, m.seq DESC LIMIT ?7";

pub(super) fn read(db: &Connection, reader: &Key, filter: MemoryQuery<'_>) -> Result<Vec<Memory>> {
    let (id, query, limit, terms): (Option<&str>, &str, u8, Vec<&str>) = match filter {
        MemoryQuery::Get(id) => (Some(id), "", 1, vec![]),
        MemoryQuery::Search { query, limit } => (None, query, limit, vec![query]),
        MemoryQuery::AllTerms { query, limit } => {
            (None, query, limit, query.split_whitespace().collect())
        }
    };
    let [workspace, principal, channel, name] = reader.parts();
    let mut args: Vec<&dyn ToSql> =
        vec![&workspace, &principal, &channel, &name, &id, &query, &limit];
    let mut sql = SELECT.to_owned();
    if id.is_some() {
        sql.push_str(" AND m.id=?5");
    }
    // Every MATCH operand is a quoted phrase. Caller text cannot introduce FTS operators.
    let phrases = terms
        .iter()
        .filter(|s| s.chars().count() >= 3)
        .map(|s| format!("\"{}\"", s.replace('"', "\"\"")))
        .collect::<Vec<_>>()
        .join(" AND ");
    if !phrases.is_empty() {
        sql.push_str(" AND m.seq IN (SELECT rowid FROM memory_fts WHERE memory_fts MATCH ?8)");
        args.push(&phrases);
    }
    for term in &terms {
        args.push(term);
        sql.push_str(&format!(
            " AND instr(lower(m.body),lower(?{}))>0",
            args.len()
        ));
    }
    sql.push_str(RANK);
    let mut stmt = db.prepare(&sql)?;
    let mut rows = stmt.query(params_from_iter(args))?;
    let mut notes = Vec::new();
    while let Some(row) = rows.next()? {
        let channel = match row.get::<_, String>(2)?.as_str() {
            "main" => Channel::Main,
            "topic" => Channel::Topic,
            _ => return Err(Error::DatabaseFormat),
        };
        let author = match row.get::<_, String>(6)?.as_str() {
            "agent" => Author::Agent,
            "host" => Author::Host,
            _ => return Err(Error::DatabaseFormat),
        };
        notes.push(Memory {
            id: row.get(0)?,
            text: row.get(1)?,
            channel,
            name: row.get(3)?,
            request: row.get(4)?,
            updated_request: row.get(5)?,
            author,
            revision: row.get(7)?,
            created_at_ms: row.get(8)?,
            updated_at_ms: row.get(9)?,
        });
    }
    Ok(notes)
}
