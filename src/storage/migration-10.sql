CREATE TABLE map_positions (
    kind TEXT NOT NULL CHECK(kind IN ('project','task')),
    entity_id TEXT NOT NULL,
    x INTEGER NOT NULL CHECK(x BETWEEN -1000000 AND 1000000),
    y INTEGER NOT NULL CHECK(y BETWEEN -1000000 AND 1000000),
    revision INTEGER NOT NULL CHECK(revision > 0),
    PRIMARY KEY(kind,entity_id)
);
INSERT INTO map_positions SELECT 'project',id,((row_number() OVER (ORDER BY rowid)-1)%3)*520,((row_number() OVER (ORDER BY rowid)-1)/3)*320,1 FROM projects;
INSERT INTO map_positions SELECT 'task',id,((row_number() OVER (PARTITION BY project_id ORDER BY rowid)-1)%3)*110,((row_number() OVER (PARTITION BY project_id ORDER BY rowid)-1)/3)*80,1 FROM todos;
PRAGMA user_version=10;
