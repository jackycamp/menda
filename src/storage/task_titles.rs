//! Generate default task titles and persist title-only changes.

use rusqlite::{Transaction, params};
use uuid::Uuid;

use super::{read_project, record_change, timestamp, todo};
use crate::ipc::{Change, Fault, ResponseBody};

pub(super) fn generate(id: Uuid) -> String {
    const ADJECTIVES: [&str; 32] = [
        "alert", "bold", "brave", "bright", "brisk", "calm", "cheery", "clever", "cozy", "curious",
        "eager", "fair", "fast", "gentle", "glad", "grand", "happy", "jolly", "keen", "kind",
        "lively", "lucky", "merry", "mighty", "nimble", "plucky", "quiet", "ready", "sharp",
        "smart", "swift", "tidy",
    ];
    const ANIMALS: [&str; 32] = [
        "badger", "bat", "bear", "bee", "bison", "boar", "camel", "crane", "dingo", "duck",
        "eagle", "falcon", "ferret", "fox", "gecko", "goat", "hare", "heron", "hippo", "koala",
        "lemur", "lynx", "moose", "otter", "owl", "panda", "puffin", "rabbit", "raven", "seal",
        "tiger", "yak",
    ];
    let [adjective, animal, ..] = *id.as_bytes();
    format!(
        "{}-{}",
        ADJECTIVES[usize::from(adjective) % ADJECTIVES.len()],
        ANIMALS[usize::from(animal) % ANIMALS.len()]
    )
}

pub(super) fn rename(
    transaction: &Transaction<'_>,
    database_id: &str,
    id: &str,
    revision: i64,
    title: &str,
) -> Result<ResponseBody, Fault> {
    let title = title.trim();
    if title.is_empty() {
        return Err(Fault::new("validation", "A task title is required."));
    }
    let mut todo = todo(transaction, id)?;
    if todo.revision != revision {
        return Err(Fault::new(
            "stale_revision",
            "The task changed. Reopen Rename task and try again.",
        ));
    }
    let project = transaction.query_row(
        "SELECT id,name,repo_path,created_at,registration FROM projects WHERE id=?1",
        [&todo.project_id],
        read_project,
    )?;
    let now = timestamp()?;
    todo.title = title.into();
    todo.revision += 1;
    todo.updated_at = now;
    transaction.execute(
        "UPDATE tasks SET title=?1,revision=?2,updated_at=?3 WHERE id=?4",
        params![todo.title, todo.revision, now, todo.id],
    )?;
    record_change(
        transaction,
        database_id,
        "WorkstreamUpdated",
        Change { project, todo },
        now,
    )
}
