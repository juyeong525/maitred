use std::env;
use std::ffi::OsStr;
use std::fs;
use std::io;
use std::io::ErrorKind;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use super::{Findings, Reason, Skip, path_line, volume_mounted};

const CACHES: [(&str, &[&str]); 5] = [
    ("node_modules", &["package.json"]),
    ("Pods", &["Podfile"]),
    (
        "build",
        &["build.gradle", "build.gradle.kts", "pubspec.yaml"],
    ),
    (
        ".gradle",
        &[
            "settings.gradle",
            "settings.gradle.kts",
            "build.gradle",
            "build.gradle.kts",
        ],
    ),
    (".build", &["Package.swift"]),
];

pub enum Checkout {
    Registered,
    Unregistered,
    Unknown,
}

pub fn scan(roots: &[PathBuf], out: &mut Findings) {
    for root in roots {
        walk(root, out);
    }
}

fn walk(dir: &Path, out: &mut Findings) {
    match fs::symlink_metadata(dir.join(".git")) {
        Ok(meta) if meta.is_file() => match checkout(dir) {
            Checkout::Registered => {}
            Checkout::Unregistered => collect(dir, dir, out),
            Checkout::Unknown => out.skip(Skip::GitFailed),
        },
        Ok(_) => {}
        Err(err) if err.kind() == ErrorKind::NotFound => match subdirs(dir) {
            Ok(children) => children.iter().for_each(|child| walk(child, out)),
            Err(_) => out.skip(Skip::Io),
        },
        Err(_) => out.skip(Skip::Io),
    }
}

fn collect(worktree: &Path, dir: &Path, out: &mut Findings) {
    let Ok(children) = subdirs(dir) else {
        return out.skip(Skip::Io);
    };
    for child in children {
        if fs::symlink_metadata(child.join(".git")).is_ok() {
            walk(&child, out);
        } else if is_cache(&child) {
            let worktree = worktree.to_path_buf();
            out.target(child, Reason::Unregistered { worktree });
        } else {
            collect(worktree, &child, out);
        }
    }
}

fn is_cache(dir: &Path) -> bool {
    let (Some(name), Some(parent)) = (dir.file_name(), dir.parent()) else {
        return false;
    };
    CACHES.iter().any(|(cache, manifests)| {
        name == *cache && manifests.iter().any(|file| parent.join(file).is_file())
    })
}

fn subdirs(dir: &Path) -> io::Result<Vec<PathBuf>> {
    let mut dirs = Vec::new();
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        if entry.file_type()?.is_dir() {
            dirs.push(entry.path());
        }
    }
    dirs.sort();
    Ok(dirs)
}

pub fn checkout(dir: &Path) -> Checkout {
    let Ok(out) = git(dir, &["rev-parse", "--show-toplevel"]) else {
        return Checkout::Unknown;
    };
    if !out.status.success() {
        return outside_any_checkout(dir);
    }
    let Ok(top) = fs::canonicalize(path_line(&out.stdout)) else {
        return Checkout::Unknown;
    };
    let Ok(out) = git(&top, &["worktree", "list", "--porcelain"]) else {
        return Checkout::Unknown;
    };
    if !out.status.success() {
        return Checkout::Unknown;
    }
    let registered = out
        .stdout
        .split(|&byte| byte == b'\n')
        .filter_map(|line| line.strip_prefix(b"worktree "))
        .any(|path| fs::canonicalize(OsStr::from_bytes(path)).is_ok_and(|path| path == top));
    if registered {
        Checkout::Registered
    } else {
        Checkout::Unregistered
    }
}

fn outside_any_checkout(dir: &Path) -> Checkout {
    let Ok(dir) = fs::canonicalize(dir) else {
        return Checkout::Unknown;
    };
    for ancestor in dir.ancestors() {
        match fs::symlink_metadata(ancestor.join(".git")) {
            Err(err) if err.kind() == ErrorKind::NotFound => continue,
            Ok(meta) if meta.is_file() && gitdir_missing(ancestor) => {
                return Checkout::Unregistered;
            }
            _ => return Checkout::Unknown,
        }
    }
    Checkout::Unregistered
}

fn gitdir_missing(worktree: &Path) -> bool {
    let Ok(link) = fs::read_to_string(worktree.join(".git")) else {
        return false;
    };
    let Some(gitdir) = link.strip_prefix("gitdir: ") else {
        return false;
    };
    let gitdir = worktree.join(gitdir.trim_end());
    match fs::symlink_metadata(&gitdir) {
        Err(err) if err.kind() == ErrorKind::NotFound => volume_mounted(&gitdir),
        _ => false,
    }
}

fn git(dir: &Path, args: &[&str]) -> io::Result<Output> {
    let mut command = Command::new("git");
    for (key, _) in env::vars_os() {
        if key.as_bytes().starts_with(b"GIT_") {
            command.env_remove(key);
        }
    }
    command.arg("-C").arg(dir).args(args).output()
}
