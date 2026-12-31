mod darwin;

use std::collections::HashMap;
use std::collections::hash_map::Entry;
use std::io;
use std::os::unix::process::CommandExt;
use std::process::{Child, Command, ExitStatus};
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

pub fn cores() -> io::Result<libc::c_int> {
    darwin::cores()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ProcessId {
    pub pid: u32,
    pub start: u64,
}

impl ProcessId {
    pub fn of(pid: u32) -> Option<Self> {
        darwin::rusage(pid).map(|usage| Self {
            pid,
            start: usage.start,
        })
    }

    pub fn footprint(self) -> Option<u64> {
        darwin::rusage(self.pid)
            .filter(|usage| usage.start == self.start)
            .map(|usage| usage.footprint)
    }

    pub fn alive(self) -> bool {
        self.footprint().is_some()
    }

    pub fn group_alive(self) -> bool {
        if darwin::group_pids(self.pid).is_empty() {
            return false;
        }
        darwin::rusage(self.pid).is_none_or(|usage| usage.start == self.start)
    }
}

#[derive(Debug, Clone)]
pub struct ProcessUsage {
    pub pid: u32,
    pub start: u64,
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
                start,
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

const KILL_AFTER: Duration = Duration::from_secs(10);

pub struct Running {
    child: Child,
    signals: darwin::Signals,
    start: Instant,
    tree: ProcessTree,
}

pub fn spawn(cmd: &mut Command) -> Result<Running, RunError> {
    let signals = darwin::Signals::catch();
    let child = cmd.process_group(0).spawn().map_err(RunError::Spawn)?;
    Ok(Running {
        start: Instant::now(),
        tree: ProcessTree::new(child.id()),
        child,
        signals,
    })
}

impl Running {
    pub fn group(&self) -> Option<ProcessId> {
        ProcessId::of(self.child.id())
    }

    pub fn wait(
        mut self,
        interval: Duration,
        mut on_sample: impl FnMut(&TreeSample),
    ) -> Result<Run, RunError> {
        let group = self.child.id();
        let start = self.start;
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
        let mut forwarded = None;
        let status = loop {
            take_sample(&mut self.tree);
            if self.signals.forward(group) {
                forwarded.get_or_insert_with(Instant::now);
            }
            if forwarded.is_some_and(|at| at.elapsed() >= KILL_AFTER) {
                darwin::kill_group(group);
            }
            match self.child.try_wait() {
                Ok(Some(status)) => break status,
                Ok(None) => thread::sleep(interval),
                Err(err) => {
                    darwin::kill_group(group);
                    let _ = self.child.wait();
                    return Err(RunError::Wait(err));
                }
            }
        };
        let elapsed = start.elapsed();
        let leftover = take_sample(&mut self.tree);
        Ok(Run {
            status,
            elapsed,
            samples,
            seen: self.tree.seen(),
            peak,
            peak_lifetime_max,
            leftover,
        })
    }
}

pub fn kill_group(group: u32) {
    darwin::kill_group(group);
}

pub fn self_cpu_time() -> Duration {
    darwin::self_cpu_time()
}
