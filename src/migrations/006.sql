ALTER TABLE workflows ADD COLUMN trace_id TEXT;
UPDATE workflows SET trace_id=lower(hex(randomblob(16)));
ALTER TABLE workflows ADD COLUMN dispatches INTEGER NOT NULL DEFAULT 0 CHECK(dispatches>=0);
ALTER TABLE workflow_steps ADD COLUMN attempts INTEGER NOT NULL DEFAULT 0 CHECK(attempts>=0);
ALTER TABLE workflow_steps ADD COLUMN ready_at INTEGER NOT NULL DEFAULT 0 CHECK(ready_at>=0);
-- Pre-v6 records cannot reveal historical retries. Count known dispatches only.
UPDATE workflow_steps SET attempts=1 WHERE phase IN ('done','sent','abandoned');
UPDATE workflows SET dispatches=(SELECT count(*) FROM workflow_steps WHERE workflow=workflows.id AND attempts=1);

CREATE TABLE workflow_limits (
    workflow INTEGER PRIMARY KEY REFERENCES workflows(id),
    max_steps INTEGER NOT NULL CHECK(max_steps>0),
    max_dispatches INTEGER NOT NULL CHECK(max_dispatches>0),
    max_attempts INTEGER NOT NULL CHECK(max_attempts>0),
    timeout_ms INTEGER NOT NULL CHECK(timeout_ms>0),
    backoff_ms INTEGER NOT NULL CHECK(backoff_ms>0),
    max_backoff_ms INTEGER NOT NULL CHECK(max_backoff_ms>=backoff_ms),
    tokens INTEGER, tokens_per_attempt INTEGER,
    cost INTEGER, cost_per_attempt INTEGER,
    CHECK((tokens IS NULL)=(tokens_per_attempt IS NULL)),
    CHECK((cost IS NULL)=(cost_per_attempt IS NULL)),
    CHECK(tokens>=tokens_per_attempt AND tokens_per_attempt>0),
    CHECK(cost>=cost_per_attempt AND cost_per_attempt>0)
) STRICT;
PRAGMA user_version = 6;
