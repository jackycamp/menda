//! Entry points for the desktop app, headless commands, and local daemon.

mod adapters;
#[cfg(feature = "desktop")]
mod app;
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

use core::models::ExecutionMode;

const USAGE: &str = "usage: menda [--data-dir ABSOLUTE_PATH] [--text | ipc | config validate] | menda --demo | menda --demo-large | menda --simulate --data-dir ABSOLUTE_PATH ipc | menda --fixture-execution --data-dir ABSOLUTE_PATH ipc";

/// Open the desktop app, run a demo, or handle a headless command.
pub fn frontend(args: impl IntoIterator<Item = String>) -> ExitCode {
    let args: Vec<_> = args.into_iter().collect();
    match args.as_slice() {
        [flag] if flag == "--help" || flag == "-h" => {
            println!(
                "{USAGE}\n\nRun menda without a command to open the saved desktop map.\nUse --demo or --demo-large to open a map with fictional tasks.\nIPC reads a versioned JSON request from stdin and starts the daemon if needed."
            );
            #[cfg(not(feature = "desktop"))]
            println!(
                "This build does not include the desktop app. Headless commands remain available."
            );
            ExitCode::SUCCESS
        }
        [flag] if flag == "--demo" || flag == "--demo-large" => {
            #[cfg(feature = "desktop")]
            let result = app::run(if flag == "--demo-large" {
                app::Source::LargeDemo
            } else {
                app::Source::Demo
            });
            #[cfg(not(feature = "desktop"))]
            let result = desktop_unavailable();
            report("menda", result)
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
                    [] if mode == ExecutionMode::Preparation => {
                        #[cfg(feature = "desktop")]
                        {
                            app::run(app::Source::Saved(root))
                        }
                        #[cfg(not(feature = "desktop"))]
                        {
                            desktop_unavailable()
                        }
                    }
                    [] => anyhow::bail!("fixture and simulation modes require the ipc command"),
                    [flag] if flag == "--text" => {
                        anyhow::ensure!(
                            io::stdin().is_terminal() && io::stdout().is_terminal(),
                            "menda requires an interactive terminal; use --demo, config validate, or ipc"
                        );
                        tui::run_live(paths::AppPaths::with_mode(&root, mode)?, false)?;
                        Ok(())
                    }
                    _ => anyhow::bail!("{USAGE}"),
                }
            })(),
        ),
    }
}

#[cfg(not(feature = "desktop"))]
fn desktop_unavailable() -> anyhow::Result<()> {
    anyhow::bail!("this build does not include the desktop app; use ipc or config validate")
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
