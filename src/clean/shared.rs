use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use super::disk::{self, Usage};
use super::{Findings, Reason, Skip, Target};

const GIB: u64 = 1 << 30;

struct SharedCache {
    name: &'static str,
    unit_dirs: &'static [&'static str],
    default_cap: u64,
}

const CACHES: [SharedCache; 4] = [
    SharedCache {
        name: "gradle",
        unit_dirs: &[".gradle/caches"],
        default_cap: 10 * GIB,
    },
    SharedCache {
        name: "swiftpm",
        unit_dirs: &[
            "Library/Caches/org.swift.swiftpm/repositories",
            "Library/Caches/org.swift.swiftpm/artifacts",
        ],
        default_cap: 10 * GIB,
    },
    SharedCache {
        name: "tuist",
        unit_dirs: &[".cache/tuist/Binaries"],
        default_cap: 10 * GIB,
    },
    SharedCache {
        name: "pnpm",
        unit_dirs: &["Library/pnpm/store"],
        default_cap: 10 * GIB,
    },
];

#[derive(Clone)]
pub struct Cap {
    name: &'static str,
    bytes: u64,
}

pub struct SharedUsage {
    pub name: &'static str,
    pub bytes: u64,
    pub cap: u64,
}

struct Unit {
    path: PathBuf,
    usage: Usage,
}

pub fn parse_cap(arg: &str) -> Result<Cap, String> {
    let (name, size) = arg
        .split_once('=')
        .ok_or_else(|| "NAME=SIZE 꼴이어야 합니다 (예: gradle=10G)".to_string())?;
    let cache = CACHES
        .iter()
        .find(|cache| cache.name == name)
        .ok_or_else(|| {
            let names: Vec<&str> = CACHES.iter().map(|cache| cache.name).collect();
            format!("모르는 공유 캐시 `{name}` (가능: {})", names.join(", "))
        })?;
    let bytes =
        parse_size(size).ok_or_else(|| format!("잘못된 크기 `{size}` (예: 512K, 300M, 2G)"))?;
    Ok(Cap {
        name: cache.name,
        bytes,
    })
}

fn parse_size(size: &str) -> Option<u64> {
    let last = size.len().checked_sub(1)?;
    let (digits, shift) = match size.as_bytes()[last].to_ascii_uppercase() {
        b'K' => (&size[..last], 10),
        b'M' => (&size[..last], 20),
        b'G' => (&size[..last], 30),
        _ => (size, 0),
    };
    digits.parse::<u64>().ok()?.checked_mul(1 << shift)
}

pub fn scan(home: &Path, caps: &[Cap], out: &mut Findings) {
    for cache in &CACHES {
        let cap = caps
            .iter()
            .rev()
            .find(|cap| cap.name == cache.name)
            .map_or(cache.default_cap, |cap| cap.bytes);
        let units = units(home, cache, out);
        let bytes = units.iter().map(|unit| unit.usage.bytes).sum();
        for unit in over_cap(units, cap) {
            out.targets.push(Target {
                path: unit.path,
                bytes: unit.usage.bytes,
                reason: Reason::OverCap {
                    cache: cache.name,
                    last_used: unit.usage.last_used,
                },
            });
        }
        out.shared.push(SharedUsage {
            name: cache.name,
            bytes,
            cap,
        });
    }
}

fn units(home: &Path, cache: &SharedCache, out: &mut Findings) -> Vec<Unit> {
    let mut units = Vec::new();
    for dir in cache.unit_dirs {
        let entries = match fs::read_dir(home.join(dir)) {
            Ok(entries) => entries,
            Err(err) if err.kind() == ErrorKind::NotFound => continue,
            Err(_) => {
                out.skip(Skip::Io);
                continue;
            }
        };
        for entry in entries {
            let unit = entry.and_then(|entry| {
                if entry.file_type()?.is_symlink() {
                    return Ok(None);
                }
                let path = entry.path();
                let usage = disk::usage(&path)?;
                Ok(Some(Unit { path, usage }))
            });
            match unit {
                Ok(Some(unit)) => units.push(unit),
                Ok(None) => {}
                Err(_) => out.skip(Skip::Io),
            }
        }
    }
    units
}

fn over_cap(mut units: Vec<Unit>, cap: u64) -> Vec<Unit> {
    units.sort_by(|a, b| {
        a.usage
            .last_used
            .cmp(&b.usage.last_used)
            .then_with(|| a.path.cmp(&b.path))
    });
    let mut total: u64 = units.iter().map(|unit| unit.usage.bytes).sum();
    let mut evicted = Vec::new();
    for unit in units {
        if total <= cap {
            break;
        }
        total -= unit.usage.bytes;
        evicted.push(unit);
    }
    evicted
}
