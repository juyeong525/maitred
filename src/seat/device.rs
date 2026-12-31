use std::env;
use std::ffi::OsStr;
use std::fs;
use std::io::{self, ErrorKind, Write};
use std::iter;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{self, Command, Output, Stdio};
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

use super::state::StateDir;
use crate::json::Json;
use crate::memory::{self, ProcessId};

pub const TIMEOUT: Duration = Duration::from_secs(30);
const READ_EVERY: Duration = Duration::from_millis(200);
const GATE: &str = r#"read -r _ && exec "$0" "$@""#;

type Gate<'a> = &'a dyn Fn(ProcessId) -> Result<(), String>;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Form {
    Physical,
    Simulator,
    Emulator,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Power {
    On,
    Off,
    Changing,
}

#[derive(Clone, PartialEq, Eq)]
pub struct Device {
    pub form: Form,
    pub id: String,
}

pub struct Tools {
    xcrun: Vec<PathBuf>,
    adb: Vec<PathBuf>,
    emulator: Vec<PathBuf>,
}

#[derive(Clone, Copy)]
enum Platform {
    Ios,
    Android,
}

pub struct Connected {
    platform: Platform,
    id: String,
    alias: Option<String>,
    name: String,
}

pub struct Simulator {
    udid: String,
    pub available: bool,
    power: Power,
    pub runtime: String,
    pub last_used: Option<u64>,
}

impl Form {
    pub fn row(self) -> Option<&'static str> {
        match self {
            Self::Physical => None,
            Self::Simulator => Some("ios-sim"),
            Self::Emulator => Some("android-emu"),
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Physical => "physical",
            Self::Simulator => "simulator",
            Self::Emulator => "emulator",
        }
    }

    pub fn parse(text: &str) -> Option<Self> {
        [Self::Physical, Self::Simulator, Self::Emulator]
            .into_iter()
            .find(|form| form.as_str() == text)
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Physical => "실기기",
            Self::Simulator => "시뮬레이터",
            Self::Emulator => "에뮬레이터",
        }
    }
}

pub fn power(device: &Device, sent: Option<&str>, tools: &Tools) -> Result<Power, String> {
    match device.form {
        Form::Physical => Ok(Power::Off),
        Form::Simulator => Ok(simulators(tools)?
            .into_iter()
            .find(|sim| sim.udid == device.id)
            .map_or(Power::Off, |sim| sim.power)),
        Form::Emulator => {
            let text = match attached(&tools.adb) {
                Ok((text, false)) => text,
                Ok((_, true)) => return Ok(Power::Changing),
                Err(_) if sent.is_some() => return Ok(Power::Changing),
                Err(err) => return Err(err),
            };
            let mut power = Power::Off;
            for (serial, state) in listed(&text).filter_map(emulator) {
                match avd_name(&tools.adb, serial) {
                    Some(avd) if avd == device.id && state == "device" => return Ok(Power::On),
                    Some(avd) if avd == device.id => return Ok(Power::Changing),
                    None if sent == Some(serial) => power = Power::Changing,
                    _ => {}
                }
            }
            Ok(power)
        }
    }
}

pub fn wait(
    device: &Device,
    sent: Option<&str>,
    tools: &Tools,
    done: fn(Power) -> bool,
) -> Result<Power, String> {
    let deadline = Instant::now() + TIMEOUT;
    loop {
        let power = power(device, sent, tools)?;
        if done(power) || Instant::now() >= deadline {
            return Ok(power);
        }
        thread::sleep(READ_EVERY);
    }
}

pub fn settled(power: Power) -> bool {
    power != Power::Changing
}

pub fn serial(device: &Device, tools: &Tools) -> Result<Option<String>, String> {
    if device.form != Form::Emulator {
        return Ok(None);
    }
    let (text, _) = attached(&tools.adb)?;
    Ok(listed(&text)
        .filter_map(emulator)
        .map(|(serial, _)| serial)
        .find(|serial| avd_name(&tools.adb, serial).as_deref() == Some(device.id.as_str()))
        .map(str::to_owned))
}

pub fn shutdown(
    device: &Device,
    serial: Option<&str>,
    tools: &Tools,
    started: Gate,
) -> Result<(), String> {
    match (device.form, serial) {
        (Form::Simulator, _) => run(
            "xcrun",
            &tools.xcrun,
            &["simctl", "shutdown", device.id.as_str()].map(OsStr::new),
            Some(started),
        ),
        (Form::Emulator, Some(serial)) => run(
            "adb",
            &tools.adb,
            &["-s", serial, "emu", "kill"].map(OsStr::new),
            Some(started),
        ),
        _ => return Ok(()),
    }
    .map(drop)
}

