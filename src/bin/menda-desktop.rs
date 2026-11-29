fn main() -> std::process::ExitCode {
    menda::desktop(std::env::args().skip(1))
}
