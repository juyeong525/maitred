use std::env;
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::thread;
use std::time::{Duration, UNIX_EPOCH};

use super::config::{self, Config};
use super::device::{self, Tools};
use super::state::{Kind, StateDir};
use super::status::short;
use super::{ago, cost, machine, project, system_memory, take_seat, unix_now, used};
use crate::size;

const SETUP: &str = "maitred setup:";
const RECENT: u64 = 30 * 86_400;
const READS: usize = 3;
const SPACING: Duration = Duration::from_secs(5);
const MIB: u64 = 1 << 20;

#[derive(clap::Args)]
pub struct Args {
    /// 쓸 작업을 쉼표로 고른다 (예: ios-build,ios-sim). 없으면 최근 30일 사용 흔적으로 고른다
    #[arg(long = "use", value_name = "작업", value_delimiter = ',')]
    tasks: Option<Vec<String>>,
    /// config에 쓰지 않고 보고만 한다
    #[arg(long, conflicts_with = "measure")]
    dry_run: bool,
    /// 이 작업의 비용을 `--` 뒤 명령으로 잰다. seat처럼 줄을 서고 비용표에 기록한다
    #[arg(long, value_name = "작업", requires = "cmd")]
    measure: Option<String>,
    /// 비용을 잴 명령
    #[arg(last = true, requires = "measure")]
    cmd: Vec<String>,
}

struct Platform {
    build: &'static str,
    device: &'static str,
    build_name: &'static str,
    device_name: &'static str,
}

const PLATFORMS: [Platform; 2] = [
    Platform {
        build: "ios-build",
        device: "ios-sim",
        build_name: "iOS 빌드",
        device_name: "시뮬레이터",
    },
    Platform {
        build: "gradle-build",
        device: "android-emu",
        build_name: "Gradle 빌드",
        device_name: "에뮬레이터",
    },
];

