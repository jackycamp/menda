CREATE TABLE todos_new (
    id TEXT PRIMARY KEY,
    project_id TEXT NOT NULL REFERENCES projects(id),
    title TEXT NOT NULL CHECK(length(trim(title)) > 0),
    objective TEXT NOT NULL,
    acceptance TEXT NOT NULL,
    status TEXT NOT NULL DEFAULT 'todo' CHECK(status IN ('todo','queued','running','blocked','needs_review','completed','cancelling','cancelled')),
    revision INTEGER NOT NULL CHECK(revision > 0),
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL,
    planned TEXT,
    deleted_at INTEGER,
    workflow TEXT,
    managed TEXT,
    checkout TEXT,
    production TEXT
);
INSERT INTO todos_new (rowid,id,project_id,title,objective,acceptance,status,revision,created_at,updated_at,planned,deleted_at,workflow,managed,checkout,production)
SELECT rowid,id,project_id,title,objective,acceptance,status,revision,created_at,updated_at,planned,deleted_at,workflow,managed,checkout,production FROM todos;
DROP TABLE todos;
ALTER TABLE todos_new RENAME TO todos;
PRAGMA user_version=13;
