CREATE TABLE main_sessions (
    task_id TEXT PRIMARY KEY REFERENCES todos(id) ON DELETE CASCADE,
    session_id TEXT NOT NULL UNIQUE,
    workspace TEXT NOT NULL
);
PRAGMA user_version=11;
