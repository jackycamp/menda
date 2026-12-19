//! Token use and estimated cost on the Overview tab.

use std::path::PathBuf;
use std::sync::mpsc;
use std::time::Duration;

use anyhow::{Result, bail};
use eframe::egui::{self, Ui};

use crate::app_data::AppData;
use crate::core::exec::Execution;
use crate::core::usage::claude::Tally;
use crate::core::usage::{Sessions, Usage};
use crate::ipc::{Operation, ResponseBody, client};

use super::State;

const REFRESH_SECONDS: f64 = 5.0;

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
    revision: i64,
    sessions: Option<Sessions>,
    tally: Tally,
    claude_home: Option<PathBuf>,
    app_data: AppData,
}

struct Reply {
    revision: i64,
    sessions: Option<Sessions>,
    tally: Tally,
    shown: Shown,
}

#[derive(Default)]
pub(super) struct Section {
    claude_home: Option<PathBuf>,
    task: String,
    tally: Option<Tally>,
    sessions: Option<(i64, Sessions)>,
    loading: Option<(String, mpsc::Receiver<Reply>)>,
    shown: Option<Shown>,
    requested: Option<i64>,
    stale: bool,
    started: f64,
    last_pass: Option<u64>,
}

impl Section {
    pub(super) fn new(claude_home: Option<PathBuf>) -> Self {
        Self {
            claude_home,
            ..Self::default()
        }
    }

