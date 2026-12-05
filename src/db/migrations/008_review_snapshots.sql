CREATE TABLE review_snapshots (
 id TEXT PRIMARY KEY, workstream_id TEXT NOT NULL REFERENCES todos(id),
 record TEXT NOT NULL, state TEXT NOT NULL CHECK(state IN ('initial','pending','approved','invalidated')),
 created_at INTEGER NOT NULL
);
CREATE TABLE approval_decisions (
 id TEXT PRIMARY KEY, workstream_id TEXT NOT NULL REFERENCES todos(id), snapshot_id TEXT NOT NULL REFERENCES review_snapshots(id),
 decision TEXT NOT NULL CHECK(decision IN ('approved','invalidated')), created_at INTEGER NOT NULL
);
PRAGMA user_version=8;
