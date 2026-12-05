//! Provider instructions and resume arguments for interactive sessions.

/// Tell the agent how to report task outcomes, outputs, plans, and steps to Menda.
pub(crate) fn report_instructions() -> String {
    let menda = std::env::current_exe()
        .ok()
        .and_then(|path| crate::app::executable::find_executable(&path.with_file_name("menda")))
        .and_then(|path| path.into_os_string().into_string().ok())
        .map_or_else(
            || "menda".into(),
            |path| format!("'{}'", path.replace('\'', "'\\''")),
        );
    format!(
        "Report meaningful task outcomes with `{menda} task update MESSAGE`. \
         If you cannot proceed, use `{menda} task blocked MESSAGE` with the reason or question. \
         Quote the message as one argument. Do not report routine progress. \
         Report outputs with `{menda} task output branch NAME`, \
         `{menda} task output pr URL`, or `{menda} task output file PATH [LINE]`. \
         Report only known PR links. Quote a path as one argument. \
         If you make or revise a plan, send the full JSON plan on stdin to `{menda} task set-workflow`. \
         Example: {{\"steps\":[{{\"id\":\"inspect\",\"name\":\"Inspect the patch\"}},\
         {{\"id\":\"verify\",\"name\":\"Verify the fix\",\"depends_on\":[\"inspect\"]}}]}}. \
         Keep the same ID for a step when its name or dependencies change. \
         Plans are optional. Mark each step with `{menda} task step ID started|done|failed|blocked`. \
         For a blocked step also report `{menda} task blocked MESSAGE`."
    )
}

/// Resume one exact Codex session. The provider handles workspace trust.
pub(crate) fn codex_resume_arguments(session_id: String) -> Vec<String> {
    vec!["--no-daemon".into(), "resume".into(), session_id]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn instructions_name_every_report_command_and_keep_plans_optional() {
        let instructions = report_instructions();
        for command in [
            "task update MESSAGE",
            "task blocked MESSAGE",
            "task output file PATH [LINE]",
            "task set-workflow",
            "task step ID started|done|failed|blocked",
            "Plans are optional.",
        ] {
            assert!(instructions.contains(command), "{command}");
        }
        assert!(!instructions.contains("subagents"));
    }

    #[test]
    fn codex_resume_never_starts_a_new_session() {
        assert_eq!(
            codex_resume_arguments("session".into()),
            ["--no-daemon", "resume", "session"]
        );
    }
}
