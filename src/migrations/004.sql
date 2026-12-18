-- Workflows may exist without native conversations. Never populate chat history here.
CREATE TABLE workflows (
    id INTEGER PRIMARY KEY,
    workspace TEXT NOT NULL,
    principal TEXT NOT NULL,
    channel TEXT NOT NULL CHECK(channel IN ('main','topic')),
    name TEXT NOT NULL,
    run TEXT NOT NULL,
    UNIQUE(workspace,principal,channel,name,run)
) STRICT;

CREATE TABLE workflow_steps (
    workflow INTEGER NOT NULL REFERENCES workflows(id),
    position INTEGER NOT NULL CHECK(position >= 0),
    step TEXT NOT NULL,
    input TEXT NOT NULL,
    effect_id TEXT NOT NULL UNIQUE DEFAULT (lower(hex(randomblob(16)))),
    ticket TEXT UNIQUE,
    phase TEXT NOT NULL DEFAULT 'queued'
        CHECK(phase IN ('queued','opening','sent','done','abandoned','cancelled')),
    output TEXT,
    PRIMARY KEY(workflow,position),
    UNIQUE(workflow,step),
    CHECK((phase IN ('opening','sent')) = (ticket IS NOT NULL)),
    CHECK((phase = 'done') = (output IS NOT NULL))
) STRICT;
CREATE UNIQUE INDEX one_active_step ON workflow_steps(workflow) WHERE phase IN ('opening','sent');
CREATE INDEX remaining_steps ON workflow_steps(workflow,position) WHERE phase != 'done';
PRAGMA user_version = 4;