pub fn find(requested: &str, tools: &Tools) -> Result<Device, String> {
    let found = |form| Device {
        form,
        id: requested.to_owned(),
    };
    let mut connected = Vec::new();
    let mut notes = Vec::new();
    match ios(tools) {
        Ok(phones) => {
            if let Some(phone) = phones.iter().find(|phone| phone.answers(requested)) {
                return Ok(Device {
                    form: Form::Physical,
                    id: phone.id.clone(),
                });
            }
            connected.extend(phones);
        }
        Err(problem) => notes.push(note("iOS 기기", &problem)),
    }
    match simulators(tools) {
        Ok(sims)
            if sims
                .iter()
                .any(|sim| sim.udid == requested && sim.available) =>
        {
            return Ok(found(Form::Simulator));
        }
        Ok(_) => {}
        Err(problem) => notes.push(note("iOS 시뮬레이터", &problem)),
    }
    match attached(&tools.adb) {
        Ok((text, _)) => {
            let phones: Vec<Connected> = listed(&text).filter_map(android_device).collect();
            if phones.iter().any(|phone| phone.answers(requested)) {
                return Ok(found(Form::Physical));
            }
            connected.extend(phones);
            if listed(&text)
                .filter_map(emulator)
                .any(|(serial, _)| serial == requested)
                && let Some(avd) = avd_name(&tools.adb, requested)
            {
                return Ok(Device {
                    form: Form::Emulator,
                    id: avd,
                });
            }
        }
        Err(problem) => notes.push(note("Android 기기", &problem)),
    }
    match avds(tools) {
        Ok(avds) if avds.iter().any(|avd| avd == requested) => return Ok(found(Form::Emulator)),
        Ok(_) => {}
        Err(problem) => notes.push(note("Android 에뮬레이터", &problem)),
    }
    Err(unknown(requested, &connected, &notes))
}

fn note(what: &str, problem: &str) -> String {
    format!("{what}를 확인하지 못했습니다: {problem}")
}

fn unknown(requested: &str, connected: &[Connected], notes: &[String]) -> String {
    let mut lines = vec![format!("찾지 못한 기기: {requested}")];
    if connected.is_empty() {
        lines.push("연결된 실기기 없음".to_owned());
    } else {
        lines.push("연결된 실기기:".to_owned());
        lines.extend(connected.iter().map(Connected::line));
    }
    lines.extend(notes.iter().map(|note| format!("참고: {note}")));
    lines.push(
        "실기기는 iOS UDID나 adb 시리얼, 시뮬레이터는 UDID(xcrun simctl list devices), 에뮬레이터는 AVD 이름(emulator -list-avds)으로 지정합니다"
            .to_owned(),
    );
    lines.join("\n")
}

impl Platform {
    fn as_str(self) -> &'static str {
        match self {
            Self::Ios => "iOS",
            Self::Android => "Android",
        }
    }
}

impl Connected {
    fn answers(&self, requested: &str) -> bool {
        self.id == requested || self.alias.as_deref() == Some(requested)
    }

    pub fn line(&self) -> String {
        format!(
            "  {:<7}  {}  {}",
            self.platform.as_str(),
            self.id,
            self.name
        )
    }
}

pub fn phones(tools: &Tools) -> Vec<Connected> {
    let mut phones = ios(tools).unwrap_or_default();
    if let Ok((text, _)) = attached(&tools.adb) {
        phones.extend(listed(&text).filter_map(android_device));
    }
    phones
}

pub fn xcode(tools: &Tools) -> Result<String, String> {
    let out = run(
        "xcrun",
        &tools.xcrun,
        &["xcodebuild", "-version"].map(OsStr::new),
        None,
    )?;
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .map(str::to_owned)
        .ok_or_else(|| "xcodebuild -version 출력이 비었음".to_owned())
}

impl Tools {
    pub fn locate(dir: &StateDir) -> Self {
        if let Some(root) =
            env::var_os("MAITRED_DEVICE_TOOLS").filter(|root| dir.overridden && !root.is_empty())
        {
            let root = PathBuf::from(root);
            return Self {
                xcrun: vec![root.join("xcrun")],
                adb: vec![root.join("adb")],
                emulator: vec![root.join("emulator")],
            };
        }
        let sdks: Vec<PathBuf> = [
            env::var_os("ANDROID_HOME").map(PathBuf::from),
            env::var_os("HOME").map(|home| PathBuf::from(home).join("Library/Android/sdk")),
        ]
        .into_iter()
        .flatten()
        .filter(|sdk| sdk.is_absolute())
        .collect();
        let sdk = |dir: &str, tool: &str| {
            iter::once(PathBuf::from(tool))
                .chain(sdks.iter().map(|sdk| sdk.join(dir).join(tool)))
                .collect()
        };
        Self {
            xcrun: vec![PathBuf::from("xcrun")],
            adb: sdk("platform-tools", "adb"),
            emulator: sdk("emulator", "emulator"),
        }
    }
}

