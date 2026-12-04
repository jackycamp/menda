//! Entry points for the Menda desktop and its command-line clients.

#[cfg(feature = "desktop")]
mod app;
#[cfg(feature = "desktop")]
pub use app::map;
#[cfg(any(feature = "desktop", test))]
mod checkout;
mod config;
mod core;
#[cfg(any(feature = "desktop", test))]
mod git;
mod git_command;
mod ipc;
#[cfg(any(feature = "desktop", test))]
mod service;
pub use ipc::VERSION as PROTOCOL_VERSION;
mod paths;
mod session_command;
#[cfg(any(feature = "desktop", test))]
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
            println!("This build provides command-line clients for the Menda desktop.");
            println!(
                "IPC reads a versioned JSON request from stdin. Open the Menda desktop before sending requests."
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

fn report(command: &str, result: anyhow::Result<()>) -> ExitCode {
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("{command}: {error:#}");
            ExitCode::FAILURE
        }
    }
}
