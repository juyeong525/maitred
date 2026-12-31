use std::process;

use super::config::Config;
use super::device::{self, Device, Power, Tools};
use super::state::{Borrowed, Locked, Mark, Records, Seat, StateDir};
use super::status::parked;
use super::{CLEAN, elapsed, holder_of, unix_now};
use crate::memory::ProcessId;

pub const TRIES: u32 = 3;
const REREAD: u64 = 30;

type Started<'a> = &'a dyn Fn(ProcessId, Option<&str>) -> Result<(), String>;

enum End {
    Gone,
    Idle,
    Failed(String),
    Unsettled(String),
}

#[derive(Clone, Copy)]
pub enum Sweeper<'a> {
    Clean,
    Seat(Option<&'a Device>),
}

pub struct Marked {
    record: Borrowed,
    reread: bool,
    taken: Option<Mark>,
}

pub fn claim(dir: &StateDir, seat: &Seat, tools: &Tools, say: fn(&str)) {
    let Some(held) = &seat.bundle.device else {
        return;
    };
    let device = &held.device;
    if device.form.row().is_none() {
        return;
    }
    match device::wait(device, None, tools, device::settled) {
        Ok(Power::On) => {}
        Ok(Power::Off) => {
            let borrowed = Borrowed {
                device: device.clone(),
                kind: seat.kind.clone(),
                memory: held.memory,
                since: unix_now(),
                owner: Some(seat.id),
                mark: None,
                tries: 0,
            };
            if let Err(err) = dir
                .lock()
                .and_then(|locked| locked.write_borrowed(&borrowed))
            {
                say(&err);
            }
        }
        Ok(Power::Changing) => say(&format!(
            "{} {}가 {}초 동안 켜지거나 꺼지는 중이라 seat가 끝나도 끄지 않습니다",
            device.form.label(),
            device.id,
            device::TIMEOUT.as_secs()
        )),
        Err(err) => say(&format!(
            "{} {}가 켜져 있는지 확인하지 못해 seat가 끝나도 끄지 않습니다: {err}",
            device.form.label(),
            device.id
        )),
    }
}

pub fn release(locked: &Locked, seat: &Seat) -> Result<(), String> {
    let Some(device) = seat.device() else {
        return Ok(());
    };
    let records = locked.load()?;
    match records
        .borrowed
        .into_iter()
        .find(|record| record.device == *device && record.owner != Some(seat.id))
    {
        Some(record) => locked.write_borrowed(&Borrowed {
            since: unix_now(),
            ..record
        }),
        None => Ok(()),
    }
}

pub fn due<'a>(
    records: &'a Records,
    idle: u64,
    now: u64,
    by: Sweeper<'a>,
) -> impl Iterator<Item = &'a Borrowed> {
    records
        .borrowed
        .iter()
        .filter(move |record| is_due(records, record, idle, now, by))
}

pub fn is_due(records: &Records, record: &Borrowed, idle: u64, now: u64, by: Sweeper) -> bool {
    holder_of(records, &record.device.id).is_none()
        && match (&record.mark, record.owner) {
            (Some(mark), _) => !mark.live() && (mark.closer.is_some() || by.rereads(record, now)),
            (None, Some(owner)) => records.seats.iter().all(|seat| seat.id != owner),
            (None, None) => now.saturating_sub(record.since) >= idle,
        }
}

pub fn given_up(record: &Borrowed) -> bool {
    record.tries >= TRIES
}

impl Sweeper<'_> {
    fn rereads(self, record: &Borrowed, now: u64) -> bool {
        match self {
            Self::Clean => true,
            Self::Seat(wanted) => {
                wanted == Some(&record.device) && now.saturating_sub(record.since) >= REREAD
            }
        }
    }
}

pub fn sweep(
    dir: &StateDir,
    idle: u64,
    tools: &Tools,
    me: ProcessId,
    by: Sweeper,
    say: fn(&str),
) -> Result<Vec<String>, String> {
    let marked = mark(&dir.lock()?, idle, me, by)?;
    settle(dir, marked, tools, me, say)
}

pub fn mark(locked: &Locked, idle: u64, me: ProcessId, by: Sweeper) -> Result<Vec<Marked>, String> {
    let records = locked.load()?;
    let mut marked = Vec::new();
    for record in due(&records, idle, unix_now(), by) {
        let reread = given_up(record);
        let taken = record.mark.clone();
        let record = Borrowed {
            mark: Some(Mark {
                closer: Some(me),
                tool: None,
                serial: taken.as_ref().and_then(|mark| mark.serial.clone()),
            }),
            tries: if reread {
                record.tries
            } else {
                record.tries + 1
            },
            ..record.clone()
        };
        locked.write_borrowed(&record)?;
        marked.push(Marked {
            record,
            reread,
            taken,
        });
    }
    Ok(marked)
}

