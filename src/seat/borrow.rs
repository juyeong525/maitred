use super::device::{self, Device, Tools};
use super::state::{Borrowed, Locked, Seat, StateDir};
use super::unix_now;

pub enum End {
    Gone,
    Idle,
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
        Some(held) if claimed => close(
            &held.device,
            keeps(&held.device, &seat.kind.task),
            &format!("{} 끝남", seat.kind.task),
            tools,
            say,
        ),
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
        End::Idle => locked.write_borrowed(&Borrowed {
            device: held.device.clone(),
            kind: seat.kind.clone(),
            memory: held.memory,
            since: now,
            owner: None,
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

fn keeps(device: &Device, task: &str) -> bool {
    device.form.row() == Some(task)
}

fn close(device: &Device, keep: bool, why: &str, tools: &Tools, say: fn(&str)) -> End {
    let name = format!("{} {}", device.form.label(), device.id);
    let closed = device::running(device, tools).and_then(|on| match (on, keep) {
        (false, _) => Ok(End::Gone),
        (true, true) => Ok(End::Idle),
        (true, false) => device::shutdown(device, tools).map(|()| {
            say(&format!("{name}를 껐습니다 ({why})"));
            End::Gone
        }),
    });
    closed.unwrap_or_else(|err| {
        say(&format!("{name}를 끄지 못했습니다: {err}"));
        End::Idle
    })
}
