mod shell;

use std::io::{self, Read, Write};
use std::process::ExitCode;

use crate::json::Json;
use shell::{Word, simple_commands};

const UNREAD: &str = "maitred 훅이 입력을 읽지 못해 이 명령이 빌드나 기기 명령인지 판정하지 않았습니다. \
    빌드나 기기 명령이라면 maitred seat를 거쳐 실행하세요.";
const WAIT: &str = "seat는 자리가 날 때까지 기다립니다. Bash 도구의 timeout을 넉넉히 주거나 \
    run_in_background로 실행하세요. 기다리는 이유는 maitred queue로 봅니다.";

const OUTSIDE: [&str; 14] = [
    "if", "then", "else", "elif", "do", "while", "until", "!", "{", "}", "exec", "command",
    "builtin", "time",
];
const SHELLS: [&str; 5] = ["sh", "bash", "zsh", "dash", "ksh"];

struct Wrapper {
    name: &'static str,
    value_flags: &'static [&'static str],
    assignments: bool,
    positionals: usize,
}

const WRAPPERS: [Wrapper; 11] = [
    Wrapper {
        name: "env",
        value_flags: &["-u", "-P", "-S"],
        assignments: true,
        positionals: 0,
    },
    Wrapper {
        name: "sudo",
        value_flags: &[
            "-u", "-g", "-C", "-h", "-p", "-U", "-r", "-t", "-D", "-R", "-T",
        ],
        assignments: true,
        positionals: 0,
    },
    Wrapper {
        name: "nohup",
        value_flags: &[],
        assignments: false,
        positionals: 0,
    },
    Wrapper {
        name: "nice",
        value_flags: &["-n"],
        assignments: false,
        positionals: 0,
    },
    Wrapper {
        name: "timeout",
        value_flags: &["-s", "-k"],
        assignments: false,
        positionals: 1,
    },
    Wrapper {
        name: "caffeinate",
        value_flags: &["-t", "-w"],
        assignments: false,
        positionals: 0,
    },
    Wrapper {
        name: "xcrun",
        value_flags: &[
            "--sdk",
            "-sdk",
            "--toolchain",
            "-toolchain",
            "-f",
            "--find",
            "-find",
        ],
        assignments: false,
        positionals: 0,
    },
    Wrapper {
        name: "arch",
        value_flags: &["-arch"],
        assignments: false,
        positionals: 0,
    },
    Wrapper {
        name: "xargs",
        value_flags: &["-I", "-J", "-L", "-n", "-P", "-E", "-R", "-s"],
        assignments: false,
        positionals: 0,
    },
    Wrapper {
        name: "script",
        value_flags: &["-t"],
        assignments: false,
        positionals: 1,
    },
    Wrapper {
        name: "time",
        value_flags: &[],
        assignments: false,
        positionals: 0,
    },
];

enum Gate {
    Pass,
    Seat(Option<String>),
}

struct Rule {
    programs: &'static [&'static str],
    task: &'static str,
    label: Option<&'static str>,
    gate: fn(&[&str]) -> Gate,
}

const RULES: [Rule; 5] = [
    Rule {
        programs: &["xcodebuild"],
        task: "ios-build",
        label: None,
        gate: xcodebuild,
    },
    Rule {
        programs: &["tuist"],
        task: "ios-build",
        label: None,
        gate: tuist,
    },
    Rule {
        programs: &["gradlew", "gradle"],
        task: "gradle-build",
        label: None,
        gate: gradle,
    },
    Rule {
        programs: &["emulator"],
        task: "android-emu",
        label: None,
        gate: emulator,
    },
    Rule {
        programs: &["simctl"],
        task: "ios-sim",
        label: Some("simctl boot"),
        gate: simctl,
    },
];

fn xcodebuild(args: &[&str]) -> Gate {
    const LOOKUPS: [&str; 9] = [
        "-version",
        "-list",
        "-showsdks",
        "-showBuildSettings",
        "-showdestinations",
        "-showTestPlans",
        "-help",
        "-usage",
        "-checkFirstLaunchStatus",
    ];
    if args.iter().any(|arg| LOOKUPS.contains(arg)) {
        return Gate::Pass;
    }
    let id = args
        .windows(2)
        .filter(|pair| pair[0] == "-destination")
        .find_map(|pair| {
            pair[1]
                .split(',')
                .find_map(|pair| pair.trim().strip_prefix("id="))
        });
    Gate::Seat(id.map(str::to_owned))
}

