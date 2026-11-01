fn main() -> std::process::ExitCode {
    menda::daemon(std::env::args().skip(1))
}
