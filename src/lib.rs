//! Shared application entrypoints for the explicitly selected Menda demo.

mod demo;
mod model;
mod tui;

use std::io::{self, IsTerminal};
use std::process::ExitCode;

/// Parse frontend arguments and launch the demo only when explicitly requested.
pub fn frontend(args: impl IntoIterator<Item = String>) -> ExitCode {
    let args: Vec<_> = args.into_iter().collect();
    match args.as_slice() {
        [flag] if flag == "--help" || flag == "-h" => {
            println!(
                "Usage: menda --demo\n\nOpen the in-memory Demo TUI. Changes are lost on exit.\nProduction mode is not implemented (delivery task 01).\nNo agents, Git operations, database, or daemon are used."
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

/// Report the daemon's intentionally unimplemented status without starting services.
pub fn daemon() -> ExitCode {
    eprintln!("mendad: daemon is not implemented (delivery task 01); use menda --demo");
    ExitCode::FAILURE
}