fn ios(tools: &Tools) -> Result<Vec<Connected>, String> {
    let path = env::temp_dir().join(format!("maitred-devicectl-{}.json", process::id()));
    let mut args = ["devicectl", "list", "devices", "--quiet", "--json-output"]
        .map(OsStr::new)
        .to_vec();
    args.push(path.as_os_str());
    let text = run("xcrun", &tools.xcrun, &args, None).map(|_| fs::read_to_string(&path).ok());
    let _ = fs::remove_file(&path);
    let json = text?.as_deref().and_then(Json::parse);
    let entries = json
        .as_ref()
        .and_then(|json| json.get("result")?.get("devices")?.as_array())
        .ok_or("xcrun devicectl 출력을 읽지 못함")?;
    Ok(entries.iter().filter_map(ios_device).collect())
}

fn ios_device(entry: &Json) -> Option<Connected> {
    let [reality, udid, state, name] = match entry.get("properties") {
        Some(properties) => [
            ["hardware", "reality"],
            ["hardware", "udid"],
            ["connection", "state"],
            ["state", "name"],
        ]
        .map(|path| text(properties, &path)),
        None => [
            ["hardwareProperties", "reality"],
            ["hardwareProperties", "udid"],
            ["connectionProperties", "tunnelState"],
            ["deviceProperties", "name"],
        ]
        .map(|path| text(entry, &path)),
    };
    if reality != Some("physical") || state != Some("connected") {
        return None;
    }
    Some(Connected {
        platform: Platform::Ios,
        id: udid?.to_owned(),
        alias: text(entry, &["identifier"]).map(str::to_owned),
        name: name.unwrap_or_default().to_owned(),
    })
}

fn text<'a>(json: &'a Json, path: &[&str]) -> Option<&'a str> {
    path.iter()
        .try_fold(json, |json, key| json.get(key))?
        .as_str()
}

pub fn simulators(tools: &Tools) -> Result<Vec<Simulator>, String> {
    let out = run(
        "xcrun",
        &tools.xcrun,
        &["simctl", "list", "devices", "--json"].map(OsStr::new),
        None,
    )?;
    let json = String::from_utf8(out.stdout)
        .ok()
        .and_then(|text| Json::parse(&text));
    let Some(Json::Object(runtimes)) = json.as_ref().and_then(|json| json.get("devices")) else {
        return Err("xcrun simctl 출력을 읽지 못함".to_owned());
    };
    Ok(runtimes
        .iter()
        .filter_map(|(runtime, list)| Some((runtime, list.as_array()?)))
        .flat_map(|(runtime, list)| list.iter().filter_map(|entry| simulator(runtime, entry)))
        .collect())
}

fn simulator(runtime: &str, entry: &Json) -> Option<Simulator> {
    Some(Simulator {
        udid: text(entry, &["udid"])?.to_owned(),
        runtime: runtime
            .strip_prefix("com.apple.CoreSimulator.SimRuntime.")
            .unwrap_or(runtime)
            .to_owned(),
        last_used: text(entry, &["lastUsedAt"]).and_then(unix_time),
        available: matches!(entry.get("isAvailable"), Some(Json::Scalar(flag)) if flag == "true"),
        power: match text(entry, &["state"])? {
            "Booted" => Power::On,
            "Shutdown" => Power::Off,
            _ => Power::Changing,
        },
    })
}

fn unix_time(iso: &str) -> Option<u64> {
    let (date, time) = iso.strip_suffix('Z')?.split_once('T')?;
    let number = |part: Option<&str>| part?.parse::<i64>().ok();
    let mut date = date.splitn(3, '-');
    let (year, month, day) = (
        number(date.next())?,
        number(date.next())?,
        number(date.next())?,
    );
    let mut time = time.splitn(3, ':');
    let (hour, minute) = (number(time.next())?, number(time.next())?);
    let second = number(time.next()?.split('.').next())?;
    let year = if month <= 2 { year - 1 } else { year };
    let era = year.div_euclid(400);
    let of_era = year - era * 400;
    let of_year = (153 * ((month + 9) % 12) + 2) / 5 + day - 1;
    let days = era * 146_097 + of_era * 365 + of_era / 4 - of_era / 100 + of_year - 719_468;
    u64::try_from(days * 86_400 + hour * 3_600 + minute * 60 + second).ok()
}

fn attached(adb: &[PathBuf]) -> Result<(String, bool), String> {
    let out = run("adb", adb, &["devices", "-l"].map(OsStr::new), None)?;
    let started = [&out.stdout, &out.stderr].into_iter().any(|bytes| {
        String::from_utf8_lossy(bytes)
            .lines()
            .any(|line| line.starts_with("* daemon"))
    });
    let text =
        String::from_utf8(out.stdout).map_err(|_| "adb devices 출력을 읽지 못함".to_owned())?;
    Ok((text, started))
}

