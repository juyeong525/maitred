mod darwin;

use std::collections::HashMap;
use std::collections::hash_map::Entry;
use std::io;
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
    members: HashMap<u32, u64>,
    seen: usize,
}

impl ProcessTree {
    pub fn new(root: u32) -> Self {
        let members: HashMap<u32, u64> = darwin::rusage(root)
            .map(|usage| (root, usage.start))
            .into_iter()
            .collect();
        Self {
            seen: members.len(),
            members,
        }
    }

    pub fn seen(&self) -> usize {
        self.seen
    }

    pub fn sample(&mut self, elapsed: Duration) -> TreeSample {
        let mut pending: Vec<u32> = self.members.keys().copied().collect();
        let mut processes = Vec::new();
        while let Some(pid) = pending.pop() {
            let start = self.members[&pid];
            let Some(usage) = darwin::rusage(pid).filter(|usage| usage.start == start) else {
                self.members.remove(&pid);
                continue;
            };
            for child in darwin::child_pids(pid) {
                if let Entry::Vacant(slot) = self.members.entry(child)
                    && let Some(child_usage) = darwin::rusage(child)
                {
                    slot.insert(child_usage.start);
                    self.seen += 1;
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
    pub peak_upper: u64,
    pub leftover: TreeSample,
}

pub fn run(
    cmd: &mut Command,
    interval: Duration,
    mut on_sample: impl FnMut(&TreeSample),
) -> io::Result<Run> {
    let mut child = cmd.spawn()?;
    let start = Instant::now();
    let mut tree = ProcessTree::new(child.id());
    let mut samples = 0;
    let mut peak = TreeSample::default();
    let mut peak_upper = 0;
    let mut take_sample = |tree: &mut ProcessTree| {
        let sample = tree.sample(start.elapsed());
        on_sample(&sample);
        samples += 1;
        peak_upper = peak_upper.max(sample.lifetime_max());
        if sample.footprint() > peak.footprint() {
            peak = sample.clone();
        }
        sample
    };
    let status = loop {
        take_sample(&mut tree);
        if let Some(status) = child.try_wait()? {
            break status;
        }
        thread::sleep(interval);
    };
    let elapsed = start.elapsed();
    let leftover = take_sample(&mut tree);
    Ok(Run {
        status,
        elapsed,
        samples,
        seen: tree.seen(),
        peak,
        peak_upper,
        leftover,
    })
}

pub fn self_cpu_time() -> Duration {
    darwin::self_cpu_time()
}
