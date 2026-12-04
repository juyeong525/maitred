use std::io;
use std::process::ExitCode;

use crate::memory::SystemMemory;

const PREFIX: &str = "maitred measure:";

#[derive(clap::Args)]
pub struct Args {}

pub fn run(_args: Args) -> ExitCode {
    snapshot().unwrap_or_else(|err| {
        eprintln!("{PREFIX} {err}");
        ExitCode::FAILURE
    })
}

fn snapshot() -> io::Result<ExitCode> {
    let m = SystemMemory::read()?;
    println!("total_bytes={}", m.total);
    println!("used_bytes={}", m.used);
    println!("compressed_bytes={}", m.compressed);
    println!("swap_used_bytes={}", m.swap_used);
    println!("swap_total_bytes={}", m.swap_total);
    println!("pressure={}", m.pressure.as_str());
    println!("available_percent={}", m.available_percent);
    Ok(ExitCode::SUCCESS)
}