fn listed(text: &str) -> impl Iterator<Item = &str> {
    text.lines().filter(|line| !line.starts_with('*')).skip(1)
}

fn android_device(line: &str) -> Option<Connected> {
    let mut fields = line.split_whitespace();
    let serial = fields.next()?;
    if fields.next()? != "device" || serial.starts_with("emulator-") {
        return None;
    }
    Some(Connected {
        platform: Platform::Android,
        id: serial.to_owned(),
        alias: None,
        name: fields
            .find_map(|field| field.strip_prefix("model:"))
            .unwrap_or_default()
            .to_owned(),
    })
}

fn emulator(line: &str) -> Option<(&str, &str)> {
    let mut fields = line.split_whitespace();
    let serial = fields
        .next()
        .filter(|serial| serial.starts_with("emulator-"))?;
    Some((serial, fields.next().unwrap_or_default()))
}

fn avd_name(adb: &[PathBuf], serial: &str) -> Option<String> {
    let out = run(
        "adb",
        adb,
        &["-s", serial, "emu", "avd", "name"].map(OsStr::new),
        None,
    )
    .ok()?;
    let text = String::from_utf8(out.stdout).ok()?;
    text.lines().next().and_then(avd).map(str::to_owned)
}

pub fn avds(tools: &Tools) -> Result<Vec<String>, String> {
    let out = run(
        "emulator",
        &tools.emulator,
        &["-list-avds"].map(OsStr::new),
        None,
    )?;
    let text = String::from_utf8(out.stdout).map_err(|_| "emulator 출력을 읽지 못함")?;
    Ok(text.lines().filter_map(avd).map(str::to_owned).collect())
}

fn avd(line: &str) -> Option<&str> {
    let name = line.trim();
    let valid =
        !name.is_empty() && !name.contains(|c: char| c.is_whitespace() || c == '|' || c == '/');
    valid.then_some(name)
}

fn run(
    name: &str,
    candidates: &[PathBuf],
    args: &[&OsStr],
    gate: Option<Gate>,
) -> Result<Output, String> {
    for program in candidates {
        let out = match output(program, args, gate) {
            Ok(Some(out)) => out,
            Ok(None) => {
                return Err(format!("{name} {}초 안에 끝나지 않음", TIMEOUT.as_secs()));
            }
            Err(err) if err.kind() == ErrorKind::NotFound => continue,
            Err(err) => return Err(format!("{name}: {err}")),
        };
        if out.status.success() {
            return Ok(out);
        }
        let ended = out.status.code().map_or_else(
            || "시그널로 끝남".to_owned(),
            |code| format!("종료 코드 {code}"),
        );
        let stderr = String::from_utf8_lossy(&out.stderr);
        return Err(
            match stderr.lines().map(str::trim).rfind(|line| !line.is_empty()) {
                Some(line) => format!("{name} {ended}: {line}"),
                None => format!("{name} {ended}"),
            },
        );
    }
    Err(format!("{name} 없음"))
}

fn output(program: &Path, args: &[&OsStr], gate: Option<Gate>) -> io::Result<Option<Output>> {
    let mut command = match gate {
        None => Command::new(program),
        Some(_) if !installed(program) => return Err(ErrorKind::NotFound.into()),
        Some(_) => {
            let mut command = Command::new("/bin/sh");
            command.args(["-c", GATE]).arg(program);
            command
        }
    };
    let mut child = command
        .args(args)
        .stdin(if gate.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .process_group(0)
        .spawn()?;
    let group = child.id();
    if let Some(gate) = gate {
        let stdin = child.stdin.take();
        let opened = ProcessId::of(group)
            .ok_or_else(|| format!("{} 프로세스를 읽지 못함", program.display()))
            .and_then(gate);
        if let Err(err) = opened {
            drop(stdin);
            let _ = child.wait();
            return Err(io::Error::other(err));
        }
        if let Some(mut stdin) = stdin {
            let _ = stdin.write_all(b"\n");
        }
    }
    let (sender, receiver) = mpsc::channel();
    thread::spawn(move || sender.send(child.wait_with_output()));
    match receiver.recv_timeout(TIMEOUT) {
        Ok(out) => out.map(Some),
        Err(_) => {
            memory::kill_group(group);
            let _ = receiver.recv_timeout(TIMEOUT);
            Ok(None)
        }
    }
}

pub fn installed(program: &Path) -> bool {
    if program.components().nth(1).is_some() {
        return program.is_file();
    }
    env::var_os("PATH")
        .is_some_and(|path| env::split_paths(&path).any(|dir| dir.join(program).is_file()))
}
