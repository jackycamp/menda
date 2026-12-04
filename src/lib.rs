//! Entry points for the desktop app, headless commands, and local daemon.

#[cfg(feature = "desktop")]
mod app;
#[cfg(feature = "desktop")]
pub use app::map;
mod checkout;
mod config;
mod core;
mod daemon;
mod git;
mod git_command;
mod ipc;
pub use ipc::VERSION as PROTOCOL_VERSION;
mod paths;
mod session_command;
mod storage;
mod task_command;
mod worktrees;

use std::process::ExitCode;

const USAGE: &str = "usage: menda [--data-dir ABSOLUTE_PATH] [ipc | config validate]\n       menda task [update | blocked] MESSAGE\n       menda task output branch NAME | pr URL | file PATH [LINE]\n       menda task set-workflow < PLAN.json\n       menda task step ID started|done|failed|blocked\n       menda session event working|waiting|idle";

/// Open the saved desktop map or handle a headless command.
pub fn frontend(args: impl IntoIterator<Item = String>) -> ExitCode {
    let args: Vec<_> = args.into_iter().collect();
    match args.as_slice() {
        [group, rest @ ..] if group == "session" => {
            report("menda session", session_command::run(rest))
        }
        [group, rest @ ..] if group == "task" => report("menda task", task_command::run(rest)),
        [flag] if flag == "--help" || flag == "-h" => {
            println!("{USAGE}\n");
            #[cfg(feature = "desktop")]
            println!("Run menda without a command to open the saved desktop map.");
            #[cfg(not(feature = "desktop"))]
            println!(
                "This build does not include the desktop app. Headless commands remain available."
            );
            println!(
                "IPC reads a versioned JSON request from stdin and starts the daemon if needed."
            );
            ExitCode::SUCCESS
        }
        _ => report(
            "menda",
            (|| -> anyhow::Result<()> {
                let (root, rest) = ipc::data_directory(&args)?;
                match rest {
                    [command] if command == "ipc" => ipc::command(root),
                    [group, command] if group == "config" && command == "validate" => {
                        let config = if root.join("menda.conf").exists() {
                            config::Config::load(&root)?
                        } else {
                            config::Config::defaults(&root)
                        };
                        println!(
                            "{}: valid (codex: {} / claude: {})",
                            root.join("menda.conf").display(),
                            config.codex.command.display(),
                            config.claude.command.display()
                        );
                        Ok(())
                    }
                    [] => {
                        #[cfg(feature = "desktop")]
                        {
                            app::run(root)
                        }
                        #[cfg(not(feature = "desktop"))]
                        {
                            desktop_unavailable()
                        }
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

/// Run the local daemon, which records tasks and the interactive sessions that the desktop opens.
/// It uses the default data directory or the one that `--data-dir` selects.
pub fn daemon(args: impl IntoIterator<Item = String>) -> ExitCode {
    let args: Vec<_> = args.into_iter().collect();
    if args == ["--help"] || args == ["-h"] {
        println!(
            "Usage: mendad [--data-dir ABSOLUTE_PATH]\n\nForeground local Todo daemon; default data directory: ~/.menda.\nIt records tasks and the interactive sessions that the desktop opens. Use Ctrl-C or an IPC shutdown request to stop."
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
