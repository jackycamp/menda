//! Decode bounded native events as they arrive. Raw bytes stay in the execution log.

use serde_json::Value;

use crate::core::task_report::{self, Report};

const MAX_EVENT: usize = 256 * 1024;

/// Structured observations of the lead session and its command results.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Event {
    SessionStarted(String),
    Attention(crate::core::execution::Attention),
    TaskReport(Report),
}

#[derive(Debug, Default)]
pub(crate) struct Events {
    line: Vec<u8>,
    discard: bool,
    session: Option<String>,
    turn_active: bool,
    completed: bool,
    failed: bool,
}

impl Events {
    /// Inspect complete provider events from the stdout of one supervised run.
    pub(crate) fn push(
        &mut self,
        bytes: &[u8],
        execution_id: &str,
        mut observe: impl FnMut(Event) -> Result<(), String>,
    ) -> Result<(), String> {
        for part in bytes.split_inclusive(|&byte| byte == b'\n') {
            if self.line.len() + part.len() > MAX_EVENT {
                self.discard = true;
                self.line.clear();
            }
            if !self.discard {
                self.line.extend_from_slice(part);
            }
            if part.ends_with(b"\n") {
                if !self.discard
                    && let Ok(event) = serde_json::from_slice::<Value>(&self.line)
                {
                    match event["type"].as_str() {
                        Some("thread.started") => {
                            let id = event["thread_id"]
                                .as_str()
                                .filter(|id| uuid::Uuid::parse_str(id).is_ok())
                                .ok_or("Codex reported an invalid session ID")?;
                            match self.session.as_deref() {
                                None => {
                                    observe(Event::SessionStarted(id.to_owned()))?;
                                    self.session = Some(id.to_owned());
                                }
                                Some(saved) if saved != id => {
                                    return Err("Codex reported multiple lead session IDs".into());
                                }
                                Some(_) => {}
                            }
                        }
                        Some("turn.started") => {
                            observe(Event::Attention(crate::core::execution::Attention::Working))?;
                            self.turn_active =
                                self.session.is_some() && !self.completed && !self.failed;
                        }
                        Some("turn.completed") => {
                            observe(Event::Attention(
                                crate::core::execution::Attention::Finished,
                            ))?;
                            self.completed = true;
                            self.turn_active = false;
                        }
                        Some("turn.failed") => {
                            observe(Event::Attention(crate::core::execution::Attention::Failed))?;
                            self.failed = true;
                            self.turn_active = false;
                        }
                        Some("item.completed") if self.turn_active => {
                            let item = &event["item"];
                            if item["type"] == "command_execution"
                                && item["exit_code"].as_i64() == Some(0)
                                && (item["status"].is_null() || item["status"] == "completed")
                                && let Some(output) = item["aggregated_output"].as_str()
                            {
                                for report in output
                                    .lines()
                                    .filter_map(|line| task_report::read_record(line, execution_id))
                                {
                                    observe(Event::TaskReport(report))?;
                                }
                            }
                        }
                        _ => {}
                    }
                }
                self.line.clear();
                self.discard = false;
            }
        }
        Ok(())
    }

    pub(crate) fn finish(&self) -> Result<(), String> {
        if self.session.is_none() {
            return Err("Codex did not report a session ID".into());
        }
        if self.failed || !self.completed {
            return Err("Codex did not complete the turn".into());
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::{Event, Events};

    const RUN: &str = "01900000-0000-7000-8000-000000000002";

    #[test]
    fn captures_only_complete_provider_events_and_requires_a_complete_turn() {
        let id = "01900000-0000-7000-8000-000000000001";
        let mut events = Events::default();
        let mut observed = Vec::new();
        let mut observe = |event| {
            observed.push(event);
            Ok(())
        };
        events.push(b"{\"type\":\"item.completed\",\"item\":{\"type\":\"agent_message\",\"text\":\"thread.started\"}}\n", RUN, &mut observe).unwrap();
        let event = format!("{{\"type\":\"thread.started\",\"thread_id\":\"{id}\"}}\n");
        events
            .push(&event.as_bytes()[..20], RUN, &mut observe)
            .unwrap();
        assert!(events.finish().is_err());
        events
            .push(&event.as_bytes()[20..], RUN, &mut observe)
            .unwrap();
        events.push(event.as_bytes(), RUN, &mut observe).unwrap();
        assert_eq!(observed, [Event::SessionStarted(id.into())]);
        events
            .push(b"{\"type\":\"turn.completed\"}\n", RUN, |event| {
                assert_eq!(
                    event,
                    Event::Attention(crate::core::execution::Attention::Finished)
                );
                Ok(())
            })
            .unwrap();
        assert!(events.finish().is_ok());
    }
}
