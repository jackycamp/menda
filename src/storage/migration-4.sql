CREATE TABLE todos_new (
    id TEXT PRIMARY KEY,
    project_id TEXT NOT NULL REFERENCES projects(id),
    title TEXT NOT NULL CHECK(length(trim(title)) > 0),
    objective TEXT NOT NULL CHECK(length(trim(objective)) > 0),
    acceptance TEXT NOT NULL,
    status TEXT NOT NULL DEFAULT 'todo' CHECK(status IN ('todo','queued','running','blocked','needs_review','completed')),
    revision INTEGER NOT NULL CHECK(revision > 0),
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL,
    planned TEXT,
    deleted_at INTEGER,
    workflow TEXT
);
INSERT INTO todos_new(id,project_id,title,objective,acceptance,status,revision,created_at,updated_at,planned,deleted_at)
SELECT id,project_id,title,objective,acceptance,status,revision,created_at,updated_at,planned,deleted_at FROM todos;
DROP TABLE todos;
ALTER TABLE todos_new RENAME TO todos;
CREATE TABLE attempts (
    id TEXT PRIMARY KEY,
    workstream_id TEXT NOT NULL REFERENCES todos(id),
    step TEXT NOT NULL,
    pass INTEGER NOT NULL,
    attempt_number INTEGER NOT NULL,
    session_id TEXT NOT NULL,
    started_at INTEGER NOT NULL,
    finished_at INTEGER,
    result TEXT,
    artifact_path TEXT
);
PRAGMA user_version = 4;
