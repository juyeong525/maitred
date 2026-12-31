use std::collections::BTreeMap;
use std::path::Path;
use std::process::ExitCode;

use super::borrow::{Sweeper, given_up, is_due};
use super::config::Config;
use super::costs::Peak;
use super::device::{Device, Form};
use super::state::{Borrowed, Kind, Mark, Reason, Records, Scan, Seat, Stale, State, StateDir};
use super::{
    Wait, admit, ago, cost, elapsed, forced_pressure, holder_of, machine, project, seated,
    system_memory, unix_now, used,
};
use crate::json::Json;
use crate::memory::Pressure;
use crate::size;

const STATUS: &str = "maitred status:";
const QUEUE: &str = "maitred queue:";

pub fn status(json: bool) -> ExitCode {
    report(json).unwrap_or_else(|err| {
        eprintln!("{STATUS} {err}");
        ExitCode::FAILURE
    })
}

pub fn queue() -> ExitCode {
    list().unwrap_or_else(|err| {
        eprintln!("{QUEUE} {err}");
        ExitCode::FAILURE
    })
}

struct Row<'a> {
    task: &'a str,
    cost: Option<u64>,
    default: Option<u64>,
    peak: Option<&'a Peak>,
}

struct Report<'a> {
    config: &'a Config,
    total: u64,
    budget: u64,
    used: u64,
    pressure: Pressure,
    records: &'a Records,
    stale: &'a [Stale],
    waiters: Vec<(&'a Seat, Result<(), Wait>)>,
    machine: &'a str,
    project: &'a str,
    costs: Vec<Row<'a>>,
    now: u64,
}

fn report(json: bool) -> Result<ExitCode, String> {
    let (dir, config, total, pressure) = inputs(STATUS)?;
    let budget = config.budget(total);
    let (scan, costs) = {
        let reader = dir.read()?;
        (reader.scan()?, reader.costs()?)
    };
    let Scan { records, stale } = scan;
    let machine = machine(total)?;
    let project = project()?;

    let mut rows: BTreeMap<&str, (Option<u64>, Option<&Peak>)> = config
        .tasks()
        .map(|(task, default)| (task, (Some(default), None)))
        .collect();
    for (task, peak) in costs.peaks(&machine, &project) {
        rows.entry(task).or_default().1 = Some(peak);
    }
    let rows = rows
        .into_iter()
        .map(|(task, (default, peak))| Row {
            task,
            cost: default.map(|default| {
                let kind = Kind {
                    project: project.clone(),
                    task: task.to_owned(),
                };
                cost(&costs, &machine, &kind, default)
            }),
            default,
            peak,
        })
        .collect();

    let report = Report {
        config: &config,
        total,
        budget,
        used: used(&records),
        pressure,
        records: &records,
        stale: &stale,
        waiters: waiters(&records, pressure, budget),
        machine: &machine,
        project: &project,
        costs: rows,
        now: unix_now(),
    };
    if json {
        println!("{}", report.json());
    } else {
        report.print();
    }
    Ok(ExitCode::SUCCESS)
}

fn list() -> Result<ExitCode, String> {
    let (dir, config, total, pressure) = inputs(QUEUE)?;
    let records = dir.read()?.scan()?.records;
    let waiters = waiters(&records, pressure, config.budget(total));
    print_waiters(&waiters, unix_now());
    Ok(ExitCode::SUCCESS)
}

fn inputs(prefix: &'static str) -> Result<(StateDir, Config, u64, Pressure), String> {
    let dir = StateDir::locate(prefix)?;
    let config = Config::load(dir.config())?;
    let memory = system_memory()?;
    let pressure = forced_pressure(&dir)?.unwrap_or(memory.pressure);
    Ok((dir, config, memory.total, pressure))
}

fn waiters(records: &Records, pressure: Pressure, budget: u64) -> Vec<(&Seat, Result<(), Wait>)> {
    records
        .seats
        .iter()
        .filter(|seat| seat.state == State::Waiting)
        .map(|seat| (seat, admit(seat, records, pressure, budget)))
        .collect()
}

fn print_waiters(waiters: &[(&Seat, Result<(), Wait>)], now: u64) {
    if waiters.is_empty() {
        println!("대기 없음");
        return;
    }
    println!("대기 {}개", waiters.len());
    for (index, (seat, wait)) in waiters.iter().enumerate() {
        let reason = match wait {
            Ok(()) => "곧 들어감".to_owned(),
            Err(wait) => wait.to_string(),
        };
        println!(
            "{:>3}  {}  {}{}  {}  pid {}  {}  {reason}",
            index + 1,
            seat.kind.task,
            size::human(seat.bundle.memory),
            device(seat),
            elapsed(now.saturating_sub(seat.since)),
            seat.id.pid,
            short(&seat.kind.project)
        );
    }
}

