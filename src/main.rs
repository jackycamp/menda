//! `fn main()` only: calls `menda::run(args)`.

use std::process::ExitCode;

fn main() -> ExitCode {
    menda::run(std::env::args_os())
}
