use std::process;

use super::config::Config;
use super::device::{self, Device, Tools};
use super::state::{Borrowed, Locked, Mark, Records, Seat, StateDir};
use super::status::parked;
use super::{CLEAN, elapsed, holder_of, unix_now};
use crate::memory::ProcessId;

pub const TRIES: u32 = 3;

enum End {
    Gone,
    Idle,
    Failed,
}

pub struct Marked {
    record: Borrowed,
    reread: bool,
}

pub fn claim(dir: &StateDir, seat: &Seat, tools: &Tools, say: fn(&str)) {
    let Some(held) = &seat.bundle.device else {
        return;
    };
    let device = &held.device;
    if device.form.row().is_none() {
        return;
    }
    match device::running(device, tools) {
        Ok(true) => {}
        Ok(false) => {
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

pub fn due(records: &Records, idle: u64, now: u64) -> impl Iterator<Item = &Borrowed> {
    records
        .borrowed
        .iter()
        .filter(move |record| is_due(records, record, idle, now))
}

pub fn is_due(records: &Records, record: &Borrowed, idle: u64, now: u64) -> bool {
    holder_of(records, &record.device.id).is_none()
        && match (record.mark, record.owner) {
            (Some(mark), _) => !mark.live(),
            (None, Some(owner)) => records.seats.iter().all(|seat| seat.id != owner),
            (None, None) => now.saturating_sub(record.since) >= idle,
        }
}

pub fn given_up(record: &Borrowed) -> bool {
    record.tries >= TRIES
}

pub fn sweep(
    dir: &StateDir,
    idle: u64,
    tools: &Tools,
    me: ProcessId,
    say: fn(&str),
) -> Result<Vec<String>, String> {
    let marked = mark(&dir.lock()?, idle, me)?;
    settle(dir, marked, tools, me, say)
}

pub fn mark(locked: &Locked, idle: u64, me: ProcessId) -> Result<Vec<Marked>, String> {
    let records = locked.load()?;
    let mut marked = Vec::new();
    for record in due(&records, idle, unix_now()) {
        let reread = given_up(record);
        let record = Borrowed {
            mark: Some(Mark {
                closer: me,
                tool: None,
            }),
            tries: if reread {
                record.tries
            } else {
                record.tries + 1
            },
            ..record.clone()
        };
        locked.write_borrowed(&record)?;
        marked.push(Marked { record, reread });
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
            let started = |tool| note(dir, &record.device, me, tool);
            let end =
                close(&record.device, shut, &why, tools, &started, say).unwrap_or_else(|err| {
                    failures.push(err);
                    End::Failed
                });
            (marked, end)
        })
        .collect();

    let locked = dir.lock()?;
    let records = locked.load()?;
    let now = unix_now();
    for (Marked { record, reread }, end) in ends {
        let mine = records.borrowed.iter().any(|current| {
            current.device == record.device && current.mark.is_some_and(|mark| mark.closer == me)
        });
        if !mine {
            continue;
        }
        let tries = match end {
            End::Gone => {
                locked.remove_borrowed(&record.device)?;
                continue;
            }
            End::Idle if !reread => 0,
            End::Idle => record.tries,
            End::Failed => {
                if !reread && given_up(&record) {
                    failures.push(format!(
                        "{} {}를 {TRIES}번 끄지 못해 더는 관리하지 않습니다. 직접 끄세요",
                        record.device.form.label(),
                        record.device.id
                    ));
                }
                record.tries
            }
        };
        locked.write_borrowed(&Borrowed {
            since: now,
            owner: None,
            mark: None,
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
        return sweep(&dir, config.idle, &tools, me, |line| println!("{line}"));
    }
    let now = unix_now();
    let due: Vec<&Borrowed> = due(&records, config.idle, now)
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

fn note(dir: &StateDir, device: &Device, me: ProcessId, tool: ProcessId) -> Result<(), String> {
    let locked = dir.lock()?;
    let record = locked
        .load()?
        .borrowed
        .into_iter()
        .find(|record| {
            record.device == *device && record.mark.is_some_and(|mark| mark.closer == me)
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
            closer: me,
            tool: Some(tool),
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
    why: &str,
    tools: &Tools,
    started: &dyn Fn(ProcessId) -> Result<(), String>,
    say: fn(&str),
) -> Result<End, String> {
    let name = format!("{} {}", device.form.label(), device.id);
    let failed = |err| format!("{name}를 끄지 못했습니다: {err}");
    if !device::running(device, tools).map_err(failed)? {
        return Ok(End::Gone);
    }
    if !shut {
        return Ok(End::Idle);
    }
    if let Err(err) = device::shutdown(device, tools, started)
        && device::running(device, tools) != Ok(false)
    {
        return Err(failed(err));
    }
    say(&format!("{name}를 껐습니다 ({why})"));
    Ok(End::Gone)
}
