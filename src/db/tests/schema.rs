use rusqlite::Connection;

use crate::db::Store;

#[test]
fn future_schema_is_rejected_without_migration() {
    let directory = tempfile::tempdir().expect("temporary data");
    let path = directory.path().join("db");
    let store = Store::open(&path, |_, _| Ok(())).expect("database");
    store
        .connection
        .pragma_update(None, "user_version", 1000)
        .expect("future schema");
    drop(store);
    assert!(
        Store::open(&path, |_, _| Ok(()))
            .err()
            .expect("must reject future schema")
            .to_string()
            .contains("unsupported database schema")
    );
    let connection = Connection::open(path).expect("inspect schema");
    assert_eq!(
        connection
            .pragma_query_value(None, "user_version", |row| row.get::<_, u32>(0))
            .expect("schema version"),
        1000
    );
}

#[test]
fn failed_step_rolls_back_to_the_previous_version() {
    let directory = tempfile::tempdir().expect("temporary data");
    let path = directory.path().join("db");
    let store = Store::open(&path, |_, _| Ok(())).expect("database");
    store
        .connection
        .execute_batch(
            "DROP TABLE task_menu_state;
             DROP TABLE task_links;
             CREATE INDEX task_links_to_task ON tasks(project_id);
             PRAGMA user_version=23;",
        )
        .expect("schema twenty-three with a conflicting index");
    drop(store);
    assert_eq!(
        Store::open(&path, |_, _| Ok(()))
            .err()
            .expect("must fail schema twenty-five")
            .to_string(),
        "index task_links_to_task already exists"
    );
    let connection = Connection::open(path).expect("inspect schema");
    assert_eq!(user_version(&connection), 24);
    assert!(table_exists(&connection, "task_menu_state"));
    assert!(!table_exists(&connection, "task_links"));
}

#[test]
fn failed_foreign_key_check_rolls_back_the_step() {
    let mut connection = Connection::open_in_memory().expect("database");
    connection
        .pragma_update(None, "foreign_keys", "OFF")
        .expect("allow a dangling task");
    for sql in [
        include_str!("../migrations/001_initial_schema.sql"),
        include_str!("../migrations/002_registration_planning_and_events.sql"),
        include_str!("../migrations/003_task_soft_deletion.sql"),
    ] {
        connection.execute_batch(sql).expect("historical schema");
    }
    connection
        .execute(
            "INSERT INTO todos (id,project_id,title,objective,acceptance,revision,created_at,updated_at)
             VALUES ('task','missing','Task','Objective','Proof',1,1,1)",
            [],
        )
        .expect("dangling task");
    connection
        .pragma_update(None, "foreign_keys", "ON")
        .expect("enforce relationships");
    let todos = table_sql(&connection, "todos");
    assert_eq!(
        crate::db::migrations::apply(&mut connection)
            .expect_err("must reject the dangling task")
            .to_string(),
        "database foreign key validation failed after migration"
    );
    assert_eq!(user_version(&connection), 3);
    assert_eq!(table_sql(&connection, "todos"), todos);
    assert!(!table_exists(&connection, "attempts"));
    assert!(
        connection
            .pragma_query_value(None, "foreign_keys", |row| row.get::<_, bool>(0))
            .expect("foreign keys")
    );
}

#[test]
fn retired_fixture_execution_data_is_rejected_before_migration() {
    let directory = tempfile::tempdir().expect("temporary data");
    let path = directory.path().join("db");
    let store = Store::open(&path, |_, _| Ok(())).expect("database");
    store
        .connection
        .execute_batch(
            "DROP TABLE task_menu_state;
             DROP TABLE task_links;
             UPDATE metadata SET value='\"fixture_execution\"' WHERE key='execution_mode';
             PRAGMA user_version=23;",
        )
        .expect("schema twenty-three from the retired fixture mode");
    drop(store);
    assert_eq!(
        Store::open(&path, |_, _| Ok(()))
            .err()
            .expect("must reject fixture execution data")
            .to_string(),
        "this data directory was created by the retired --fixture-execution mode; use a separate directory"
    );
    let connection = Connection::open(path).expect("inspect schema");
    assert_eq!(user_version(&connection), 23);
    assert!(!table_exists(&connection, "task_menu_state"));
    let saved: String = connection
        .query_row(
            "SELECT value FROM metadata WHERE key='execution_mode'",
            [],
            |row| row.get(0),
        )
        .expect("saved mode");
    assert_eq!(saved, "\"fixture_execution\"");
}

fn user_version(connection: &Connection) -> u32 {
    connection
        .pragma_query_value(None, "user_version", |row| row.get(0))
        .expect("schema version")
}

fn table_exists(connection: &Connection, name: &str) -> bool {
    connection
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE type='table' AND name=?1)",
            [name],
            |row| row.get(0),
        )
        .expect("table lookup")
}

fn table_sql(connection: &Connection, name: &str) -> String {
    connection
        .query_row(
            "SELECT sql FROM sqlite_schema WHERE type='table' AND name=?1",
            [name],
            |row| row.get(0),
        )
        .expect("table definition")
}
