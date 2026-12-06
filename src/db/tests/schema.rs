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
