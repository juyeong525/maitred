mod borrow;
mod config;
mod costs;
mod device;
mod setup;
mod state;
mod status;

use std::collections::HashMap;
use std::env;
use std::fmt;
use std::fs;
use std::os::unix::process::CommandExt;
use std::path::PathBuf;
use std::process::{self, Command, ExitCode};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use crate::exit;
use crate::git;
use crate::memory::{self, Pressure, ProcessId, Run, RunError, SystemMemory};
use crate::size;
use borrow::Sweeper;
pub use borrow::devices;
use config::Config;
use costs::Costs;
use device::Tools;
pub use setup::{Args as SetupArgs, setup};
use state::{Bundle, Daemon, Held, Kind, Locked, Records, Seat, State, StateDir};
pub use status::{queue, status};

const SEAT: &str = "maitred seat:";
const CLEAN: &str = "maitred clean:";
const POLL: Duration = Duration::from_millis(200);
const INTERVAL: Duration = Duration::from_millis(100);

pub fn seat(task: String, device: Option<String>, cmd: Vec<String>) -> ExitCode {
    take_seat(task, device.as_deref(), &cmd).unwrap_or_else(|err| {
        eprintln!("{SEAT} {err}");
        ExitCode::FAILURE
    })
}

pub fn costs(delete: bool) -> ExitCode {
    recorded_costs(delete).unwrap_or_else(|err| {
        eprintln!("{CLEAN} {err}");
        ExitCode::FAILURE
    })
}

fn take_seat(task: String, device: Option<&str>, cmd: &[String]) -> Result<ExitCode, String> {
    let (program, rest) = cmd.split_first().ok_or("실행할 명령이 없습니다")?;
    let dir = StateDir::locate(SEAT)?;
    let config = Config::load(dir.config())?;
    let default = config.cost(&task)?;
    let forced = forced_pressure(&dir)?;
    let tools = Tools::locate(&dir);
    let device = device.map(|id| device::find(id, &tools)).transpose()?;
    let defaults = (
        default,
        match device.as_ref().and_then(|device| device.form.row()) {
            Some(row) => config.cost(row)?,
            None => 0,
        },
    );
    let total = system_memory()?.total;
    let budget = config.budget(total);
    let machine = machine(total)?;
    let id = ProcessId::of(process::id()).ok_or("자기 프로세스를 읽지 못했습니다")?;
    let mut seat = Seat {
        id,
        ticket: 0,
        state: State::Waiting,
        kind: Kind {
            project: project()?,
            task,
        },
        bundle: Bundle {
            memory: default,
            device: device.map(|device| Held {
                device,
                memory: defaults.1,
            }),
        },
        since: unix_now(),
        dir: env::current_dir()
            .map(|dir| dir.display().to_string())
            .unwrap_or_default(),
        cmd: cmd.join(" "),
        group: None,
    };

    let locked = dir.lock()?;
    let records = locked.load()?;
    if let Some(outer) = nested(&records) {
        drop(locked);
        return exec_nested(&seat, outer, program, rest);
    }
    seat.ticket = records
        .seats
        .iter()
        .map(|other| other.ticket)
        .max()
        .unwrap_or(0)
        + 1;
    reserve(&mut seat, &locked.costs()?, &machine, defaults);
    locked.write_seat(&seat)?;
    drop(locked);
    let wanted = seat.device().cloned();
    let by = Sweeper::Seat(wanted.as_ref());
    sweep(&dir, config.idle, &tools, seat.id, by);

    let joined = Instant::now();
    let mut announced = false;
    loop {
        let locked = dir.lock()?;
        let records = locked.load()?;
        if let Some(outer) = nested(&records) {
            locked.remove_seat(seat.id.pid)?;
            drop(locked);
            return exec_nested(&seat, outer, program, rest);
        }
        let changed = reserve(&mut seat, &locked.costs()?, &machine, defaults);
        if changed || !records.seats.iter().any(|other| other.id == seat.id) {
            locked.write_seat(&seat)?;
        }
        let pressure = match forced {
            Some(pressure) => pressure,
            None => system_memory()?.pressure,
        };
        let due = borrow::due(&records, config.idle, unix_now(), by)
            .next()
            .is_some();
        match admit(&seat, &records, pressure, budget) {
            Ok(()) => {
                seat.state = State::Seated;
                locked.write_seat(&seat)?;
                break;
            }
            Err(wait) if !announced => {
                eprintln!("{SEAT} {} 대기 — {wait}", seat.kind.task);
                announced = true;
            }
            Err(_) => {}
        }
        drop(locked);
        if due {
            sweep(&dir, config.idle, &tools, seat.id, by);
        }
        thread::sleep(POLL);
    }
    if announced {
        eprintln!(
            "{SEAT} {} 입장 ({}초 대기)",
            seat.kind.task,
            joined.elapsed().as_secs()
        );
    }

    borrow::claim(&dir, &seat, &tools, say);
    let run = memory::spawn(Command::new(program).args(rest)).and_then(|running| {
        if let Some(group) = running.group() {
            seat.group = Some(group);
            if let Err(err) = dir.lock().and_then(|locked| locked.write_seat(&seat)) {
                eprintln!("{SEAT} {err}");
            }
        }
        running.wait(INTERVAL, |_| {})
    });
    let marked = dir.lock().and_then(|locked| {
        leave(&locked, &seat, &machine, run.as_ref().ok())?;
        borrow::mark(&locked, config.idle, seat.id, Sweeper::Seat(None))
    });
    report(marked.and_then(|marked| borrow::settle(&dir, marked, &tools, seat.id, say)));
    match run {
        Ok(run) => Ok(exit::status(run.status)),
        Err(RunError::Spawn(err)) => Ok(exit::spawn_failed(SEAT, program, &err)),
        Err(RunError::Wait(err)) => Err(format!("{program}: {err}")),
    }
}

