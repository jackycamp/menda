ALTER TABLE projects ADD COLUMN registration TEXT;
ALTER TABLE todos ADD COLUMN planned TEXT;
ALTER TABLE events RENAME TO events_v1;
CREATE TABLE events (
    sequence INTEGER PRIMARY KEY AUTOINCREMENT,
    id TEXT NOT NULL UNIQUE,
    workstream_id TEXT REFERENCES todos(id),
    event_type TEXT NOT NULL,
    timestamp INTEGER NOT NULL,
    payload TEXT NOT NULL
);
INSERT INTO events SELECT * FROM events_v1;
DROP TABLE events_v1;
PRAGMA user_version = 2;
