CREATE TABLE run_child_activity(
    id INTEGER PRIMARY KEY,
    run_id TEXT NOT NULL REFERENCES executions(id),
    record_id TEXT NOT NULL,
    observation TEXT NOT NULL,
    UNIQUE(run_id,record_id)
);
CREATE INDEX run_child_activity_by_run ON run_child_activity(run_id,id);
PRAGMA user_version=18;
