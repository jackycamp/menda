use super::*;

#[test]
fn quotes_paths_and_duplicates_resolve_without_shell_or_environment_expansion() {
    let config = parse(
        Path::new("/fixture/config/menda.conf"),
        r#"
# comment
agent codex command "../Agent Tools/codex"
agent claude model "a\\b\"c"
agent codex model default
agent codex model "model # literal"
worktree_directory "trees with spaces"
max_process_retries 0
max_process_retries 2
unattended_execution yes
map ctrl+n open_details
"#,
    )
    .expect("valid configuration");
    assert_eq!(
        config.codex.command,
        PathBuf::from("/fixture/config/../Agent Tools/codex")
    );
    assert_eq!(config.codex.model.as_deref(), Some("model # literal"));
    assert_eq!(config.claude.model.as_deref(), Some("a\\b\"c"));
    assert_eq!(
        config.worktree_directory,
        PathBuf::from("/fixture/config/trees with spaces")
    );
    assert_eq!(config.max_process_retries, 2);
    assert_eq!(config.keybindings["ctrl+n"], "open_details");
    assert!(config.unattended_execution);
    let config=parse(Path::new("/fixture/menda.conf"),"agent codex command missing-provider\nagent codex model default\nworktree_directory $HOME/not-expanded").expect("availability is a Start check");
    assert_eq!(config.codex.command, PathBuf::from("missing-provider"));
    assert_eq!(config.codex.model, None);
    assert_eq!(
        config.worktree_directory,
        PathBuf::from("/fixture/$HOME/not-expanded")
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
    assert_eq!(config, Config::defaults(directory.path()));
    assert_eq!(config.max_process_retries, 0);
    assert_eq!(config.step_timeout_seconds, 1800);
    assert!(!config.unattended_execution);
    let path = directory.path().join("menda.conf");
    fs::write(&path, "max_process_retries 4\n").expect("custom config");
    assert_eq!(
        Config::load_or_create(directory.path())
            .expect("custom config preserved")
            .max_process_retries,
        4
    );
    assert_eq!(
        fs::read_to_string(path).expect("read custom file"),
        "max_process_retries 4\n"
    );
}

#[test]
fn tilde_expands_only_in_path_settings() {
    let config=parse(Path::new("/fixture/menda.conf"),"worktree_directory ~/trees\nagent codex command ~/tools/codex\nagent codex model ~/literal\n").expect("tilde paths");
    let home = PathBuf::from(std::env::var_os("HOME").expect("HOME"));
    assert_eq!(config.worktree_directory, home.join("trees"));
    assert_eq!(config.codex.command, home.join("tools/codex"));
    assert_eq!(config.codex.model.as_deref(), Some("~/literal"));
}

#[test]
fn global_provider_model_and_effort_apply_to_all_roles_with_optional_overrides() {
    let config = parse(
        Path::new("/fixture/menda.conf"),
        "default_agent claude\ndefault_model test-model\ndefault_effort high\n",
    )
    .expect("global defaults");
    assert_eq!(config.default_agent, Provider::Claude);
    assert_eq!(config.review_agent, Provider::Claude);
    assert_eq!(config.lead_agent, Provider::Claude);
    assert_eq!(
        config.agent(config.lead_agent).model.as_deref(),
        Some("test-model")
    );
    assert_eq!(config.agent(config.review_agent).effort, Some(Effort::High));
    let config=parse(Path::new("/fixture/menda.conf"),"review_agent codex\ndefault_agent claude\ndefault_model global-model\ndefault_effort high\nagent codex model default\nagent codex effort low\n").expect("optional overrides");
    assert_eq!(config.lead_agent, Provider::Claude);
    assert_eq!(config.review_agent, Provider::Codex);
    assert_eq!(
        config.agent(Provider::Claude).model.as_deref(),
        Some("global-model")
    );
    assert_eq!(config.agent(Provider::Codex).model, None);
    assert_eq!(config.agent(Provider::Codex).effort, Some(Effort::Low));
    assert!(
        parse(
            Path::new("/fixture/menda.conf"),
            "default_effort unlimited\n"
        )
        .is_err()
    );
}

#[test]
fn a_default_file_from_before_the_retired_run_settings_still_parses_to_the_defaults() {
    // Copied unchanged from the default file of commit f0c3fc1.
    let previous = include_str!("fixtures/f0c3fc1-default.conf");
    assert!(previous.contains("codex_run_sandbox") && previous.contains("step_timeout_seconds"));
    let directory = Path::new("/fixture");
    let config = parse(&directory.join("menda.conf"), previous).expect("previous defaults");
    assert_eq!(config, Config::defaults(directory));
}
