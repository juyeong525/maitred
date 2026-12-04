use std::env;
use std::ffi::OsStr;
use std::fs;
use std::io;
use std::os::unix::ffi::OsStrExt;
use std::path::Path;
use std::process::{Command, Output};

use super::path_line;

pub enum Checkout {
    Registered,
    Unregistered,
    Unknown,
}

pub fn checkout(dir: &Path) -> Checkout {
    let Ok(out) = git(dir, &["rev-parse", "--show-toplevel"]) else {
        return Checkout::Unknown;
    };
    if !out.status.success() {
        return if String::from_utf8_lossy(&out.stderr).contains("not a git repository") {
            Checkout::Unregistered
        } else {
            Checkout::Unknown
        };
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

fn git(dir: &Path, args: &[&str]) -> io::Result<Output> {
    let mut command = Command::new("git");
    for (key, _) in env::vars_os() {
        if key.as_bytes().starts_with(b"GIT_") {
            command.env_remove(key);
        }
    }
    command
        .env("LC_ALL", "C")
        .arg("-C")
        .arg(dir)
        .args(args)
        .output()
}
