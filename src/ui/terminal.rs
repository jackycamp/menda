//! Terminal panel: a task's agent terminal and editors, show/hide/close; find a program on PATH.

mod agent;
mod input;
mod launch;
mod open_file;
mod pty;
mod reporting;
#[cfg(test)]
mod tests;
mod view;

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::mpsc;

use anyhow::Result;
use eframe::egui::{self, Align2, Color32, Context, Key, Modifiers, RichText, Ui, Vec2, vec2};

use self::agent::{AgentAction, Launch, Notice};
use self::launch::InteractiveSession;
use self::pty::Terminal;
use self::reporting::{ReportDrain, ReportTicket};
use crate::app_data::AppData;
use crate::core::agent::Provider;
use crate::core::exec::SessionStatus;
use crate::ui::{PANEL_GAP, panel_frame};

const MUTED: Color32 = Color32::from_rgb(155, 174, 165);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Target {
    Agent,
    File(i64),
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Request {
    Agent(Launch),
    File(i64),
}

impl Request {
    fn target(&self) -> Target {
        match self {
            Self::Agent(_) => Target::Agent,
            Self::File(output) => Target::File(*output),
        }
    }

    fn preparing_label(&self) -> &'static str {
        match self {
            Self::Agent(launch) => launch.preparing_label(),
            Self::File(_) => "Opening Neovim…",
        }
    }

    fn prepare(
        self,
        task: String,
        app_data: AppData,
        reports: ReportTicket,
    ) -> Result<PreparedTerminal> {
        match self {
            Self::Agent(Launch::Resume(execution_id)) => {
                InteractiveSession::resume(task, execution_id, app_data, reports)
                    .map(PreparedTerminal::tracked)
            }
            Self::Agent(Launch::Start(provider)) => {
                InteractiveSession::start(task, provider, app_data, reports)
                    .map(PreparedTerminal::tracked)
            }
            Self::File(output) => {
                open_file::prepare(task, output, &app_data).map(|command| PreparedTerminal {
                    command,
                    session: None,
                })
            }
        }
    }
}

struct PreparedTerminal {
    command: ProcessCommand,
    session: Option<InteractiveSession>,
}

impl PreparedTerminal {
    fn tracked((command, session): (ProcessCommand, InteractiveSession)) -> Self {
        Self {
            command,
            session: Some(session),
        }
    }

    fn start(self, ctx: &Context) -> Result<(Terminal, Option<Provider>)> {
        let Self { command, session } = self;
        let provider = session.as_ref().map(|session| session.provider);
        let terminal =
            Terminal::start_tracked(ctx, command.program, command.args, &command.cwd, session)?;
        Ok((terminal, provider))
    }
}

struct Pending {
    request: Request,
    title: String,
    result: mpsc::Receiver<Result<PreparedTerminal>>,
}

struct Session {
    request: Request,
    provider: Option<Provider>,
    title: String,
    terminal: Terminal,
}

impl Session {
    fn status(&self) -> String {
        if self.terminal.ended() {
            self.terminal.exit_message()
        } else if let Some(provider) = self.provider {
            format!("{} · session open", agent::name(provider))
        } else {
            "Neovim · editor open".into()
        }
    }
}

