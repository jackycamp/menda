//! Decode bounded native events as they arrive. Raw bytes stay in the execution log.

use serde_json::Value;

const MAX_EVENT: usize = 256 * 1024;

#[derive(Default)]
pub(crate) struct Events {
    line: Vec<u8>,
    discard: bool,
    session: Option<String>,
    completed: bool,
    failed: bool,
}

impl Events {
    /// Inspect complete JSON lines and publish the first provider session identity.
    pub(crate) fn push(
        &mut self,
        bytes: &[u8],
        mut session_started: impl FnMut(String) -> Result<(), String>,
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
                                    session_started(id.to_owned())?;
                                    self.session = Some(id.to_owned());
                                }
                                Some(saved) if saved != id => {
                                    return Err("Codex reported multiple lead session IDs".into());
                                }
                                Some(_) => {}
                            }
                        }
                        Some("turn.completed") => self.completed = true,
                        Some("turn.failed") => self.failed = true,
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
    use super::Events;

    #[test]
    fn captures_only_complete_provider_events_and_requires_a_complete_turn() {
        let id = "01900000-0000-7000-8000-000000000001";
        let mut events = Events::default();
        let mut observed = Vec::new();
        let mut observe = |id| {
            observed.push(id);
            Ok(())
        };
        events.push(b"{\"type\":\"item.completed\",\"item\":{\"type\":\"agent_message\",\"text\":\"thread.started\"}}\n", &mut observe).unwrap();
        let event = format!("{{\"type\":\"thread.started\",\"thread_id\":\"{id}\"}}\n");
        events.push(&event.as_bytes()[..20], &mut observe).unwrap();
        assert!(events.finish().is_err());
        events.push(&event.as_bytes()[20..], &mut observe).unwrap();
        events.push(event.as_bytes(), &mut observe).unwrap();
        assert_eq!(observed, [id]);
        events
            .push(b"{\"type\":\"turn.completed\"}\n", |_| unreachable!())
            .unwrap();
        assert!(events.finish().is_ok());
    }
}
