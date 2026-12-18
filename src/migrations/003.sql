CREATE TABLE memories (
    seq INTEGER PRIMARY KEY,
    id TEXT NOT NULL UNIQUE DEFAULT (lower(hex(randomblob(16)))),
    turn INTEGER NOT NULL REFERENCES turns(seq),
    body TEXT NOT NULL,
    UNIQUE(turn,body)
) STRICT;

-- Logical readers may be provisioned before their first turn.
CREATE TABLE memory_access (
    workspace TEXT NOT NULL, principal TEXT NOT NULL,
    channel TEXT NOT NULL, name TEXT NOT NULL,
    source_channel TEXT NOT NULL, source_name TEXT NOT NULL,
    PRIMARY KEY(workspace,principal,channel,name,source_channel,source_name)
) STRICT, WITHOUT ROWID;

CREATE TABLE tool_access (
    workspace TEXT NOT NULL, principal TEXT NOT NULL,
    channel TEXT NOT NULL, name TEXT NOT NULL,
    server TEXT NOT NULL, tool TEXT NOT NULL,
    PRIMARY KEY(workspace,principal,channel,name,server,tool)
) STRICT, WITHOUT ROWID;
PRAGMA user_version = 3;