impl Report<'_> {
    fn print(&self) {
        println!(
            "예산 {} = 메모리 {} - 평소 앱 {} - 여유 {}",
            size::human(self.budget),
            size::human(self.total),
            size::human(self.config.usual_apps),
            size::human(self.config.headroom)
        );
        println!(
            "사용 {}, 남음 {}, 압력 {}",
            size::human(self.used),
            size::human(self.budget.saturating_sub(self.used)),
            self.pressure.as_str()
        );
        let seated: Vec<&Seat> = seated(self.records).collect();
        if seated.is_empty() {
            println!("앉은 작업 없음");
        } else {
            println!("앉은 작업 {}개", seated.len());
        }
        for seat in seated {
            println!(
                "  {}  {}  {}  pid {}  {}{}",
                seat.kind.task,
                size::human(seat.bundle.memory),
                elapsed(self.now.saturating_sub(seat.since)),
                seat.id.pid,
                short(&seat.kind.project),
                device(seat)
            );
        }
        print_waiters(&self.waiters, self.now);
        let leftover = &self.records.leftover;
        if !leftover.is_empty() {
            println!("남은 데몬 {}개", leftover.len());
        }
        for item in leftover {
            println!(
                "  {}  {}  pid {}  {}  {}",
                item.daemon.name,
                size::human(item.footprint),
                item.daemon.id.pid,
                item.daemon.kind.task,
                short(&item.daemon.kind.project)
            );
        }
        let unheld: Vec<&Borrowed> = self.unheld().collect();
        if !unheld.is_empty() {
            println!("켜 둔 기기 {}개", unheld.len());
        }
        for record in unheld {
            println!(
                "  {}",
                parked(record, self.records, self.config.idle, self.now)
            );
        }
        println!("비용 ({})", short(self.project));
        for row in &self.costs {
            let cost = row.cost.map_or("모르는 작업".to_owned(), size::human);
            let peak = row.peak.map_or("기록 없음".to_owned(), |peak| {
                format!(
                    "기록 {}, {}",
                    size::human(peak.bytes),
                    ago(self.now.saturating_sub(peak.at))
                )
            });
            println!("  {}  {cost}  {peak}", row.task);
        }
        if !self.stale.is_empty() {
            println!("회수할 기록 {}개 (다음 seat가 지움)", self.stale.len());
        }
        for stale in self.stale {
            let reason = match stale.reason {
                Reason::Dead => "죽음",
                Reason::Unreadable => "읽을 수 없음",
            };
            println!("  {}  {reason}", stale.path.display());
        }
    }

    fn unheld(&self) -> impl Iterator<Item = &Borrowed> {
        self.records
            .borrowed
            .iter()
            .filter(|record| holder_of(self.records, &record.device.id).is_none())
    }

    fn json(&self) -> Json {
        let seats: Vec<Json> = seated(self.records)
            .map(|seat| seat_json(seat, self.now).into())
            .collect();
        let waiting: Vec<Json> = self
            .waiters
            .iter()
            .enumerate()
            .map(|(index, (seat, wait))| {
                let mut pairs = seat_json(seat, self.now);
                pairs.push(("position", (index as u64 + 1).into()));
                pairs.push(("blocked_by", wait.as_ref().err().map(Wait::label).into()));
                pairs.push((
                    "reason",
                    wait.as_ref().err().map(ToString::to_string).into(),
                ));
                pairs.into()
            })
            .collect();
        let daemons: Vec<Json> = self
            .records
            .leftover
            .iter()
            .map(|item| {
                vec![
                    ("pid", item.daemon.id.pid.into()),
                    ("name", item.daemon.name.as_str().into()),
                    ("project", item.daemon.kind.project.as_str().into()),
                    ("task", item.daemon.kind.task.as_str().into()),
                    ("footprint", item.footprint.into()),
                ]
                .into()
            })
            .collect();
        let held = seated(self.records).filter_map(|seat| {
            let held = seat.bundle.device.as_ref()?;
            let id = held.device.id.as_str();
            let managed = self
                .records
                .borrowed
                .iter()
                .any(|record| record.device.id == id && !given_up(record));
            Some(
                vec![
                    ("type", held.device.form.as_str().into()),
                    ("id", id.into()),
                    ("task", seat.kind.task.as_str().into()),
                    ("pid", Some(seat.id.pid).into()),
                    ("memory", held.memory.into()),
                    ("managed", managed.into()),
                    ("closing", false.into()),
                    ("idle", None::<u64>.into()),
                    ("tries", 0u32.into()),
                ]
                .into(),
            )
        });
        let unheld = self.unheld().map(|record| {
            vec![
                ("type", record.device.form.as_str().into()),
                ("id", record.device.id.as_str().into()),
                ("task", record.kind.task.as_str().into()),
                ("pid", None::<u32>.into()),
                ("memory", record.memory.into()),
                (
                    "managed",
                    (!given_up(record) || record.mark.is_some()).into(),
                ),
                ("closing", record.mark.is_some().into()),
                ("idle", Some(self.now.saturating_sub(record.since)).into()),
                ("tries", record.tries.into()),
            ]
            .into()
        });
        let devices: Vec<Json> = held.chain(unheld).collect();
        let tasks: Vec<Json> = self
            .costs
            .iter()
            .map(|row| {
                vec![
                    ("task", row.task.into()),
                    ("cost", row.cost.into()),
                    ("default", row.default.into()),
                    ("peak", row.peak.map(|peak| peak.bytes).into()),
                    ("peak_at", row.peak.map(|peak| peak.at).into()),
                    (
                        "peak_age",
                        row.peak.map(|peak| self.now.saturating_sub(peak.at)).into(),
                    ),
                ]
                .into()
            })
            .collect();
        let stale: Vec<Json> = self
            .stale
            .iter()
            .map(|stale| {
                let reason = match stale.reason {
                    Reason::Dead => "dead",
                    Reason::Unreadable => "unreadable",
                };
                vec![
                    ("path", stale.path.display().to_string().into()),
                    ("reason", reason.into()),
                ]
                .into()
            })
            .collect();
        vec![
            ("total", self.total.into()),
            ("usual_apps", self.config.usual_apps.into()),
            ("headroom", self.config.headroom.into()),
            ("budget", self.budget.into()),
            ("used", self.used.into()),
            ("free", self.budget.saturating_sub(self.used).into()),
            ("pressure", self.pressure.as_str().into()),
            ("seated", seats.into()),
            ("waiting", waiting.into()),
            ("daemons", daemons.into()),
            ("devices", devices.into()),
            (
                "costs",
                vec![
                    ("machine", self.machine.into()),
                    ("project", self.project.into()),
                    ("tasks", tasks.into()),
                ]
                .into(),
            ),
            ("stale", stale.into()),
        ]
        .into()
    }
}

