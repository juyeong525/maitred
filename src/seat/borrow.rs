use std::process;

use super::config::Config;
use super::device::{self, Device, Tools};
use super::state::{Borrowed, Locked, Records, Seat, StateDir};
use super::status::parked;
use super::{CLEAN, elapsed, holder_of, unix_now};
use crate::memory::ProcessId;

pub const TRIES: u32 = 3;

pub enum End {
    Gone,
    Idle,
    Failed,
    Theirs,
}

pub fn claim(dir: &StateDir, seat: &Seat, tools: &Tools, say: fn(&str)) -> bool {
    let Some(held) = &seat.bundle.device else {
        return false;
    };
    let device = &held.device;
    if device.form.row().is_none() {
        return false;
    }
    match device::running(device, tools) {
        Ok(true) => false,
        Ok(false) => {
            let borrowed = Borrowed {
                device: device.clone(),
                kind: seat.kind.clone(),
                memory: held.memory,
                since: unix_now(),
                owner: Some(seat.id),
                closer: None,
                tries: 0,
            };
            match dir
                .lock()
                .and_then(|locked| locked.write_borrowed(&borrowed))
            {
                Ok(()) => true,
                Err(err) => {
                    say(&err);
                    false
                }
            }
        }
        Err(err) => {
            say(&format!(
                "{} {}가 켜져 있는지 확인하지 못해 seat가 끝나도 끄지 않습니다: {err}",
                device.form.label(),
                device.id
            ));
            false
        }
    }
}

pub fn end(seat: &Seat, claimed: bool, tools: &Tools, say: fn(&str)) -> End {
    match &seat.bundle.device {
        Some(held) if claimed => {
            let keep = keeps(&held.device, &seat.kind.task);
            let why = format!("{} 끝남", seat.kind.task);
            close(&held.device, keep, &why, tools, say).unwrap_or_else(|err| {
                say(&err);
                End::Failed
            })
        }
        _ => End::Theirs,
    }
}

pub fn release(locked: &Locked, seat: &Seat, end: End) -> Result<(), String> {
    let Some(held) = &seat.bundle.device else {
        return Ok(());
    };
    let now = unix_now();
    match end {
        End::Gone => locked.remove_borrowed(&held.device),
        End::Idle | End::Failed => locked.write_borrowed(&Borrowed {
            device: held.device.clone(),
            kind: seat.kind.clone(),
            memory: held.memory,
            since: now,
            owner: None,
            closer: None,
            tries: u32::from(matches!(end, End::Failed)),
        }),
        End::Theirs => {
            let records = locked.load()?;
            match records
                .borrowed
                .into_iter()
                .find(|record| record.device == held.device)
            {
                Some(record) => locked.write_borrowed(&Borrowed {
                    since: now,
                    ..record
                }),
                None => Ok(()),
            }
        }
    }
}

pub fn due(records: &Records, idle: u64, now: u64) -> impl Iterator<Item = &Borrowed> {
    records
        .borrowed
        .iter()
        .filter(move |record| is_due(records, record, idle, now))
}

pub fn is_due(records: &Records, record: &Borrowed, idle: u64, now: u64) -> bool {
    record.closer.is_none()
        && holder_of(records, &record.device.id).is_none()
        && match record.owner {
            Some(owner) => records.seats.iter().all(|seat| seat.id != owner),
            None => now.saturating_sub(record.since) >= idle,
        }
}

pub fn sweep(
    dir: &StateDir,
    idle: u64,
    tools: &Tools,
    me: ProcessId,
    say: fn(&str),
) -> Result<Vec<String>, String> {
    let (marked, mut failures) = mark(dir, idle, me)?;
    if marked.is_empty() {
        return Ok(failures);
    }
    let now = unix_now();
    let ends: Vec<(Borrowed, End)> = marked
        .into_iter()
        .map(|record| {
            let (keep, why) = match record.owner {
                Some(_) => (
                    keeps(&record.device, &record.kind.task),
                    format!("{} 끝남", record.kind.task),
                ),
                None => (
                    false,
                    format!("유휴 {}", elapsed(now.saturating_sub(record.since))),
                ),
            };
            let end = close(&record.device, keep, &why, tools, say).unwrap_or_else(|err| {
                failures.push(err);
                End::Failed
            });
            (record, end)
        })
        .collect();

    let locked = dir.lock()?;
    let records = locked.load()?;
    let now = unix_now();
    for (record, end) in ends {
        let mine = records
            .borrowed
            .iter()
            .any(|current| current.device == record.device && current.closer == Some(me));
        if !mine {
            continue;
        }
        match end {
            End::Gone => locked.remove_borrowed(&record.device)?,
            End::Idle | End::Theirs => locked.write_borrowed(&Borrowed {
                since: now,
                owner: None,
                closer: None,
                tries: 0,
                ..record
            })?,
            End::Failed => locked.write_borrowed(&Borrowed {
                since: now,
                owner: None,
                closer: None,
                ..record
            })?,
        }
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
    let due: Vec<&Borrowed> = due(&records, config.idle, now).collect();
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

fn mark(dir: &StateDir, idle: u64, me: ProcessId) -> Result<(Vec<Borrowed>, Vec<String>), String> {
    let locked = dir.lock()?;
    let records = locked.load()?;
    let mut marked = Vec::new();
    let mut dropped = Vec::new();
    for record in due(&records, idle, unix_now()) {
        let device = &record.device;
        if record.tries >= TRIES {
            locked.remove_borrowed(device)?;
            dropped.push(format!(
                "{} {}를 {TRIES}번 끄지 못해 더는 관리하지 않습니다. 직접 끄세요",
                device.form.label(),
                device.id
            ));
            continue;
        }
        let record = Borrowed {
            closer: Some(me),
            tries: record.tries + 1,
            ..record.clone()
        };
        locked.write_borrowed(&record)?;
        marked.push(record);
    }
    Ok((marked, dropped))
}

fn keeps(device: &Device, task: &str) -> bool {
    device.form.row() == Some(task)
}

fn close(
    device: &Device,
    keep: bool,
    why: &str,
    tools: &Tools,
    say: fn(&str),
) -> Result<End, String> {
    let name = format!("{} {}", device.form.label(), device.id);
    let failed = |err| format!("{name}를 끄지 못했습니다: {err}");
    if !device::running(device, tools).map_err(failed)? {
        return Ok(End::Gone);
    }
    if keep {
        return Ok(End::Idle);
    }
    device::shutdown(device, tools).map_err(failed)?;
    say(&format!("{name}를 껐습니다 ({why})"));
    Ok(End::Gone)
}