fn tuist(args: &[&str]) -> Gate {
    const BUILDS: [&str; 11] = [
        "build",
        "cache",
        "clean",
        "fetch",
        "generate",
        "graph",
        "install",
        "run",
        "scaffold",
        "test",
        "xcodebuild",
    ];
    match args.first() {
        Some(first) if BUILDS.contains(first) => Gate::Seat(None),
        _ => Gate::Pass,
    }
}

fn gradle(args: &[&str]) -> Gate {
    const LOOKUPS: [&str; 7] = [
        "--version",
        "-v",
        "--help",
        "-h",
        "-?",
        "--stop",
        "--status",
    ];
    if args.iter().any(|arg| LOOKUPS.contains(arg)) {
        Gate::Pass
    } else {
        Gate::Seat(None)
    }
}

fn emulator(args: &[&str]) -> Gate {
    let avd = args.iter().enumerate().find_map(|(at, arg)| {
        if *arg == "-avd" {
            args.get(at + 1).copied()
        } else {
            arg.strip_prefix('@')
        }
    });
    match avd {
        Some(avd) if !avd.is_empty() => Gate::Seat(Some(avd.to_owned())),
        _ => Gate::Pass,
    }
}

fn simctl(args: &[&str]) -> Gate {
    match args {
        ["boot", device, ..] => Gate::Seat(Some((*device).to_owned())),
        ["bootstatus", device, rest @ ..] if rest.contains(&"-b") => {
            Gate::Seat(Some((*device).to_owned()))
        }
        _ => Gate::Pass,
    }
}

struct Found {
    label: String,
    task: &'static str,
    device: Option<String>,
}

impl Found {
    fn seat(&self) -> String {
        match self.device.as_deref().and_then(device_word) {
            Some(device) => format!("maitred seat --device {device} {} -- ", self.task),
            None => format!("maitred seat {} -- ", self.task),
        }
    }
}

pub fn run() -> ExitCode {
    let mut input = String::new();
    let parsed = io::stdin()
        .read_to_string(&mut input)
        .ok()
        .and_then(|_| Json::parse(&input));
    let reply = match parsed {
        Some(json @ Json::Object(_)) => verdict(&json),
        _ => Some(Json::from(vec![("systemMessage", UNREAD.into())])),
    };
    if let Some(reply) = reply {
        let _ = writeln!(io::stdout(), "{reply}");
    }
    ExitCode::SUCCESS
}

fn verdict(input: &Json) -> Option<Json> {
    if input
        .get("tool_name")
        .is_some_and(|name| name.as_str() != Some("Bash"))
    {
        return None;
    }
    let command = input.get("tool_input")?.get("command")?.as_str()?;
    let mut offences: Vec<(usize, Found)> = simple_commands(command)
        .iter()
        .filter_map(|words| judge(words))
        .collect();
    if offences.is_empty() {
        return None;
    }
    offences.sort_by_key(|(at, _)| *at);
    offences.dedup_by_key(|(at, _)| *at);

    let mut labels: Vec<&str> = Vec::new();
    for (_, found) in &offences {
        if !labels.contains(&found.label.as_str()) {
            labels.push(&found.label);
        }
    }
    let mut seated = command.to_owned();
    for (at, found) in offences.iter().rev() {
        seated.insert_str(*at, &found.seat());
    }
    let reason = format!(
        "maitred: 빌드와 기기 명령은 maitred seat를 거쳐야 이 맥의 메모리 예산 안에서 줄을 섭니다\
         (막은 명령: {}). 아래 명령으로 다시 실행하세요.\n\n{seated}\n\n{WAIT}",
        labels.join(", ")
    );
    Some(Json::from(vec![(
        "hookSpecificOutput",
        Json::from(vec![
            ("hookEventName", "PreToolUse".into()),
            ("permissionDecision", "deny".into()),
            ("permissionDecisionReason", reason.into()),
        ]),
    )]))
}

