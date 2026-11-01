fn main() -> std::process::ExitCode {
    menda::frontend(std::env::args().skip(1))
}
