-- Old timestamps are unknown. Preserve note IDs, insertion order and original provenance.
CREATE TABLE memories_v7 (
    seq INTEGER PRIMARY KEY,
    id TEXT NOT NULL UNIQUE DEFAULT (lower(hex(randomblob(16)))),
    turn INTEGER NOT NULL REFERENCES turns(seq),
    updated_turn INTEGER NOT NULL REFERENCES turns(seq),
    body TEXT NOT NULL,
    author TEXT NOT NULL CHECK(author IN ('host','agent')),
    revision INTEGER NOT NULL DEFAULT 1 CHECK(revision>=1),
    created_ms INTEGER,
    updated_ms INTEGER,
    UNIQUE(turn,body,author)
) STRICT;
INSERT INTO memories_v7(seq,id,turn,updated_turn,body,author)
    SELECT seq,id,turn,turn,body,'host' FROM memories;
DROP TABLE memories;
ALTER TABLE memories_v7 RENAME TO memories;

-- External content keeps one copy of the body. Short terms use a literal scan.
CREATE VIRTUAL TABLE memory_fts USING fts5(body,content='memories',content_rowid='seq',tokenize='trigram');
INSERT INTO memory_fts(memory_fts) VALUES ('rebuild');
CREATE TRIGGER memory_index_insert AFTER INSERT ON memories BEGIN
    INSERT INTO memory_fts(rowid,body) VALUES (new.seq,new.body);
END;
CREATE TRIGGER memory_index_delete AFTER DELETE ON memories BEGIN
    INSERT INTO memory_fts(memory_fts,rowid,body) VALUES ('delete',old.seq,old.body);
END;
CREATE TRIGGER memory_index_update AFTER UPDATE OF body ON memories BEGIN
    INSERT INTO memory_fts(memory_fts,rowid,body) VALUES ('delete',old.seq,old.body);
    INSERT INTO memory_fts(rowid,body) VALUES (new.seq,new.body);
END;
PRAGMA user_version = 7;
