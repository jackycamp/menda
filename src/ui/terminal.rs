//! Terminal panel: one terminal per task slot, show/hide/close; find a program on PATH.

mod files;
mod io;
mod keys;
mod launch;
mod open_file;
mod pty;
mod reporting;
mod scroll;
mod selection;

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::mpsc;

use anyhow::Result;
use eframe::egui::{self, Align2, Color32, Context, Key, Modifiers, RichText, Ui, Vec2, vec2};

use self::launch::InteractiveSession;
use self::pty::Terminal;
use self::reporting::{ReportDrain, ReportTicket};
use crate::app_data::AppData;
use crate::core::agent::Provider;
use crate::ui::{PANEL_GAP, panel_frame};

const MUTED: Color32 = Color32::from_rgb(155, 174, 165);

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
enum Target {
    Resume(String),
    Manual(Provider),
    File(i64),
}

impl Target {
    fn open_label(&self, provider: Option<Provider>) -> &'static str {
        match self {
            Self::Resume(_) if provider == Some(Provider::Claude) => "Claude Code · session open",
            Self::Resume(_) => "Codex · session open",
            Self::Manual(Provider::Codex) => "Codex · manual session open",
            Self::Manual(Provider::Claude) => "Claude Code · manual session open",
            Self::File(_) => "Neovim · editor open",
        }
    }

    fn preparing_label(&self) -> &'static str {
        match self {
            Self::Resume(_) => "Resuming session…",
            Self::Manual(Provider::Codex) => "Opening Codex…",
            Self::Manual(Provider::Claude) => "Opening Claude Code…",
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
            Self::Resume(session) => InteractiveSession::resume(task, session, app_data, reports)
                .map(PreparedTerminal::tracked),
            Self::Manual(provider) => InteractiveSession::start(task, provider, app_data, reports)
                .map(PreparedTerminal::tracked),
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
}

struct Pending {
    title: String,
    result: mpsc::Receiver<Result<PreparedTerminal>>,
}

struct Session {
    provider: Option<Provider>,
    title: String,
    terminal: Terminal,
}

impl Session {
    fn status(&self, target: &Target) -> String {
        if self.terminal.ended() {
            self.terminal.exit_message()
        } else {
            target.open_label(self.provider).into()
        }
    }
}

