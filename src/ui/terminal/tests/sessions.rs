use std::path::Path;

use eframe::egui::{Context, Rect};

use super::support::shell;
use crate::ui::terminal::pty::Terminal;
use crate::ui::terminal::{Sessions, Slot, SlotKey, Target, TerminalRequest, TerminalState};

impl Sessions {
    pub(in crate::ui) fn show_test_shell(
        &mut self,
        ctx: &Context,
        task: &str,
        cwd: &Path,
        script: &str,
    ) {
        let key = SlotKey {
            task: task.to_owned(),
            target: Target::File(0),
        };
        let slot = Slot {
            request: TerminalRequest::File(0),
            title: "Test shell".into(),
            state: TerminalState::Open(shell(ctx, cwd, script)),
        };
        self.slots.insert(key.clone(), slot);
        self.show(ctx, key);
    }

    fn open_terminal(&self, key: &SlotKey) -> Option<&Terminal> {
        match &self.slots.get(key)?.state {
            TerminalState::Open(terminal) => Some(terminal),
            _ => None,
        }
    }

    fn shown_terminal(&self) -> Option<&Terminal> {
        self.open_terminal(self.shown.as_ref()?)
    }

    pub(in crate::ui) fn has_agent_reader(&self, task: &str) -> bool {
        self.open_terminal(&SlotKey::agent(task))
            .is_some_and(|terminal| terminal.reader.is_some())
    }

    pub(in crate::ui) fn agent_text(&self, task: &str) -> Option<String> {
        self.open_terminal(&SlotKey::agent(task))
            .map(Terminal::test_text)
    }

    pub(in crate::ui) fn shown_text(&self) -> Option<String> {
        self.shown_terminal().map(Terminal::test_text)
    }

    pub(in crate::ui) fn shown_grid(&self) -> Option<(u16, u16)> {
        self.shown_terminal()
            .map(|terminal| (terminal.size.cols, terminal.size.rows))
    }

    pub(in crate::ui) fn shown_selection(&self) -> Option<String> {
        self.shown_terminal()?.grid.lock().selection_to_string()
    }

    pub(in crate::ui) fn shown_text_rect(&self, ctx: &Context) -> Option<Rect> {
        let id = self.shown_terminal()?.input_id?;
        ctx.read_response(id).map(|response| response.rect)
    }
}
