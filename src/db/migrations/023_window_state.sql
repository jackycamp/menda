-- Logical points: the inner size and the outer top-left corner. The bounds match
-- WindowState::is_valid. The position is NULL where the platform reports none (Wayland).
CREATE TABLE window_state (
    id INTEGER PRIMARY KEY CHECK(id = 1),
    width REAL NOT NULL CHECK(width BETWEEN 1 AND 100000),
    height REAL NOT NULL CHECK(height BETWEEN 1 AND 100000),
    x REAL CHECK(x BETWEEN -100000 AND 100000),
    y REAL CHECK(y BETWEEN -100000 AND 100000),
    maximized INTEGER NOT NULL CHECK(maximized IN (0,1)),
    CHECK((x IS NULL) = (y IS NULL))
);
PRAGMA user_version=23;
