//! Shared entrypoints for the demo frontend and durable Todo daemon.

mod adapters;
mod checkout;
mod config;
mod core;
mod daemon;
mod demo;
mod fixture;
mod git;
mod git_command;
mod ipc;
mod model;
mod paths;
mod runner;
mod simulation;
mod snapshots;
mod storage;
mod supervision;
mod tui;
mod worktrees;

use std::io::{self, IsTerminal};
use std::process::ExitCode;

/// Launch the persistent frontend, explicit demo, or supported CLI commands.
pub fn frontend(args: impl IntoIterator<Item = String>) -> ExitCode {
    let args: Vec<_> = args.into_iter().collect();
    match args.as_slice() {
        [flag] if flag == "--help" || flag == "-h" => {
            println!(
                "Usage: menda --demo | menda --demo-large | menda [--data-dir PATH] [--text | ipc | config validate] | menda --simulate --data-dir PATH [ipc] | menda --fixture-execution --data-dir PATH [ipc]\n\nIPC reads one versioned JSON request from stdin; the daemon starts automatically.\nOpen the in-memory Demo TUI. --demo-large opens a zoomable hex grid in direct Kitty windows. Other terminals show 24 projects and 480 tasks with fictional graphs. Changes are lost on exit.\nRun without --demo for persistent tasks and explicit Codex workflows.\nDemo uses no database, daemon, or Git commands. Start offers Current/New branch and requires agent authorization. Worktree is Coming soon."
            );
            ExitCode::SUCCESS
        }
        [flag] if flag == "--demo" || flag == "--demo-large" => {
            if !io::stdin().is_terminal() || !io::stdout().is_terminal() {
                eprintln!("menda: {flag} requires an interactive terminal");
                return ExitCode::FAILURE;
            }
            match if flag == "--demo-large" {
                tui::run_demo_large()
            } else {
                tui::run_demo()
            } {
                Ok(()) => ExitCode::SUCCESS,
                Err(error) => {
                    eprintln!("menda: demo terminal error: {error}");
                    ExitCode::FAILURE
                }
            }
        }
        _ => report(
            "menda",
            (|| -> anyhow::Result<()> {
                let (mode, args) = ipc::client::mode_args(&args)?;
                let (root, rest) = ipc::data_directory(args)?;
                match rest {
                    [command] if command == "ipc" => ipc::command(root, mode),
                    [group, command] if group == "config" && command == "validate" => {
                        let config = if root.join("menda.conf").exists() {
                            config::Config::load(&root)?
                        } else {
                            config::Config::defaults(&root)
                        };
                        println!(
                            "{}: valid ({} / {} / {})",
                            root.join("menda.conf").display(),
                            config.default_agent,
                            config.review_agent,
                            config.lead_agent
                        );
                        Ok(())
                    }
                    args if args.is_empty() || args == ["--text"] => {
                        anyhow::ensure!(
                            io::stdin().is_terminal() && io::stdout().is_terminal(),
                            "menda requires an interactive terminal; use --demo, config validate, or ipc"
                        );
                        tui::run_live(paths::AppPaths::with_mode(&root, mode)?, args.is_empty())?;
                        Ok(())
                    }
                    _ => anyhow::bail!(
                        "usage: menda [--data-dir ABSOLUTE_PATH] [--text | ipc | config validate] | --demo | --demo-large"
                    ),
                }
            })(),
        ),
    }
}

/// Run the local Todo daemon using the default or explicitly selected data directory.
pub fn daemon(args: impl IntoIterator<Item = String>) -> ExitCode {
    let args: Vec<_> = args.into_iter().collect();
    if args
        .first()
        .is_some_and(|arg| arg.starts_with("--fixture-child") || arg == "--fixture-descendant")
    {
        return report("fixture subprocess", fixture::run(&args));
    }
    if args == ["--help"] || args == ["-h"] {
        println!(
            "Usage: mendad [--data-dir ABSOLUTE_PATH] | mendad --simulate --data-dir ABSOLUTE_PATH | mendad --fixture-execution --data-dir ABSOLUTE_PATH\n\nForeground local Todo daemon; default data directory: ~/.menda.\nAuthorized Start runs the configured Codex workflow. Use Ctrl-C or an IPC shutdown request to stop."
        );
        return ExitCode::SUCCESS;
    }
    let result = (|| {
        let (mode, args) = ipc::client::mode_args(&args)?;
        let (root, rest) = ipc::data_directory(args)?;
        anyhow::ensure!(rest.is_empty(), "usage: mendad [--data-dir ABSOLUTE_PATH]");
        let paths = paths::AppPaths::with_mode(&root, mode)?;
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?;
        runtime.block_on(daemon::run(paths))
    })();
    report("mendad", result)
}

fn report(command: &str, result: anyhow::Result<()>) -> ExitCode {
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("{command}: {error:#}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(feature = "desktop")]
mod desktop;

/// Open the native map with a saved Menda workspace or a demonstration map.
#[cfg(feature = "desktop")]
pub fn desktop(args: impl IntoIterator<Item = String>) -> ExitCode {
    report("menda-desktop", desktop::run(args))
}
