//! Snapshot rows publish only durable immutable artifacts; decisions never rewrite their content.
use crate::core::snapshot::Snapshot;
use crate::ipc::Fault;
use rusqlite::{Connection, Transaction, params};

#[cfg(test)]
pub(super) fn record(
    transaction: &Transaction<'_>,
    snapshot: &Snapshot,
    state: &str,
) -> Result<(), Fault> {
    transaction.execute("INSERT INTO review_snapshots(id,workstream_id,record,state,created_at) VALUES(?1,?2,?3,?4,?5)",params![snapshot.id,snapshot.task,serde_json::to_string(snapshot)?,state,super::timestamp()?])?;
    Ok(())
}
pub(super) fn load(connection: &Connection, task: &str, id: &str) -> Result<Snapshot, Fault> {
    let json: String = connection
        .query_row(
            "SELECT record FROM review_snapshots WHERE id=?1 AND workstream_id=?2",
            params![id, task],
            |row| row.get(0),
        )
        .map_err(|_| Fault::new("snapshot", "Snapshot does not belong to this task"))?;
    Ok(serde_json::from_str(&json)?)
}
pub(super) fn decision(
    transaction: &Transaction<'_>,
    task: &str,
    id: &str,
    approved: bool,
) -> Result<(), Fault> {
    let state = if approved { "approved" } else { "invalidated" };
    let changed = transaction.execute(
        "UPDATE review_snapshots SET state=?1 WHERE id=?2 AND workstream_id=?3 AND state='pending'",
        params![state, id, task],
    )?;
    if changed != 1 {
        return Err(Fault::new(
            "stale_snapshot",
            "Snapshot is no longer pending",
        ));
    }
    transaction.execute("INSERT INTO approval_decisions(id,workstream_id,snapshot_id,decision,created_at) VALUES(?1,?2,?3,?4,?5)",params![uuid::Uuid::new_v4().to_string(),task,id,state,super::timestamp()?])?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn snapshot_rows_and_decisions_are_immutable_scoped_and_transactional() {
        let mut connection = Connection::open_in_memory().expect("isolated database");
        connection.execute_batch("PRAGMA foreign_keys=ON; CREATE TABLE todos(id TEXT PRIMARY KEY); INSERT INTO todos VALUES('task');").expect("owner");
        connection
            .execute_batch(include_str!("migrations/008_review_snapshots.sql"))
            .expect("snapshot schema");
        let source = crate::core::snapshot::Source {
            starting_commit: "base".into(),
            head: "head".into(),
            branch: "main".into(),
            base: vec![],
            committed: vec![],
            index: vec![],
            worktree: vec![],
            untracked: vec![],
            fingerprint: "fingerprint".into(),
        };
        let snapshot = Snapshot {
            id: "snapshot".into(),
            task: "task".into(),
            directory: "/isolated/snapshot".into(),
            digests: Default::default(),
            initial: None,
            source,
            context: None,
            report_digest: None,
        };
        let tx = connection.transaction().expect("transaction");
        record(&tx, &snapshot, "pending").expect("publish");
        tx.commit().expect("commit");
        assert_eq!(
            load(&connection, "task", "snapshot").expect("owner read"),
            snapshot
        );
        assert!(load(&connection, "other-task", "snapshot").is_err());
        let tx = connection.transaction().expect("duplicate transaction");
        assert!(record(&tx, &snapshot, "pending").is_err());
        tx.rollback().expect("rollback");
        let tx = connection.transaction().expect("decision transaction");
        decision(&tx, "task", "snapshot", true).expect("approve");
        tx.rollback()
            .expect("faulted completion rolls back decision");
        let state: String = connection
            .query_row("SELECT state FROM review_snapshots", [], |r| r.get(0))
            .expect("pending state");
        assert_eq!(state, "pending");
        let tx = connection.transaction().expect("approval");
        decision(&tx, "task", "snapshot", true).expect("approve");
        tx.commit().expect("atomic decision");
        let tx = connection.transaction().expect("stale decision");
        assert!(decision(&tx, "task", "snapshot", false).is_err());
        tx.rollback().expect("rollback");
        assert_eq!(
            load(&connection, "task", "snapshot").expect("retained content"),
            snapshot
        );
    }
}
