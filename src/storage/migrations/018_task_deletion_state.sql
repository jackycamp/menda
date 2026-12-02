-- Keep the deletion timestamp as the only source of truth.
ALTER TABLE tasks ADD COLUMN is_deleted BOOLEAN GENERATED ALWAYS AS (deleted_at IS NOT NULL) VIRTUAL;
PRAGMA user_version = 18;
