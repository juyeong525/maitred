mod clean;
mod exit;
mod git;
mod hook;
mod json;
mod measure;
mod memory;
mod seat;
mod size;

use std::process::ExitCode;

use clap::{Parser, Subcommand};

#[derive(Parser)]
#[command(name = "maitred", version, about)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// 자리가 나면 명령을 실행, 없으면 대기
    Seat {
        /// 잠글 실기기 (iOS UDID 또는 adb 시리얼)
        #[arg(long, value_name = "ID")]
        device: Option<String>,
        /// 작업 종류 (예: ios-build)
        task: String,
        /// 자리가 나면 실행할 명령
        #[arg(last = true, required = true)]
        cmd: Vec<String>,
    },
    /// 기다리는 작업 보기
    Queue,
    /// 예산, 쓰는 중인 자원, 메모리 압력 보기
    Status {
        /// 에이전트용 JSON으로 출력
        #[arg(long)]
        json: bool,
    },
    /// 메모리 신호와 명령의 최대 메모리 측정(개발용)
    #[command(hide = true)]
    Measure(measure::Args),
    /// 맥 탐지·측정·예산 결정
    Setup(seat::SetupArgs),
    /// 캐시 정리, 빌린 자원 반납
    Clean(clean::Args),
    /// Claude Code PreToolUse 훅: 맨 빌드·기기 명령을 막고 seat 명령을 알림
    #[command(hide = true)]
    Hook,
}

fn main() -> ExitCode {
    match Cli::parse().command {
        Command::Seat { device, task, cmd } => seat::seat(task, device, cmd),
        Command::Queue => seat::queue(),
        Command::Status { json } => seat::status(json),
        Command::Measure(args) => measure::run(args),
        Command::Setup(args) => seat::setup(args),
        Command::Clean(args) => clean::run(args),
        Command::Hook => hook::run(),
    }
}
