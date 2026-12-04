use std::collections::HashSet;
use std::fs;
use std::io;
use std::os::unix::fs::MetadataExt;
use std::path::Path;
use std::time::SystemTime;

pub struct Usage {
    pub bytes: u64,
    pub last_used: SystemTime,
}

pub fn usage(root: &Path) -> io::Result<Usage> {
    let root_meta = fs::symlink_metadata(root)?;
    if !root_meta.is_dir() {
        return Ok(Usage {
            bytes: root_meta.blocks() * 512,
            last_used: root_meta.accessed()?.max(root_meta.modified()?),
        });
    }
    let mut bytes = root_meta.blocks() * 512;
    let mut last_used = None;
    let mut linked = HashSet::new();
    let mut dirs = vec![root.to_path_buf()];
    while let Some(dir) = dirs.pop() {
        for entry in fs::read_dir(&dir)? {
            let entry = entry?;
            let meta = entry.metadata()?;
            if meta.is_dir() {
                dirs.push(entry.path());
            } else {
                last_used = last_used.max(Some(meta.accessed()?.max(meta.modified()?)));
                if meta.nlink() > 1 && !linked.insert((meta.dev(), meta.ino())) {
                    continue;
                }
            }
            bytes += meta.blocks() * 512;
        }
    }
    let last_used = match last_used {
        Some(time) => time,
        None => root_meta.modified()?,
    };
    Ok(Usage { bytes, last_used })
}

pub fn human(bytes: u64) -> String {
    const UNITS: [&str; 4] = ["K", "M", "G", "T"];
    if bytes < 1024 {
        return format!("{bytes}B");
    }
    let mut value = bytes as f64 / 1024.0;
    let mut unit = 0;
    while value >= 1024.0 && unit + 1 < UNITS.len() {
        value /= 1024.0;
        unit += 1;
    }
    format!("{value:.1}{}", UNITS[unit])
}
