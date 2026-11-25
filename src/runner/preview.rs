//! Read-only previews of complete assistant messages from bounded retained native logs.
use crate::core::{
    execution::Execution,
    preview::{self, Preview, Source},
};
use serde_json::Value;

pub(crate) fn read(execution: &Execution) -> Preview {
    let mut result = Preview {
        task_id: execution.workstream_id.clone(),
        execution_id: execution.id.clone(),
        session_id: execution
            .native_result
            .as_ref()
            .map(|v| v.session_id.clone()),
        source: Source::Unavailable,
        text: "No retained assistant message is available.".into(),
    };
    if let Ok(bytes) = super::artifacts::preview_log(execution) {
        let (session, message) = decode(&bytes);
        if result.session_id.is_none() {
            result.session_id = session;
        }
        if let Some(text) = message {
            result.source = Source::AssistantMessage;
            result.text = text;
        }
    }
    if let Some(native) = &execution.native_result {
        result.source = Source::LastResult;
        result.text = preview::summary(&native.outcome);
    }
    result
}
fn decode(bytes: &[u8]) -> (Option<String>, Option<String>) {
    let mut session = None;
    let mut message = None;
    for line in bytes.split_inclusive(|b| *b == b'\n') {
        if line.len() > 256 * 1024 || !line.ends_with(b"\n") {
            continue;
        }
        let Ok(event) = serde_json::from_slice::<Value>(line) else {
            continue;
        };
        match event["type"].as_str() {
            Some("thread.started") => {
                if let Some(id) = event["thread_id"]
                    .as_str()
                    .filter(|id| uuid::Uuid::parse_str(id).is_ok())
                {
                    session = Some(id.into());
                }
            }
            Some("item.completed") if event["item"]["type"] == "agent_message" => {
                if let Some(text) = event["item"]["text"].as_str() {
                    // Structured role results become readable only after normal validation.
                    if serde_json::from_str::<Value>(text).is_ok() {
                        continue;
                    }
                    let text = preview::excerpt(text);
                    if !text.is_empty() {
                        message = Some(text);
                    }
                }
            }
            _ => {}
        }
    }
    (session, message)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_complete_assistant_text_is_exposed() {
        let log=b"{\"type\":\"item.completed\",\"item\":{\"type\":\"agent_message\",\"text\":\"Hello duck\"}}\n{\"type\":\"item.completed\",\"item\":{\"type\":\"command_execution\",\"text\":\"secret tool output\"}}\n{\"type\":\"item.completed\",\"item\":{\"type\":\"agent_message\",\"text\":\"incomplete";
        assert_eq!(decode(log).1.as_deref(), Some("Hello duck"));
        assert_eq!(decode(b"bad\n{\"type\":\"item.completed\",\"item\":{\"type\":\"agent_message\",\"text\":\"{\\\"status\\\":\\\"success\\\"}\"}}\n").1,None);
    }
}
