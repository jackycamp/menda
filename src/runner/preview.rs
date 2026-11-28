//! Read-only previews of complete assistant messages from bounded retained native logs.
use crate::core::{
    execution::Execution,
    preview::{self, Preview, Source},
};
use serde_json::Value;
use std::{
    collections::HashMap,
    io::Read,
    path::PathBuf,
    sync::{Mutex, OnceLock},
};

struct Cached {
    observation: super::artifacts::Observation,
    preview: Preview,
}
type CacheKey = (String, String, PathBuf, Option<i64>);
static CACHE: OnceLock<Mutex<HashMap<CacheKey, Cached>>> = OnceLock::new();

pub(crate) fn read(execution: &Execution) -> Preview {
    let mut result = Preview {
        task_id: execution.workstream_id.clone(),
        execution_id: execution.id.clone(),
        session_id: execution
            .native_result
            .as_ref()
            .map(|v| v.session_id.clone()),
        finished_at: execution.finished_at,
        source: Source::Unavailable,
        text: "No retained assistant message is available.".into(),
    };
    // Validated terminal results are immutable and require no log reads.
    if let Some(native) = &execution.native_result {
        result.source = Source::LastResult;
        result.text = preview::summary(&native.outcome);
        return result;
    }
    if let Ok((file, observation)) = super::artifacts::preview_file(execution) {
        let key = (
            execution.workstream_id.clone(),
            execution.id.clone(),
            execution.spec.artifacts.clone(),
            execution.finished_at,
        );
        let cache = CACHE.get_or_init(Mutex::default);
        if let Ok(cache) = cache.lock()
            && let Some(cached) = cache
                .get(&key)
                .filter(|cached| cached.observation == observation)
        {
            return cached.preview.clone();
        }
        let mut bytes = Vec::new();
        let limit = execution.spec.output_limit.min(8 * 1024 * 1024);
        if file.take(limit + 1).read_to_end(&mut bytes).is_ok() && bytes.len() as u64 <= limit {
            let (session, message) = decode(&bytes);
            // Text without a retained thread identity cannot establish a session observation.
            if let (Some(session), Some(text)) = (session.clone(), message) {
                result.source = Source::AssistantMessage;
                result.text = text;
                result.session_id = Some(session);
            } else {
                result.session_id = session;
            }
            if let Ok(mut cache) = cache.lock() {
                if cache.len() >= 64 {
                    cache.clear();
                }
                cache.insert(
                    key,
                    Cached {
                        observation,
                        preview: result.clone(),
                    },
                );
            }
        }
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

#[cfg(test)]
#[path = "preview_tests.rs"]
mod artifact_tests;
