//! The desktop owns each interactive session, even when its pane is hidden.

mod io;
mod keys;
mod launch;
mod pty;

use std::collections::HashMap;
use std::sync::mpsc;

use anyhow::Result;
use eframe::egui::{self, Color32, Context, Key, Modifiers, RichText, Ui, Vec2, vec2};

use self::launch::{Launch, label};
use self::pty::Terminal;
use crate::config::Provider;
use crate::paths::AppPaths;

const MUTED: Color32 = Color32::from_rgb(155, 174, 165);

struct Pending {
    provider: Provider,
    title: String,
    result: mpsc::Receiver<Result<Launch>>,
}

struct Session {
    provider: Provider,
    title: String,
    terminal: Terminal,
}

impl Session {
    fn status(&self) -> String {
        if self.terminal.ended() {
            self.terminal.exit_message()
        } else {
            format!("{} · session open", label(self.provider))
        }
    }
}

enum Slot {
    Opening(Pending),
    Open(Session),
    Failed(String),
}

#[derive(Default)]
pub(super) struct Sessions {
    slots: HashMap<String, Slot>,
    shown: Option<String>,
    focus: bool,
}

impl Sessions {
    pub(super) fn sync(
        &mut self,
        ctx: &Context,
        selected: Option<&str>,
        keep_saved: impl Fn(&str) -> bool,
    ) {
        if self.shown.as_ref().is_some_and(|key| !keep_saved(key)) {
            self.hide(ctx);
        }
        self.slots.retain(|key, _| keep_saved(key));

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
                Slot::Failed(_) => continue,
            };
            match result
                .and_then(|launch| Terminal::start(ctx, launch.program, launch.args, &launch.cwd))
            {
                Ok(terminal) => {
                    *slot = Slot::Open(Session {
                        provider: pending.provider,
                        title: std::mem::take(&mut pending.title),
                        terminal,
                    });
                    if self.shown.is_none() && selected == Some(key.as_str()) {
                        show = Some(key.clone());
                    }
                }
                Err(error) => *slot = Slot::Failed(format!("{error:#}")),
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

    pub(super) fn task_buttons(
        &mut self,
        ui: &mut Ui,
        key: &str,
        paths: &AppPaths,
        title: impl FnOnce() -> String,
    ) {
        match self.slots.get(key) {
            Some(Slot::Opening(_)) => {
                ui.spinner();
                ui.label("Opening agent…");
                return;
            }
            Some(Slot::Open(session)) => {
                let ended = session.terminal.ended();
                ui.label(RichText::new(session.status()).color(MUTED));
                if ui.button("Show terminal").clicked() {
                    self.show(ui.ctx(), key.to_owned());
                    return;
                }
                if !ended {
                    return;
                }
            }
            Some(Slot::Failed(message)) => {
                ui.colored_label(Color32::LIGHT_RED, message);
            }
            None => {}
        }
        ui.separator();
        let provider = ui
            .horizontal(|ui| {
                [Provider::Codex, Provider::Claude]
                    .into_iter()
                    .find(|&provider| ui.button(format!("Open {}", label(provider))).clicked())
            })
            .inner;
        if let Some(provider) = provider {
            self.start(ui.ctx(), key.to_owned(), title(), paths.clone(), provider);
        }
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

    fn show(&mut self, ctx: &Context, key: String) {
        self.hide(ctx);
        self.shown = Some(key);
        self.focus = true;
        ctx.request_repaint();
    }

    fn start(
        &mut self,
        ctx: &Context,
        key: String,
        title: String,
        paths: AppPaths,
        provider: Provider,
    ) {
        let lookup = key.clone();
        let (send, result) = mpsc::channel();
        let ctx = ctx.clone();
        let spawn = std::thread::Builder::new()
            .name("menda-terminal-lookup".into())
            .spawn(move || {
                let _ = send.send(Launch::prepare(lookup, paths, provider));
                ctx.request_repaint();
            });
        let slot = match spawn {
            Ok(_) => Slot::Opening(Pending {
                provider,
                title,
                result,
            }),
            Err(error) => Slot::Failed(error.to_string()),
        };
        self.slots.insert(key, slot);
    }
    #[cfg(test)]
    pub(super) fn test_text(&self, key: &str) -> Option<String> {
        match self.slots.get(key) {
            Some(Slot::Open(session)) => Some(session.terminal.test_text()),
            _ => None,
        }
    }
}
