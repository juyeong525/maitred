mod derived_data;
mod disk;
mod shared;
mod worktree;

use std::collections::BTreeMap;
use std::env;
use std::ffi::OsStr;
use std::fmt;
use std::fs;
use std::io::ErrorKind;
use std::os::unix::ffi::OsStrExt;
use std::path::{Component, Path, PathBuf};
use std::process::ExitCode;
use std::time::SystemTime;

#[derive(clap::Args)]
pub struct Args {
    /// 미리보기 대신 대상을 실제로 지운다
    #[arg(long)]
    delete: bool,
    /// git에서 해제된 워크트리를 찾을 폴더 (여러 번 지정 가능)
    #[arg(long, value_name = "DIR", value_parser = existing_dir)]
    root: Vec<PathBuf>,
    /// 공유 캐시 크기 상한, 예: gradle=10G (여러 번 지정 가능)
    #[arg(long, value_name = "NAME=SIZE", value_parser = shared::parse_cap)]
    cap: Vec<shared::Cap>,
}

fn existing_dir(arg: &str) -> Result<PathBuf, String> {
    match fs::canonicalize(arg) {
        Ok(path) if path.is_dir() => Ok(path),
        _ => Err("폴더가 아닙니다".to_string()),
    }
}

struct Target {
    path: PathBuf,
    bytes: u64,
    reason: Reason,
}

enum Reason {
    WorktreeMissing {
        workspace: PathBuf,
    },
    Unregistered {
        worktree: PathBuf,
    },
    OverCap {
        cache: &'static str,
        last_used: SystemTime,
    },
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Skip {
    NoMeta,
    VolumeNotMounted,
    GitFailed,
    Io,
}

#[derive(Default)]
struct Findings {
    targets: Vec<Target>,
    skipped: BTreeMap<Skip, usize>,
    shared: Vec<shared::SharedUsage>,
}

impl Findings {
    fn target(&mut self, path: PathBuf, reason: Reason) {
        if self.targets.iter().any(|target| target.path == path) {
            return;
        }
        match disk::usage(&path) {
            Ok(usage) => self.targets.push(Target {
                path,
                bytes: usage.bytes,
                reason,
            }),
            Err(_) => self.skip(Skip::Io),
        }
    }

    fn skip(&mut self, skip: Skip) {
        *self.skipped.entry(skip).or_default() += 1;
    }
}

pub fn run(args: Args) -> ExitCode {
    let Some(home) = env::var_os("HOME")
        .map(PathBuf::from)
        .filter(|home| home.is_absolute())
    else {
        eprintln!("maitred clean: HOME이 설정되지 않았습니다");
        return ExitCode::FAILURE;
    };
    let mut findings = Findings::default();
    derived_data::scan(&home, &mut findings);
    worktree::scan(&args.root, &mut findings);
    shared::scan(&home, &args.cap, &mut findings);
    report(&findings);
    if args.delete {
        delete(&findings.targets)
    } else {
        if !findings.targets.is_empty() {
            println!("지우려면 --delete");
        }
        ExitCode::SUCCESS
    }
}

fn report(findings: &Findings) {
    let total: u64 = findings.targets.iter().map(|target| target.bytes).sum();
    if findings.targets.is_empty() {
        println!("지울 대상 없음");
    } else {
        println!(
            "지울 대상 {}개 ({})",
            findings.targets.len(),
            disk::human(total)
        );
    }
    for target in &findings.targets {
        println!(
            "  {:>7}  {}  {}",
            disk::human(target.bytes),
            target.path.display(),
            target.reason
        );
    }
    println!("공유 캐시 (현재 / 상한)");
    for cache in &findings.shared {
        println!(
            "  {:<8} {} / {}",
            cache.name,
            disk::human(cache.bytes),
            disk::human(cache.cap)
        );
    }
    if !findings.skipped.is_empty() {
        let counts: Vec<String> = findings
            .skipped
            .iter()
            .map(|(skip, count)| format!("{skip} {count}개"))
            .collect();
        println!("건너뜀: {}", counts.join(", "));
    }
}

fn delete(targets: &[Target]) -> ExitCode {
    let mut deleted = 0;
    let mut freed = 0;
    let mut failed = false;
    for target in targets {
        let removed = match fs::symlink_metadata(&target.path) {
            Ok(meta) if meta.is_dir() => fs::remove_dir_all(&target.path),
            Ok(_) => fs::remove_file(&target.path),
            Err(err) => Err(err),
        };
        match removed {
            Ok(()) => {
                deleted += 1;
                freed += target.bytes;
            }
            Err(err) if err.kind() == ErrorKind::NotFound => {}
            Err(err) => {
                eprintln!(
                    "maitred clean: {} 지우지 못했습니다: {err}",
                    target.path.display()
                );
                failed = true;
            }
        }
    }
    if deleted > 0 {
        println!("{deleted}개를 지웠습니다 ({})", disk::human(freed));
    }
    if failed {
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    }
}

fn path_line(stdout: &[u8]) -> PathBuf {
    PathBuf::from(OsStr::from_bytes(
        stdout.strip_suffix(b"\n").unwrap_or(stdout),
    ))
}

fn volume_mounted(path: &Path) -> bool {
    let mut parts = path.components();
    match (parts.next(), parts.next(), parts.next()) {
        (
            Some(Component::RootDir),
            Some(Component::Normal(top)),
            Some(Component::Normal(volume)),
        ) if top == "Volumes" => Path::new("/Volumes").join(volume).exists(),
        _ => true,
    }
}

impl fmt::Display for Reason {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self {
            Reason::WorktreeMissing { workspace } => {
                write!(f, "워크트리 없음: {}", workspace.display())
            }
            Reason::Unregistered { worktree } => {
                write!(f, "git에서 해제됨: {}", worktree.display())
            }
            Reason::OverCap { cache, last_used } => {
                let days = SystemTime::now()
                    .duration_since(*last_used)
                    .map_or(0, |age| age.as_secs() / 86_400);
                write!(f, "{cache} 상한 초과, {days}일 전 사용")
            }
        }
    }
}

impl fmt::Display for Skip {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str(match self {
            Skip::NoMeta => "메타 없음",
            Skip::VolumeNotMounted => "볼륨 미장착",
            Skip::GitFailed => "git 실패",
            Skip::Io => "읽기 오류",
        })
    }
}