struct Found {
    task: &'static str,
    installed: Option<String>,
    used: Option<(u64, &'static str)>,
}

struct Read {
    share: u64,
    counted: u64,
}

pub fn setup(args: Args) -> ExitCode {
    run(args).unwrap_or_else(|err| {
        eprintln!("{SETUP} {err}");
        ExitCode::FAILURE
    })
}

fn run(args: Args) -> Result<ExitCode, String> {
    let dir = StateDir::locate(SETUP)?;
    let mut config = Config::load(dir.config())?;
    for task in args.tasks.iter().flatten().chain(&args.measure) {
        config.cost(task)?;
    }
    let tools = Tools::locate(&dir);
    eprintln!(
        "{SETUP} 평소 앱 몫을 재려고 사용 중 메모리를 {}초 간격으로 {READS}번 읽습니다",
        SPACING.as_secs()
    );
    let reads = usual_apps(&dir)?;
    let home = env::var_os("HOME")
        .map(PathBuf::from)
        .filter(|home| home.is_absolute());
    let found = detect(&tools, home.as_deref());
    let now = unix_now();
    let mut chosen: Vec<String> = match &args.tasks {
        Some(tasks) => tasks.clone(),
        None => found
            .iter()
            .filter(|found| found.recent(now))
            .map(|found| found.task.to_owned())
            .collect(),
    };
    if let Some(task) = &args.measure
        && !chosen.contains(task)
    {
        chosen.push(task.clone());
    }

    let usual = reads
        .iter()
        .map(|read| read.share)
        .max()
        .unwrap_or(0)
        .div_ceil(MIB)
        * MIB;
    config.usual_apps = usual;
    let path = dir.config();
    let text = match fs::read_to_string(&path) {
        Ok(text) => text,
        Err(err) if err.kind() == ErrorKind::NotFound => String::new(),
        Err(err) => return Err(format!("{}: {err}", path.display())),
    };
    let updated = config::with_usual_apps(&text, usual);
    let saved = if args.dry_run {
        "--dry-run이라 config에 쓰지 않았습니다"
    } else if updated == text {
        "config에 이미 있습니다"
    } else {
        dir.save_config(&updated)?;
        "config에 썼습니다"
    };

    let measured = match &args.measure {
        Some(task) => Some(take_seat(task.clone(), None, &args.cmd)?),
        None => None,
    };

    let total = system_memory()?.total;
    let budget = config.budget(total);
    let machine = machine(total)?;
    let project = project()?;
    let costs = dir.read()?.costs()?;
    let priced = chosen
        .iter()
        .map(|task| {
            let default = config.cost(task)?;
            let kind = Kind {
                project: project.clone(),
                task: task.clone(),
            };
            let cost = cost(&costs, &machine, &kind, default);
            Ok((task.as_str(), cost, cost > default))
        })
        .collect::<Result<Vec<_>, String>>()?;

    println!(
        "쓸 작업 ({})",
        if args.tasks.is_some() {
            "--use로 고름"
        } else {
            "최근 30일 안에 쓴 흔적으로 고름. 바꾸려면 --use 작업,작업"
        }
    );
    for found in &found {
        let mark = if chosen.iter().any(|task| task == found.task) {
            'x'
        } else {
            ' '
        };
        println!("  [{mark}] {:<12}  {}", found.task, found.describe(now));
    }
    for task in chosen
        .iter()
        .filter(|task| !found.iter().any(|found| found.task == task.as_str()))
    {
        println!("  [x] {task:<12}  config의 작업");
    }
    let phones = device::phones(&tools);
    if !phones.is_empty() {
        println!(
            "연결된 실기기 {}대 (예산이 아니라 seat --device로 잠급니다)",
            phones.len()
        );
    }
    for phone in &phones {
        println!("{}", phone.line());
    }
    let later: Vec<&str> = ["flutter", "node"]
        .into_iter()
        .filter(|tool| device::installed(Path::new(tool)))
        .collect();
    if !later.is_empty() {
        println!("2차에서 다룰 도구: {}", later.join(", "));
    }

    let shares: Vec<String> = reads.iter().map(|read| size::human(read.share)).collect();
    print!(
        "평소 앱 몫 {} = 사용 중 메모리를 {}초 간격으로 {READS}번 읽은 값 {}의 최댓값",
        size::human(usual),
        SPACING.as_secs(),
        shares.join(", ")
    );
    match reads.iter().map(|read| read.counted).max() {
        Some(counted) if counted > 0 => println!(
            " (maitred가 이미 세는 남은 데몬과 켜 둔 기기 {}를 뺌)",
            size::human(counted)
        ),
        _ => println!(),
    }
    println!(
        "예산 {} = 메모리 {} - 평소 앱 {} - 여유 {}",
        size::human(budget),
        size::human(total),
        size::human(config.usual_apps),
        size::human(config.headroom)
    );
    println!("비용 ({})", short(&project));
    for &(task, cost, recorded) in &priced {
        println!(
            "  {task:<12}  {:>6}  {}  혼자 동시 {}{}",
            size::human(cost),
            if recorded { "기록" } else { "기본값" },
            fit(budget, 0, cost),
            unit(task)
        );
    }
    let over: Vec<&str> = priced
        .iter()
        .filter(|&&(_, cost, _)| cost > budget)
        .map(|&(task, ..)| task)
        .collect();
    if !over.is_empty() {
        println!(
            "예산보다 큰 작업: {} (앉은 작업이 없을 때만 혼자 들어갑니다)",
            over.join(", ")
        );
    }
    println!("이 맥: {}", headline(&priced, budget));
    println!(
        "{saved}: usual_apps = {}M ({})",
        usual / MIB,
        path.display()
    );
    let mut doubts = Vec::new();
    if usual > total / 2 {
        doubts.push(format!(
            "평소 앱 몫 {}가 메모리 {}의 절반을 넘습니다.",
            size::human(usual),
            size::human(total)
        ));
    }
    if !priced.is_empty() && priced.iter().all(|&(_, cost, _)| cost > budget) {
        doubts.push(format!(
            "예산 {}에 고른 작업이 하나도 들어가지 않습니다.",
            size::human(budget)
        ));
    }
    if !doubts.is_empty() {
        eprintln!(
            "{SETUP} 주의: {} 다른 빌드나 에이전트가 도는 동안 잰 값일 수 있습니다. 빌드와 에이전트가 모두 쉴 때 다시 실행하세요. --dry-run은 config에 쓰지 않고 숫자만 보여 줍니다",
            doubts.join(" ")
        );
    }
    Ok(measured.unwrap_or(ExitCode::SUCCESS))
}

fn usual_apps(dir: &StateDir) -> Result<Vec<Read>, String> {
    let fake = fake_used(dir)?;
    let mut reads = Vec::new();
    for index in 0..READS {
        if index > 0 && fake.is_none() {
            thread::sleep(SPACING);
        }
        let memory = match &fake {
            Some(list) => list[index],
            None => system_memory()?.used,
        };
        let records = dir.read()?.scan()?.records;
        if !records.seats.is_empty() {
            return Err(format!(
                "seat {}개가 돌거나 기다리는 동안에는 평소 앱 몫을 잴 수 없습니다. 끝난 뒤 다시 실행하세요 (maitred status)",
                records.seats.len()
            ));
        }
        let counted = used(&records);
        reads.push(Read {
            share: memory.saturating_sub(counted),
            counted,
        });
    }
    Ok(reads)
}

fn fake_used(dir: &StateDir) -> Result<Option<Vec<u64>>, String> {
    let Some(value) = env::var_os("MAITRED_USED_MEMORY").filter(|_| dir.overridden) else {
        return Ok(None);
    };
    value
        .to_str()
        .and_then(|text| {
            text.split(',')
                .map(|part| size::parse(part.trim()))
                .collect::<Option<Vec<u64>>>()
        })
        .filter(|list| list.len() == READS)
        .map(Some)
        .ok_or_else(|| {
            format!(
                "MAITRED_USED_MEMORY는 쉼표로 나눈 크기 {READS}개여야 합니다: {}",
                value.display()
            )
        })
}

fn detect(tools: &Tools, home: Option<&Path>) -> Vec<Found> {
    let under = |path: &str| home.map(|home| home.join(path));
    let newest_in =
        |path: &str, wanted: fn(&str) -> bool| under(path).and_then(|dir| newest(&dir, wanted));
    let sims = device::simulators(tools).unwrap_or_default();
    let sims: Vec<_> = sims.iter().filter(|sim| sim.available).collect();
    let mut runtimes: Vec<&str> = sims.iter().map(|sim| sim.runtime.as_str()).collect();
    runtimes.sort_unstable();
    runtimes.dedup();
    let sdk = env::var_os("ANDROID_HOME")
        .map(PathBuf::from)
        .filter(|sdk| sdk.is_absolute())
        .or_else(|| under("Library/Android/sdk"));
    let gradle: Vec<&str> = [
        under(".gradle")
            .is_some_and(|dir| dir.is_dir())
            .then_some("~/.gradle"),
        sdk.is_some_and(|sdk| sdk.is_dir()).then_some("Android SDK"),
        device::installed(Path::new("gradle")).then_some("gradle"),
    ]
    .into_iter()
    .flatten()
    .collect();
    let avds = device::avds(tools).unwrap_or_default();
    vec![
        Found {
            task: "ios-build",
            installed: device::xcode(tools).ok(),
            used: newest_in("Library/Developer/Xcode/DerivedData", |_| true)
                .map(|at| (at, "DerivedData")),
        },
        Found {
            task: "ios-sim",
            installed: (!sims.is_empty())
                .then(|| format!("시뮬레이터 {}대 ({})", sims.len(), runtimes.join(", "))),
            used: sims
                .iter()
                .filter_map(|sim| sim.last_used)
                .max()
                .map(|at| (at, "마지막 사용")),
        },
        Found {
            task: "gradle-build",
            installed: (!gradle.is_empty()).then(|| gradle.join(", ")),
            used: newest_in(".gradle/daemon", |_| true).map(|at| (at, "Gradle 데몬")),
        },
        Found {
            task: "android-emu",
            installed: (!avds.is_empty())
                .then(|| format!("AVD {}개 ({})", avds.len(), avds.join(", "))),
            used: newest_in(".android/avd", |name| name.ends_with(".avd"))
                .map(|at| (at, "AVD 폴더")),
        },
    ]
}

fn newest(dir: &Path, wanted: fn(&str) -> bool) -> Option<u64> {
    fs::read_dir(dir)
        .ok()?
        .flatten()
        .filter(|entry| entry.file_name().to_str().is_some_and(wanted))
        .filter_map(|entry| entry.metadata().ok()?.modified().ok())
        .filter_map(|time| time.duration_since(UNIX_EPOCH).ok())
        .map(|since| since.as_secs())
        .max()
}

impl Found {
    fn recent(&self, now: u64) -> bool {
        self.installed.is_some()
            && self
                .used
                .is_some_and(|(at, _)| now.saturating_sub(at) <= RECENT)
    }

