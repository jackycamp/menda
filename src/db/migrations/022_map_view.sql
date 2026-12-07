-- The center and cursor bounds match MapView::is_valid. The scale bound is f32::MAX,
-- because a larger REAL can read back into an f32 as infinity.
CREATE TABLE map_view (
    id INTEGER PRIMARY KEY CHECK(id = 1),
    center_x REAL NOT NULL CHECK(center_x BETWEEN -2000000 AND 2000000),
    center_y REAL NOT NULL CHECK(center_y BETWEEN -2000000 AND 2000000),
    scale REAL NOT NULL CHECK(scale > 0 AND scale <= 3.4028234663852886e38),
    cursor_q INTEGER NOT NULL CHECK(cursor_q BETWEEN -1000000 AND 1000000),
    cursor_r INTEGER NOT NULL CHECK(cursor_r BETWEEN -1000000 AND 1000000),
    cursor_shown INTEGER NOT NULL CHECK(cursor_shown IN (0,1))
);
PRAGMA user_version=22;
