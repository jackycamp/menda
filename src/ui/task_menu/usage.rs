use std::collections::HashMap;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::PathBuf;
use std::sync::mpsc;

use anyhow::{Result, bail};
use eframe::egui::{self, Ui};

use crate::app_data::AppData;
use crate::core::exec::Execution;
use crate::core::usage::claude::Tally;
use crate::core::usage::{Sessions, Usage};
use crate::ipc::{Operation, ResponseBody, client};

#[derive(Clone, Debug, PartialEq)]
struct Summary {
    usage: Usage,
    missing: usize,
    codex: bool,
}

#[derive(Debug)]
enum Shown {
    NoClaudeSession,
    Usage(Summary),
    Failed(String),
}

struct Request {
    task: String,
    tally: Tally,
    claude_home: Option<PathBuf>,
    app_data: AppData,
}

struct Reply {
    tally: Tally,
    shown: Shown,
}

#[derive(Default)]
pub(super) struct Section {
    claude_home: Option<PathBuf>,
    task: String,
    tallies: HashMap<String, Tally>,
    loading: Option<(String, mpsc::Receiver<Reply>)>,
    shown: Option<Shown>,
    due: bool,
    last_pass: Option<u64>,
}

impl Section {
    pub(super) fn new(claude_home: Option<PathBuf>) -> Self {
        Self {
            claude_home,
            ..Self::default()
        }
    }

    pub(super) fn show(&mut self, ui: &mut Ui, id: &str, app_data: &AppData) {
        self.receive();
        let pass = ui.ctx().cumulative_pass_nr();
        if self.last_pass.is_none_or(|last| last + 1 < pass) {
            self.due = true;
        }
        self.last_pass = Some(pass);
        if self.task != id {
            self.task = id.to_owned();
            self.shown = None;
            self.due = true;
        }
        if self.due && self.loading.is_none() {
            self.load(ui.ctx(), app_data);
        }
        match &self.shown {
            None | Some(Shown::NoClaudeSession) => {}
            Some(Shown::Usage(summary)) => summary.show(ui, id),
            Some(Shown::Failed(error)) => {
                ui.weak("Token usage is not available.")
                    .on_hover_text(error);
            }
        }
    }

    #[cfg(test)]
    pub(super) fn settled(&self, id: &str) -> bool {
        self.task == id && self.loading.is_none() && self.shown.is_some()
    }

    fn receive(&mut self) {
        let Some((task, receiver)) = self.loading.take() else {
            return;
        };
        let shown = match receiver.try_recv() {
            Ok(reply) => {
                self.tallies.insert(task.clone(), reply.tally);
                reply.shown
            }
            Err(mpsc::TryRecvError::Empty) => {
                self.loading = Some((task, receiver));
                return;
            }
            Err(mpsc::TryRecvError::Disconnected) => {
                Shown::Failed("Token usage worker stopped.".to_owned())
            }
        };
        if task == self.task {
            self.shown = Some(shown);
        }
    }

    fn load(&mut self, ctx: &egui::Context, app_data: &AppData) {
        self.due = false;
        let request = Request {
            task: self.task.clone(),
            tally: self.tallies.remove(&self.task).unwrap_or_default(),
            claude_home: self.claude_home.clone(),
            app_data: app_data.clone(),
        };
        match spawn(ctx.clone(), request) {
            Ok(receiver) => self.loading = Some((self.task.clone(), receiver)),
            Err(error) => self.shown = Some(Shown::Failed(format!("{error:#}"))),
        }
    }
}

fn spawn(ctx: egui::Context, request: Request) -> Result<mpsc::Receiver<Reply>> {
    let (send, receive) = mpsc::channel();
    std::thread::Builder::new()
        .name("menda-task-usage".into())
        .spawn(move || {
            if let Ok(reply) = catch_unwind(AssertUnwindSafe(|| request.run())) {
                let _ = send.send(reply);
            }
            drop(send);
            ctx.request_repaint();
        })?;
    Ok(receive)
}

impl Request {
    fn run(self) -> Reply {
        let Self {
            task,
            mut tally,
            claude_home,
            app_data,
        } = self;
        let shown = match executions(&task, &app_data).map(|executions| Sessions::of(&executions)) {
            Err(error) => Shown::Failed(format!("{error:#}")),
            Ok(sessions) if sessions.claude.is_empty() => Shown::NoClaudeSession,
            Ok(sessions) => match tally.update(claude_home.as_deref(), &sessions.claude) {
                Ok(()) => Shown::Usage(Summary {
                    usage: tally.usage().clone(),
                    missing: tally.missing_transcripts(),
                    codex: sessions.codex,
                }),
                Err(error) => Shown::Failed(format!("{error:#}")),
            },
        };
        Reply { tally, shown }
    }
}

