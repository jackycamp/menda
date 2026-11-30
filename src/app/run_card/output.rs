//! Display selected native events while the daemon retains the complete raw logs.

use std::sync::mpsc;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use std::time::Duration;

use eframe::egui::{self, Ui};
use serde_json::Value;

use crate::core::execution::LogStream;
use crate::ipc::{Operation, ResponseBody, client};
use crate::paths::AppPaths;

const PAGE: u32 = 16 * 1024;
const MAX_TRANSCRIPT: usize = 48 * 1024;
const MAX_LINE: usize = 256 * 1024;
const POLL: Duration = Duration::from_millis(240);

pub(super) struct Output {
    pub run_id: String,
    transcript: String,
    receiver: mpsc::Receiver<String>,
    active: Arc<AtomicBool>,
    live: Arc<AtomicBool>,
    worker_error: Option<String>,
}

impl Output {
    pub fn start(run_id: String, paths: AppPaths, ctx: egui::Context) -> Self {
        let (send, receiver) = mpsc::sync_channel(16);
        let active = Arc::new(AtomicBool::new(true));
        let worker_active = Arc::clone(&active);
        let id = run_id.clone();
        let live = Arc::new(AtomicBool::new(true));
        let worker_live = Arc::clone(&live);
        let worker_error = std::thread::Builder::new()
            .name("menda-run-output".into())
            .spawn(move || {
                let Ok(runtime) = super::super::runtime() else {
                    return;
                };
                let mut reader = Reader::default();
                while worker_live.load(Ordering::Relaxed) {
                    let active = worker_active.load(Ordering::Relaxed);
                    let (text, more) = runtime.block_on(reader.read(&paths, &id));
                    if !text.is_empty() {
                        if send.send(text).is_err() {
                            return;
                        }
                        ctx.request_repaint();
                    }
                    if !active && !more {
                        return;
                    }
                    if !more {
                        std::thread::sleep(POLL);
                    }
                }
            })
            .err()
            .map(|error| error.to_string());
        Self {
            run_id,
            transcript: String::new(),
            receiver,
            active,
            live,
            worker_error,
        }
    }

    pub fn show(&mut self, ui: &mut Ui, active: bool, connected: bool) {
        self.active.store(active || !connected, Ordering::Relaxed);
        for chunk in self.receiver.try_iter().take(16) {
            self.transcript.push_str(&chunk);
        }
        if self.transcript.len() > MAX_TRANSCRIPT {
            let index = tail_start(&self.transcript, MAX_TRANSCRIPT);
            self.transcript.drain(..index);
        }
        if let Some(error) = &self.worker_error {
            ui.label(format!("Could not read run output. {error}"));
        } else if self.transcript.is_empty() {
            ui.label(if active {
                "Waiting for output…"
            } else {
                "No output recorded."
            });
        } else {
            egui::ScrollArea::vertical()
                .id_salt(&self.run_id)
                .max_height(190.0)
                .stick_to_bottom(true)
                .show(ui, |ui| {
                    ui.label(egui::RichText::new(&self.transcript).monospace());
                });
        }
    }
}

impl Drop for Output {
    fn drop(&mut self) {
        self.live.store(false, Ordering::Relaxed);
    }
}

#[derive(Default)]
struct Reader {
    stdout: u64,
    stderr: u64,
    incomplete: String,
    skip_line: bool,
}

impl Reader {
    async fn read(&mut self, paths: &AppPaths, run: &str) -> (String, bool) {
        let mut transcript = String::new();
        let mut more = false;
        for stream in [LogStream::Stdout, LogStream::Stderr] {
            let offset = match stream {
                LogStream::Stdout => self.stdout,
                LogStream::Stderr => self.stderr,
            };
            let Ok(ResponseBody::Log {
                next_offset, text, ..
            }) = client::request_existing(
                paths,
                Operation::ReadLog {
                    execution_id: run.to_owned(),
                    stream,
                    offset,
                    limit: PAGE,
                },
            )
            .await
            else {
                continue;
            };
            more |= next_offset > offset;
            match stream {
                LogStream::Stdout => {
                    self.stdout = next_offset;
                    self.events(&text, &mut transcript);
                }
                LogStream::Stderr => {
                    self.stderr = next_offset;
                    transcript.push_str(&text);
                }
            }
        }
        (transcript, more)
    }

    fn events(&mut self, text: &str, output: &mut String) {
        for part in text.split_inclusive('\n') {
            if self.incomplete.len() + part.len() > MAX_LINE {
                self.incomplete.clear();
                self.skip_line = true;
            }
            if !self.skip_line {
                self.incomplete.push_str(part);
            }
            if part.ends_with('\n') {
                if !self.skip_line
                    && let Ok(event) = serde_json::from_str::<Value>(&self.incomplete)
                    && let Some(text) = event_text(&event)
                {
                    output.push_str(&text);
                    output.push('\n');
                }
                self.incomplete.clear();
                self.skip_line = false;
            }
        }
    }
}

fn event_text(event: &Value) -> Option<String> {
    let item = &event["item"];
    match (
        event["type"].as_str()?,
        item["type"].as_str().unwrap_or_default(),
    ) {
        ("item.completed", "agent_message" | "reasoning") => {
            item["text"].as_str().map(str::to_owned)
        }
        ("item.started", "command_execution") => Some(format!("$ {}", item["command"].as_str()?)),
        ("item.completed", "command_execution") => {
            let output = item["aggregated_output"]
                .as_str()
                .filter(|text| !text.is_empty())?;
            let start = tail_start(output, MAX_TRANSCRIPT / 4);
            Some(output[start..].to_owned())
        }
        ("error", _) => event["message"].as_str().map(str::to_owned),
        ("turn.failed", _) => event["error"]["message"].as_str().map(str::to_owned),
        _ => None,
    }
}

fn tail_start(text: &str, limit: usize) -> usize {
    let mut index = text.len().saturating_sub(limit);
    while !text.is_char_boundary(index) {
        index += 1;
    }
    index
}
