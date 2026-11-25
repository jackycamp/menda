ALTER TABLE todos ADD COLUMN checkout TEXT;
ALTER TABLE workspace_reservations ADD COLUMN workspace_identity TEXT;
ALTER TABLE workspace_reservations ADD COLUMN git_directory_identity TEXT;
CREATE UNIQUE INDEX reserved_checkout_identity ON workspace_reservations(workspace_identity) WHERE workspace_identity IS NOT NULL;
CREATE UNIQUE INDEX reserved_git_directory_identity ON workspace_reservations(git_directory_identity) WHERE git_directory_identity IS NOT NULL;
PRAGMA user_version=7;
