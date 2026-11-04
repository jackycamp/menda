//! Retained native ownership keys are shared by checkout and managed reservations.
use crate::core::workspace::{Identity, Managed};
use crate::ipc::Fault;
use rusqlite::{Connection, OptionalExtension, Transaction, TransactionBehavior, params};

pub(super) fn native_key(identity: &Identity) -> String {
    format!("{}:{}", identity.device, identity.inode)
}

pub(super) fn retain_managed(
    transaction: &Transaction<'_>,
    id: &str,
    managed: &Managed,
) -> Result<(), Fault> {
    let Some(owned) = &managed.owned else {
        return Ok(());
    };
    let reservation=transaction.query_row("SELECT token,workspace_identity,git_directory_identity FROM workspace_reservations WHERE workstream_id=?1",[id],|row|Ok((row.get::<_,String>(0)?,row.get::<_,Option<String>>(1)?,row.get::<_,Option<String>>(2)?))).optional()?;
    let Some((token, workspace, git_directory)) = reservation else {
        return Ok(());
    }; // Released terminal ownership must stay released.
    let workspace_key = native_key(&owned.workspace);
    let git_key = native_key(&owned.git_directory);
    if managed.owner != id
        || managed.token != token
        || workspace.as_ref().is_some_and(|key| key != &workspace_key)
        || git_directory.as_ref().is_some_and(|key| key != &git_key)
    {
        return Err(Fault::new(
            "workspace_conflict",
            "retained managed reservation identities differ; ownership was not replaced or released",
        ));
    }
    transaction.execute("UPDATE workspace_reservations SET workspace_identity=?1,git_directory_identity=?2 WHERE workstream_id=?3",params![workspace_key,git_key,id])
        .map_err(|error|Fault::new("workspace_conflict",format!("native workspace ownership conflicts; neither reservation was replaced or released: {error}")))?;
    Ok(())
}

pub(super) fn backfill_managed(connection: &mut Connection) -> Result<(), Fault> {
    let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let records = {
        let mut statement=transaction.prepare("SELECT todos.id,todos.managed FROM todos JOIN workspace_reservations ON workspace_reservations.workstream_id=todos.id WHERE todos.managed IS NOT NULL")?;
        statement
            .query_map([], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
            })?
            .collect::<Result<Vec<_>, _>>()?
    };
    for (id, json) in records {
        if let Some(managed) = serde_json::from_str::<Option<Managed>>(&json)? {
            retain_managed(&transaction, &id, &managed)?;
        }
    }
    transaction.commit()?;
    Ok(())
}

/// An interrupted legacy operation can retain a native lock without committed inode proof.
/// Matching its durable reservation excludes another owner without adopting the resource.
pub(super) fn reject_retained_lock(
    transaction: &Transaction<'_>,
    git_directory: &Identity,
) -> Result<(), Fault> {
    let Some(lock) = crate::worktrees::reservation_lock(&git_directory.path)? else {
        return Ok(());
    };
    let claimed: bool = transaction.query_row(
        "SELECT EXISTS(SELECT 1 FROM workspace_reservations WHERE 'menda:' || workstream_id || ':' || token = ?1)",
        [lock], |row| row.get(0))?;
    if claimed {
        return Err(Fault::new(
            "workspace_conflict",
            "a retained managed operation owns this native worktree lock; no resource was adopted or released",
        ));
    }
    Ok(())
}
