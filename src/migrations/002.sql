-- Rebuild the phase constraint. Keep all receipts, including unconfirmed dispatches.
CREATE TABLE turns_v2 (
    seq INTEGER PRIMARY KEY,
    session INTEGER NOT NULL REFERENCES sessions(id),
    request TEXT NOT NULL,
    input TEXT NOT NULL,
    ticket TEXT NOT NULL UNIQUE DEFAULT (lower(hex(randomblob(16)))),
    phase TEXT NOT NULL CHECK(phase IN ('queued','opening','sent','done','abandoned','cancelled')),
    durable INTEGER NOT NULL DEFAULT 0 CHECK(durable IN (0,1)),
    output TEXT,
    CHECK(phase != 'queued' OR durable = 1),
    CHECK((phase = 'done') = (output IS NOT NULL)),
    UNIQUE(session, request)
) STRICT;

INSERT INTO turns_v2(seq,session,request,input,ticket,phase,output)
SELECT seq,session,request,input,ticket,phase,output FROM turns;
DROP TABLE turns;
ALTER TABLE turns_v2 RENAME TO turns;
CREATE UNIQUE INDEX one_active_turn ON turns(session) WHERE phase IN ('opening','sent');
CREATE INDEX queued_by_session ON turns(session,seq) WHERE phase='queued';
PRAGMA user_version = 2;
