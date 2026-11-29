//! Daemon-owned subprocess dispatch. The SQLite actor never waits for subprocess lifetime.
use crate::core::execution::{Dispatch, Update};
use crate::storage::Database;
use std::sync::Arc;
use std::sync::atomic::{AtomicU8, Ordering};
use tokio::sync::{Notify, broadcast, watch};

pub(crate) async fn run(
    database: Database,
    wake: Arc<Notify>,
    changes: broadcast::Sender<()>,
    mut shutdown: watch::Receiver<bool>,
) {
    loop {
        tokio::select! {
            _ = wake.notified() => {}
            _ = shutdown.changed() => {}
        }
        if *shutdown.borrow() {
            interrupt_queued(&database, &changes).await;
            return;
        }
        let execution = match database.dispatch().await {
            Ok(Dispatch::Launch(execution)) => {
                let _ = changes.send(());
                *execution
            }
            Ok(Dispatch::Idle) => continue,
            Err(error) => {
                eprintln!("mendad: execution dispatch blocked: {error}");
                continue;
            }
        };
        let id = execution.id.clone();
        let lead = execution.lead.is_some();
        let stop = Arc::new(AtomicU8::new(0));
        let runner_stop = stop.clone();
        let worker_database = database.clone();
        let worker_changes = changes.clone();
        let handle = tokio::runtime::Handle::current();
        let worker_id = id.clone();
        let mut worker = tokio::task::spawn_blocking(move || {
            crate::runner::run(execution, runner_stop, |update| {
                let mutation = !matches!(update, Update::Inspect);
                let result = handle
                    .block_on(worker_database.execution(Some(&worker_id), update))
                    .map_err(|e| e.to_string())?;
                if mutation {
                    let _ = worker_changes.send(());
                }
                result.ok_or_else(|| "execution disappeared".into())
            })
        });
        let outcome = loop {
            tokio::select! {
                result=&mut worker=>break result,
                _=wake.notified()=>{
                    match database.execution(Some(&id),Update::Inspect).await {
                        Ok(Some(record)) if record.cancellation_requested=>stop.store(crate::runner::CANCEL,Ordering::SeqCst),
                        Ok(Some(record)) if !record.phase.active()=>{let _=stop.compare_exchange(0,crate::runner::SHUTDOWN,Ordering::SeqCst,Ordering::SeqCst);},
                        Err(_)=>{let _=stop.compare_exchange(0,crate::runner::SHUTDOWN,Ordering::SeqCst,Ordering::SeqCst);},_=>{}
                    }
                }
                _=shutdown.changed()=>{let _=stop.compare_exchange(0,crate::runner::SHUTDOWN,Ordering::SeqCst,Ordering::SeqCst);}
            }
        };
        let result = match outcome {
            Ok(outcome) if lead && outcome.interrupted => {
                database
                    .execution(
                        Some(&id),
                        Update::Interrupted {
                            stopped: outcome.stopped,
                            reason: outcome.reason,
                        },
                    )
                    .await
            }
            Ok(outcome) => {
                database
                    .execution(
                        Some(&id),
                        Update::Finished {
                            success: outcome.success,
                            stopped: outcome.stopped,
                            reason: outcome.reason,
                            exit_code: outcome.exit_code,
                        },
                    )
                    .await
            }
            Err(error) => {
                database
                    .execution(
                        Some(&id),
                        Update::Finished {
                            success: false,
                            stopped: false,
                            reason: format!("supervisor failed: {error}; ownership uncertain"),
                            exit_code: None,
                        },
                    )
                    .await
            }
        };
        if let Err(error) = result {
            // The runner may have spawned even when both metadata/result writes failed.
            // Stop dispatch permanently for this daemon run; the active row preserves
            // capacity and startup reconciliation fences the unfinished execution.
            eprintln!("mendad: execution finalization failed; dispatch stopped: {error}");
            let _ = changes.send(());
            return;
        }
        let _ = changes.send(());
        wake.notify_one();
        if *shutdown.borrow() {
            interrupt_queued(&database, &changes).await;
            return;
        }
    }
}

async fn interrupt_queued(database: &Database, changes: &broadcast::Sender<()>) {
    // The supervisor has not spawned a process for a queued run at this point.
    // Restart recovery still fences intents left behind by a crash.
    match database
        .execution(
            None,
            Update::Interrupted {
                stopped: true,
                reason: "Daemon shutdown interrupted the run before launch.".into(),
            },
        )
        .await
    {
        Ok(Some(_)) => {
            let _ = changes.send(());
        }
        Ok(None) => {}
        Err(error) => eprintln!("mendad: could not record interruption of queued run: {error}"),
    }
}
