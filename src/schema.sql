PRAGMA application_id = 0x41474831;
PRAGMA user_version = 1;

CREATE TABLE sessions (
    id INTEGER PRIMARY KEY,
    workspace TEXT NOT NULL,
    principal TEXT NOT NULL,
    channel TEXT NOT NULL CHECK(channel IN ('main', 'topic')),
    name TEXT NOT NULL,
    runtime TEXT NOT NULL,
    thread TEXT,
    UNIQUE(workspace, principal, channel, name),
    UNIQUE(runtime, thread)
) STRICT;

CREATE TABLE turns (
    seq INTEGER PRIMARY KEY,
    session INTEGER NOT NULL REFERENCES sessions(id),
    request TEXT NOT NULL,
    input TEXT NOT NULL,
    ticket TEXT NOT NULL UNIQUE DEFAULT (lower(hex(randomblob(16)))),
    phase TEXT NOT NULL CHECK(phase IN ('opening','sent','done','abandoned')),
    output TEXT,
    CHECK((phase = 'done') = (output IS NOT NULL)),
    UNIQUE(session, request)
) STRICT;

CREATE UNIQUE INDEX one_active_turn ON turns(session) WHERE phase IN ('opening','sent');
