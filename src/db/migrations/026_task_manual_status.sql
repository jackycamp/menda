ALTER TABLE tasks ADD COLUMN manual_status TEXT
    CHECK(manual_status IN ('idle','running','waiting','blocked','failed','completed','stopped'));
PRAGMA user_version=26;
