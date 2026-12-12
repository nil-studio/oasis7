use std::process::ExitCode;

fn main() -> ExitCode {
    let code = oasis7_ci::run_cli(std::env::args());
    let byte = u8::try_from(code).unwrap_or(1);
    ExitCode::from(byte)
}
