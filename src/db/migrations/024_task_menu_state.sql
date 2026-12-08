-- Logical points at egui zoom 1, outer panel rects. x, y, width and height are the rect of the
-- panel that showed last. A panel size is NULL until that panel shows. The bounds match
-- TaskMenuState::is_valid.
CREATE TABLE task_menu_state (
    id INTEGER PRIMARY KEY CHECK(id = 1),
    x REAL NOT NULL CHECK(x BETWEEN -100000 AND 100000),
    y REAL NOT NULL CHECK(y BETWEEN -100000 AND 100000),
    width REAL NOT NULL CHECK(width BETWEEN 1 AND 100000),
    height REAL NOT NULL CHECK(height BETWEEN 1 AND 100000),
    menu_width REAL CHECK(menu_width BETWEEN 1 AND 100000),
    menu_height REAL CHECK(menu_height BETWEEN 1 AND 100000),
    terminal_width REAL CHECK(terminal_width BETWEEN 1 AND 100000),
    terminal_height REAL CHECK(terminal_height BETWEEN 1 AND 100000),
    CHECK((menu_width IS NULL) = (menu_height IS NULL)),
    CHECK((terminal_width IS NULL) = (terminal_height IS NULL))
);
PRAGMA user_version=24;
