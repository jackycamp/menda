-- Retain rows for immutable event references and successful request retries.
ALTER TABLE todos ADD COLUMN deleted_at INTEGER;
PRAGMA user_version = 3;
