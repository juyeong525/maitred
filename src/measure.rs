use std::cmp::Reverse;
use std::collections::BTreeMap;
use std::fs::File;
use std::io::{self, BufWriter, Write};
use std::os::unix::process::ExitStatusExt;
use std::path::PathBuf;
use std::process::{Command, ExitCode, ExitStatus};
use std::time::Duration;

use crate::memory::{self, Run, RunError, SystemMemory, TreeSample};

const PREFIX: &str = "maitred measure:";
const TRACE_HEADER: &str = "ms,processes,footprint,lifetime_max,resident,pressure,available_percent,used,compressed,swap_used";

#[derive(clap::Args)]
pub struct Args {
    /// 샘플 간격(밀리초)
    #[arg(long, default_value_t = 100, value_parser = clap::value_parser!(u64).range(1..))]
    interval_ms: u64,
    /// 샘플마다 CSV 한 줄을 쓸 파일
    #[arg(long, requires = "cmd")]
    trace: Option<PathBuf>,
    /// 측정할 명령. 없으면 시스템 메모리를 한 번 읽는다
    #[arg(last = true)]
    cmd: Vec<String>,
}

pub fn run(args: Args) -> ExitCode {
    let result = match args.cmd.split_first() {
        None => snapshot(),
        Some((program, rest)) => measure(
            program,
            rest,
            Duration::from_millis(args.interval_ms),
            args.trace,
        ),
    };
    result.unwrap_or_else(|err| {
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

fn measure(
    program: &str,
    rest: &[String],
    interval: Duration,
    trace: Option<PathBuf>,
) -> io::Result<ExitCode> {
    let mut trace = trace.map(Trace::create).transpose()?;
    let run = memory::run(Command::new(program).args(rest), interval, |sample| {
        if let Some(trace) = &mut trace {
            trace.row(sample);
        }
    });
    if let Some(trace) = trace {
        trace.finish();
    }
    match run {
        Ok(run) => {
            report(&run);
            Ok(exit_code(run.status))
        }
        Err(RunError::Spawn(err)) => {
            eprintln!("{PREFIX} {program}: {err}");
            let code = if err.kind() == io::ErrorKind::NotFound {
                127
            } else {
                126
            };
            Ok(ExitCode::from(code))
        }
        Err(RunError::Wait(err)) => Err(io::Error::new(err.kind(), format!("{program}: {err}"))),
    }
}

fn report(run: &Run) {
    eprintln!("{PREFIX} exit={}", describe(run.status));
    eprintln!("{PREFIX} elapsed_ms={}", run.elapsed.as_millis());
    eprintln!("{PREFIX} samples={}", run.samples);
    eprintln!("{PREFIX} seen={}", run.seen);
    eprintln!("{PREFIX} peak_footprint_bytes={}", run.peak.footprint());
    eprintln!("{PREFIX} peak_at_ms={}", run.peak.elapsed.as_millis());
    eprintln!("{PREFIX} peak_lifetime_max_bytes={}", run.peak_lifetime_max);
    for (name, (count, bytes)) in groups(&run.peak) {
        eprintln!("{PREFIX} peak_group={name} count={count} bytes={bytes}");
    }
    let mut leftover: Vec<_> = run.leftover.processes.iter().collect();
    leftover.sort_by_key(|process| Reverse(process.footprint));
    for process in leftover {
        eprintln!(
            "{PREFIX} leftover={} {} {}",
            process.pid, process.name, process.footprint
        );
    }
    eprintln!(
        "{PREFIX} self_cpu_ms={}",
        memory::self_cpu_time().as_millis()
    );
}

fn groups(sample: &TreeSample) -> Vec<(&str, (usize, u64))> {
    let mut groups = BTreeMap::<&str, (usize, u64)>::new();
    for process in &sample.processes {
        let group = groups.entry(&process.name).or_default();
        group.0 += 1;
        group.1 += process.footprint;
    }
    let mut groups: Vec<_> = groups.into_iter().collect();
    groups.sort_by_key(|(_, (_, bytes))| Reverse(*bytes));
    groups
}

fn describe(status: ExitStatus) -> String {
    match (status.code(), status.signal()) {
        (Some(code), _) => code.to_string(),
        (None, Some(signal)) => format!("signal:{signal}"),
        (None, None) => "unknown".to_owned(),
    }
}

fn exit_code(status: ExitStatus) -> ExitCode {
    let code = status
        .code()
        .or_else(|| status.signal().map(|signal| 128 + signal))
        .unwrap_or(1);
    ExitCode::from(u8::try_from(code).unwrap_or(1))
}

struct Trace {
    path: PathBuf,
    out: BufWriter<File>,
    warned: bool,
}

impl Trace {
    fn create(path: PathBuf) -> io::Result<Self> {
        let shown = path.display().to_string();
        let context = |err: io::Error| io::Error::new(err.kind(), format!("{shown}: {err}"));
        let mut out = BufWriter::new(File::create(&path).map_err(context)?);
        writeln!(out, "{TRACE_HEADER}").map_err(context)?;
        Ok(Self {
            path,
            out,
            warned: false,
        })
    }

    fn row(&mut self, sample: &TreeSample) {
        let result = self.write_row(sample);
        self.warn(result);
    }

    fn write_row(&mut self, sample: &TreeSample) -> io::Result<()> {
        let system = SystemMemory::read();
        let columns = match &system {
            Ok(m) => format!(
                "{},{},{},{},{}",
                m.pressure.as_str(),
                m.available_percent,
                m.used,
                m.compressed,
                m.swap_used,
            ),
            Err(_) => ",,,,".to_owned(),
        };
        writeln!(
            self.out,
            "{},{},{},{},{},{columns}",
            sample.elapsed.as_millis(),
            sample.processes.len(),
            sample.footprint(),
            sample.lifetime_max(),
            sample.resident(),
        )?;
        system.map(|_| ())
    }

    fn finish(mut self) {
        let result = self.out.flush();
        self.warn(result);
    }

    fn warn(&mut self, result: io::Result<()>) {
        if let Err(err) = result
            && !self.warned
        {
            self.warned = true;
            eprintln!("{PREFIX} trace {}: {err}", self.path.display());
        }
    }
}
