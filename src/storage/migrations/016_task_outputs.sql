CREATE TABLE task_outputs(
    id INTEGER PRIMARY KEY,
    task_id TEXT NOT NULL REFERENCES tasks(id),
    run_id TEXT NOT NULL REFERENCES executions(id),
    reported_at INTEGER NOT NULL,
    output TEXT NOT NULL
);
CREATE INDEX task_outputs_by_task ON task_outputs(task_id,id);
PRAGMA user_version=16;