enum Slot {
    Opening(Pending),
    Open(Session),
    Failed {
        request: Request,
        title: String,
        message: String,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct SlotKey {
    task: String,
    target: Target,
}

impl SlotKey {
    fn agent(task: &str) -> Self {
        Self {
            task: task.to_owned(),
            target: Target::Agent,
        }
    }
}

pub(super) struct Sessions {
    slots: HashMap<SlotKey, Slot>,
    shown: Option<SlotKey>,
    focus: bool,
    reports: Option<ReportDrain>,
}

impl Default for Sessions {
    fn default() -> Self {
        Self {
            slots: HashMap::new(),
            shown: None,
            focus: false,
            reports: Some(ReportDrain::new()),
        }
    }
}

impl Sessions {
    pub(super) fn close(&mut self) -> Result<()> {
        self.slots.clear();
        self.shown = None;
        self.reports.take().map_or(Ok(()), ReportDrain::finish)
    }

    pub(super) fn sync(
        &mut self,
        ctx: &Context,
        selected: Option<&str>,
        keep_saved: impl Fn(&str) -> bool,
    ) {
        if self
            .shown
            .as_ref()
            .is_some_and(|key| !keep_saved(&key.task))
        {
            self.hide(ctx);
        }
        self.slots.retain(|key, _| keep_saved(&key.task));

        let mut ready = Vec::new();
        for (key, slot) in &mut self.slots {
            match slot {
                Slot::Open(session) => session.terminal.update(),
                Slot::Opening(pending) => match pending.result.try_recv() {
                    Ok(result) => ready.push((key.clone(), result)),
                    Err(mpsc::TryRecvError::Empty) => {}
                    Err(mpsc::TryRecvError::Disconnected) => ready.push((
                        key.clone(),
                        Err(anyhow::anyhow!("agent launch worker exited")),
                    )),
                },
                Slot::Failed { .. } => {}
            }
        }
        let mut show = None;
        for (key, result) in ready {
            let Some(Slot::Opening(Pending { request, title, .. })) = self.slots.remove(&key)
            else {
                continue;
            };
            let slot = match result.and_then(|prepared| prepared.start(ctx)) {
                Ok((terminal, provider)) => {
                    if self.shown.is_none() && selected == Some(key.task.as_str()) {
                        show = Some(key.clone());
                    }
                    Slot::Open(Session {
                        request,
                        provider,
                        title,
                        terminal,
                    })
                }
                Err(error) => Slot::Failed {
                    request,
                    title,
                    message: format!("{error:#}"),
                },
            };
            self.slots.insert(key, slot);
        }
        if let Some(key) = show {
            self.show(ctx, key);
        }
    }

    pub(super) fn shown(&self) -> bool {
        self.shown.is_some()
    }

    pub(super) fn escape(&mut self, ctx: &Context) -> bool {
        let terminal_focused = self
            .shown
            .as_ref()
            .and_then(|key| self.slots.get(key))
            .is_some_and(|slot| {
                matches!(slot, Slot::Open(session) if session.terminal.has_keyboard_focus(ctx))
            });
        let dismiss = ctx.input_mut(|input| {
            (self.shown() && input.consume_key(Modifiers::SHIFT, Key::Escape))
                || (!terminal_focused && input.consume_key(Modifiers::NONE, Key::Escape))
        });
        if dismiss {
            self.hide(ctx);
        }
        dismiss
    }

    pub(super) fn agent_controls(
        &mut self,
        ui: &mut Ui,
        task: (&str, &str),
        session: Option<&SessionStatus>,
        app_data: &AppData,
    ) {
        let action = self.agent_action(task.0, session);
        let mut choice = None;
        let clicked = match action.label() {
            None => {
                match &action {
                    AgentAction::Open(Some(Notice::Unresumable { reason })) => {
                        let warning =
                            ui.colored_label(ui.visuals().warn_fg_color, agent::UNRESUMABLE);
                        if let Some(reason) = reason {
                            warning.on_hover_text(reason);
                        }
                    }
                    AgentAction::Open(Some(Notice::Failed(message))) => {
                        ui.colored_label(Color32::LIGHT_RED, message);
                    }
                    _ => {}
                }
                ui.horizontal_wrapped(|ui| {
                    for provider in agent::PROVIDERS {
                        let hover = format!("Start a new {} session.", agent::name(provider));
                        if ui
                            .button(agent::open_label(provider))
                            .on_hover_text(hover)
                            .clicked()
                        {
                            choice = Some(provider);
                        }
                    }
                });
                false
            }
            Some(label) if matches!(action, AgentAction::Opening(_)) => {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label(label);
                });
                false
            }
            Some(label) => {
                let hover = action.hover().unwrap_or_default();
                ui.add_enabled(action.enabled(), egui::Button::new(label))
                    .on_hover_text(&hover)
                    .on_disabled_hover_text(hover)
                    .clicked()
            }
        };
        if clicked || choice.is_some() {
            self.perform(ui.ctx(), task, &action, choice, app_data);
        }
    }

    pub(super) fn open_file(
        &mut self,
        ctx: &Context,
        task: &str,
        output: i64,
        app_data: &AppData,
        title: String,
    ) {
        let key = SlotKey {
            task: task.to_owned(),
            target: Target::File(output),
        };
        match self.slots.get(&key) {
            Some(Slot::Open(session)) if !session.terminal.ended() => self.show(ctx, key),
            Some(Slot::Opening(_)) => {}
            _ => self.start(ctx, task, Request::File(output), title, app_data.clone()),
        }
    }

    pub(super) fn editor_buttons(&mut self, ui: &mut Ui, task: &str) -> bool {
        let mut editors: Vec<_> = self
            .slots
            .iter()
            .filter_map(|(key, slot)| {
                let Target::File(id) = key.target else {
                    return None;
                };
                (key.task == task).then_some((id, key, slot))
            })
            .collect();
        if editors.is_empty() {
            return false;
        }
        editors.sort_unstable_by_key(|(id, _, _)| *id);
        let mut show = None;
        let mut close = None;
        egui::CollapsingHeader::new("Neovim editors")
            .id_salt(task)
            .default_open(true)
            .show(ui, |ui| {
                for (id, key, slot) in editors {
                    ui.push_id(id, |ui| {
                        match slot {
                            Slot::Opening(pending) => {
                                ui.label(&pending.title);
                                ui.label(pending.request.preparing_label());
                            }
                            Slot::Open(session) => {
                                ui.label(&session.title);
                                if ui.button("Show Neovim").clicked() {
                                    show = Some(key.clone());
                                }
                            }
                            Slot::Failed { title, message, .. } => {
                                ui.label(title);
                                ui.colored_label(Color32::LIGHT_RED, message);
                            }
                        }
                        if ui.small_button("Close Neovim").clicked() {
                            close = Some(key.clone());
                        }
                    });
                }
            });
        if let Some(key) = close {
            self.slots.remove(&key);
        }
        if let Some(key) = show {
            self.show(ui.ctx(), key);
        }
        true
    }