    pub(super) fn show(&mut self, ui: &mut Ui, id: &str, state: &State, app_data: &AppData) {
        self.receive();
        let pass = ui.ctx().cumulative_pass_nr();
        if self.last_pass.is_none_or(|last| last + 1 < pass) {
            self.stale = true;
        }
        self.last_pass = Some(pass);
        if self.task != id {
            self.select(id);
        }
        let now = ui.input(|input| input.time);
        let active = state.sessions.iter().any(|session| session.active);
        let due = active && now - self.started >= REFRESH_SECONDS;
        if self.loading.is_none() && (self.stale || self.requested != Some(state.revision) || due) {
            self.load(ui.ctx(), state.revision, now, app_data);
        }
        if active {
            let wait = (self.started + REFRESH_SECONDS - now).max(0.0);
            ui.ctx()
                .request_repaint_after(Duration::from_secs_f64(wait));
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

    fn select(&mut self, id: &str) {
        *self = Self {
            claude_home: self.claude_home.take(),
            task: id.to_owned(),
            loading: self.loading.take(),
            stale: true,
            last_pass: self.last_pass,
            ..Self::default()
        };
    }

    fn receive(&mut self) {
        let Some((task, receiver)) = &self.loading else {
            return;
        };
        let reply = match receiver.try_recv() {
            Ok(reply) => Ok(reply),
            Err(mpsc::TryRecvError::Empty) => return,
            Err(mpsc::TryRecvError::Disconnected) => Err("Token usage worker stopped."),
        };
        let current = *task == self.task;
        self.loading = None;
        if !current {
            return;
        }
        match reply {
            Ok(reply) => {
                self.tally = Some(reply.tally);
                self.sessions = reply.sessions.map(|sessions| (reply.revision, sessions));
                self.shown = Some(reply.shown);
            }
            Err(error) => self.shown = Some(Shown::Failed(error.to_owned())),
        }
    }

    fn load(&mut self, ctx: &egui::Context, revision: i64, now: f64, app_data: &AppData) {
        self.requested = Some(revision);
        self.started = now;
        self.stale = false;
        let request = Request {
            task: self.task.clone(),
            revision,
            sessions: self
                .sessions
                .take()
                .filter(|(saved, _)| *saved == revision)
                .map(|(_, sessions)| sessions),
            tally: self.tally.take().unwrap_or_default(),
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
            let _ = send.send(request.run());
            ctx.request_repaint();
        })?;
    Ok(receive)
}

impl Request {
    fn run(self) -> Reply {
        let Self {
            task,
            revision,
            sessions,
            mut tally,
            claude_home,
            app_data,
        } = self;
        let sessions = match sessions {
            Some(sessions) => Ok(sessions),
            None => executions(&task, &app_data).map(|executions| Sessions::of(&executions)),
        };
        let shown = match &sessions {
            Err(error) => Shown::Failed(format!("{error:#}")),
            Ok(sessions) if sessions.claude.is_empty() => Shown::NoClaudeSession,
            Ok(sessions) => match tally.update(claude_home.as_deref(), &sessions.claude) {
                Ok(()) => Shown::Usage(Summary {
                    usage: tally.usage().clone(),
                    missing: tally.missing_transcripts(),
                    codex: sessions.codex,
                }),
                Err(error) => Shown::Failed(error.to_string()),
            },
        };
        Reply {
            revision,
            sessions: sessions.ok(),
            tally,
            shown,
        }
    }
}

fn executions(task: &str, app_data: &AppData) -> Result<Vec<Execution>> {
    super::super::runtime()?.block_on(async {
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
        if !self.usage.unpriced_models.is_empty() {
            let models: Vec<_> = self
                .usage
                .unpriced_models
                .iter()
                .map(String::as_str)
                .collect();
            lines.push(format!("No price for {}.", models.join(", ")));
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
    if usage.unpriced_models.is_empty() {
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
    use std::collections::BTreeSet;

    use super::*;
    use crate::core::usage::Tokens;

    #[test]
    fn token_counts_show_exactly_below_1000_and_then_with_one_decimal_and_a_unit() {
        for (count, shown) in [
            (0, "0"),
            (999, "999"),
            (1_000, "1.0K"),
            (1_049, "1.0K"),
            (1_050, "1.1K"),
            (123_440, "123.4K"),
            (999_949, "999.9K"),
            (999_950, "1.0M"),
            (3_249_999, "3.2M"),
            (999_950_000, "1.0B"),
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
            unpriced_models: unpriced.iter().map(|model| (*model).to_owned()).collect(),
        }
    }

    #[test]
    fn costs_show_in_dollars_or_as_a_lower_bound_when_a_reply_has_no_price() {
        for (usage, shown) in [
            (usage(0.0, 0, &[]), "$0.00"),
            (usage(0.004, 1, &[]), "< $0.01"),
            (usage(0.006, 1, &[]), "$0.01"),
            (usage(36.786, 9, &[]), "$36.79"),
            (usage(1.5, 2, &["claude-future-9"]), "At least $1.50"),
            (usage(0.0, 0, &["claude-future-9"]), "Unknown"),
        ] {
            assert_eq!(cost(&usage), shown, "{usage:?}");
        }
    }

    #[test]
    fn large_counts_group_their_digits_by_three() {
        for (count, shown) in [
            (0, "0"),
            (999, "999"),
            (1_062, "1,062"),
            (64_051_395, "64,051,395"),
            (100_000, "100,000"),
        ] {
            assert_eq!(grouped(count), shown, "{count}");
        }
    }

    #[test]
    fn the_hover_lists_each_count_and_the_limits_of_the_estimate() {
        let mut summary = Summary {
            usage: Usage {
                tokens: Tokens {
                    input: 1_062,
                    cache_write: 2_708_570,
                    cache_read: 64_051_395,
                    output: 474_643,
                },
                cost: 36.79,
                priced_replies: 10,
                unpriced_models: BTreeSet::new(),
            },
            missing: 0,
            codex: false,
        };
        let basic = [
            "Input: 1,062",
            "Cache write: 2,708,570",
            "Cache read: 64,051,395",
            "Output: 474,643",
            "Tokens used does not count cache reads.",
            "Estimated at API list prices from Claude Code transcripts.",
            "Claude Code's internal calls, such as compaction, are not counted.",
        ];
        assert_eq!(summary.hover(), basic.join("\n"));

        summary.usage.unpriced_models =
            BTreeSet::from(["claude-future-9".to_owned(), "claude-next".to_owned()]);
        summary.missing = 2;
        summary.codex = true;
        let full = [
            &basic[..],
            &[
                "No price for claude-future-9, claude-next.",
                "No transcript found for 2 sessions.",
                "Codex sessions are not counted.",
            ],
        ]
        .concat();
        assert_eq!(summary.hover(), full.join("\n"));
        summary.missing = 1;
        assert!(
            summary
                .hover()
                .contains("\nNo transcript found for 1 session.\n")
        );
        assert!(!summary.hover().contains('·'));
    }
}
