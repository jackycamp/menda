CREATE TABLE task_links (
    from_task_id TEXT NOT NULL REFERENCES tasks(id),
    to_task_id TEXT NOT NULL REFERENCES tasks(id),
    PRIMARY KEY (from_task_id, to_task_id),
    CHECK (from_task_id <> to_task_id)
);
CREATE INDEX task_links_to_task ON task_links(to_task_id);
PRAGMA user_version=25;
