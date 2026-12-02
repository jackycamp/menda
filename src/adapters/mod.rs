//! Concrete native provider integrations; process lifetime belongs to the shared runner.
pub(crate) mod codex;

pub(crate) fn report_instructions(kind: crate::core::execution::Kind) -> String {
    let menda = std::env::current_exe()
        .ok()
        .and_then(|path| crate::paths::find_executable(&path.with_file_name("menda")))
        .and_then(|path| path.into_os_string().into_string().ok())
        .map_or_else(
            || "menda".into(),
            |path| format!("'{}'", path.replace('\'', "'\\''")),
        );
    let plan_rule = match kind {
        crate::core::execution::Kind::Autonomous => {
            "Send the plan before delegating work to subagents."
        }
        crate::core::execution::Kind::Interactive => "Plans are optional.",
    };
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
         {plan_rule} Mark each step with `{menda} task step ID started|done|failed|blocked`. \
         For a blocked step also report `{menda} task blocked MESSAGE`."
    )
}