fn seat_json(seat: &Seat, now: u64) -> Vec<(&'static str, Json)> {
    vec![
        ("task", seat.kind.task.as_str().into()),
        ("project", seat.kind.project.as_str().into()),
        ("dir", seat.dir.as_str().into()),
        ("cmd", seat.cmd.as_str().into()),
        (
            "device",
            seat.device().map(|device| device.id.as_str()).into(),
        ),
        ("memory", seat.bundle.memory.into()),
        ("pid", seat.id.pid.into()),
        ("since", seat.since.into()),
        ("age", now.saturating_sub(seat.since).into()),
    ]
}

pub fn parked(record: &Borrowed, records: &Records, idle: u64, now: u64) -> String {
    let age = now.saturating_sub(record.since);
    let mut plan = match &record.mark {
        Some(Mark {
            closer: Some(closer),
            ..
        }) if closer.alive() => format!("끄는 중 (pid {})", closer.pid),
        Some(Mark {
            tool: Some(tool), ..
        }) if tool.group_alive() => format!(
            "끄던 정리가 죽음, 남은 끄기 도구(pid {})가 끝나기를 기다림",
            tool.pid
        ),
        Some(Mark { closer: None, .. }) => {
            "꺼지는 중에서 멈춤, 이 기기를 기다리는 seat나 clean --delete가 다시 봄".to_owned()
        }
        Some(_) => "끄던 정리가 죽음, 다음 seat나 clean --delete가 상태를 다시 봄".to_owned(),
        None if given_up(record) => "관리 중단, 켜져 있음".to_owned(),
        None if record.owner.is_some() => {
            "켠 seat가 사라짐, 다음 seat나 clean --delete가 정리".to_owned()
        }
        None if is_due(records, record, idle, now, Sweeper::Clean) => {
            format!("유휴 {}, 다음 seat나 clean --delete가 끔", elapsed(age))
        }
        None => format!(
            "유휴 {}, {} 뒤 끔",
            elapsed(age),
            elapsed(idle.saturating_sub(age))
        ),
    };
    if record
        .mark
        .as_ref()
        .is_none_or(|mark| mark.closer.is_none())
        && record.tries > 0
    {
        plan += &format!(" (끄기 {}번 실패)", record.tries);
    }
    if let Some(Mark {
        closer: None,
        serial,
        ..
    }) = &record.mark
    {
        plan += &by_hand(&record.device, serial.as_deref());
    }
    format!(
        "{}  {}  {}  {}  {}  {plan}",
        record.device.form.label(),
        record.device.id,
        size::human(record.memory),
        record.kind.task,
        short(&record.kind.project)
    )
}

fn by_hand(device: &Device, serial: Option<&str>) -> String {
    match (device.form, serial) {
        (Form::Emulator, Some(serial)) => format!(". 직접 끄세요: adb -s {serial} emu kill"),
        (Form::Emulator, None) => ". 에뮬레이터를 직접 끄세요".to_owned(),
        _ => format!(". 직접 끄세요: xcrun simctl shutdown {}", device.id),
    }
}

fn device(seat: &Seat) -> String {
    seat.device()
        .map(|device| format!("  기기 {}", device.id))
        .unwrap_or_default()
}

pub(super) fn short(project: &str) -> &str {
    let path = Path::new(project);
    let path = if path.ends_with(".git") {
        path.parent().unwrap_or(path)
    } else {
        path
    };
    path.file_name()
        .and_then(|name| name.to_str())
        .unwrap_or(project)
}
