//! Daemon-owned fixture dispatch. The SQLite actor never waits for subprocess lifetime.
use crate::core::execution::{Phase, Update};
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
        tokio::select! {_=wake.notified()=>{},_=shutdown.changed()=>return}
        if *shutdown.borrow() {
            return;
        }
        let execution = match database.execution(None, Update::Inspect).await {
            Ok(Some(execution)) => execution,
            Ok(None) => continue,
            Err(error) => {
                eprintln!("mendad: fixture dispatch blocked: {error}");
                continue;
            }
        };
        let id = execution.id.clone();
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
            eprintln!(
                "mendad: execution finalization failed; persisted launch remains fenced: {error}"
            );
        }
        let _ = changes.send(());
        if *shutdown.borrow() {
            return;
        }
        // There is no retry: finished/interrupted phases are never eligible for claim.
        if let Ok(Some(record)) = database.execution(Some(&id), Update::Inspect).await
            && matches!(record.phase, Phase::LaunchIntended)
        {
            eprintln!("mendad: refusing to redispatch incomplete launch");
        }
    }
}
