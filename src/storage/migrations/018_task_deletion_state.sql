-- Keep the deletion timestamp as the only source of truth.
ALTER TABLE tasks ADD COLUMN is_deleted BOOLEAN GENERATED ALWAYS AS (deleted_at IS NOT NULL) VIRTUAL;
-- Preserve replay fences without keeping task data or a task association.
CREATE TABLE retired_requests (request_id TEXT PRIMARY KEY NOT NULL);
CREATE TABLE pending_task_artifact_removals (task_id TEXT PRIMARY KEY NOT NULL);
PRAGMA user_version = 18;
