mod darwin;

use std::collections::HashMap;
use std::collections::hash_map::Entry;
use std::io;
use std::os::unix::process::CommandExt;
use std::process::{Command, ExitStatus};
use std::thread;
use std::time::{Duration, Instant};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pressure {
    Normal,
    Warning,
    Critical,
}

impl Pressure {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Normal => "normal",
            Self::Warning => "warning",
            Self::Critical => "critical",
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct SystemMemory {
    pub total: u64,
    pub used: u64,
    pub compressed: u64,
    pub swap_used: u64,
    pub swap_total: u64,
    pub pressure: Pressure,
    pub available_percent: u8,
}

impl SystemMemory {
    pub fn read() -> io::Result<Self> {
        darwin::system_memory()
    }
}

#[derive(Debug, Clone)]
pub struct ProcessUsage {
    pub pid: u32,
    pub name: String,
    pub footprint: u64,
    pub lifetime_max: u64,
    pub resident: u64,
}

#[derive(Debug, Clone, Default)]
pub struct TreeSample {
    pub elapsed: Duration,
    pub processes: Vec<ProcessUsage>,
}

impl TreeSample {
    pub fn footprint(&self) -> u64 {
        self.processes.iter().map(|p| p.footprint).sum()
    }

    pub fn lifetime_max(&self) -> u64 {
        self.processes.iter().map(|p| p.lifetime_max).sum()
    }

    pub fn resident(&self) -> u64 {
        self.processes.iter().map(|p| p.resident).sum()
    }
}

pub struct ProcessTree {
    group: u32,
    members: HashMap<u32, u64>,
    seen: usize,
}

impl ProcessTree {
    pub fn new(root: u32) -> Self {
        let mut tree = Self {
            group: root,
            members: HashMap::new(),
            seen: 0,
        };
        tree.admit(root);
        tree
    }

    fn admit(&mut self, pid: u32) -> bool {
        let Entry::Vacant(slot) = self.members.entry(pid) else {
            return false;
        };
        let Some(usage) = darwin::rusage(pid) else {
            return false;
        };
        slot.insert(usage.start);
        self.seen += 1;
        true
    }

    pub fn seen(&self) -> usize {
        self.seen
    }

    pub fn sample(&mut self, elapsed: Duration) -> TreeSample {
        for pid in darwin::group_pids(self.group) {
            self.admit(pid);
        }
        let mut pending: Vec<u32> = self.members.keys().copied().collect();
        let mut processes = Vec::new();
        while let Some(pid) = pending.pop() {
            let start = self.members[&pid];
            let Some(usage) = darwin::rusage(pid).filter(|usage| usage.start == start) else {
                self.members.remove(&pid);
                continue;
            };
            for child in darwin::child_pids(pid) {
                if self.admit(child) {
                    pending.push(child);
                }
            }
            processes.push(ProcessUsage {
                pid,
                name: darwin::name(pid).unwrap_or_else(|| "?".to_owned()),
                footprint: usage.footprint,
                lifetime_max: usage.lifetime_max,
                resident: usage.resident,
            });
        }
        TreeSample { elapsed, processes }
    }
}

pub struct Run {
    pub status: ExitStatus,
    pub elapsed: Duration,
    pub samples: usize,
    pub seen: usize,
    pub peak: TreeSample,
    pub peak_lifetime_max: u64,
    pub leftover: TreeSample,
}

pub enum RunError {
    Spawn(io::Error),
    Wait(io::Error),
}

pub fn run(
    cmd: &mut Command,
    interval: Duration,
    mut on_sample: impl FnMut(&TreeSample),
) -> Result<Run, RunError> {
    let signals = darwin::Signals::catch();
    let mut child = cmd.process_group(0).spawn().map_err(RunError::Spawn)?;
    let start = Instant::now();
    let mut tree = ProcessTree::new(child.id());
    let mut samples = 0;
    let mut peak = TreeSample::default();
    let mut peak_lifetime_max = 0;
    let mut take_sample = |tree: &mut ProcessTree| {
        let sample = tree.sample(start.elapsed());
        on_sample(&sample);
        samples += 1;
        peak_lifetime_max = peak_lifetime_max.max(sample.lifetime_max());
        if sample.footprint() > peak.footprint() {
            peak = sample.clone();
        }
        sample
    };
    let status = loop {
        take_sample(&mut tree);
        signals.forward(child.id());
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) => thread::sleep(interval),
            Err(err) => {
                darwin::kill_group(child.id());
                let _ = child.wait();
                return Err(RunError::Wait(err));
            }
        }
    };
    let elapsed = start.elapsed();
    let leftover = take_sample(&mut tree);
    Ok(Run {
        status,
        elapsed,
        samples,
        seen: tree.seen(),
        peak,
        peak_lifetime_max,
        leftover,
    })
}

pub fn self_cpu_time() -> Duration {
    darwin::self_cpu_time()
}
