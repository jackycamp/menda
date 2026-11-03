ALTER TABLE todos ADD COLUMN managed TEXT;
CREATE TABLE workspace_reservations (
    workstream_id TEXT PRIMARY KEY REFERENCES todos(id),
    repository TEXT NOT NULL,
    branch TEXT NOT NULL,
    path TEXT NOT NULL UNIQUE,
    token TEXT NOT NULL UNIQUE,
    UNIQUE(repository, branch)
);
CREATE TABLE provisioning_requests (
    request_id TEXT PRIMARY KEY,
    operation TEXT NOT NULL,
    workstream_id TEXT NOT NULL REFERENCES todos(id)
);
PRAGMA user_version = 5;
