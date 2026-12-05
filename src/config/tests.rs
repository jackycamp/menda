use super::*;

#[test]
fn executable_paths_preserve_quotes_spaces_literals_and_last_value() {
    let config = parse(
        Path::new("/fixture/config/menda.conf"),
        r#"
# comment
agent codex command replaced
agent codex command "../Agent Tools/codex"
agent claude command "$HOME/Agent Tools/claude"
agent codex model "model # literal"
map ctrl+n open_details
"#,
    )
    .expect("valid configuration");
    assert_eq!(
        config.codex.command,
        PathBuf::from("/fixture/config/../Agent Tools/codex")
    );
    assert_eq!(
        config.claude.command,
        PathBuf::from("/fixture/config/$HOME/Agent Tools/claude")
    );
    assert_eq!(
        config.retired,
        ["agent codex model".into(), "map".into()].into()
    );
}

#[test]
fn malformed_lines_report_path_and_line_without_ignoring_unsupported_directives() {
    for invalid in [
        "codex_run_sandbox all",
        "codex_run_approval always",
        "codex_run_workspace_network true",
        "include other.conf",
        "unknown yes",
        "agent other command tool",
        "default_agent other",
        "refresh_interval 0",
        "step_timeout_seconds 0",
        "max_process_retries -1",
        "unattended_execution true",
        "max_concurrent_agents 0",
        "agent codex model \"x\\n\"",
        "agent codex model \"unterminated",
        "agent codex model \"x\"suffix",
        "agent codex model pre\"quoted\"",
        "lead_agent claude # inline comment",
        "map ctrl+ new_workstream",
        "agent codex command \"\"",
    ] {
        let error = parse(
            Path::new("/fixture/menda.conf"),
            &format!("# heading\n{invalid}\n"),
        )
        .expect_err(invalid);
        assert!(
            error.to_string().starts_with("/fixture/menda.conf:2:"),
            "{invalid}: {error}"
        );
    }
}

#[test]
fn generated_defaults_match_typed_defaults_and_existing_files_are_never_overwritten() {
    let directory = tempfile::tempdir().expect("isolated config");
    let config = Config::load_or_create(directory.path()).expect("default file");
    assert_eq!(config, Config::default());
    let path = directory.path().join("menda.conf");
    let contents = "agent codex command existing-provider\nmax_process_retries 4\n";
    fs::write(&path, contents).expect("custom config");
    let existing = Config::load_or_create(directory.path()).expect("custom config preserved");
    assert_eq!(existing.codex.command, PathBuf::from("existing-provider"));
    assert!(existing.retired.contains("max_process_retries"));
    assert_eq!(
        fs::read_to_string(path).expect("read custom file"),
        contents
    );
}

#[test]
fn executable_path_expands_tilde_without_expanding_ignored_settings() {
    let config = parse(
        Path::new("/fixture/menda.conf"),
        "worktree_directory ~/trees\nagent codex command ~/tools/codex\nagent codex model ~/literal\n",
    ).expect("tilde paths");
    let home = PathBuf::from(std::env::var_os("HOME").expect("HOME"));
    assert_eq!(config.codex.command, home.join("tools/codex"));
    assert!(config.retired.contains("worktree_directory"));
    assert!(config.retired.contains("agent codex model"));
}

#[test]
fn a_default_file_from_before_the_retired_run_settings_still_parses_to_the_defaults() {
    // Copied unchanged from the default file of commit f0c3fc1.
    let previous = include_str!("fixtures/f0c3fc1-default.conf");
    assert!(previous.contains("codex_run_sandbox") && previous.contains("step_timeout_seconds"));
    let config = parse(Path::new("/fixture/menda.conf"), previous).expect("previous defaults");
    let active = Config::default();
    assert_eq!(config.codex, active.codex);
    assert_eq!(config.claude, active.claude);
    assert!(config.retired.contains("codex_run_sandbox"));
    assert!(config.retired.contains("step_timeout_seconds"));
}
