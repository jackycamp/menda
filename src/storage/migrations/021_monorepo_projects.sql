CREATE TABLE projects_new (
    id TEXT PRIMARY KEY,
    name TEXT NOT NULL,
    repo_path TEXT NOT NULL,
    created_at INTEGER NOT NULL,
    registration TEXT,
    subdirectory TEXT NOT NULL DEFAULT '',
    UNIQUE(repo_path, subdirectory)
);
INSERT INTO projects_new (rowid,id,name,repo_path,created_at,registration)
SELECT rowid,id,name,repo_path,created_at,registration FROM projects;
DROP TABLE projects;
ALTER TABLE projects_new RENAME TO projects;
PRAGMA user_version=21;
