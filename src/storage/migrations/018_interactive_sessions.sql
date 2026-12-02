ALTER TABLE executions ADD COLUMN kind TEXT NOT NULL DEFAULT 'autonomous' CHECK(kind IN ('autonomous','interactive'));
ALTER TABLE executions ADD COLUMN parent_execution_id TEXT REFERENCES executions(id);
ALTER TABLE executions ADD COLUMN owner_pid INTEGER;
DROP INDEX one_execution_slot;
CREATE UNIQUE INDEX one_execution_slot ON executions(active) WHERE active=1 AND kind='autonomous';
PRAGMA user_version=18;