    pub(super) fn panel_size(&self, ctx: &Context) -> Vec2 {
        let screen = ctx.screen_rect();
        vec2(
            (screen.width() * 0.58).clamp(430.0, 900.0),
            (screen.height() * 0.56).clamp(260.0, 660.0),
        )
    }

    pub(super) fn pane(&mut self, ui: &mut Ui, size: Vec2) {
        let Some(key) = &self.shown else { return };
        let Some(Slot::Open(session)) = self.slots.get_mut(key) else {
            return;
        };
        ui.set_width(size.x);
        let hide = ui
            .horizontal(|ui| {
                ui.label(RichText::new(&session.title).strong().color(Color32::WHITE));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.button("Hide").on_hover_text("Shift+Escape").clicked()
                })
                .inner
            })
            .inner;
        let close = ui
            .horizontal(|ui| {
                ui.label(RichText::new(session.status()).color(MUTED));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.small_button("Close terminal").clicked()
                })
                .inner
            })
            .inner;
        if close {
            let key = key.clone();
            self.hide(ui.ctx());
            self.close_slot(key);
        } else if hide {
            self.hide(ui.ctx());
        } else {
            ui.add_space(6.0);
            ui.allocate_ui_with_layout(size, egui::Layout::top_down(egui::Align::Min), |ui| {
                ui.set_min_size(size);
                session.terminal.show(ui, std::mem::take(&mut self.focus));
            });
        }
    }

    fn hide(&mut self, ctx: &Context) {
        if let Some(key) = self.shown.take() {
            if let Some(Slot::Open(session)) = self.slots.get(&key) {
                session.terminal.release_focus(ctx);
            }
            ctx.request_repaint();
        }
        self.focus = false;
    }

    fn show(&mut self, ctx: &Context, key: SlotKey) {
        self.hide(ctx);
        self.shown = Some(key);
        self.focus = true;
        ctx.request_repaint();
    }

    fn start(
        &mut self,
        ctx: &Context,
        task: &str,
        request: Request,
        title: String,
        app_data: AppData,
    ) {
        let Some(reports) = self.reports.as_ref().map(ReportDrain::ticket) else {
            return;
        };
        let key = SlotKey {
            task: task.to_owned(),
            target: request.target(),
        };
        let (job, task) = (request.clone(), task.to_owned());
        let (send, result) = mpsc::channel();
        let ctx = ctx.clone();
        let spawn = std::thread::Builder::new()
            .name("menda-terminal-lookup".into())
            .spawn(move || {
                let _ = send.send(job.prepare(task, app_data, reports));
                ctx.request_repaint();
            });
        let slot = match spawn {
            Ok(_) => Slot::Opening(Pending {
                request,
                title,
                result,
            }),
            Err(error) => Slot::Failed {
                request,
                title,
                message: error.to_string(),
            },
        };
        self.slots.insert(key, slot);
    }

    #[cfg(test)]
    pub(super) fn agent_text(&self, task: &str) -> Option<String> {
        match self.slots.get(&SlotKey::agent(task)) {
            Some(Slot::Open(session)) => Some(session.terminal.test_text()),
            _ => None,
        }
    }
}

pub(super) fn show_panel(ctx: &Context, contents: impl FnOnce(&mut Ui)) {
    egui::Area::new(egui::Id::new("task-command"))
        .anchor(Align2::RIGHT_BOTTOM, [-PANEL_GAP, -PANEL_GAP])
        .order(egui::Order::Foreground)
        .movable(false)
        .show(ctx, |ui| {
            panel_frame().show(ui, contents);
        });
}

#[derive(Debug)]
struct ProcessCommand {
    program: String,
    args: Vec<String>,
    cwd: PathBuf,
}

// Relative PATH entries are skipped, so the current folder cannot supply the program.
fn find_executable(path: &Path) -> Option<PathBuf> {
    use std::os::unix::fs::PermissionsExt;

    let is_executable = |path: &Path| {
        path.metadata()
            .is_ok_and(|metadata| metadata.is_file() && metadata.permissions().mode() & 0o111 != 0)
    };
    if path.is_absolute() {
        is_executable(path).then(|| path.to_owned())
    } else {
        std::env::var_os("PATH").and_then(|dirs| {
            std::env::split_paths(&dirs)
                .filter(|directory| directory.is_absolute())
                .map(|directory| directory.join(path))
                .find(|candidate| is_executable(candidate))
        })
    }
}