fn executions(task: &str, app_data: &AppData) -> Result<Vec<Execution>> {
    crate::ui::runtime()?.block_on(async {
        let mut executions = Vec::new();
        let mut after = None;
        loop {
            let ResponseBody::Executions {
                executions: page,
                next,
                ..
            } = client::request(
                app_data,
                Operation::GetExecutions {
                    id: task.to_owned(),
                    after,
                },
            )
            .await?
            else {
                bail!("Expected the session history of the task.");
            };
            executions.extend(page);
            match next {
                Some(next) => after = Some(next),
                None => return Ok(executions),
            }
        }
    })
}

impl Summary {
    fn show(&self, ui: &mut Ui, id: &str) {
        egui::Grid::new(("task-usage", id))
            .num_columns(2)
            .show(ui, |ui| {
                ui.weak("Tokens used");
                ui.label(tokens(self.usage.tokens.used()));
                ui.end_row();
                ui.weak("Estimated cost");
                ui.label(cost(&self.usage));
                ui.end_row();
            })
            .response
            .on_hover_text(self.hover());
    }

    fn hover(&self) -> String {
        let tokens = self.usage.tokens;
        let mut lines = vec![
            format!("Input: {}", grouped(tokens.input)),
            format!("Cache write: {}", grouped(tokens.cache_write)),
            format!("Cache read: {}", grouped(tokens.cache_read)),
            format!("Output: {}", grouped(tokens.output)),
            "Tokens used does not count cache reads.".to_owned(),
            "Estimated at API list prices from Claude Code transcripts.".to_owned(),
            "Claude Code's internal calls, such as compaction, are not counted.".to_owned(),
        ];
        if !self.usage.unpriced.is_empty() {
            let unpriced: Vec<_> = self.usage.unpriced.iter().map(String::as_str).collect();
            lines.push(format!("No price for {}.", unpriced.join(", ")));
        }
        match self.missing {
            0 => {}
            1 => lines.push("No transcript found for 1 session.".to_owned()),
            missing => lines.push(format!("No transcript found for {missing} sessions.")),
        }
        if self.codex {
            lines.push("Codex sessions are not counted.".to_owned());
        }
        lines.join("\n")
    }
}

fn tokens(count: u64) -> String {
    if count < 1_000 {
        return count.to_string();
    }
    let count = u128::from(count);
    let mut shown = (0, "");
    for (scale, unit) in [(1_000, "K"), (1_000_000, "M"), (1_000_000_000, "B")] {
        shown = ((count * 10 + scale / 2) / scale, unit);
        if shown.0 < 10_000 {
            break;
        }
    }
    let (tenths, unit) = shown;
    format!("{}.{}{unit}", tenths / 10, tenths % 10)
}

fn cost(usage: &Usage) -> String {
    if usage.unpriced.is_empty() {
        let amount = format!("${:.2}", usage.cost);
        if usage.cost > 0.0 && amount == "$0.00" {
            "< $0.01".to_owned()
        } else {
            amount
        }
    } else if usage.priced_replies == 0 {
        "Unknown".to_owned()
    } else {
        format!("At least ${:.2}", usage.cost)
    }
}

fn grouped(count: u64) -> String {
    let digits = count.to_string();
    let mut grouped = String::with_capacity(digits.len() + digits.len() / 3);
    for (index, digit) in digits.chars().enumerate() {
        if index > 0 && (digits.len() - index).is_multiple_of(3) {
            grouped.push(',');
        }
        grouped.push(digit);
    }
    grouped
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::usage::Tokens;

    #[test]
    fn token_counts_show_exactly_below_1000_and_then_with_one_decimal_and_a_unit() {
        for (count, shown) in [
            (999, "999"),
            (1_000, "1.0K"),
            (999_949, "999.9K"),
            (999_950, "1.0M"),
            (1_234_567_890_123, "1234.6B"),
            (u64::MAX, "18446744073.7B"),
        ] {
            assert_eq!(tokens(count), shown, "{count}");
        }
    }

    fn usage(cost: f64, priced_replies: u64, unpriced: &[&str]) -> Usage {
        Usage {
            tokens: Tokens::default(),
            cost,
            priced_replies,
            unpriced: unpriced.iter().map(|model| (*model).to_owned()).collect(),
        }
    }

    #[test]
    fn costs_show_in_dollars_or_as_a_lower_bound_when_a_reply_has_no_price() {
        for (usage, shown) in [
            (usage(0.0, 0, &[]), "$0.00"),
            (usage(0.004, 1, &[]), "< $0.01"),
            (usage(1.5, 2, &["claude-future-9"]), "At least $1.50"),
            (usage(0.0, 0, &["claude-future-9"]), "Unknown"),
        ] {
            assert_eq!(cost(&usage), shown, "{usage:?}");
        }
    }
}
