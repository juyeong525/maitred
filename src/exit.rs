use std::io;
use std::os::unix::process::ExitStatusExt;
use std::process::{ExitCode, ExitStatus};

pub fn status(status: ExitStatus) -> ExitCode {
    let code = status
        .code()
        .or_else(|| status.signal().map(|signal| 128 + signal))
        .unwrap_or(1);
    ExitCode::from(u8::try_from(code).unwrap_or(1))
}

pub fn spawn_failed(prefix: &str, program: &str, err: &io::Error) -> ExitCode {
    eprintln!("{prefix} {program}: {err}");
    let code = if err.kind() == io::ErrorKind::NotFound {
        127
    } else {
        126
    };
    ExitCode::from(code)
}