fn say(line: &str) {
    eprintln!("{SEAT} {line}");
}

fn sweep(dir: &StateDir, idle: u64, tools: &Tools, me: ProcessId, by: Sweeper) {
    report(borrow::sweep(dir, idle, tools, me, by, say));
}

fn report(swept: Result<Vec<String>, String>) {
    match swept {
        Ok(failures) => failures.iter().for_each(|line| say(line)),
        Err(err) => say(&err),
    }
}

fn leave(locked: &Locked, seat: &Seat, machine: &str, run: Option<&Run>) -> Result<(), String> {
    if let Some(run) = run {
        for process in &run.leftover.processes {
            locked.write_daemon(&Daemon {
                id: ProcessId {
                    pid: process.pid,
                    start: process.start,
                },
                name: process.name.clone(),
                kind: seat.kind.clone(),
            })?;
        }
        if let Err(err) = calibrate(locked, machine, &seat.kind, run.peak_lifetime_max) {
            say(&err);
        }
    }
    borrow::release(locked, seat)?;
    locked.remove_seat(seat.id.pid)
}

fn calibrate(locked: &Locked, machine: &str, kind: &Kind, peak: u64) -> Result<(), String> {
    let mut costs = locked.costs()?;
    if costs.raise(machine, kind, peak, unix_now()) {
        locked.save_costs(&costs)?;
    }
    Ok(())
}

fn reserve(seat: &mut Seat, costs: &Costs, machine: &str, defaults: (u64, u64)) -> bool {
    let memory = cost(costs, machine, &seat.kind, defaults.0);
    let mut changed = memory != seat.bundle.memory;
    seat.bundle.memory = memory;
    if let Some(held) = &mut seat.bundle.device
        && let Some(row) = held.device.form.row()
    {
        let kind = Kind {
            project: seat.kind.project.clone(),
            task: row.to_owned(),
        };
        let memory = cost(costs, machine, &kind, defaults.1);
        changed |= memory != held.memory;
        held.memory = memory;
    }
    changed
}

fn cost(costs: &Costs, machine: &str, kind: &Kind, default: u64) -> u64 {
    costs
        .peak(machine, kind)
        .map_or(default, |peak| peak.bytes.max(default))
}

fn machine(total: u64) -> Result<String, String> {
    let cores = memory::cores().map_err(|err| err.to_string())?;
    Ok(format!("{cores} cores, {}", size::human(total)))
}

fn project() -> Result<String, String> {
    let dir = env::current_dir().map_err(|err| format!("현재 폴더를 읽지 못했습니다: {err}"))?;
    let common = git::run(
        &dir,
        &["rev-parse", "--path-format=absolute", "--git-common-dir"],
    )
    .ok()
    .filter(|out| out.status.success())
    .and_then(|out| String::from_utf8(out.stdout).ok())
    .map(|text| PathBuf::from(text.trim_end_matches('\n')));
    let path = common.unwrap_or(dir);
    Ok(fs::canonicalize(&path)
        .unwrap_or(path)
        .display()
        .to_string())
}

