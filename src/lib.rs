//! Shared entrypoints for the demo frontend and durable Todo daemon.

mod daemon;
mod demo;
mod ipc;
mod model;
mod paths;
mod storage;
mod tui;

use std::io::{self, IsTerminal};
use std::process::ExitCode;

/// Parse frontend arguments and launch the demo only when explicitly requested.
pub fn frontend(args: impl IntoIterator<Item = String>) -> ExitCode {
    let args: Vec<_> = args.into_iter().collect();
    if args
        .first()
        .is_some_and(|arg| arg == "ipc" || arg == "--data-dir")
    {
        let result = ipc::data_directory(&args).and_then(|(root, rest)| {
            anyhow::ensure!(rest == ["ipc"], "usage: menda [--data-dir PATH] ipc");
            ipc::command(root)
        });
        return report("menda", result);
    }
    match args.as_slice() {
        [flag] if flag == "--help" || flag == "-h" => {
            println!(
                "Usage: menda --demo | menda [--data-dir PATH] ipc\n\nIPC reads one versioned JSON request from stdin; the daemon starts automatically.\nOpen the in-memory Demo TUI. Changes are lost on exit.\nProduction TUI is deferred to task 03.\nDemo uses no database or daemon. No agents or Git operations are launched."
            );
            ExitCode::SUCCESS
        }
        [flag] if flag == "--demo" => {
            if !io::stdin().is_terminal() || !io::stdout().is_terminal() {
                eprintln!("menda: --demo requires an interactive terminal");
                return ExitCode::FAILURE;
            }
            match tui::run_demo() {
                Ok(()) => ExitCode::SUCCESS,
                Err(error) => {
                    eprintln!("menda: demo terminal error: {error}");
                    ExitCode::FAILURE
                }
            }
        }
        _ => {
            eprintln!("menda: production mode is not implemented; use menda --demo or --help");
            ExitCode::FAILURE
        }
    }
}

/// Run the local Todo daemon using the default or explicitly selected data directory.
pub fn daemon(args: impl IntoIterator<Item = String>) -> ExitCode {
    let args: Vec<_> = args.into_iter().collect();
    if args == ["--help"] || args == ["-h"] {
        println!(
            "Usage: mendad [--data-dir ABSOLUTE_PATH]\n\nForeground local Todo daemon; default data directory: ~/.menda.\nNo agents or Git operations are launched. Use Ctrl-C or an IPC shutdown request to stop."
        );
        return ExitCode::SUCCESS;
    }
    let result = (|| {
        let (root, rest) = ipc::data_directory(&args)?;
        anyhow::ensure!(rest.is_empty(), "usage: mendad [--data-dir ABSOLUTE_PATH]");
        let paths = paths::AppPaths::prepare(&root)?;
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
