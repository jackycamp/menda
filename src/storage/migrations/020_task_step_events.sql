CREATE TABLE task_step_events(
    id INTEGER PRIMARY KEY,
    task_id TEXT NOT NULL REFERENCES tasks(id),
    run_id TEXT NOT NULL REFERENCES executions(id),
    step_id TEXT NOT NULL,
    state TEXT NOT NULL CHECK(state IN ('started','done','failed','blocked')),
    reported_at INTEGER NOT NULL
);
CREATE INDEX step_events_by_task ON task_step_events(task_id,id);
CREATE INDEX step_events_by_step ON task_step_events(task_id,step_id,id);
PRAGMA user_version=20;