fn recorded_costs(delete: bool) -> Result<ExitCode, String> {
    let dir = StateDir::locate(CLEAN)?;
    let machine = machine(system_memory()?.total)?;
    let project = project()?;
    let locked = dir.lock()?;
    let mut costs = locked.costs()?;
    let Some(block) = costs.forget(&machine, &project) else {
        println!("기록된 비용 없음");
        return Ok(ExitCode::SUCCESS);
    };
    if delete {
        locked.save_costs(&costs)?;
    }
    drop(locked);
    println!("기록된 비용 {}개 ({project})", block.peaks.len());
    let now = unix_now();
    for (task, peak) in &block.peaks {
        println!(
            "  {:>7}  {task}  {}",
            size::human(peak.bytes),
            ago(now.saturating_sub(peak.at))
        );
    }
    if delete {
        println!(
            "{}개를 지웠습니다. 다음 seat부터 기본값을 씁니다",
            block.peaks.len()
        );
    } else {
        println!("지우고 기본값으로 되돌리려면 --delete");
    }
    Ok(ExitCode::SUCCESS)
}

fn elapsed(seconds: u64) -> String {
    match seconds {
        ..60 => format!("{seconds}초"),
        60..3600 => format!("{}분", seconds / 60),
        3600..86400 => format!("{}시간", seconds / 3600),
        _ => format!("{}일", seconds / 86400),
    }
}

fn ago(seconds: u64) -> String {
    format!("{} 전", elapsed(seconds))
}

enum Wait {
    Ahead(usize),
    Device { id: String, task: String, pid: u32 },
    Closing { id: String, pid: Option<u32> },
    Pressure(Pressure),
    Budget { used: u64, need: u64, budget: u64 },
}

fn admit(me: &Seat, records: &Records, pressure: Pressure, budget: u64) -> Result<(), Wait> {
    let ahead = records
        .seats
        .iter()
        .filter(|other| other.state == State::Waiting && other.ticket < me.ticket)
        .filter(|other| {
            other
                .device()
                .is_none_or(|device| blocker(records, &device.id).is_none())
        })
        .count();
    if ahead > 0 {
        return Err(Wait::Ahead(ahead));
    }
    if let Some(device) = me.device()
        && let Some(wait) = blocker(records, &device.id)
    {
        return Err(wait);
    }
    if pressure != Pressure::Normal {
        return Err(Wait::Pressure(pressure));
    }
    let mut seated = seated(records).peekable();
    if seated.peek().is_none() {
        return Ok(());
    }
    let used = used(records);
    let with = usage(records, seated.chain([me]));
    if with <= budget {
        Ok(())
    } else {
        Err(Wait::Budget {
            used,
            need: with.saturating_sub(used),
            budget,
        })
    }
}

fn blocker(records: &Records, id: &str) -> Option<Wait> {
    if let Some(holder) = holder_of(records, id) {
        return Some(Wait::Device {
            id: id.to_owned(),
            task: holder.kind.task.clone(),
            pid: holder.id.pid,
        });
    }
    let mark = records
        .borrowed
        .iter()
        .find(|record| record.device.id == id)?
        .mark
        .as_ref()?;
    Some(Wait::Closing {
        id: id.to_owned(),
        pid: mark.closer.map(|closer| closer.pid),
    })
}

fn holder_of<'a>(records: &'a Records, id: &str) -> Option<&'a Seat> {
    seated(records).find(|seat| seat.device().is_some_and(|device| device.id == id))
}

fn seated(records: &Records) -> impl Iterator<Item = &Seat> {
    records
        .seats
        .iter()
        .filter(|seat| seat.state == State::Seated)
}

fn used(records: &Records) -> u64 {
    usage(records, seated(records))
}