pub fn settle(
    dir: &StateDir,
    marked: Vec<Marked>,
    tools: &Tools,
    me: ProcessId,
    say: fn(&str),
) -> Result<Vec<String>, String> {
    let mut failures = Vec::new();
    if marked.is_empty() {
        return Ok(failures);
    }
    let now = unix_now();
    let ends: Vec<(Marked, End)> = marked
        .into_iter()
        .map(|marked| {
            let record = &marked.record;
            let why = match record.owner {
                Some(_) => format!("{} 끝남", record.kind.task),
                None => format!("유휴 {}", elapsed(now.saturating_sub(record.since))),
            };
            let shut = !marked.reread
                && (record.owner.is_none() || !keeps(&record.device, &record.kind.task));
            let started = |tool, serial: Option<&str>| note(dir, &record.device, me, tool, serial);
            let end = close(
                &record.device,
                shut,
                marked.taken.as_ref(),
                &why,
                tools,
                &started,
                say,
            );
            (marked, end)
        })
        .collect();

    let locked = dir.lock()?;
    let records = locked.load()?;
    let now = unix_now();
    for (Marked { record, reread, .. }, end) in ends {
        let Some(current) = records.borrowed.iter().find(|current| {
            current.device == record.device
                && current
                    .mark
                    .as_ref()
                    .is_some_and(|mark| mark.closer == Some(me))
        }) else {
            continue;
        };
        let failed = matches!(end, End::Failed(_) | End::Unsettled(_));
        let (tries, owner, mark) = match end {
            End::Gone => {
                locked.remove_borrowed(&record.device)?;
                continue;
            }
            End::Idle if !reread => (0, None, None),
            End::Idle => (record.tries, None, None),
            End::Failed(err) => {
                failures.push(err);
                (record.tries, None, None)
            }
            End::Unsettled(err) => {
                failures.push(err);
                let mark = Mark {
                    closer: None,
                    tool: None,
                    serial: current.mark.as_ref().and_then(|mark| mark.serial.clone()),
                };
                (record.tries, record.owner, Some(mark))
            }
        };
        if failed && !reread && given_up(&record) {
            failures.push(format!(
                "{} {}를 {TRIES}번 끄지 못해 더는 관리하지 않습니다. 직접 끄세요",
                record.device.form.label(),
                record.device.id
            ));
        }
        locked.write_borrowed(&Borrowed {
            since: now,
            owner,
            mark,
            tries,
            ..record
        })?;
    }
    Ok(failures)
}

pub fn devices(delete: bool) -> bool {
    match borrowed(delete) {
        Ok(failures) => {
            for line in &failures {
                eprintln!("{CLEAN} {line}");
            }
            failures.is_empty()
        }
        Err(err) => {
            eprintln!("{CLEAN} {err}");
            false
        }
    }
}

fn borrowed(delete: bool) -> Result<Vec<String>, String> {
    let dir = StateDir::locate(CLEAN)?;
    let records = dir.read()?.scan()?.records;
    if records.borrowed.is_empty() {
        return Ok(Vec::new());
    }
    let config = Config::load(dir.config())?;
    if delete {
        let me = ProcessId::of(process::id()).ok_or("자기 프로세스를 읽지 못했습니다")?;
        let tools = Tools::locate(&dir);
        return sweep(&dir, config.idle, &tools, me, Sweeper::Clean, |line| {
            println!("{line}")
        });
    }
    let now = unix_now();
    let due: Vec<&Borrowed> = due(&records, config.idle, now, Sweeper::Clean)
        .filter(|record| !given_up(record))
        .collect();
    if due.is_empty() {
        println!("끌 기기 없음");
        return Ok(Vec::new());
    }
    println!("끌 기기 {}개", due.len());
    for record in due {
        println!("  {}", parked(record, &records, config.idle, now));
    }
    println!("끄려면 --delete");
    Ok(Vec::new())
}

fn note(
    dir: &StateDir,
    device: &Device,
    me: ProcessId,
    tool: ProcessId,
    serial: Option<&str>,
) -> Result<(), String> {
    let locked = dir.lock()?;
    let record = locked
        .load()?
        .borrowed
        .into_iter()
        .find(|record| {
            record.device == *device
                && record
                    .mark
                    .as_ref()
                    .is_some_and(|mark| mark.closer == Some(me))
        })
        .ok_or_else(|| {
            format!(
                "{} {}를 끄려던 표시가 사라졌습니다",
                device.form.label(),
                device.id
            )
        })?;
    locked.write_borrowed(&Borrowed {
        mark: Some(Mark {
            closer: Some(me),
            tool: Some(tool),
            serial: serial.map(str::to_owned),
        }),
        ..record
    })
}

fn keeps(device: &Device, task: &str) -> bool {
    device.form.row() == Some(task)
}

fn close(
    device: &Device,
    shut: bool,
    taken: Option<&Mark>,
    why: &str,
    tools: &Tools,
    started: Started,
    say: fn(&str),
) -> End {
    let name = format!("{} {}", device.form.label(), device.id);
    let failed = |err| End::Failed(format!("{name}를 끄지 못했습니다: {err}"));
    let unsettled = |seen: Result<Power, String>| {
        let why = match seen {
            Ok(_) => format!("{}초 안에 꺼지지 않았습니다", device::TIMEOUT.as_secs()),
            Err(err) => format!("꺼졌는지 확인하지 못했습니다: {err}"),
        };
        End::Unsettled(format!(
            "{name}가 {why}. 꺼진 것을 볼 때까지 seat에 넘기지 않습니다"
        ))
    };
    let sent = taken.and_then(|mark| mark.serial.as_deref());
    match device::wait(device, sent, tools, device::settled) {
        Ok(Power::Off) => return End::Gone,
        Ok(Power::On) if !shut => return End::Idle,
        Ok(Power::On) => {}
        Err(err) if taken.is_none() => return failed(err),
        seen => return unsettled(seen),
    }
    let serial = match device::serial(device, tools) {
        Ok(serial) => serial,
        Err(err) => return failed(err),
    };
    let serial = serial.as_deref();
    let result = device::shutdown(device, serial, tools, &|tool| started(tool, serial));
    let done: fn(Power) -> bool = match result {
        Ok(()) => |power| power == Power::Off,
        Err(_) => device::settled,
    };
    match (device::wait(device, serial, tools, done), result) {
        (Ok(Power::Off), _) => {
            say(&format!("{name}를 껐습니다 ({why})"));
            End::Gone
        }
        (Ok(Power::On), Err(err)) => failed(err),
        (seen, _) => unsettled(seen),
    }
}