enum Slot {
    Opening(Pending),
    Open(Session),
    Failed { title: String, message: String },
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct SlotKey {
    task: String,
    target: Target,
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

        let mut show = None;
        for (key, slot) in &mut self.slots {
            let (pending, result) = match slot {
                Slot::Open(session) => {
                    session.terminal.update();
                    continue;
                }
                Slot::Opening(pending) => match pending.result.try_recv() {
                    Ok(result) => (pending, result),
                    Err(mpsc::TryRecvError::Empty) => continue,
                    Err(mpsc::TryRecvError::Disconnected) => {
                        (pending, Err(anyhow::anyhow!("agent launch worker exited")))
                    }
                },
                Slot::Failed { .. } => continue,
            };
            match result.and_then(|PreparedTerminal { command, session }| {
                let provider = session.as_ref().map(|s| s.provider);
                let terminal = Terminal::start_tracked(
                    ctx,
                    command.program,
                    command.args,
                    &command.cwd,
                    session,
                )?;
                Ok((terminal, provider))
            }) {
                Ok((terminal, provider)) => {
                    *slot = Slot::Open(Session {
                        provider,
                        title: std::mem::take(&mut pending.title),
                        terminal,
                    });
                    if self.shown.is_none() && selected == Some(key.task.as_str()) {
                        show = Some(key.clone());
                    }
                }
                Err(error) => {
                    *slot = Slot::Failed {
                        title: std::mem::take(&mut pending.title),
                        message: format!("{error:#}"),
                    }
                }
            }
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

    pub(super) fn manual_buttons(
        &mut self,
        ui: &mut Ui,
        task: &str,
        app_data: &AppData,
        title: &str,
    ) {
        let choices = [
            (Provider::Codex, "Open Codex", "Codex"),
            (Provider::Claude, "Open Claude Code", "Claude Code"),
        ];
        let mut error = [None, None];
        let mut launch = None;
        ui.horizontal_wrapped(|ui| {
            for (index, (provider, button, name)) in choices.into_iter().enumerate() {
                let key = SlotKey {
                    task: task.to_owned(),
                    target: Target::Manual(provider),
                };
                let slot = self.slots.get(&key);
                let opening = matches!(slot, Some(Slot::Opening(_)));
                if let Some(Slot::Failed { message, .. }) = slot {
                    error[index] = Some(message);
                }
                let label = if opening {
                    key.target.preparing_label()
                } else {
                    button
                };
                if ui
                    .add_enabled(!opening, egui::Button::new(label))
                    .on_hover_text("Open a standalone session or show its existing terminal")
                    .clicked()
                {
                    launch = Some((key, name));
                }
            }
        });
        for (message, (_, _, name)) in error.into_iter().zip(choices) {
            if let Some(message) = message {
                ui.colored_label(Color32::LIGHT_RED, format!("{name}: {message}"));
            }
        }
        if let Some((key, name)) = launch {
            self.open(ui.ctx(), key, format!("{title} · {name}"), app_data);
        }
    }

    pub(super) fn resume_button(
        &mut self,
        ui: &mut Ui,
        task: &str,
        session: &str,
        app_data: &AppData,
        title: &str,
        label: &str,
    ) {
        let key = SlotKey {
            task: task.to_owned(),
            target: Target::Resume(session.to_owned()),
        };
        match self.slots.get(&key) {
            Some(Slot::Opening(_)) => {
                ui.spinner();
                ui.label(key.target.preparing_label());
                return;
            }
            Some(Slot::Open(session)) => {
                let ended = session.terminal.ended();
                if ui.button("Show terminal").clicked() {
                    self.show(ui.ctx(), key);
                    return;
                }
                if !ended {
                    return;
                }
            }
            Some(Slot::Failed { message, .. }) => {
                ui.colored_label(Color32::LIGHT_RED, message);
            }
            None => {}
        }
        if ui.button(label).clicked() {
            self.start(ui.ctx(), key, title.to_owned(), app_data.clone());
        }
    }

    // Each resumed terminal outlives the closed session that it resumed.
    pub(super) fn earlier_buttons(&mut self, ui: &mut Ui, task: &str) -> bool {
        let mut live: Vec<_> = self
            .slots
            .iter()
            .filter_map(|(key, slot)| {
                let Target::Resume(session) = &key.target else {
                    return None;
                };
                (key.task == task && matches!(slot, Slot::Open(open) if !open.terminal.ended()))
                    .then_some((session, key))
            })
            .collect();
        if live.is_empty() {
            return false;
        }
        live.sort_unstable_by_key(|(session, _)| *session);
        let mut show = None;
        let mut close = None;
        egui::CollapsingHeader::new("Earlier terminals")
            .id_salt(task)
            .default_open(true)
            .show(ui, |ui| {
                for (session, key) in live {
                    ui.push_id(session, |ui| {
                        let short_id: String = session.chars().take(8).collect();
                        ui.label(format!("Session {short_id}"));
                        ui.horizontal(|ui| {
                            if ui
                                .button("Show earlier terminal")
                                .on_hover_text(session)
                                .clicked()
                            {
                                show = Some(key.clone());
                            }
                            if ui
                                .button("Close earlier terminal")
                                .on_hover_text(session)
                                .clicked()
                            {
                                close = Some(key.clone());
                            }
                        });
                    });
                }
            });
        if let Some(key) = show {
            self.show(ui.ctx(), key);
        } else if let Some(key) = close {
            self.slots.remove(&key);
        }
        true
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
        self.open(ctx, key, title, app_data);
    }

    fn open(&mut self, ctx: &Context, key: SlotKey, title: String, app_data: &AppData) {
        match self.slots.get(&key) {
            Some(Slot::Open(session)) if !session.terminal.ended() => self.show(ctx, key),
            Some(Slot::Opening(_)) => {}
            _ => self.start(ctx, key, title, app_data.clone()),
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
                                ui.label(key.target.preparing_label());
                            }
                            Slot::Open(session) => {
                                ui.label(&session.title);
                                if ui.button("Show Neovim").clicked() {
                                    show = Some(key.clone());
                                }
                            }
                            Slot::Failed { title, message } => {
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
                ui.label(RichText::new(session.status(&key.target)).color(MUTED));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.small_button("Close terminal").clicked()
                })
                .inner
            })
            .inner;
        if close {
            let key = key.clone();
            self.hide(ui.ctx());
            self.slots.remove(&key);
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

    fn start(&mut self, ctx: &Context, key: SlotKey, title: String, app_data: AppData) {
        let Some(reports) = self.reports.as_ref().map(ReportDrain::ticket) else {
            return;
        };
        let lookup = key.clone();
        let (send, result) = mpsc::channel();
        let ctx = ctx.clone();
        let spawn = std::thread::Builder::new()
            .name("menda-terminal-lookup".into())
            .spawn(move || {
                let _ = send.send(lookup.target.prepare(lookup.task, app_data, reports));
                ctx.request_repaint();
            });
        let slot = match spawn {
            Ok(_) => Slot::Opening(Pending { title, result }),
            Err(error) => Slot::Failed {
                title,
                message: error.to_string(),
            },
        };
        self.slots.insert(key, slot);
    }

    #[cfg(test)]
    pub(super) fn manual_text(&self, task: &str, provider: Provider) -> Option<String> {
        self.terminal_text(task, Target::Manual(provider))
    }

    #[cfg(test)]
    pub(super) fn test_text(&self, task: &str, session: &str) -> Option<String> {
        self.terminal_text(task, Target::Resume(session.to_owned()))
    }

    #[cfg(test)]
    fn terminal_text(&self, task: &str, target: Target) -> Option<String> {
        let key = SlotKey {
            task: task.to_owned(),
            target,
        };
        match self.slots.get(&key) {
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
