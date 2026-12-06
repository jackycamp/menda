//! Database: opens the file, owns the worker thread, one transaction per call.

pub(crate) mod events;
pub(crate) mod layout;
pub(crate) mod migrations;
pub(crate) mod project;
pub(crate) mod rows;
pub(crate) mod session;
pub(crate) mod task;
#[cfg(test)]
mod tests;

use std::fmt;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTimeError};

use anyhow::{Context, Result, anyhow};
use rusqlite::{Connection, Transaction, TransactionBehavior};
use tokio::sync::{mpsc, oneshot};
use tokio::task::JoinHandle;

use crate::config::Config;
use events::TaskChange;
use task::Tombstone;

const DATABASE_QUEUE: usize = 32;

// The daemon supplies the recorder, because it owns the event payload format.
pub(crate) type RecordChange = fn(&Transaction<'_>, TaskChange) -> Result<(), Error>;

#[derive(Debug)]
pub(crate) enum Error {
    Storage(rusqlite::Error),
    Encoding(serde_json::Error),
    Clock(SystemTimeError),
    ResultTooLarge,
    Validation(String),
    Folder(String),
    ProjectExists(String),
    NotFound(&'static str),
    InvalidState(&'static str),
    StaleRevision(&'static str),
    LayoutFull,
    HexOccupied,
    HexReserved,
    HexNotAvailable,
    InvalidTaskId,
    DeleteActive(&'static str),
    DeleteUncertain(&'static str),
    PurgeFiles(String),
    Session(&'static str),
    Busy,
    RegistrationPending,
    Workspace(String),
    Execution,
    HistoryLimit,
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Storage(error) => error.fmt(f),
            Self::Encoding(error) => error.fmt(f),
            Self::Clock(error) => error.fmt(f),
            Self::ProjectExists(name) => write!(f, "That folder already belongs to {name}."),
            Self::Validation(message)
            | Self::Folder(message)
            | Self::PurgeFiles(message)
            | Self::Workspace(message) => f.write_str(message),
            Self::NotFound(message)
            | Self::InvalidState(message)
            | Self::StaleRevision(message)
            | Self::DeleteActive(message)
            | Self::DeleteUncertain(message)
            | Self::Session(message) => f.write_str(message),
            Self::ResultTooLarge => f.write_str(
                "state exceeds snapshot/list size limit; pagination is not yet supported",
            ),
            Self::LayoutFull => f.write_str("No empty hex is available for this territory."),
            Self::HexOccupied => f.write_str("That hex is occupied. Choose an empty hex."),
            Self::HexReserved => f.write_str("That hex is reserved for an existing territory."),
            Self::HexNotAvailable => f.write_str("That hex is not available in this territory."),
            Self::InvalidTaskId => f.write_str("Task ID is not a file name."),
            Self::Busy => f.write_str("The saved session must be stopped before resume."),
            Self::RegistrationPending => {
                f.write_str("The desktop is registering the terminal process.")
            }
            Self::Execution => f.write_str("Saved execution identity does not match its owner."),
            Self::HistoryLimit => f.write_str("A saved execution exceeds the history page size."),
        }
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Storage(error) => error.source(),
            Self::Encoding(error) => error.source(),
            Self::Clock(error) => error.source(),
            _ => None,
        }
    }
}

impl From<rusqlite::Error> for Error {
    fn from(error: rusqlite::Error) -> Self {
        Self::Storage(error)
    }
}

impl From<serde_json::Error> for Error {
    fn from(error: serde_json::Error) -> Self {
        Self::Encoding(error)
    }
}

impl From<SystemTimeError> for Error {
    fn from(error: SystemTimeError) -> Self {
        Self::Clock(error)
    }
}

pub(crate) enum Lock {
    Deferred,
    Immediate,
}

pub(crate) struct Store {
    config: Config,
    pub(crate) connection: Connection,
    database_id: String,
    pub(crate) root: PathBuf,
}

impl Store {
    pub(crate) fn open(path: &Path) -> Result<Self> {
        drop(crate::app_data::private_file(path)?);
        let mut connection = Connection::open(path)?;
        connection.busy_timeout(Duration::from_secs(5))?;
        connection.pragma_update(None, "foreign_keys", "ON")?;
        migrations::apply(&mut connection)?;
        let config = Config::load_or_create(path.parent().unwrap_or(Path::new(".")))?;
        connection.pragma_update(None, "journal_mode", "WAL")?;
        let database_id = connection.query_row(
            "SELECT value FROM metadata WHERE key='database_id'",
            [],
            |row| row.get(0),
        )?;
        Ok(Self {
            config,
            connection,
            database_id,
            root: path.parent().unwrap_or(Path::new(".")).into(),
        })
    }

    pub(crate) fn recover(&mut self, record: RecordChange) -> Result<()> {
        session::fence_historical(&mut self.connection, record)
            .map_err(|error| anyhow!("{error}"))?;
        self.reconcile_interactive(record)
            .map_err(|error| anyhow!("{error}"))?;
        task::sweep_purged(&self.connection, &self.root);
        Ok(())
    }

    pub(crate) fn reconcile_interactive(&mut self, record: RecordChange) -> Result<bool, Error> {
        self.transaction(Lock::Deferred, |scope| {
            session::reconcile(&scope.transaction, record)
        })
    }

    pub(crate) fn transaction<T, E, F>(&mut self, lock: Lock, work: F) -> Result<T, E>
    where
        F: FnOnce(&mut Scope<'_>) -> Result<T, E>,
        E: From<Error>,
    {
        let behavior = match lock {
            Lock::Deferred => TransactionBehavior::Deferred,
            Lock::Immediate => TransactionBehavior::Immediate,
        };
        let mut scope = Scope {
            purged: None,
            transaction: self
                .connection
                .transaction_with_behavior(behavior)
                .map_err(Error::from)?,
            database_id: &self.database_id,
            root: &self.root,
            config: &self.config,
        };
        let value = work(&mut scope)?;
        let Scope {
            purged,
            transaction,
            ..
        } = scope;
        transaction.commit().map_err(Error::from)?;
        if let Some(purged) = purged {
            purged.discard();
        }
        Ok(value)
    }
}

pub(crate) struct Scope<'a> {
    // Declared before the transaction, so failed work restores purged files before the rollback.
    purged: Option<Tombstone>,
    transaction: Transaction<'a>,
    database_id: &'a str,
    root: &'a Path,
    config: &'a Config,
}

impl<'a> Scope<'a> {
    pub(crate) fn transaction(&self) -> &Transaction<'a> {
        &self.transaction
    }

    pub(crate) fn database_id(&self) -> &str {
        self.database_id
    }

    pub(crate) fn root(&self) -> &Path {
        self.root
    }

    pub(crate) fn config(&self) -> &Config {
        self.config
    }

    // The files return to their place if the transaction does not commit.
    pub(crate) fn set_aside(&mut self, artifacts: PathBuf, id: &str) -> Result<(), Error> {
        self.purged = Tombstone::new(artifacts, id)?;
        Ok(())
    }
}

type Work = Box<dyn FnOnce(&mut Store) + Send>;

enum Job {
    ReconcileInteractive(oneshot::Sender<Result<bool, Error>>),
    Run(Work),
}

#[derive(Clone, Debug)]
pub(crate) struct Database {
    sender: mpsc::Sender<Job>,
}

impl Database {
    pub(crate) async fn start(
        path: PathBuf,
        record: RecordChange,
    ) -> Result<(Self, JoinHandle<()>)> {
        let (sender, mut receiver) = mpsc::channel::<Job>(DATABASE_QUEUE);
        let (ready_sender, ready_receiver) = oneshot::channel();
        let worker = tokio::task::spawn_blocking(move || {
            let opened = Store::open(&path).and_then(|mut store| {
                store.recover(record)?;
                Ok(store)
            });
            let mut store = match opened {
                Ok(store) => {
                    let _ = ready_sender.send(Ok(()));
                    store
                }
                Err(error) => {
                    let _ = ready_sender.send(Err(error));
                    return;
                }
            };
            while let Some(job) = receiver.blocking_recv() {
                match job {
                    Job::ReconcileInteractive(reply) => {
                        let _ = reply.send(store.reconcile_interactive(record));
                    }
                    Job::Run(work) => work(&mut store),
                }
            }
        });
        ready_receiver
            .await
            .context("database worker stopped during startup")??;
        Ok((Self { sender }, worker))
    }

    // A job is not Sync, so anyhow cannot keep a rejected one. The message stays "channel closed".
    async fn send(&self, job: Job) -> Result<(), mpsc::error::SendError<()>> {
        self.sender
            .send(job)
            .await
            .map_err(|_| mpsc::error::SendError(()))
    }

    // A job fault can be retried. A channel error means the worker is gone.
    pub(crate) async fn reconcile_interactive(&self) -> Result<Result<bool, Error>> {
        let (tx, rx) = oneshot::channel();
        self.send(Job::ReconcileInteractive(tx))
            .await
            .context("database worker unavailable")?;
        rx.await
            .context("database worker stopped before reconciliation completed")
    }

    pub(crate) async fn run<T, F>(&self, work: F) -> Result<T>
    where
        T: Send + 'static,
        F: FnOnce(&mut Store) -> T + Send + 'static,
    {
        let (sender, receiver) = oneshot::channel();
        let job = Job::Run(Box::new(move |store| {
            let _ = sender.send(work(store));
        }));
        self.send(job)
            .await
            .context("database worker is unavailable")?;
        receiver
            .await
            .context("database worker stopped before replying")
    }
}
