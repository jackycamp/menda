ALTER TABLE tasks ADD COLUMN unread_reply TEXT CHECK(unread_reply IS NULL OR json_valid(unread_reply));
ALTER TABLE tasks ADD COLUMN reply_observed_at INTEGER NOT NULL DEFAULT 0;
PRAGMA user_version=27;
