//! Terminal panel: a task's agent terminal and editors, show/hide/close; find a program on PATH.

mod agent;
mod agent_keys;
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
use std::time::Duration;

use anyhow::Result;
use eframe::egui::style::Spacing;
use eframe::egui::{
    self, Align, Color32, Context, Key, Label, Layout, Modifiers, Rect, RichText, Ui, Vec2, vec2,
};

use self::agent::AgentLaunch;
pub(super) use self::agent::TaskConnectionStatus;
use self::agent_keys::AgentKeys;
use self::launch::{InteractiveSession, Refused};
use self::pty::Terminal;
use self::reporting::{ReportDrain, ReportTicket};
use crate::app_data::AppData;
use crate::ui::map::{MapTask, World};
use crate::ui::panel::{self, PanelWindow};

const MUTED: Color32 = Color32::from_rgb(155, 174, 165);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Target {
    Agent,
    File(i64),
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum TerminalRequest {
    Agent(AgentLaunch),
    File(i64),
}

impl TerminalRequest {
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

    fn status_label(&self) -> String {
        match self {
            Self::Agent(launch) => format!("{} · session open", agent::name(launch.provider())),
            Self::File(_) => "Neovim · editor open".into(),
        }
    }

    fn prepare(
        self,
        task: String,
        app_data: AppData,
        reports: ReportTicket,
    ) -> Result<PreparedTerminal> {
        match self {
            Self::Agent(AgentLaunch::Resume { execution_id, .. }) => {
                InteractiveSession::resume(task, execution_id, app_data, reports)
                    .map(PreparedTerminal::tracked)
            }
            Self::Agent(AgentLaunch::Start(provider)) => {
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

    fn start(self, ctx: &Context) -> Result<Terminal> {
        let Self { command, session } = self;
        Terminal::start_tracked(ctx, command.program, command.args, &command.cwd, session)
    }
}

struct Slot {
    request: TerminalRequest,
    title: String,
    state: TerminalState,
}

enum TerminalState {
    Launching(mpsc::Receiver<Result<PreparedTerminal>>),
    Open(Terminal),
    LaunchFailed(LaunchFailure),
}

#[derive(Debug, PartialEq, Eq)]
enum LaunchFailure {
    Permanent(String),
    Retryable(String),
}

impl LaunchFailure {
    fn new(error: anyhow::Error) -> Self {
        match error.downcast::<Refused>() {
            Ok(Refused(message)) => Self::Permanent(message),
            Err(error) => Self::Retryable(format!("{error:#}")),
        }
    }

    fn message(&self) -> &str {
        match self {
            Self::Permanent(message) | Self::Retryable(message) => message,
        }
    }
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
    command_timeout: Duration,
    reports: Option<ReportDrain>,
}

impl Sessions {
    pub(super) fn new(command_timeout: Duration) -> Self {
        Self {
            slots: HashMap::new(),
            shown: None,
            focus: false,
            command_timeout,
            reports: Some(ReportDrain::new()),
        }
    }

    pub(super) fn close(&mut self) -> Result<()> {
        self.slots.clear();
        self.shown = None;
        self.reports.take().map_or(Ok(()), ReportDrain::finish)
    }

    pub(super) fn sync(
        &mut self,
        ctx: &Context,
        selected: Option<&str>,
        world: &World,
    ) -> Option<usize> {
        let shown_index = self
            .shown
            .as_ref()
            .and_then(|key| world.task_index(&key.task));
        if self.shown.is_some() && shown_index.is_none() {
            self.hide(ctx);
        }
        self.slots.retain(|key, _| {
            self.shown.as_ref() == Some(key) || world.task_index(&key.task).is_some()
        });

        let mut show = None;
        for (key, slot) in &mut self.slots {
            let result = match &mut slot.state {
                TerminalState::Open(terminal) => {
                    terminal.update();
                    if terminal.ended() && self.shown.as_ref() != Some(key) {
                        terminal.reader = None;
                    }
                    continue;
                }
                TerminalState::LaunchFailed(_) => continue,
                TerminalState::Launching(receiver) => match receiver.try_recv() {
                    Ok(result) => result,
                    Err(mpsc::TryRecvError::Empty) => continue,
                    Err(mpsc::TryRecvError::Disconnected) => {
                        Err(anyhow::anyhow!("agent launch worker exited"))
                    }
                },
            };
            slot.state = match result.and_then(|prepared| prepared.start(ctx)) {
                Ok(terminal) => {
                    if self.shown.is_none() && selected == Some(key.task.as_str()) {
                        show = Some(key.clone());
                    }
                    TerminalState::Open(terminal)
                }
                Err(error) => TerminalState::LaunchFailed(LaunchFailure::new(error)),
            };
        }
        if let Some(key) = show {
            let index = world.task_index(&key.task);
            self.show(ctx, key);
            return index;
        }
        shown_index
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
                matches!(&slot.state, TerminalState::Open(terminal) if terminal.has_keyboard_focus(ctx))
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
        match self.slots.get(&key).map(|slot| &slot.state) {
            Some(TerminalState::Open(terminal)) if !terminal.ended() => self.show(ctx, key),
            Some(TerminalState::Launching(_)) => {}
            _ => self.start(
                ctx,
                task,
                TerminalRequest::File(output),
                title,
                app_data.clone(),
            ),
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
                        ui.label(&slot.title);
                        match &slot.state {
                            TerminalState::Launching(_) => {
                                ui.label(slot.request.preparing_label());
                            }
                            TerminalState::Open(_) => {
                                if ui.button("Show Neovim").clicked() {
                                    show = Some(key.clone());
                                }
                            }
                            TerminalState::LaunchFailed(failure) => {
                                ui.colored_label(Color32::LIGHT_RED, failure.message());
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

    /// Return true when a terminal command also dismisses the task menu.
    pub(super) fn pane(&mut self, ui: &mut Ui, task: &mut MapTask) -> bool {
        let Some(Slot {
            request,
            title,
            state: TerminalState::Open(terminal),
        }) = self.shown.as_ref().and_then(|key| self.slots.get_mut(key))
        else {
            // An egui window takes the size of its content, so every path fills the panel.
            ui.allocate_space(ui.available_size());
            return false;
        };
        let hide = header_row(
            ui,
            RichText::new(title.as_str()).strong().color(Color32::WHITE),
            |ui| {
                let hide = ui.button("Hide").on_hover_text("Shift+Escape").clicked();
                if let Some(keys) = &terminal.agent_keys
                    && !terminal.ended()
                {
                    let label = if keys.normal() { "NORMAL" } else { "INSERT" };
                    ui.add(Label::new(RichText::new(label).monospace().strong()).selectable(false))
                        .on_hover_text("jk for Normal mode · i to type · wd to return to the map");
                }
                hide
            },
        );
        let status = if terminal.ended() {
            terminal.exit_message()
        } else {
            request.status_label()
        };
        let close = header_row(ui, RichText::new(status).color(MUTED), |ui| {
            ui.small_button("Close terminal").clicked()
        });
        if close || hide {
            ui.allocate_space(ui.available_size());
            let key = self.shown.clone();
            self.hide(ui.ctx());
            if close && let Some(key) = key {
                self.close_slot(key);
            }
        } else {
            ui.add_space(HEADER_GAP);
            // egui drops the focus on a press outside the focused widget, and plain
            // Escape then hides the terminal.
            let refocus = ui
                .ctx()
                .drag_stopped_id()
                .and_then(|id| ui.ctx().read_response(id))
                .is_some_and(|response| response.layer_id == ui.layer_id());
            let response = terminal.show(ui, std::mem::take(&mut self.focus) || refocus);
            if response.dismiss {
                self.hide(ui.ctx());
                return true;
            }
            if response.viewing_latest
                && let Some(reader) = &terminal.reader
                && let Some(key) = &self.shown
                && let Some(token) = task.mark_reply_read(&reader.execution_id)
            {
                reader.reports.send(crate::ipc::Operation::MarkReplyRead {
                    id: key.task.clone(),
                    token,
                });
                // The map was drawn before the terminal. Repaint it without flashing the inlay.
                ui.ctx().request_discard("viewed the agent reply");
            }
        }
        false
    }

    fn hide(&mut self, ctx: &Context) {
        if let Some(key) = self.shown.take() {
            if let Some(TerminalState::Open(terminal)) =
                self.slots.get_mut(&key).map(|slot| &mut slot.state)
            {
                terminal.release_focus(ctx);
            }
            ctx.request_repaint();
        }
        self.focus = false;
    }

    fn show(&mut self, ctx: &Context, key: SlotKey) {
        self.hide(ctx);
        if key.target == Target::Agent
            && let Some(Slot {
                state: TerminalState::Open(terminal),
                ..
            }) = self.slots.get_mut(&key)
        {
            terminal.agent_keys = Some(AgentKeys::new(self.command_timeout));
        }
        self.shown = Some(key);
        self.focus = true;
        ctx.request_repaint();
    }

    fn start(
        &mut self,
        ctx: &Context,
        task: &str,
        request: TerminalRequest,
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
        let state = match spawn {
            Ok(_) => TerminalState::Launching(result),
            Err(error) => TerminalState::LaunchFailed(LaunchFailure::Retryable(error.to_string())),
        };
        self.slots.insert(
            key,
            Slot {
                request,
                title,
                state,
            },
        );
    }
}

const HEADER_GAP: f32 = 6.0;
const HEADER_ROWS: f32 = 2.0;
const TERMINAL_MIN_SIZE: Vec2 = vec2(360.0, 200.0);

fn header_row(ui: &mut Ui, text: RichText, button: impl FnOnce(&mut Ui) -> bool) -> bool {
    let height = header_row_height(ui.spacing());
    let (_, rect) = ui.allocate_space(vec2(ui.available_width(), height));
    let mut row = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(rect)
            .layout(Layout::right_to_left(Align::Center)),
    );
    let clicked = button(&mut row);
    row.with_layout(Layout::left_to_right(Align::Center), |ui| {
        // A selectable label takes the drag, and the drag must move the panel.
        ui.add(Label::new(text).selectable(false).truncate());
    });
    clicked
}

fn header_row_height(spacing: &Spacing) -> f32 {
    spacing.interact_size.y
}

fn header_height(spacing: &Spacing) -> f32 {
    HEADER_ROWS * (header_row_height(spacing) + spacing.item_spacing.y) + HEADER_GAP
}

fn default_text_size(screen: Rect) -> Vec2 {
    vec2(
        (screen.width() * 0.58).clamp(430.0, 900.0),
        (screen.height() * 0.56).clamp(260.0, 660.0),
    )
}

pub(super) fn show_panel(ctx: &Context, contents: impl FnOnce(&mut Ui)) {
    let header = vec2(0.0, header_height(&ctx.style().spacing));
    let window = PanelWindow {
        id: panel_id(),
        title: "Terminal",
        default_size: default_text_size(ctx.screen_rect()) + header,
        min_size: TERMINAL_MIN_SIZE,
        max_width: f32::INFINITY,
    };
    panel::show(ctx, window, contents);
}

pub(super) fn panel_id() -> egui::Id {
    egui::Id::new("task-command")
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