    fn describe(&self, now: u64) -> String {
        let Some(installed) = &self.installed else {
            return "설치 안 됨".to_owned();
        };
        match self.used {
            Some((at, what)) => format!("{installed}, {what} {}", ago(now.saturating_sub(at))),
            None => format!("{installed}, 사용 흔적 없음"),
        }
    }
}

fn headline(priced: &[(&str, u64, bool)], budget: u64) -> String {
    let cost = |task: &str| {
        priced
            .iter()
            .find(|(chosen, ..)| *chosen == task)
            .map(|&(_, cost, _)| cost)
    };
    let mut parts = Vec::new();
    for platform in &PLATFORMS {
        let (build, device) = (platform.build_name, platform.device_name);
        parts.push(match (cost(platform.build), cost(platform.device)) {
            (Some(each), Some(held)) => {
                format!("{build} 동시 {}개 + {device} 1대", fit(budget, held, each))
            }
            (Some(each), None) => format!("{build} 동시 {}개", fit(budget, 0, each)),
            (None, Some(each)) => format!("{device} {}대", fit(budget, 0, each)),
            (None, None) => continue,
        });
    }
    for &(task, each, _) in priced.iter().filter(|(task, ..)| {
        !PLATFORMS
            .iter()
            .any(|platform| platform.build == *task || platform.device == *task)
    }) {
        parts.push(format!("{task} 동시 {}개", fit(budget, 0, each)));
    }
    if parts.is_empty() {
        return "고른 작업 없음".to_owned();
    }
    parts.join(", 또는 ")
}

fn fit(budget: u64, held: u64, cost: u64) -> u64 {
    (budget.saturating_sub(held) / cost).max(1)
}

fn unit(task: &str) -> &'static str {
    if PLATFORMS.iter().any(|platform| platform.device == task) {
        "대"
    } else {
        "개"
    }
}
