use std::ffi::OsStr;
use std::fs;
use std::io::ErrorKind;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::process::Command;

use super::worktree::{Checkout, checkout};
use super::{Findings, Reason, Skip, volume_mounted};

pub fn scan(home: &Path, out: &mut Findings) {
    let entries = match fs::read_dir(home.join("Library/Developer/Xcode/DerivedData")) {
        Ok(entries) => entries,
        Err(err) if err.kind() == ErrorKind::NotFound => return,
        Err(_) => return out.skip(Skip::Io),
    };
    let mut dirs = Vec::new();
    for entry in entries {
        match entry {
            Ok(entry) => dirs.push(entry.path()),
            Err(_) => out.skip(Skip::Io),
        }
    }
    dirs.sort();
    for dir in dirs {
        match judge(&dir) {
            Ok(Some(reason)) => out.target(dir, reason),
            Ok(None) => {}
            Err(skip) => out.skip(skip),
        }
    }
}

fn judge(dir: &Path) -> Result<Option<Reason>, Skip> {
    let meta = fs::symlink_metadata(dir).map_err(|_| Skip::Io)?;
    let plist = dir.join("info.plist");
    if !meta.is_dir() || !plist.is_file() {
        return Err(Skip::NoMeta);
    }
    let workspace = workspace_path(&plist).ok_or(Skip::NoMeta)?;
    let root = project_dir(&workspace).ok_or(Skip::NoMeta)?;
    if !volume_mounted(root) {
        return Err(Skip::VolumeNotMounted);
    }
    match fs::metadata(root) {
        Ok(meta) if meta.is_dir() => {}
        Ok(_) => return Ok(Some(Reason::WorktreeMissing { workspace })),
        Err(err) if matches!(err.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory) => {
            return Ok(Some(Reason::WorktreeMissing { workspace }));
        }
        Err(_) => return Err(Skip::Io),
    }
    match checkout(root) {
        Checkout::Live => Ok(None),
        Checkout::Unregistered => Ok(Some(Reason::Unregistered {
            worktree: root.to_path_buf(),
        })),
        Checkout::Unknown => Err(Skip::GitFailed),
    }
}

fn project_dir(workspace: &Path) -> Option<&Path> {
    match workspace.extension() {
        Some(ext) if ext == "xcworkspace" || ext == "xcodeproj" => workspace.parent(),
        _ => Some(workspace),
    }
}

fn workspace_path(plist: &Path) -> Option<PathBuf> {
    let out = Command::new("/usr/bin/plutil")
        .args(["-extract", "WorkspacePath", "raw", "-o", "-"])
        .arg(plist)
        .output()
        .ok()?;
    let line = out.stdout.strip_suffix(b"\n").unwrap_or(&out.stdout);
    let path = out
        .status
        .success()
        .then(|| PathBuf::from(OsStr::from_bytes(line)))?;
    path.is_absolute().then_some(path)
}
