DROP INDEX one_fixture_slot;
ALTER TABLE executions RENAME TO executions_previous;
CREATE TABLE executions(id TEXT PRIMARY KEY,workstream_id TEXT NOT NULL REFERENCES todos(id),record TEXT NOT NULL,active INTEGER NOT NULL CHECK(active IN (0,1)));
INSERT INTO executions SELECT id,workstream_id,record,active FROM executions_previous;
DROP TABLE executions_previous;
CREATE UNIQUE INDEX one_execution_slot ON executions(active) WHERE active=1;
ALTER TABLE todos ADD COLUMN production TEXT;
PRAGMA user_version=9;