fn judge(words: &[Word]) -> Option<(usize, Found)> {
    let mut rest = words;
    loop {
        let (first, tail) = rest.split_first()?;
        if is_assignment(&first.text) {
            rest = tail;
            continue;
        }
        if !OUTSIDE.contains(&first.text.as_str()) {
            break;
        }
        let flags = tail.iter().take_while(|word| is_flag(&word.text)).count();
        if first.text == "command"
            && tail[..flags]
                .iter()
                .any(|word| word.text.contains(['v', 'V']))
        {
            return None;
        }
        rest = &tail[flags..];
    }
    let at = rest.first()?.start;
    program(rest).map(|found| (at, found))
}

fn program(mut words: &[Word]) -> Option<Found> {
    loop {
        let (first, args) = words.split_first()?;
        let name = basename(&first.text);
        if name == "maitred" {
            return None;
        }
        if SHELLS.contains(&name) {
            return shell(args);
        }
        if name == "mise" {
            let exec = args
                .iter()
                .position(|word| word.text == "exec" || word.text == "x")?;
            let dashes = args[exec..].iter().position(|word| word.text == "--")?;
            words = &args[exec + dashes + 1..];
            continue;
        }
        if let Some(wrapper) = WRAPPERS.iter().find(|wrapper| wrapper.name == name) {
            words = wrapper.skip(args);
            continue;
        }
        let rule = RULES.iter().find(|rule| rule.programs.contains(&name))?;
        let args: Vec<&str> = args.iter().map(|word| word.text.as_str()).collect();
        return match (rule.gate)(&args) {
            Gate::Pass => None,
            Gate::Seat(device) => Some(Found {
                label: rule.label.unwrap_or(name).to_owned(),
                task: rule.task,
                device,
            }),
        };
    }
}

impl Wrapper {
    fn skip<'a>(&self, args: &'a [Word]) -> &'a [Word] {
        let mut at = 0;
        while let Some(word) = args.get(at) {
            let text = word.text.as_str();
            if text == "--" {
                at += 1;
                break;
            }
            if is_flag(text) {
                at += if self.value_flags.contains(&text) {
                    2
                } else {
                    1
                };
            } else if self.assignments && is_assignment(text) {
                at += 1;
            } else {
                break;
            }
        }
        args.get(at + self.positionals..).unwrap_or(&[])
    }
}

fn shell(args: &[Word]) -> Option<Found> {
    let mut at = 0;
    let mut command = false;
    while let Some(text) = args.get(at).map(|word| word.text.as_str()) {
        if text == "--" || text == "-" {
            at += 1;
            break;
        }
        let Some(group) = text
            .strip_prefix(['-', '+'])
            .filter(|group| !group.is_empty())
        else {
            break;
        };
        at += 1;
        if group.starts_with('-') {
            continue;
        }
        command |= text.starts_with('-') && group.contains('c');
        if group.contains(['o', 'O']) {
            at += 1;
        }
    }
    if !command {
        return program(args.get(at..)?);
    }
    simple_commands(&args.get(at)?.text)
        .iter()
        .filter_map(|words| judge(words))
        .min_by_key(|(at, _)| *at)
        .map(|(_, found)| found)
}

fn basename(word: &str) -> &str {
    word.rsplit('/').next().unwrap_or(word)
}

fn is_flag(text: &str) -> bool {
    text.len() > 1 && text.starts_with('-')
}

fn is_assignment(text: &str) -> bool {
    text.split_once('=').is_some_and(|(name, _)| {
        name.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_')
            && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
    })
}

fn device_word(text: &str) -> Option<String> {
    if text.contains("$(") || text.contains('`') {
        return None;
    }
    if text.contains('$') {
        return (!text.contains(['"', '\\'])).then(|| format!("\"{text}\""));
    }
    let plain = !text.is_empty()
        && text
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "._:@%+=,/-".contains(c));
    Some(if plain {
        text.to_owned()
    } else {
        format!("'{}'", text.replace('\'', r"'\''"))
    })
}
