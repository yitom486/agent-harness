-- Absence of graph metadata preserves the original sequential protocol.
CREATE TABLE workflow_graphs (
    workflow INTEGER PRIMARY KEY REFERENCES workflows(id),
    parallelism INTEGER NOT NULL CHECK(parallelism BETWEEN 1 AND 65535),
    initial_count INTEGER NOT NULL CHECK(initial_count > 0)
) STRICT;

CREATE TABLE workflow_edges (
    workflow INTEGER NOT NULL REFERENCES workflow_graphs(workflow),
    child TEXT NOT NULL,
    prerequisite TEXT NOT NULL,
    PRIMARY KEY(workflow,child,prerequisite),
    FOREIGN KEY(workflow,child) REFERENCES workflow_steps(workflow,step),
    FOREIGN KEY(workflow,prerequisite) REFERENCES workflow_steps(workflow,step),
    CHECK(child <> prerequisite)
) STRICT, WITHOUT ROWID;
CREATE INDEX workflow_successors ON workflow_edges(workflow,prerequisite);

DROP INDEX one_active_step;
CREATE INDEX active_steps ON workflow_steps(workflow,position) WHERE phase IN ('opening','sent');
CREATE INDEX queued_steps ON workflow_steps(workflow,position) WHERE phase='queued';
CREATE INDEX abandoned_steps ON workflow_steps(workflow) WHERE phase='abandoned';
CREATE TRIGGER enforce_step_limit BEFORE UPDATE OF phase ON workflow_steps
WHEN NEW.phase='opening' AND OLD.phase='queued'
BEGIN
    SELECT RAISE(ABORT,'workflow parallelism exceeded')
    WHERE (SELECT count(*) FROM workflow_steps
           WHERE workflow=NEW.workflow AND phase IN ('opening','sent'))
          >= COALESCE((SELECT parallelism FROM workflow_graphs WHERE workflow=NEW.workflow),1);
END;
PRAGMA user_version = 5;
