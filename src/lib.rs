//! Entry points for the Menda desktop and its command-line clients.

mod app;
pub use app::map;
mod cli;
mod config;
mod core;
mod git;
mod git_command;
mod ipc;
mod service;
pub use ipc::VERSION as PROTOCOL_VERSION;
mod paths;
mod storage;

/// Run the desktop or a command from this process's arguments.
pub fn run() -> std::process::ExitCode {
    cli::run(std::env::args_os())
}
