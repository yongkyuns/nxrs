#![forbid(unsafe_code)]

fn main() -> std::process::ExitCode {
    motion_tracker::run(std::env::args().skip(1))
}
