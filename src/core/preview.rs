//! Bounded, readable observations of retained agent output; never execution authority.
use super::outcomes::Outcome;
use serde::{Deserialize, Serialize};
use unicode_segmentation::UnicodeSegmentation;

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Source {
    AssistantMessage,
    LastResult,
    Unavailable,
}
impl Source {
    pub(crate) fn label(&self) -> &'static str {
        match self {
            Self::AssistantMessage => "Latest message",
            Self::LastResult => "Last result",
            Self::Unavailable => "Output unavailable",
        }
    }
}
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub(crate) struct Preview {
    pub(crate) task_id: String,
    pub(crate) execution_id: String,
    pub(crate) session_id: Option<String>,
    #[serde(default)]
    pub(crate) finished_at: Option<i64>,
    pub(crate) source: Source,
    pub(crate) text: String,
}

/// Remove terminal controls and constrain excerpts by characters rather than UTF-8 bytes.
pub(crate) fn excerpt(text: &str) -> String {
    let mut chars = text.chars().peekable();
    let mut clean = String::new();
    while let Some(c) = chars.next() {
        if c == '\u{1b}' {
            if chars.peek() == Some(&'[') {
                chars.next();
                for c in chars.by_ref() {
                    if ('@'..='~').contains(&c) {
                        break;
                    }
                }
            }
            continue;
        }
        if c.is_whitespace() {
            clean.push(' ');
        } else if !c.is_control()
            && !('\u{202a}'..='\u{202e}').contains(&c)
            && !('\u{2066}'..='\u{2069}').contains(&c)
        {
            clean.push(c);
        }
    }
    let clean = clean.split_whitespace().collect::<Vec<_>>().join(" ");
    if clean.chars().count() <= 512 {
        return clean;
    }
    let mut bounded = String::new();
    let mut length = 0;
    for grapheme in clean.graphemes(true) {
        let count = grapheme.chars().count();
        if length + count > 511 {
            break;
        }
        bounded.push_str(grapheme);
        length += count;
    }
    bounded.push('…');
    bounded
}
pub(crate) fn summary(outcome: &Outcome) -> String {
    excerpt(&match outcome {
        Outcome::Plan(value) => value.assignment.clone(),
        Outcome::Implement(value) => value.summary.clone(),
        Outcome::Review(value) => value.summary.clone(),
        Outcome::Assess(value) => value.reason.clone(),
        Outcome::NeedsIntervention {
            reason,
            requested_information,
            ..
        } => format!("{reason} {requested_information}"),
        Outcome::SafeProcessFailure { reason } => reason.clone(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn excerpts_are_unicode_bounded_and_do_not_emit_terminal_controls() {
        assert_eq!(excerpt("\x1b[31mred\x1b[0m\nhello\u{202e}!"), "red hello!");
        let output = excerpt(&"🦆".repeat(600));
        assert_eq!(output.chars().count(), 512);
        assert!(output.ends_with('…'));
    }
}
