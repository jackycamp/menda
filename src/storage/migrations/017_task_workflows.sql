CREATE TABLE task_workflows(
    id INTEGER PRIMARY KEY,
    task_id TEXT NOT NULL REFERENCES tasks(id),
    run_id TEXT NOT NULL REFERENCES executions(id),
    reported_at INTEGER NOT NULL,
    plan TEXT NOT NULL
);
CREATE INDEX task_workflows_by_task ON task_workflows(task_id,id);
PRAGMA user_version=17;
