use std::env;
use std::ffi::OsStr;
use std::fs;
use std::io::ErrorKind;
use std::iter;
use std::path::PathBuf;
use std::process::{self, Command, Stdio};

use super::state::StateDir;
use crate::json::Json;

#[derive(Clone, Copy)]
enum Platform {
    Ios,
    Android,
}

struct Device {
    platform: Platform,
    id: String,
    alias: Option<String>,
    name: String,
}

struct Tools {
    xcrun: Vec<PathBuf>,
    adb: Vec<PathBuf>,
}

pub fn find(requested: &str, dir: &StateDir) -> Result<String, String> {
    let tools = Tools::locate(dir);
    let mut connected = Vec::new();
    let mut notes = Vec::new();
    for platform in [Platform::Ios, Platform::Android] {
        match platform.connected(&tools) {
            Ok(devices) => {
                if let Some(device) = devices.iter().find(|device| device.answers(requested)) {
                    return Ok(device.id.clone());
                }
                connected.extend(devices);
            }
            Err(problem) => notes.push(format!(
                "{} 기기를 확인하지 못했습니다: {problem}",
                platform.as_str()
            )),
        }
    }
    Err(unknown(requested, &connected, &notes))
}

fn unknown(requested: &str, connected: &[Device], notes: &[String]) -> String {
    let mut lines = vec![format!("연결된 실기기에서 찾지 못한 기기: {requested}")];
    if connected.is_empty() {
        lines.push("연결된 실기기 없음".to_owned());
    } else {
        lines.push("연결된 실기기:".to_owned());
        lines.extend(connected.iter().map(|device| {
            format!(
                "  {:<7}  {}  {}",
                device.platform.as_str(),
                device.id,
                device.name
            )
        }));
    }
    lines.extend(notes.iter().map(|note| format!("참고: {note}")));
    lines.push(
        "iOS는 UDID, Android는 adb 시리얼로 지정합니다. 시뮬레이터와 에뮬레이터는 --device로 잡지 않습니다"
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

    fn connected(self, tools: &Tools) -> Result<Vec<Device>, String> {
        match self {
            Self::Ios => ios(&tools.xcrun),
            Self::Android => android(&tools.adb),
        }
    }
}

impl Device {
    fn answers(&self, requested: &str) -> bool {
        self.id == requested || self.alias.as_deref() == Some(requested)
    }
}

impl Tools {
    fn locate(dir: &StateDir) -> Self {
        if let Some(root) =
            env::var_os("MAITRED_DEVICE_TOOLS").filter(|root| dir.overridden && !root.is_empty())
        {
            let root = PathBuf::from(root);
            return Self {
                xcrun: vec![root.join("xcrun")],
                adb: vec![root.join("adb")],
            };
        }
        let sdks = [
            env::var_os("ANDROID_HOME").map(PathBuf::from),
            env::var_os("HOME").map(|home| PathBuf::from(home).join("Library/Android/sdk")),
        ];
        Self {
            xcrun: vec![PathBuf::from("xcrun")],
            adb: iter::once(PathBuf::from("adb"))
                .chain(
                    sdks.into_iter()
                        .flatten()
                        .filter(|sdk| sdk.is_absolute())
                        .map(|sdk| sdk.join("platform-tools/adb")),
                )
                .collect(),
        }
    }
}

fn ios(xcrun: &[PathBuf]) -> Result<Vec<Device>, String> {
    let path = env::temp_dir().join(format!("maitred-devicectl-{}.json", process::id()));
    let mut args = ["devicectl", "list", "devices", "--quiet", "--json-output"]
        .map(OsStr::new)
        .to_vec();
    args.push(path.as_os_str());
    let text = run("xcrun", xcrun, &args).map(|_| fs::read_to_string(&path).ok());
    let _ = fs::remove_file(&path);
    let json = text?.as_deref().and_then(Json::parse);
    let entries = json
        .as_ref()
        .and_then(|json| json.get("result")?.get("devices")?.as_array())
        .ok_or("xcrun devicectl 출력을 읽지 못함")?;
    Ok(entries.iter().filter_map(ios_device).collect())
}

fn ios_device(entry: &Json) -> Option<Device> {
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
    if reality != Some("physical") || state == Some("unavailable") {
        return None;
    }
    Some(Device {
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

fn android(adb: &[PathBuf]) -> Result<Vec<Device>, String> {
    let out = run("adb", adb, &["devices", "-l"].map(OsStr::new))?;
    let text = String::from_utf8(out).map_err(|_| "adb devices 출력을 읽지 못함")?;
    Ok(text
        .lines()
        .filter(|line| !line.starts_with('*'))
        .skip(1)
        .filter_map(android_device)
        .collect())
}

fn android_device(line: &str) -> Option<Device> {
    let mut fields = line.split_whitespace();
    let serial = fields.next()?;
    if fields.next()? != "device" || serial.starts_with("emulator-") {
        return None;
    }
    Some(Device {
        platform: Platform::Android,
        id: serial.to_owned(),
        alias: None,
        name: fields
            .find_map(|field| field.strip_prefix("model:"))
            .unwrap_or_default()
            .to_owned(),
    })
}

fn run(name: &str, candidates: &[PathBuf], args: &[&OsStr]) -> Result<Vec<u8>, String> {
    for program in candidates {
        let out = match Command::new(program)
            .args(args)
            .stdin(Stdio::null())
            .output()
        {
            Ok(out) => out,
            Err(err) if err.kind() == ErrorKind::NotFound => continue,
            Err(err) => return Err(format!("{name}: {err}")),
        };
        if out.status.success() {
            return Ok(out.stdout);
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
