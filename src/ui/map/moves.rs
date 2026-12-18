//! The move_task request for a task that the map moves to another hex.

use std::sync::mpsc;

use anyhow::{Result, bail};
use eframe::egui::Context as UiContext;

use super::TaskMove;
use crate::app_data::AppData;
use crate::core::geom::{HexCell, Target};
use crate::ipc::{Operation, Request, ResponseBody, client};
use crate::ui::runtime;

pub(crate) struct PendingMove {
    pub(crate) id: String,
    pub(crate) step: TaskMove,
    request: Request,
    reply: Option<mpsc::Receiver<Result<()>>>,
    error: Option<String>,
}

impl PendingMove {
    // A retry of a failed move keeps its request ID, because the service can save
    // the move although its reply does not arrive.
    pub(crate) fn send(
        last: Option<Self>,
        id: String,
        step: TaskMove,
        app_data: &AppData,
        ctx: &UiContext,
    ) -> Self {
        let request = last
            .filter(|last| last.id == id && last.step == step)
            .map_or_else(
                || {
                    client::new_request(Operation::MoveTask {
                        id: id.clone(),
                        from: step.from,
                        to: step.to,
                    })
                },
                |last| last.request,
            );
        let mut pending = Self {
            id,
            step,
            request,
            reply: None,
            error: None,
        };
        pending.start(app_data, ctx);
        pending
    }

    fn start(&mut self, app_data: &AppData, ctx: &UiContext) {
        let request = self.request.clone();
        let target = Target::Task {
            id: self.id.clone(),
        };
        let to = self.step.to;
        let app_data = app_data.clone();
        let ctx = ctx.clone();
        let (send, receive) = mpsc::channel();
        match std::thread::Builder::new()
            .name("menda-task-move".into())
            .spawn(move || {
                let result = runtime().and_then(|runtime| {
                    runtime.block_on(exchange(&app_data, &request, &target, to))
                });
                let _ = send.send(result);
                ctx.request_repaint();
            }) {
            Ok(_) => self.reply = Some(receive),
            Err(error) => self.error = Some(error.to_string()),
        }
    }

    pub(crate) fn in_flight(&self) -> bool {
        self.reply.is_some()
    }

    pub(crate) fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    // True once the service has moved the task. A failed move keeps its request and error.
    pub(crate) fn poll(&mut self) -> bool {
        let Some(reply) = &self.reply else {
            return false;
        };
        let result = match reply.try_recv() {
            Ok(result) => result,
            Err(mpsc::TryRecvError::Empty) => return false,
            Err(mpsc::TryRecvError::Disconnected) => Err(anyhow::anyhow!("move worker exited")),
        };
        self.reply = None;
        match result {
            Ok(()) => true,
            Err(error) => {
                self.error = Some(format!("{error:#}"));
                false
            }
        }
    }
}

async fn exchange(
    app_data: &AppData,
    request: &Request,
    target: &Target,
    to: HexCell,
) -> Result<()> {
    match client::exchange_body(app_data, request).await? {
        ResponseBody::Moved { placement, .. }
            if placement.target == *target && placement.hex == Some(to) =>
        {
            Ok(())
        }
        _ => bail!("unexpected reply when moving the task"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_retry_of_the_same_move_keeps_its_request_id() {
        let temp = tempfile::tempdir().expect("private data directory");
        let app_data = AppData::prepare(&temp.path().join("data")).expect("prepare data");
        let ctx = UiContext::default();
        let step = TaskMove {
            from: (0, 0),
            to: (0, 1),
        };
        let elsewhere = TaskMove { to: (1, 0), ..step };
        for (id, retry, kept) in [
            ("task", step, true),
            ("task", elsewhere, false),
            ("other", step, false),
        ] {
            let last = PendingMove::send(None, "task".into(), step, &app_data, &ctx);
            let last_id = last.request.request_id.clone();
            let next = PendingMove::send(Some(last), id.into(), retry, &app_data, &ctx);
            assert_eq!(next.request.request_id == last_id, kept, "{id} {retry:?}");
        }
    }
}