fn usage<'a>(records: &'a Records, seated: impl Iterator<Item = &'a Seat>) -> u64 {
    let seated: Vec<&Seat> = seated.collect();
    let daemons = records.leftover.iter().map(|item| {
        let kind = &item.daemon.kind;
        (kind.project.as_str(), kind.task.as_str(), item.footprint)
    });
    let devices = seated.iter().filter_map(|seat| {
        let held = seat.bundle.device.as_ref()?;
        Some((
            seat.kind.project.as_str(),
            held.device.form.row()?,
            held.memory,
        ))
    });
    let borrowed = records
        .borrowed
        .iter()
        .filter(|record| {
            !seated
                .iter()
                .any(|seat| seat.device() == Some(&record.device))
        })
        .filter_map(|record| {
            let row = record.device.form.row()?;
            Some((record.kind.project.as_str(), row, record.memory))
        });
    let mut kinds: HashMap<(&str, &str), [u64; 3]> = HashMap::new();
    let mut add = |project, task, slot: usize, bytes: u64| {
        let total = &mut kinds.entry((project, task)).or_default()[slot];
        *total = total.saturating_add(bytes);
    };
    for (project, task, bytes) in daemons {
        add(project, task, 0, bytes);
    }
    for (project, task, bytes) in devices.chain(borrowed) {
        add(project, task, 1, bytes);
    }
    for seat in &seated {
        add(&seat.kind.project, &seat.kind.task, 2, seat.bundle.memory);
    }
    kinds.values().fold(0, |sum, &[daemon, device, reserved]| {
        sum.saturating_add(daemon.max(device).max(reserved))
    })
}

impl Wait {
    fn label(&self) -> &'static str {
        match self {
            Wait::Ahead(_) => "ahead",
            Wait::Device { .. } | Wait::Closing { .. } => "device",
            Wait::Pressure(_) => "pressure",
            Wait::Budget { .. } => "budget",
        }
    }
}

impl fmt::Display for Wait {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self {
            Wait::Ahead(count) => write!(f, "앞에 {count}개"),
            Wait::Device { id, task, pid } => write!(f, "기기 {id} 사용 중 ({task}, pid {pid})"),
            Wait::Closing { id, pid: Some(pid) } => write!(f, "기기 {id} 끄는 중 (pid {pid})"),
            Wait::Closing { id, pid: None } => write!(f, "기기 {id} 끄는 중 (꺼지기를 기다림)"),
            Wait::Pressure(pressure) => write!(f, "메모리 압력 {}", pressure.as_str()),
            Wait::Budget { used, need, budget } => write!(
                f,
                "예산 부족 (사용 중 {} + 이 작업 {} > 예산 {})",
                size::human(*used),
                size::human(*need),
                size::human(*budget)
            ),
        }
    }
}

fn nested(records: &Records) -> Option<&Seat> {
    // SAFETY: getpgrp has no preconditions and cannot fail.
    let own = unsafe { libc::getpgrp() };
    records.seats.iter().find(|seat| {
        seat.state == State::Seated
            && seat.group.is_some_and(|group| {
                libc::pid_t::try_from(group.pid) == Ok(own) && group.group_alive()
            })
    })
}

fn exec_nested(
    seat: &Seat,
    outer: &Seat,
    program: &str,
    rest: &[String],
) -> Result<ExitCode, String> {
    match seat.device() {
        Some(device) if outer.device().map(|outer| &outer.id) != Some(&device.id) => {
            let id = &device.id;
            Err(format!(
                "seat 안의 seat는 바깥 seat가 잡은 기기만 쓸 수 있습니다 (요청한 기기: {id}). 바깥 seat에 `--device {id}` 옵션을 붙이세요"
            ))
        }
        _ => Ok(exec(program, rest)),
    }
}

fn exec(program: &str, rest: &[String]) -> ExitCode {
    let err = Command::new(program).args(rest).exec();
    exit::spawn_failed(SEAT, program, &err)
}

fn forced_pressure(dir: &StateDir) -> Result<Option<Pressure>, String> {
    let Some(value) = env::var_os("MAITRED_PRESSURE").filter(|_| dir.overridden) else {
        return Ok(None);
    };
    [Pressure::Normal, Pressure::Warning, Pressure::Critical]
        .into_iter()
        .find(|pressure| value.to_str() == Some(pressure.as_str()))
        .map(Some)
        .ok_or_else(|| {
            format!(
                "MAITRED_PRESSURE는 normal, warning, critical 중 하나여야 합니다: {}",
                value.display()
            )
        })
}

fn system_memory() -> Result<SystemMemory, String> {
    SystemMemory::read().map_err(|err| err.to_string())
}

fn unix_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_secs())
}
