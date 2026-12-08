#[path = "../src/json.rs"]
mod json;

use std::collections::HashMap;
use std::env;
use std::fs::{self, File};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{self, Child, Command, ExitStatus, Stdio};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use json::Json;

const BIN: &str = env!("CARGO_BIN_EXE_maitred");
const MIB: u64 = 1 << 20;
const GIB: u64 = 1 << 30;
const DD: &str = "/bin/dd if=/dev/zero bs=64m count=1 2>/dev/null";
const LIMIT: Duration = Duration::from_secs(5);
const THREE_POLLS: Duration = Duration::from_millis(600);
const TICK: Duration = Duration::from_millis(20);
const PHONE: &str = "00000000-0000AAAA1111BBBB";
const PHONE_ALIAS: &str = "AAAAAAAA-BBBB-4CCC-8DDD-EEEEEEEEEEEE";
const SERIAL: &str = "TESTSERIAL01";
const ADB_STARTING: &str = "* daemon not running; starting now at tcp:5037\n\
    * daemon started successfully\n";
const ADB: &str = "List of devices attached\n\
    TESTSERIAL01   device usb:1-1 product:testprod model:Test_Pixel device:testdev transport_id:1\n\
    emulator-5554  device product:sdk_phone model:sdk_phone_arm64 device:emu64a transport_id:2\n\
    TESTSERIAL02   unauthorized usb:1-2 transport_id:3\n\
    \n";
const SIM: &str = "11111111-2222-4333-8444-555555555555";
const OTHER_SIM: &str = "66666666-7777-4888-8999-AAAAAAAAAAAA";
const AVD: &str = "Test_Pixel_API_35";
const SLOW: Duration = Duration::from_secs(15);
const QUICK: Duration = Duration::from_secs(1);
const REREAD: Duration = Duration::from_secs(30);
const XCRUN_TOOL: &str = r#"T='@TOOLS@'
slow() { [ ! -e "$T/slow" ] || /bin/sleep "$(/bin/cat "$T/slow")"; }
shutting() { [ -e "$T/shutting" ] && read -r u _ < "$T/shutting" && [ "$u" = "$1" ]; }
if [ -e "$T/shutting" ] && read -r u at < "$T/shutting" && [ "$(/bin/date +%s)" -ge "$at" ] \
    && /bin/mv "$T/shutting" "$T/landing.$$" 2>/dev/null; then
    /usr/bin/grep -vx "$u" "$T/booted" > "$T/booted.$$"
    /bin/mv "$T/booted.$$" "$T/booted"
    /bin/rm -f "$T/landing.$$"
    echo "off $u" >> "$T/calls"
fi
case "$1 $2" in
"devicectl list")
    while [ $# -gt 1 ]; do [ "$1" = --json-output ] && exec /bin/cp '@FIXTURE@' "$2"; shift; done ;;
"simctl list")
    slow
    printf '{"devices": {"com.apple.CoreSimulator.SimRuntime.iOS-18-0": ['
    sep=
    if [ -e "$T/sims" ]; then
        while read -r udid flag; do
            state=Shutdown
            ! /usr/bin/grep -qx "$udid" "$T/booted" 2>/dev/null || state=Booted
            ! shutting "$udid" || state='Shutting Down'
            available=true
            [ "$flag" != unavailable ] || available=false
            printf '%s{"udid": "%s", "isAvailable": %s, "state": "%s", "name": "Test Sim"}' \
                "$sep" "$udid" "$available" "$state"
            sep=', '
        done < "$T/sims"
    fi
    printf ']}}\n'
    exit 0 ;;
"simctl boot")
    if shutting "$3"; then
        echo "Unable to boot device in current state: Shutting Down" >&2
        exit 149
    fi
    echo "$3" >> "$T/booted"
    exit 0 ;;
"simctl shutdown")
    trap 'echo "ended $*" >> "$T/calls"' EXIT
    slow
    if [ -e "$T/slow-shutdown" ]; then
        delay=$(/bin/cat "$T/slow-shutdown")
        /bin/rm -f "$T/slow-shutdown"
        /bin/sleep "$delay"
    fi
    if [ -e "$T/stuck" ]; then
        echo "An error was encountered processing the command (code=164)" >&2
        exit 164
    fi
    if shutting "$3"; then
        echo "Unable to shutdown device in current state: Shutting Down" >&2
        exit 149
    fi
    if ! /usr/bin/grep -qx "$3" "$T/booted" 2>/dev/null; then
        echo "Unable to shutdown device in current state: Shutdown" >&2
        exit 149
    fi
    if [ -e "$T/transit" ]; then
        echo "$3 $(($(/bin/date +%s) + $(/bin/cat "$T/transit")))" > "$T/shutting"
        /bin/rm -f "$T/transit"
    else
        /usr/bin/grep -vx "$3" "$T/booted" > "$T/booted.new"
        /bin/mv "$T/booted.new" "$T/booted"
        echo "off $3" >> "$T/calls"
    fi
    [ ! -e "$T/hang" ] || /bin/sleep 60
    exit 0 ;;
esac
exit 64"#;
const EMULATOR_GONE: &str = r#"dying() { [ -e "$T/dying" ] && read -r d _ how < "$T/dying" && [ "$d" = "$1" ]; }
if [ -e "$T/dying" ] && read -r d at _ < "$T/dying" && [ "$(/bin/date +%s)" -ge "$at" ] \
    && /bin/mv "$T/dying" "$T/gone.$$" 2>/dev/null; then
    /usr/bin/awk -v s="$d" '$1 != s' "$T/emulators" > "$T/emulators.$$"
    /bin/mv "$T/emulators.$$" "$T/emulators"
    /bin/rm -f "$T/gone.$$"
    echo "gone $d" >> "$T/calls"
fi"#;
const ADB_TOOL: &str = r#"T='@TOOLS@'
@GONE@
if [ "$*" = "devices -l" ]; then
    if [ -e "$T/restart" ] && read -r until how < "$T/restart" && [ "$(/bin/date +%s)" -lt "$until" ]; then
        echo "* daemon not running; starting now at tcp:5037" >&2
        if [ "$how" = fail ]; then
            echo "* failed to start daemon" >&2
            echo "error: cannot connect to daemon" >&2
            exit 1
        fi
        echo "* daemon started successfully" >&2
        echo "List of devices attached"
        exit 0
    fi
    /bin/cat '@FIXTURE@'
    if [ -e "$T/emulators" ]; then
        while read -r serial avd; do
            state=device
            ! dying "$serial" || [ "$how" = "device-console" ] || state=offline
            echo "$serial          $state product:sdk_gphone64_arm64 model:sdk_gphone64_arm64 transport_id:9"
        done < "$T/emulators"
    fi
    exit 0
fi
[ "$1" = -s ] || exit 64
serial=$2
shift 2
avd=$(/usr/bin/awk -v s="$serial" '$1 == s { print $2 }' "$T/emulators" 2>/dev/null)
if [ -z "$avd" ] || { dying "$serial" && [ "$how" = offline-silent ]; }; then
    echo "error: could not connect to TCP port ${serial#emulator-}: Connection refused" >&2
    exit 1
fi
case "$*" in
"emu avd name")
    printf '%s\r\nOK\r\n' "$avd"
    exit 0 ;;
"emu kill")
    if [ -e "$T/restart-on-kill" ] && read -r secs how < "$T/restart-on-kill"; then
        echo "$(($(/bin/date +%s) + secs)) $how" > "$T/restart"
        /bin/rm -f "$T/restart-on-kill"
    fi
    if dying "$serial"; then
        :
    elif [ -e "$T/linger" ]; then
        read -r secs how < "$T/linger"
        echo "$serial $(($(/bin/date +%s) + secs)) $how" > "$T/dying"
        /bin/rm -f "$T/linger"
    else
        /usr/bin/awk -v s="$serial" '$1 != s' "$T/emulators" > "$T/emulators.new"
        /bin/mv "$T/emulators.new" "$T/emulators"
    fi
    printf 'OK: killing emulator, bye bye\r\nOK\r\n'
    exit 0 ;;
esac
exit 64"#;
const EMULATOR_TOOL: &str = r#"T='@TOOLS@'
@GONE@
case "$1" in
-list-avds)
    [ ! -e "$T/avds" ] || /bin/cat "$T/avds"
    exit 0 ;;
-avd)
    if /usr/bin/awk -v a="$2" '$2 == a { found = 1 } END { exit !found }' "$T/emulators" 2>/dev/null; then
        echo "ERROR | Running multiple emulators with the same AVD is an experimental feature." >&2
        exit 1
    fi
    n=$(/bin/cat "$T/emulators" 2>/dev/null | /usr/bin/wc -l | /usr/bin/tr -d ' ')
    echo "emulator-$((5556 + 2 * n)) $2" >> "$T/emulators"
    exit 0 ;;
esac
exit 64"#;

fn within(limit: Duration, mut check: impl FnMut() -> bool) -> bool {
    let deadline = Instant::now() + limit;
    while Instant::now() < deadline {
        if check() {
            return true;
        }
        thread::sleep(TICK);
    }
    false
}

fn eventually(check: impl FnMut() -> bool) -> bool {
    within(LIMIT, check)
}

fn never(check: impl FnMut() -> bool) -> bool {
    !within(THREE_POLLS, check)
}

fn kill(signal: &str, target: &str) -> bool {
    Command::new("/bin/kill")
        .args([signal, target])
        .stderr(Stdio::null())
        .status()
        .expect("failed to run kill")
        .success()
}

fn sysctl(name: &str) -> u64 {
    let out = Command::new("/usr/sbin/sysctl")
        .args(["-n", name])
        .output()
        .expect("failed to run sysctl");
    String::from_utf8(out.stdout)
        .expect("sysctl output is not UTF-8")
        .trim()
        .parse()
        .unwrap_or_else(|_| panic!("{name} is not a number"))
}

fn memsize() -> u64 {
    sysctl("hw.memsize")
}

fn machine() -> String {
    format!(
        "{} cores, {:.1}G",
        sysctl("hw.ncpu"),
        memsize() as f64 / GIB as f64
    )
}

fn mib(bytes: u64) -> String {
    format!("{:.1}M", bytes as f64 / MIB as f64)
}

fn gib(bytes: u64) -> String {
    format!("{:.1}G", bytes as f64 / GIB as f64)
}

fn unix_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("clock before 1970")
        .as_secs()
}

fn canonical(path: &Path) -> String {
    fs::canonicalize(path)
        .expect("canonicalize")
        .display()
        .to_string()
}

type Block = HashMap<String, String>;

fn number(block: &Block, key: &str) -> u64 {
    block
        .get(key)
        .unwrap_or_else(|| panic!("`{key}` missing from {block:?}"))
        .parse()
        .unwrap_or_else(|_| panic!("`{key}` is not a number in {block:?}"))
}

fn held(name: &str) -> String {
    format!(
        "echo start {name} >> trace; n=0; \
         while [ ! -e release-{name} ] && [ $n -lt 600 ]; do /bin/sleep 0.05; n=$((n+1)); done; \
         echo end {name} >> trace"
    )
}

fn sizes(queue: &str) -> Vec<(&str, &str)> {
    queue
        .lines()
        .filter_map(|line| {
            let mut fields = line.split_whitespace();
            fields.next()?.parse::<usize>().ok()?;
            Some((fields.next()?, fields.next()?))
        })
        .collect()
}

fn waiting(queue: &str) -> Vec<&str> {
    sizes(queue).into_iter().map(|(task, _)| task).collect()
}

fn field<'a>(json: &'a Json, key: &str) -> &'a Json {
    json.get(key)
        .unwrap_or_else(|| panic!("`{key}` missing from {json}"))
}

fn uint(json: &Json, key: &str) -> u64 {
    match field(json, key) {
        Json::Scalar(token) => token.parse().ok(),
        _ => None,
    }
    .unwrap_or_else(|| panic!("`{key}` is not a whole number in {json}"))
}

fn string<'a>(json: &'a Json, key: &str) -> &'a str {
    field(json, key)
        .as_str()
        .unwrap_or_else(|| panic!("`{key}` is not a string in {json}"))
}

fn list<'a>(json: &'a Json, key: &str) -> &'a [Json] {
    field(json, key)
        .as_array()
        .unwrap_or_else(|| panic!("`{key}` is not an array in {json}"))
}

fn type_of(json: &Json) -> &'static str {
    match json {
        Json::Scalar(token) if token == "null" => "null",
        Json::Scalar(token) if token == "true" || token == "false" => "bool",
        Json::Scalar(token) if token.parse::<u64>().is_ok() => "number",
        Json::Scalar(_) => "other",
        Json::String(_) => "string",
        Json::Array(_) => "array",
        Json::Object(_) => "object",
    }
}

fn shaped(json: &Json, fields: &[(&str, &str)]) {
    for (key, types) in fields {
        let actual = type_of(field(json, key));
        assert!(
            types.split('|').any(|wanted| wanted == actual),
            "`{key}` is {actual}, not {types}: {json}"
        );
    }
}

const SEAT_FIELDS: [(&str, &str); 9] = [
    ("task", "string"),
    ("project", "string"),
    ("dir", "string"),
    ("cmd", "string"),
    ("device", "string|null"),
    ("memory", "number"),
    ("pid", "number"),
    ("since", "number"),
    ("age", "number"),
];

fn reason(seat: &Seat) -> Option<String> {
    let stderr = seat.stderr();
    let (_, rest) = stderr.split_once("대기 — ")?;
    rest.lines().next().map(str::to_owned)
}

fn snapshot(root: &Path) -> Vec<(PathBuf, Vec<u8>, SystemTime)> {
    let mut entries = Vec::new();
    let mut dirs = vec![root.to_path_buf()];
    while let Some(dir) = dirs.pop() {
        for entry in fs::read_dir(&dir).expect("read the state dir") {
            let path = entry.expect("state dir entry").path();
            let meta = fs::symlink_metadata(&path).expect("state file metadata");
            let modified = meta.modified().expect("state file mtime");
            if meta.is_dir() {
                dirs.push(path.clone());
                entries.push((path, Vec::new(), modified));
            } else {
                let bytes = fs::read(&path).expect("read a state file");
                entries.push((path, bytes, modified));
            }
        }
    }
    entries.sort();
    entries
}

fn phone(udid: &str, identifier: &str, reality: &str, state: &str, name: &str) -> String {
    format!(
        r#"{{"identifier": "{identifier}",
            "capabilities": [{{"name": "Install", "featureIdentifier": "com.example.install"}}],
            "properties": {{
                "hardware": {{"reality": "{reality}", "udid": "{udid}", "supportsSiri": true,
                    "cpuType": {{"type": 16777228, "subtype": -2}}, "supportedBiometrics": ["faceID"]}},
                "connection": {{"state": "{state}", "transportType": null}},
                "state": {{"name": "{name}", "bootState": "booted"}}}}}}"#
    )
}

fn old_phone(udid: &str, identifier: &str, state: &str, name: &str) -> String {
    format!(
        r#"{{"identifier": "{identifier}",
            "hardwareProperties": {{"reality": "physical", "udid": "{udid}", "cpuType": {{"type": 16777228}}}},
            "connectionProperties": {{"tunnelState": "{state}", "isMobileDeviceOnly": false}},
            "deviceProperties": {{"name": "{name}", "osVersionNumber": "17.0.1"}}}}"#
    )
}

fn devicectl(devices: &[String]) -> String {
    format!(
        r#"{{"info": {{"outcome": "success", "jsonVersion": 5, "elapsed": 1.5e-3}},
            "result": {{"devices": [{}]}}}}"#,
        devices.join(", ")
    )
}

fn boot(sim: &str) -> String {
    format!("\"$MAITRED_DEVICE_TOOLS/xcrun\" simctl boot {sim}")
}

fn start(avd: &str) -> String {
    format!("\"$MAITRED_DEVICE_TOOLS/emulator\" -avd {avd}")
}

fn simulators(name: &str) -> Sandbox {
    let sandbox = Sandbox::new(name, 4, &[("ios-build", 1), ("ios-sim", 2), ("job", 1)]);
    sandbox.connected();
    sandbox.write("tools/sims", &[SIM, OTHER_SIM]);
    sandbox
}

fn borrow(sandbox: &Sandbox) {
    let mut lend = sandbox.seat_on("lend", SIM, "ios-sim", &boot(SIM));
    assert_eq!(lend.exit_code(), Some(0), "{}", lend.stderr());
    assert_eq!(sandbox.lines("tools/booted"), [SIM]);
    assert!(
        sandbox.shutdowns().is_empty(),
        "{}",
        sandbox.read("tools/calls")
    );
}

fn fake_tool(path: &Path, calls: &Path, body: &str) {
    fs::write(
        path,
        format!("#!/bin/sh\necho \"$*\" >> '{}'\n{body}\n", calls.display()),
    )
    .expect("write a fake tool");
    fs::set_permissions(path, fs::Permissions::from_mode(0o755))
        .expect("make a fake tool executable");
}

struct Occupancy {
    running: Vec<String>,
    peak: usize,
}

struct Sandbox {
    dir: PathBuf,
}

impl Sandbox {
    fn bare(name: &str) -> Self {
        let dir = env::temp_dir().join(format!("maitred-seat-{}-{name}", process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("temp dir");
        Self { dir }
    }

    fn new(name: &str, budget: u64, costs: &[(&str, u64)]) -> Self {
        let costs: Vec<(&str, u64)> = costs
            .iter()
            .map(|&(task, cost)| (task, cost * GIB))
            .collect();
        Self::sized(name, budget * GIB, &costs)
    }

    fn sized(name: &str, budget: u64, costs: &[(&str, u64)]) -> Self {
        let sandbox = Self::bare(name);
        let mut config = format!("headroom = 0\nusual_apps = {}\n", memsize() - budget);
        for (task, cost) in costs {
            config += &format!("cost.{task} = {cost}\n");
        }
        fs::write(sandbox.path("config"), config).expect("write config");
        sandbox
    }

    fn seat(&self, name: &str, task: &str, script: &str) -> Seat {
        self.seat_with(name, task, script, |_| {})
    }

    fn seat_with(
        &self,
        name: &str,
        task: &str,
        script: &str,
        adjust: impl FnOnce(&mut Command),
    ) -> Seat {
        self.launch(name, &[task], script, adjust)
    }

    fn seat_on(&self, name: &str, device: &str, task: &str, script: &str) -> Seat {
        self.launch(name, &["--device", device, task], script, |_| {})
    }

    fn launch(
        &self,
        name: &str,
        args: &[&str],
        script: &str,
        adjust: impl FnOnce(&mut Command),
    ) -> Seat {
        let stderr = File::create(self.dir.join(format!("{name}.err"))).expect("stderr file");
        let mut command = Command::new(BIN);
        command
            .arg("seat")
            .args(args)
            .args(["--", "/bin/sh", "-c"])
            .arg(format!(
                "echo $$ > '{}/{name}.group'; {script}",
                self.dir.display()
            ))
            .current_dir(&self.dir)
            .env("MAITRED_STATE_DIR", &self.dir)
            .env("MAITRED_DEVICE_TOOLS", self.path("tools"))
            .env("MAITRED_PRESSURE", "normal")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(stderr);
        adjust(&mut command);
        Seat {
            child: command.spawn().expect("failed to run maitred seat"),
            dir: self.dir.clone(),
            name: name.to_owned(),
        }
    }

    fn tools(&self, devicectl: Option<&str>, adb: Option<&str>) {
        let dir = self.path("tools");
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("tools dir");
        let calls = dir.join("calls");
        let fake = |name: &str, fixture: Option<&str>, body: &str| {
            let path = dir.join(format!("{name}.fixture"));
            if let Some(text) = fixture {
                fs::write(&path, text).expect("write a fake tool fixture");
            }
            let body = body
                .replace("@GONE@", EMULATOR_GONE)
                .replace("@TOOLS@", &dir.display().to_string())
                .replace("@FIXTURE@", &path.display().to_string());
            fake_tool(&dir.join(name), &calls, &body);
        };
        if let Some(json) = devicectl {
            fake("xcrun", Some(json), XCRUN_TOOL);
        }
        if let Some(list) = adb {
            fake("adb", Some(list), ADB_TOOL);
        }
        fake("emulator", None, EMULATOR_TOOL);
    }

    fn write(&self, file: &str, lines: &[&str]) {
        let text: String = lines.iter().map(|line| format!("{line}\n")).collect();
        fs::write(self.path(file), text).expect("write a sandbox file");
    }

    fn lines(&self, file: &str) -> Vec<String> {
        self.read(file).lines().map(str::to_owned).collect()
    }

    fn set(&self, line: &str) {
        let config = self.read("config") + line + "\n";
        fs::write(self.path("config"), config).expect("write config");
    }

    fn shutdowns(&self) -> Vec<String> {
        self.lines("tools/calls")
            .into_iter()
            .filter(|call| call.starts_with("simctl shutdown") || call.ends_with("emu kill"))
            .collect()
    }

    fn cleaner(&self, delete: bool) -> Command {
        let home = self.path("home");
        fs::create_dir_all(&home).expect("home dir");
        let mut command = Command::new(BIN);
        command
            .arg("clean")
            .args(delete.then_some("--delete"))
            .current_dir(&self.dir)
            .env("HOME", home)
            .env("MAITRED_STATE_DIR", &self.dir)
            .env("MAITRED_DEVICE_TOOLS", self.path("tools"))
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        command
    }

    fn connected(&self) {
        self.tools(
            Some(&devicectl(&[phone(
                PHONE,
                PHONE_ALIAS,
                "physical",
                "connected",
                "Test Phone",
            )])),
            Some(ADB),
        );
    }

    fn records(&self) -> usize {
        fs::read_dir(self.path("seats")).map_or(0, Iterator::count)
    }

    fn path(&self, file: &str) -> PathBuf {
        self.dir.join(file)
    }

    fn read(&self, file: &str) -> String {
        fs::read_to_string(self.path(file)).unwrap_or_default()
    }

    fn release(&self, name: &str) {
        File::create(self.path(&format!("release-{name}"))).expect("release file");
    }

    fn started(&self) -> Vec<String> {
        self.read("trace")
            .lines()
            .filter_map(|line| line.strip_prefix("start "))
            .map(str::to_owned)
            .collect()
    }

    fn occupancy(&self) -> Occupancy {
        let mut running: Vec<String> = Vec::new();
        let mut peak = 0;
        for line in self.read("trace").lines() {
            match line.split_once(' ') {
                Some(("start", name)) => running.push(name.to_owned()),
                Some(("end", name)) => running.retain(|other| other != name),
                _ => panic!("unexpected trace line {line:?}"),
            }
            peak = peak.max(running.len());
        }
        Occupancy { running, peak }
    }

    fn run(&self, task: &str, dir: &Path, script: &str) -> (u64, u64) {
        let start = unix_now();
        let mut seat = self.seat_with("run", task, script, |command| {
            command.current_dir(dir);
        });
        assert_eq!(seat.exit_code(), Some(0), "{}", seat.stderr());
        (start, unix_now())
    }

    fn queued_cost(&self, task: &str, dir: &Path) -> String {
        let waiter = self.seat_with("waiter", task, "echo start waiter >> trace", |command| {
            command.current_dir(dir).env("MAITRED_PRESSURE", "warning");
        });
        let mut cost = None;
        assert!(
            eventually(|| {
                cost = sizes(&self.queue())
                    .first()
                    .map(|(_, size)| size.to_string());
                cost.is_some()
            }),
            "{}",
            waiter.stderr()
        );
        cost.unwrap_or_default()
    }

    fn blocks(&self) -> Vec<Block> {
        self.read("costs")
            .split("\n\n")
            .filter(|block| !block.trim().is_empty())
            .map(|block| {
                block
                    .lines()
                    .filter_map(|line| line.split_once(" = "))
                    .map(|(key, value)| (key.to_owned(), value.to_owned()))
                    .collect()
            })
            .collect()
    }

    fn block(&self, project: &str) -> Option<Block> {
        self.blocks()
            .into_iter()
            .find(|block| block.get("project").map(String::as_str) == Some(project))
    }

    fn git(&self, args: &[&str]) {
        let out = Command::new("git")
            .env_clear()
            .env("HOME", &self.dir)
            .env("PATH", env::var_os("PATH").expect("PATH is not set"))
            .args(["-c", "user.name=t", "-c", "user.email=t@t"])
            .args(args)
            .current_dir(&self.dir)
            .output()
            .expect("failed to run git");
        assert!(
            out.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }

    fn clean_costs(&self, dir: &Path, delete: bool) -> String {
        let mut command = Command::new(BIN);
        command
            .args(["clean", "--costs"])
            .current_dir(dir)
            .env("MAITRED_STATE_DIR", &self.dir);
        if delete {
            command.arg("--delete");
        }
        let out = command.output().expect("failed to run maitred clean");
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8(out.stdout).expect("clean output is not UTF-8")
    }

    fn status_in(&self, dir: &Path, args: &[&str]) -> String {
        let out = Command::new(BIN)
            .arg("status")
            .args(args)
            .current_dir(dir)
            .env("MAITRED_STATE_DIR", &self.dir)
            .env("MAITRED_PRESSURE", "normal")
            .output()
            .expect("failed to run maitred status");
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8(out.stdout).expect("status output is not UTF-8")
    }

    fn status(&self) -> String {
        self.status_in(&self.dir, &[])
    }

    fn report(&self) -> Json {
        let text = self.status_in(&self.dir, &["--json"]);
        assert_eq!(text.lines().count(), 1, "{text}");
        Json::parse(&text).unwrap_or_else(|| panic!("status --json is not JSON: {text}"))
    }

    fn pause(&self, seat: &Seat) {
        let paused = eventually(|| {
            kill("-STOP", &seat.pid());
            thread::sleep(TICK);
            let free = File::open(self.path("lock")).is_ok_and(|lock| lock.try_lock().is_ok());
            if !free {
                kill("-CONT", &seat.pid());
            }
            free
        });
        assert!(paused, "seat {} kept the lock", seat.name);
    }

    fn queue(&self) -> String {
        let out = Command::new(BIN)
            .arg("queue")
            .env("MAITRED_STATE_DIR", &self.dir)
            .env("MAITRED_PRESSURE", "normal")
            .output()
            .expect("failed to run maitred queue");
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8(out.stdout).expect("queue output is not UTF-8")
    }
}

impl Drop for Sandbox {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}

struct Sweep(Child);

impl Drop for Sweep {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

struct Seat {
    child: Child,
    dir: PathBuf,
    name: String,
}

impl Seat {
    fn pid(&self) -> String {
        self.child.id().to_string()
    }

    fn stderr(&self) -> String {
        fs::read_to_string(self.dir.join(format!("{}.err", self.name))).unwrap_or_default()
    }

    fn group(&self) -> Option<String> {
        let text = fs::read_to_string(self.dir.join(format!("{}.group", self.name))).ok()?;
        text.ends_with('\n').then(|| text.trim().to_owned())
    }

    fn group_alive(&self) -> bool {
        self.group()
            .is_some_and(|group| kill("-0", &format!("-{group}")))
    }

    fn record(&self) -> String {
        fs::read_to_string(self.dir.join("seats").join(self.pid())).unwrap_or_default()
    }

    fn group_recorded(&self) -> bool {
        self.record().contains("group_pid=")
    }

    fn wait(&mut self, limit: Duration) -> Option<ExitStatus> {
        let mut status = None;
        within(limit, || {
            status = self.child.try_wait().expect("wait for maitred seat");
            status.is_some()
        });
        status
    }

    fn exit_code(&mut self) -> Option<i32> {
        match self.wait(LIMIT) {
            Some(status) => status.code(),
            None => panic!("seat {} is still running:\n{}", self.name, self.stderr()),
        }
    }

    fn kill(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }

    fn kill_group(&self) {
        if let Some(group) = self.group() {
            kill("-KILL", &format!("-{group}"));
        }
    }
}

impl Drop for Seat {
    fn drop(&mut self) {
        self.kill();
        self.kill_group();
    }
}

#[test]
fn seats_run_as_many_commands_as_the_budget_fits_and_no_more() {
    let sandbox = Sandbox::new("budget", 2, &[("job", 1)]);
    let names = ["a", "b", "c", "d", "e", "f"];
    let mut seats: Vec<Seat> = names
        .iter()
        .map(|name| sandbox.seat(name, "job", &held(name)))
        .collect();

    for released in 0..names.len() {
        let full = (names.len() - released).min(2);
        assert!(
            eventually(|| sandbox.occupancy().running.len() >= full),
            "{}",
            sandbox.read("trace")
        );
        assert!(
            never(|| sandbox.occupancy().running.len() > 2),
            "{}",
            sandbox.read("trace")
        );
        let oldest = sandbox.occupancy().running[0].clone();
        sandbox.release(&oldest);
        let ended = format!("end {oldest}\n");
        assert!(eventually(|| sandbox.read("trace").contains(&ended)));
    }
    for seat in &mut seats {
        assert_eq!(seat.exit_code(), Some(0), "{}", seat.stderr());
    }
    assert_eq!(sandbox.occupancy().peak, 2, "{}", sandbox.read("trace"));
}

#[test]
fn a_waiter_that_fits_does_not_pass_an_earlier_waiter() {
    let sandbox = Sandbox::new("fifo", 3, &[("a", 2), ("b", 3), ("c", 1)]);
    let mut a = sandbox.seat("a", "a", &held("a"));
    assert!(eventually(|| sandbox.started() == ["a"]));
    let mut b = sandbox.seat("b", "b", &held("b"));
    assert!(eventually(|| waiting(&sandbox.queue()) == ["b"]));
    let mut c = sandbox.seat("c", "c", &held("c"));
    assert!(eventually(|| waiting(&sandbox.queue()) == ["b", "c"]));
    assert!(never(|| sandbox.started() != ["a"]));

    sandbox.release("a");
    assert!(eventually(|| sandbox.started() == ["a", "b"]));
    sandbox.release("b");
    assert!(eventually(|| sandbox.started().len() == 3));
    sandbox.release("c");
    for seat in [&mut a, &mut b, &mut c] {
        assert_eq!(seat.exit_code(), Some(0), "{}", seat.stderr());
    }
    assert_eq!(sandbox.started(), ["a", "b", "c"]);
}

#[test]
fn queue_lists_waiters_in_line_order() {
    let sandbox = Sandbox::new(
        "queue",
        1,
        &[("holder", 1), ("charlie", 1), ("alpha", 1), ("bravo", 1)],
    );
    assert_eq!(sandbox.queue(), "대기 없음\n");
    let mut holder = sandbox.seat("holder", "holder", &held("holder"));
    assert!(eventually(|| sandbox.started() == ["holder"]));
    assert_eq!(sandbox.queue(), "대기 없음\n");

    let mut waiters = Vec::new();
    for task in ["charlie", "alpha", "bravo"] {
        waiters.push(sandbox.seat(task, task, &format!("echo start {task} >> trace")));
        assert!(eventually(
            || waiting(&sandbox.queue()).len() == waiters.len()
        ));
    }
    let queue = sandbox.queue();
    assert_eq!(queue.lines().next(), Some("대기 3개"), "{queue}");
    assert_eq!(waiting(&queue), ["charlie", "alpha", "bravo"], "{queue}");

    sandbox.release("holder");
    assert_eq!(holder.exit_code(), Some(0));
    for waiter in &mut waiters {
        assert_eq!(waiter.exit_code(), Some(0), "{}", waiter.stderr());
    }
    assert_eq!(sandbox.queue(), "대기 없음\n");
}

#[test]
fn a_killed_seat_keeps_its_reservation_while_its_command_runs() {
    let sandbox = Sandbox::new("orphan", 1, &[("a", 1), ("b", 1)]);
    let mut a = sandbox.seat("a", "a", &held("a"));
    assert!(eventually(|| sandbox.started() == ["a"]));
    assert!(eventually(|| a.group_recorded()));
    a.kill();

    let mut b = sandbox.seat("b", "b", "echo start b >> trace");
    assert!(eventually(|| waiting(&sandbox.queue()) == ["b"]));
    assert!(never(|| sandbox.started() != ["a"]));
    assert!(a.group_alive());

    sandbox.release("a");
    assert_eq!(b.exit_code(), Some(0), "{}", b.stderr());
    assert_eq!(sandbox.read("trace"), "start a\nend a\nstart b\n");
}

#[test]
fn a_seat_whose_command_is_also_gone_frees_its_reservation() {
    let sandbox = Sandbox::new("reclaim", 1, &[("a", 1), ("b", 1)]);
    let mut a = sandbox.seat("a", "a", &held("a"));
    assert!(eventually(|| sandbox.started() == ["a"]));
    assert!(eventually(|| a.group_recorded()));
    a.kill();
    a.kill_group();
    assert!(eventually(|| !a.group_alive()));
    assert!(!a.record().is_empty(), "the killed seat left no record");

    let mut b = sandbox.seat("b", "b", "echo start b >> trace");
    assert_eq!(b.exit_code(), Some(0), "{}", b.stderr());
    assert_eq!(sandbox.started(), ["a", "b"]);
}

#[test]
fn a_seat_inside_a_seated_command_runs_without_waiting() {
    let sandbox = Sandbox::new("nested", 1, &[("outer", 1), ("inner", 1)]);
    let mut outer = sandbox.seat(
        "outer",
        "outer",
        &format!("'{BIN}' seat inner -- /bin/sh -c 'echo start inner >> trace'"),
    );
    assert_eq!(outer.exit_code(), Some(0), "{}", outer.stderr());
    assert_eq!(sandbox.started(), ["inner"]);
}

#[test]
fn a_seat_outside_the_command_group_waits_even_with_a_seat_marker() {
    let sandbox = Sandbox::new("forged", 1, &[("holder", 1), ("forged", 1)]);
    let mut holder = sandbox.seat("holder", "holder", &held("holder"));
    assert!(eventually(|| sandbox.started() == ["holder"]));

    let mut forged = sandbox.seat_with(
        "forged",
        "forged",
        "echo start forged >> trace",
        |command| {
            command.env("MAITRED_SEAT", "1");
        },
    );
    assert!(eventually(|| waiting(&sandbox.queue()) == ["forged"]));
    assert!(never(|| sandbox.started() != ["holder"]));

    sandbox.release("holder");
    assert_eq!(forged.exit_code(), Some(0), "{}", forged.stderr());
    assert_eq!(holder.exit_code(), Some(0));
    assert_eq!(sandbox.started(), ["holder", "forged"]);
}

#[test]
fn a_command_ignoring_term_is_killed_ten_seconds_later() {
    let sandbox = Sandbox::new("term", 1, &[("job", 1)]);
    let mut seat = sandbox.seat(
        "job",
        "job",
        "trap '' TERM; /bin/sleep 30 & echo $! > sleep.pid; wait",
    );
    let mut sleep = String::new();
    assert!(eventually(|| {
        sleep = sandbox.read("sleep.pid");
        sleep.ends_with('\n')
    }));
    let sleep = sleep.trim();

    assert!(kill("-TERM", &seat.pid()));
    let termed = Instant::now();
    let status = seat.wait(Duration::from_secs(25));
    let waited = termed.elapsed();

    assert!(
        eventually(|| !kill("-0", sleep)),
        "command outlived the seat"
    );
    assert_eq!(status.and_then(|status| status.code()), Some(137));
    assert!(
        (Duration::from_secs(10)..Duration::from_secs(20)).contains(&waited),
        "seat exited {waited:?} after TERM"
    );
}

#[test]
fn seat_exits_with_the_command_exit_code() {
    let sandbox = Sandbox::new("exit", 1, &[("job", 1)]);
    assert_eq!(sandbox.seat("job", "job", "exit 3").exit_code(), Some(3));
}

#[test]
fn unknown_task_fails_without_running_the_command() {
    let sandbox = Sandbox::new("unknown", 1, &[("job", 1)]);
    let mut seat = sandbox.seat("typo", "jbo", "echo start typo >> trace");
    assert_eq!(seat.exit_code(), Some(1), "{}", seat.stderr());
    assert!(sandbox.started().is_empty());
}

#[test]
fn warning_pressure_keeps_a_lone_seat_waiting() {
    let sandbox = Sandbox::new("warning", 1, &[("job", 1)]);
    let _seat = sandbox.seat_with("job", "job", "echo start job >> trace", |command| {
        command.env("MAITRED_PRESSURE", "warning");
    });
    assert!(eventually(|| waiting(&sandbox.queue()) == ["job"]));
    assert!(never(|| !sandbox.started().is_empty()));
}

#[test]
fn pressure_override_is_ignored_in_the_default_state_dir() {
    let sandbox = Sandbox::new("default-dir", 1, &[]);
    let mut seat = sandbox.seat_with("job", "ios-build", "echo start job >> trace", |command| {
        command
            .env_remove("MAITRED_STATE_DIR")
            .env("HOME", sandbox.path("home"))
            .env("MAITRED_PRESSURE", "bogus");
    });
    match seat.wait(Duration::from_secs(1)) {
        Some(status) => assert_eq!(status.code(), Some(0), "{}", seat.stderr()),
        None => seat.kill(),
    }
    assert!(
        !seat.stderr().contains("MAITRED_PRESSURE"),
        "{}",
        seat.stderr()
    );
}

#[test]
fn built_in_costs_cover_the_four_first_release_tasks() {
    let sandbox = Sandbox::bare("defaults");
    let tasks = ["ios-build", "gradle-build", "ios-sim", "android-emu"];
    let mut waiters = Vec::new();
    for task in tasks {
        waiters.push(sandbox.seat_with(
            task,
            task,
            &format!("echo start {task} >> trace"),
            |command| {
                command.env("MAITRED_PRESSURE", "warning");
            },
        ));
        assert!(
            eventually(|| waiting(&sandbox.queue()).contains(&task)),
            "{}",
            waiters[waiters.len() - 1].stderr()
        );
    }
    assert_eq!(
        sizes(&sandbox.queue()),
        [
            ("ios-build", "4.0G"),
            ("gradle-build", "10.0G"),
            ("ios-sim", "4.0G"),
            ("android-emu", "4.0G"),
        ]
    );
    assert!(sandbox.started().is_empty());
}

#[test]
fn a_project_without_a_record_waits_with_the_default_cost() {
    let sandbox = Sandbox::sized("first-use", GIB, &[("job", 32 * MIB)]);
    assert_eq!(sandbox.queued_cost("job", &sandbox.dir), "32.0M");
    assert!(
        sandbox.block(&canonical(&sandbox.dir)).is_none(),
        "{}",
        sandbox.read("costs")
    );
}

#[test]
fn a_finished_seat_records_its_peak_for_this_machine_and_project() {
    let sandbox = Sandbox::sized("record", GIB, &[("job", 32 * MIB)]);
    let (start, end) = sandbox.run("job", &sandbox.dir, &format!("{DD} | /bin/sleep 0.5"));

    let blocks = sandbox.blocks();
    assert_eq!(blocks.len(), 1, "{}", sandbox.read("costs"));
    let block = &blocks[0];
    assert_eq!(block["device"], machine());
    assert_eq!(block["project"], canonical(&sandbox.dir));
    let peak = number(block, "peak.job");
    assert!((64 * MIB..128 * MIB).contains(&peak), "peak {peak}");
    let at = number(block, "peak_at.job");
    assert!(
        (start..=end).contains(&at),
        "peak_at {at} outside {start}..={end}"
    );
}

#[test]
fn a_recorded_peak_only_rises() {
    let sandbox = Sandbox::sized("ratchet", GIB, &[("job", 32 * MIB)]);
    let project = canonical(&sandbox.dir);
    let recorded = || {
        let block = sandbox
            .block(&project)
            .unwrap_or_else(|| panic!("no block for {project}:\n{}", sandbox.read("costs")));
        (number(&block, "peak.job"), number(&block, "peak_at.job"))
    };

    sandbox.run("job", &sandbox.dir, &format!("{DD} | /bin/sleep 0.5"));
    let (first, first_at) = recorded();
    assert!(first > 32 * MIB, "peak {first}");

    sandbox.run("job", &sandbox.dir, "true");
    assert_eq!(recorded(), (first, first_at));
    assert_eq!(sandbox.queued_cost("job", &sandbox.dir), mib(first));

    let (start, end) = sandbox.run(
        "job",
        &sandbox.dir,
        &format!("{DD} | /bin/sleep 0.5 & {DD} | /bin/sleep 0.5 & wait"),
    );
    let (higher, higher_at) = recorded();
    assert!(higher > first, "peak {higher} after {first}");
    assert!(
        (start..=end).contains(&higher_at),
        "peak_at {higher_at} outside {start}..={end}"
    );
}

#[test]
fn worktrees_share_their_repository_peak_and_other_repositories_keep_their_own() {
    let sandbox = Sandbox::sized("projects", GIB, &[("job", 32 * MIB)]);
    for repo in ["a", "b"] {
        sandbox.git(&["init", "-q", repo]);
        sandbox.git(&["-C", repo, "commit", "-q", "--allow-empty", "-m", "init"]);
    }
    sandbox.git(&["-C", "a", "worktree", "add", "-q", "--detach", "../a-wt"]);
    let (a, b) = (sandbox.path("a"), sandbox.path("b"));
    let (a_project, b_project) = (canonical(&a.join(".git")), canonical(&b.join(".git")));

    sandbox.run("job", &a, &format!("{DD} | /bin/sleep 0.5"));
    let peak = number(
        &sandbox
            .block(&a_project)
            .expect("no block for repository a"),
        "peak.job",
    );
    assert!(peak > 32 * MIB, "peak {peak}");
    assert_eq!(sandbox.queued_cost("job", &sandbox.path("a-wt")), mib(peak));

    sandbox.run("job", &b, "true");
    assert_eq!(sandbox.queued_cost("job", &b), "32.0M");

    let projects: Vec<String> = sandbox
        .blocks()
        .iter()
        .map(|block| block["project"].clone())
        .collect();
    assert_eq!(
        projects,
        [a_project, b_project],
        "{}",
        sandbox.read("costs")
    );
}

#[test]
fn seats_ending_together_all_record_their_peaks() {
    let names: Vec<String> = (0..16).map(|n| format!("t{n}")).collect();
    let costs: Vec<(&str, u64)> = names.iter().map(|name| (name.as_str(), MIB)).collect();
    let sandbox = Sandbox::sized("together", GIB, &costs);
    let mut seats: Vec<Seat> = names
        .iter()
        .map(|name| sandbox.seat(name, name, &held(name)))
        .collect();
    assert!(
        eventually(|| sandbox.started().len() == names.len()),
        "{}",
        sandbox.read("trace")
    );
    assert!(eventually(|| seats.iter().all(Seat::group_recorded)));

    let lock = File::options()
        .write(true)
        .open(sandbox.path("lock"))
        .expect("open the state lock");
    lock.lock().expect("hold the state lock");
    for name in &names {
        sandbox.release(name);
    }
    assert!(
        eventually(|| sandbox.occupancy().running.is_empty()),
        "{}",
        sandbox.read("trace")
    );
    thread::sleep(THREE_POLLS);
    drop(lock);

    for seat in &mut seats {
        assert_eq!(seat.exit_code(), Some(0), "{}", seat.stderr());
    }
    let block = sandbox
        .block(&canonical(&sandbox.dir))
        .unwrap_or_else(|| panic!("no block:\n{}", sandbox.read("costs")));
    for name in &names {
        assert!(
            block.contains_key(&format!("peak.{name}")),
            "peak.{name} missing:\n{}",
            sandbox.read("costs")
        );
    }
    let mut after = sandbox.seat("after", "t0", "true");
    assert_eq!(after.exit_code(), Some(0), "{}", after.stderr());
}

#[test]
fn a_waiter_takes_up_a_peak_recorded_while_it_waits() {
    let sandbox = Sandbox::sized("recalc", GIB, &[("job", 32 * MIB)]);
    let mut holder = sandbox.seat(
        "holder",
        "job",
        &format!("{DD} | /bin/sleep 0.5; {}", held("holder")),
    );
    assert!(eventually(|| sandbox.started() == ["holder"]));
    let _waiter = sandbox.seat_with("waiter", "job", "echo start waiter >> trace", |command| {
        command.env("MAITRED_PRESSURE", "warning");
    });
    assert!(eventually(|| sizes(&sandbox.queue()) == [("job", "32.0M")]));

    sandbox.release("holder");
    assert_eq!(holder.exit_code(), Some(0), "{}", holder.stderr());
    let peak = number(
        &sandbox
            .block(&canonical(&sandbox.dir))
            .expect("no block after the holder ended"),
        "peak.job",
    );
    let expected = mib(peak);
    assert!(
        eventually(|| sizes(&sandbox.queue()) == [("job", expected.as_str())]),
        "{}",
        sandbox.queue()
    );
}

#[test]
fn clean_costs_shows_this_projects_peaks_and_delete_restores_the_default() {
    let sandbox = Sandbox::sized("clean-costs", GIB, &[("job", 32 * MIB)]);
    let (p, q) = (sandbox.path("p"), sandbox.path("q"));
    for project in [&p, &q] {
        fs::create_dir_all(project).expect("project dir");
        sandbox.run("job", project, &format!("{DD} | /bin/sleep 0.5"));
    }
    let peak = number(
        &sandbox.block(&canonical(&p)).expect("no block for p"),
        "peak.job",
    );

    let preview = sandbox.clean_costs(&p, false);
    assert!(
        preview.lines().any(|line| line
            .split_whitespace()
            .take(2)
            .eq([mib(peak).as_str(), "job"])),
        "{preview}"
    );
    assert_eq!(sandbox.queued_cost("job", &p), mib(peak));

    sandbox.clean_costs(&p, true);
    assert_eq!(sandbox.queued_cost("job", &p), "32.0M");
    assert_eq!(sandbox.clean_costs(&p, false), "기록된 비용 없음\n");
    assert!(
        sandbox.block(&canonical(&q)).is_some(),
        "{}",
        sandbox.read("costs")
    );
}

#[test]
fn a_run_reuses_its_own_projects_leftover_instead_of_adding_to_it() {
    let sandbox = Sandbox::sized(
        "reuse",
        160 * MIB,
        &[("job", 100 * MIB), ("other", 40 * MIB)],
    );
    let (p, q) = (sandbox.path("p"), sandbox.path("q"));
    for project in [&p, &q] {
        fs::create_dir_all(project).expect("project dir");
    }
    let trace = sandbox.path("trace");
    let in_dir = |dir: &Path| {
        let dir = dir.to_path_buf();
        move |command: &mut Command| {
            command.current_dir(dir);
        }
    };

    let mut leftover = sandbox.seat_with(
        "leftover",
        "job",
        &format!("({DD} | /bin/sleep 30) >/dev/null 2>&1 & /bin/sleep 0.5"),
        in_dir(&p),
    );
    assert_eq!(leftover.exit_code(), Some(0), "{}", leftover.stderr());
    let mut other = sandbox.seat("other", "other", &held("other"));
    assert!(eventually(|| sandbox.started() == ["other"]));

    let mut here = sandbox.seat_with(
        "here",
        "job",
        &format!("echo start here >> '{}'", trace.display()),
        in_dir(&p),
    );
    assert_eq!(here.exit_code(), Some(0), "{}", here.stderr());
    assert_eq!(sandbox.started(), ["other", "here"]);

    let mut there = sandbox.seat_with(
        "there",
        "job",
        &format!("echo start there >> '{}'", trace.display()),
        in_dir(&q),
    );
    assert!(eventually(|| there.stderr().contains("예산 부족")));
    assert!(never(|| sandbox.started().len() > 2));
    sandbox.release("other");
    assert_eq!(there.exit_code(), Some(0), "{}", there.stderr());
    assert_eq!(other.exit_code(), Some(0), "{}", other.stderr());
    assert!(
        leftover.group_alive(),
        "the leftover ended before the test did"
    );
}

#[test]
fn an_unknown_device_fails_before_joining_the_queue() {
    let sandbox = Sandbox::new("unknown-device", 1, &[("job", 1)]);
    let name = r#"Test \"Phone\" é📱"#;
    sandbox.tools(
        Some(&devicectl(&[phone(
            PHONE,
            PHONE_ALIAS,
            "physical",
            "connected",
            name,
        )])),
        Some(ADB),
    );
    let mut seat = sandbox.seat_on("typo", "NOT-A-DEVICE", "job", "echo start typo >> trace");
    assert_eq!(seat.exit_code(), Some(1), "{}", seat.stderr());
    assert!(sandbox.started().is_empty());
    assert_eq!(sandbox.records(), 0);

    let stderr = seat.stderr();
    for shown in [
        "NOT-A-DEVICE",
        PHONE,
        "Test \"Phone\" é📱",
        SERIAL,
        "Test_Pixel",
    ] {
        assert!(stderr.contains(shown), "{shown} missing:\n{stderr}");
    }
    for hidden in ["emulator-5554", "TESTSERIAL02"] {
        assert!(!stderr.contains(hidden), "{hidden} listed:\n{stderr}");
    }
    for hint in ["xcrun simctl list devices", "emulator -list-avds"] {
        assert!(stderr.contains(hint), "{hint} missing:\n{stderr}");
    }
}

#[test]
fn an_ios_phone_is_taken_by_its_udid_or_its_coredevice_identifier() {
    let sandbox = Sandbox::new("ios-ids", 1, &[("job", 1)]);
    sandbox.connected();
    for (name, id) in [("udid", PHONE), ("identifier", PHONE_ALIAS)] {
        let mut seat = sandbox.seat_on(name, id, "job", &format!("echo start {name} >> trace"));
        assert_eq!(seat.exit_code(), Some(0), "{}", seat.stderr());
    }
    assert_eq!(sandbox.started(), ["udid", "identifier"]);
}

#[test]
fn devicectl_only_or_unavailable_simulators_and_unavailable_phones_are_not_taken() {
    let simulator = "BBBBBBBB-CCCC-4DDD-8EEE-FFFFFFFFFFFF";
    let unavailable = "CCCCCCCC-DDDD-4EEE-8FFF-000000000000";
    let away = "00000000-0000CCCC2222DDDD";
    let sandbox = Sandbox::new("not-ios", 1, &[("job", 1)]);
    sandbox.tools(
        Some(&devicectl(&[
            phone(
                simulator,
                simulator,
                "simulated",
                "disconnected",
                "Test Simulator",
            ),
            phone(away, PHONE_ALIAS, "physical", "unavailable", "Away Phone"),
        ])),
        None,
    );
    sandbox.write("tools/sims", &[&format!("{unavailable} unavailable")]);
    for id in [simulator, unavailable, away] {
        let mut seat = sandbox.seat_on(id, id, "job", "echo start job >> trace");
        assert_eq!(seat.exit_code(), Some(1), "{}", seat.stderr());
    }
    assert!(sandbox.started().is_empty());
}

#[test]
fn paired_but_disconnected_devices_are_neither_taken_nor_listed() {
    let watch = "00000000-0000AAAA4444BBBB";
    let old = "00000000-0000CCCC5555DDDD";
    let sandbox = Sandbox::new("disconnected", 1, &[("job", 1)]);
    sandbox.tools(
        Some(&devicectl(&[
            phone(PHONE, PHONE_ALIAS, "physical", "connected", "Test Phone"),
            phone(watch, watch, "physical", "disconnected", "Test Watch"),
            old_phone(old, old, "disconnected", "Old Phone"),
        ])),
        None,
    );
    for id in [watch, old] {
        let mut seat = sandbox.seat_on(id, id, "job", "echo start job >> trace");
        assert_eq!(seat.exit_code(), Some(1), "{}", seat.stderr());
        let stderr = seat.stderr();
        assert!(stderr.contains(PHONE), "connected phone missing:\n{stderr}");
        for hidden in ["Test Watch", "Old Phone"] {
            assert!(!stderr.contains(hidden), "{hidden} listed:\n{stderr}");
        }
    }
    assert!(sandbox.started().is_empty());
}

#[test]
fn a_phone_listed_by_an_older_devicectl_is_taken() {
    let old = "00000000-0000EEEE3333FFFF";
    let sandbox = Sandbox::new("old-devicectl", 1, &[("job", 1)]);
    sandbox.tools(
        Some(&devicectl(&[old_phone(
            old,
            PHONE_ALIAS,
            "connected",
            "Old Phone",
        )])),
        None,
    );
    let mut seat = sandbox.seat_on("old", old, "job", "echo start old >> trace");
    assert_eq!(seat.exit_code(), Some(0), "{}", seat.stderr());
    assert_eq!(sandbox.started(), ["old"]);
}

#[test]
fn an_android_serial_is_taken_while_xcrun_is_missing_or_broken() {
    let sandbox = Sandbox::new("android", 1, &[("job", 1)]);
    sandbox.tools(None, Some(&format!("{ADB_STARTING}{ADB}")));
    let mut missing = sandbox.seat_on("missing", SERIAL, "job", "echo start missing >> trace");
    assert_eq!(missing.exit_code(), Some(0), "{}", missing.stderr());

    sandbox.tools(Some(r#"{"result": "#), Some(ADB));
    let mut broken = sandbox.seat_on("broken", SERIAL, "job", "echo start broken >> trace");
    assert_eq!(broken.exit_code(), Some(0), "{}", broken.stderr());
    assert_eq!(sandbox.started(), ["missing", "broken"]);

    let mut typo = sandbox.seat_on("typo", "NOT-A-DEVICE", "job", "echo start typo >> trace");
    assert_eq!(typo.exit_code(), Some(1), "{}", typo.stderr());
    assert!(typo.stderr().contains("xcrun"), "{}", typo.stderr());
}

#[test]
fn a_silent_emulator_serial_and_unauthorized_android_devices_are_not_taken() {
    let sandbox = Sandbox::new("not-android", 1, &[("job", 1)]);
    sandbox.tools(None, Some(ADB));
    for id in ["emulator-5554", "TESTSERIAL02"] {
        let mut seat = sandbox.seat_on(id, id, "job", "echo start job >> trace");
        assert_eq!(seat.exit_code(), Some(1), "{}", seat.stderr());
    }
    assert!(sandbox.started().is_empty());
}

#[test]
fn a_seat_without_a_device_never_runs_the_device_tools() {
    let sandbox = Sandbox::new("no-device", 1, &[("job", 1)]);
    sandbox.connected();
    let mut plain = sandbox.seat("plain", "job", "echo start plain >> trace");
    assert_eq!(plain.exit_code(), Some(0), "{}", plain.stderr());
    assert_eq!(sandbox.read("tools/calls"), "");

    let mut probe = sandbox.seat_on("probe", SERIAL, "job", "echo start probe >> trace");
    assert_eq!(probe.exit_code(), Some(0), "{}", probe.stderr());
    assert_ne!(sandbox.read("tools/calls"), "");
    assert_eq!(sandbox.started(), ["plain", "probe"]);
}

#[test]
fn the_udid_and_the_coredevice_identifier_share_one_lock() {
    let sandbox = Sandbox::new("alias-lock", 2, &[("job", 1)]);
    sandbox.connected();
    let mut a = sandbox.seat_on("a", PHONE, "job", &held("a"));
    assert!(eventually(|| sandbox.started() == ["a"]), "{}", a.stderr());
    let mut b = sandbox.seat_on("b", PHONE_ALIAS, "job", &held("b"));
    assert!(
        eventually(|| waiting(&sandbox.queue()) == ["job"]),
        "{}",
        b.stderr()
    );
    assert!(sandbox.queue().contains(PHONE), "{}", sandbox.queue());
    assert!(never(|| sandbox.started() != ["a"]));

    sandbox.release("a");
    assert!(eventually(|| sandbox.started() == ["a", "b"]));
    sandbox.release("b");
    for seat in [&mut a, &mut b] {
        assert_eq!(seat.exit_code(), Some(0), "{}", seat.stderr());
    }
    assert_eq!(sandbox.occupancy().peak, 1, "{}", sandbox.read("trace"));
}

#[test]
fn seats_for_one_device_run_one_at_a_time_in_arrival_order() {
    let names = ["a", "b", "c"];
    let sandbox = Sandbox::new("one-device", 3, &[("a", 1), ("b", 1), ("c", 1)]);
    sandbox.connected();
    let mut seats = Vec::new();
    for (index, name) in names.iter().enumerate() {
        seats.push(sandbox.seat_on(name, SERIAL, name, &held(name)));
        assert!(
            eventually(
                || sandbox.started() == ["a"] && waiting(&sandbox.queue()) == names[1..=index]
            ),
            "{}",
            sandbox.queue()
        );
    }

    for (index, name) in names.iter().enumerate() {
        assert!(
            eventually(|| sandbox.started() == names[..=index]),
            "{}",
            sandbox.read("trace")
        );
        assert!(
            never(|| sandbox.occupancy().running.len() > 1),
            "{}",
            sandbox.read("trace")
        );
        sandbox.release(name);
    }
    for seat in &mut seats {
        assert_eq!(seat.exit_code(), Some(0), "{}", seat.stderr());
    }
    assert_eq!(sandbox.started(), names);
    assert_eq!(sandbox.occupancy().peak, 1, "{}", sandbox.read("trace"));
}

#[test]
fn seats_for_different_devices_run_together() {
    let sandbox = Sandbox::new("two-devices", 2, &[("job", 1)]);
    sandbox.connected();
    let mut ios = sandbox.seat_on("ios", PHONE, "job", &held("ios"));
    let mut android = sandbox.seat_on("android", SERIAL, "job", &held("android"));
    assert!(
        eventually(|| sandbox.occupancy().running.len() == 2),
        "{}\n{}",
        ios.stderr(),
        android.stderr()
    );
    sandbox.release("ios");
    sandbox.release("android");
    for seat in [&mut ios, &mut android] {
        assert_eq!(seat.exit_code(), Some(0), "{}", seat.stderr());
    }
}

#[test]
fn a_seat_waiting_for_a_device_holds_no_memory() {
    let sandbox = Sandbox::new("bundle", 2, &[("job", 1)]);
    sandbox.connected();
    let mut a = sandbox.seat_on("a", SERIAL, "job", &held("a"));
    assert!(eventually(|| sandbox.started() == ["a"]));
    let mut b = sandbox.seat_on("b", SERIAL, "job", &held("b"));
    assert!(eventually(|| waiting(&sandbox.queue()) == ["job"]));

    let mut c = sandbox.seat("c", "job", &held("c"));
    assert!(
        eventually(|| sandbox.started() == ["a", "c"]),
        "{}",
        c.stderr()
    );
    assert_eq!(waiting(&sandbox.queue()), ["job"]);

    sandbox.release("a");
    assert!(eventually(|| sandbox.started() == ["a", "c", "b"]));
    sandbox.release("b");
    sandbox.release("c");
    for seat in [&mut a, &mut b, &mut c] {
        assert_eq!(seat.exit_code(), Some(0), "{}", seat.stderr());
    }
}

#[test]
fn a_waiter_whose_device_frees_is_not_passed_again() {
    let sandbox = Sandbox::new("device-turn", 2, &[("small", 1), ("big", 2)]);
    sandbox.connected();
    let mut a = sandbox.seat_on("a", SERIAL, "small", &held("a"));
    assert!(eventually(|| sandbox.started() == ["a"]));
    let mut b = sandbox.seat_on("b", SERIAL, "big", &held("b"));
    assert!(eventually(|| waiting(&sandbox.queue()) == ["big"]));
    let mut c = sandbox.seat("c", "small", &held("c"));
    assert!(eventually(|| sandbox.started() == ["a", "c"]));

    sandbox.release("a");
    assert_eq!(a.exit_code(), Some(0), "{}", a.stderr());
    let mut e = sandbox.seat("e", "small", &held("e"));
    assert!(eventually(|| waiting(&sandbox.queue()) == ["big", "small"]));
    assert!(
        never(|| sandbox.started().len() > 2),
        "{}",
        sandbox.read("trace")
    );

    sandbox.release("c");
    assert!(eventually(|| sandbox.started() == ["a", "c", "b"]));
    assert!(never(|| sandbox.started().len() > 3));
    sandbox.release("b");
    assert!(eventually(|| sandbox.started() == ["a", "c", "b", "e"]));
    sandbox.release("e");
    for seat in [&mut b, &mut c, &mut e] {
        assert_eq!(seat.exit_code(), Some(0), "{}", seat.stderr());
    }
}

#[test]
fn a_device_stays_held_while_its_command_outlives_the_seat() {
    let sandbox = Sandbox::new("device-orphan", 2, &[("job", 1)]);
    sandbox.connected();
    let mut a = sandbox.seat_on("a", SERIAL, "job", &held("a"));
    assert!(eventually(|| sandbox.started() == ["a"]));
    assert!(eventually(|| a.group_recorded()));
    a.kill();

    let mut b = sandbox.seat_on("b", SERIAL, "job", "echo start b >> trace");
    assert!(
        eventually(|| waiting(&sandbox.queue()) == ["job"]),
        "{}",
        b.stderr()
    );
    assert!(never(|| sandbox.started() != ["a"]));
    assert!(a.group_alive());

    a.kill_group();
    assert_eq!(b.exit_code(), Some(0), "{}", b.stderr());
    assert_eq!(sandbox.started(), ["a", "b"]);
}

#[test]
fn queue_shows_the_device_a_seat_waits_for() {
    let sandbox = Sandbox::new("device-queue", 2, &[("holder", 1), ("next", 1)]);
    sandbox.connected();
    let mut holder = sandbox.seat_on("holder", SERIAL, "holder", &held("holder"));
    assert!(eventually(|| sandbox.started() == ["holder"]));
    let mut next = sandbox.seat_on("next", SERIAL, "next", "echo start next >> trace");
    assert!(eventually(|| waiting(&sandbox.queue()) == ["next"]));

    let queue = sandbox.queue();
    assert_eq!(sizes(&queue), [("next", "1.0G")], "{queue}");
    assert!(
        queue
            .lines()
            .nth(1)
            .is_some_and(|line| line.contains(SERIAL)),
        "{queue}"
    );
    let reason = format!("기기 {SERIAL} 사용 중 (holder");
    assert!(
        eventually(|| next.stderr().contains(&reason)),
        "{}",
        next.stderr()
    );

    sandbox.release("holder");
    for seat in [&mut holder, &mut next] {
        assert_eq!(seat.exit_code(), Some(0), "{}", seat.stderr());
    }
}

#[test]
fn a_nested_seat_takes_only_the_device_its_outer_seat_holds() {
    let sandbox = Sandbox::new("nested-device", 1, &[("outer", 1), ("inner", 1)]);
    sandbox.connected();
    let inner = |name: &str, device: &str| {
        format!("'{BIN}' seat --device {device} inner -- /bin/sh -c 'echo start {name} >> trace'")
    };
    let mut outer = sandbox.seat_on(
        "outer",
        PHONE,
        "outer",
        &format!(
            "{} && {}",
            inner("same", PHONE_ALIAS),
            inner("other", SERIAL)
        ),
    );
    assert_eq!(outer.exit_code(), Some(1), "{}", outer.stderr());
    assert_eq!(sandbox.started(), ["same"]);
    assert!(
        outer.stderr().contains(&format!("--device {SERIAL}")),
        "{}",
        outer.stderr()
    );
}

#[test]
fn a_seat_on_a_simulator_reserves_the_simulator_once() {
    let sandbox = simulators("sim-memory");
    let mut build = sandbox.seat_on("build", SIM, "ios-build", &held("build"));
    assert!(
        eventually(|| sandbox.started() == ["build"]),
        "{}",
        build.stderr()
    );
    assert_eq!(uint(&sandbox.report(), "used"), 3 * GIB);
    sandbox.release("build");
    assert_eq!(build.exit_code(), Some(0), "{}", build.stderr());

    let mut sim = sandbox.seat_on("sim", SIM, "ios-sim", &held("sim"));
    assert!(
        eventually(|| sandbox.started() == ["build", "sim"]),
        "{}",
        sim.stderr()
    );
    assert_eq!(uint(&sandbox.report(), "used"), 2 * GIB);
    sandbox.release("sim");
    assert_eq!(sim.exit_code(), Some(0), "{}", sim.stderr());
}

#[test]
fn a_running_emulator_serial_is_its_avds_alias_and_shares_its_lock() {
    let sandbox = Sandbox::new("emu-alias", 4, &[("job", 1)]);
    sandbox.connected();
    sandbox.write("tools/avds", &[AVD]);
    sandbox.write("tools/emulators", &[&format!("emulator-5556 {AVD}")]);
    let mut a = sandbox.seat_on("a", AVD, "job", &held("a"));
    assert!(eventually(|| sandbox.started() == ["a"]), "{}", a.stderr());
    let mut b = sandbox.seat_on("b", "emulator-5556", "job", &held("b"));
    assert!(
        eventually(|| waiting(&sandbox.queue()) == ["job"]),
        "{}",
        b.stderr()
    );
    assert!(sandbox.queue().contains(AVD), "{}", sandbox.queue());
    assert!(never(|| sandbox.started() != ["a"]));

    sandbox.release("a");
    assert!(eventually(|| sandbox.started() == ["a", "b"]));
    sandbox.release("b");
    for seat in [&mut a, &mut b] {
        assert_eq!(seat.exit_code(), Some(0), "{}", seat.stderr());
    }
    assert_eq!(sandbox.occupancy().peak, 1, "{}", sandbox.read("trace"));
    assert!(
        sandbox.shutdowns().is_empty(),
        "{}",
        sandbox.read("tools/calls")
    );
}

#[test]
fn a_simulator_a_build_seat_booted_is_shut_down_once_when_the_seat_ends() {
    let sandbox = simulators("sim-build");
    let mut build = sandbox.seat_on("build", SIM, "ios-build", &boot(SIM));
    assert_eq!(build.exit_code(), Some(0), "{}", build.stderr());
    assert_eq!(sandbox.shutdowns(), [format!("simctl shutdown {SIM}")]);
    assert!(sandbox.lines("tools/booted").is_empty());
    assert!(build.stderr().contains(SIM), "{}", build.stderr());
    let report = sandbox.report();
    assert!(list(&report, "devices").is_empty(), "{report}");
}

#[test]
fn an_emulator_a_build_seat_started_is_killed_once_when_the_seat_ends() {
    let sandbox = Sandbox::new("emu-build", 4, &[("gradle-build", 1)]);
    sandbox.connected();
    sandbox.write("tools/avds", &[AVD]);
    let mut build = sandbox.seat_on("build", AVD, "gradle-build", &start(AVD));
    assert_eq!(build.exit_code(), Some(0), "{}", build.stderr());
    assert_eq!(sandbox.shutdowns(), ["-s emulator-5556 emu kill"]);
    assert!(sandbox.lines("tools/emulators").is_empty());
    assert!(build.stderr().contains(AVD), "{}", build.stderr());
    let report = sandbox.report();
    assert!(list(&report, "devices").is_empty(), "{report}");
}

#[test]
fn an_ios_sim_seat_leaves_its_simulator_running_and_borrowed() {
    let sandbox = simulators("sim-borrow");
    borrow(&sandbox);
    let report = sandbox.report();
    let devices = list(&report, "devices");
    assert_eq!(devices.len(), 1, "{report}");
    let device = &devices[0];
    assert_eq!(string(device, "type"), "simulator");
    assert_eq!(string(device, "id"), SIM);
    assert_eq!(string(device, "task"), "ios-sim");
    assert_eq!(type_of(field(device, "pid")), "null", "{report}");
    assert_eq!(field(device, "managed").to_string(), "true", "{report}");
    assert_eq!(uint(device, "memory"), 2 * GIB);
    assert!(uint(device, "idle") < 60, "{report}");
    assert_eq!(uint(&report, "used"), 2 * GIB);

    let status = sandbox.status();
    assert!(status.contains("켜 둔 기기 1개"), "{status}");
    assert!(
        status
            .lines()
            .any(|line| line.contains(SIM) && line.contains("뒤 끔")),
        "{status}"
    );
}

#[test]
fn an_emulator_an_android_emu_seat_started_in_its_tree_is_counted_once() {
    let sandbox = Sandbox::new("emu-borrow", 4, &[("android-emu", 2)]);
    sandbox.connected();
    sandbox.write("tools/avds", &[AVD]);
    let script = format!("{}; /bin/sleep 30 & echo $! > emulator.pid", start(AVD));
    let mut lend = sandbox.seat_on("lend", AVD, "android-emu", &script);
    assert_eq!(lend.exit_code(), Some(0), "{}", lend.stderr());
    let report = sandbox.report();
    kill("-KILL", sandbox.read("emulator.pid").trim());
    assert!(
        sandbox.shutdowns().is_empty(),
        "{}",
        sandbox.read("tools/calls")
    );
    assert_eq!(list(&report, "daemons").len(), 1, "{report}");
    let devices = list(&report, "devices");
    assert_eq!(devices.len(), 1, "{report}");
    assert_eq!(string(&devices[0], "type"), "emulator");
    assert_eq!(string(&devices[0], "id"), AVD);
    assert_eq!(uint(&report, "used"), 2 * GIB, "{report}");
}

#[test]
fn an_idle_borrowed_simulator_is_shut_down_after_the_threshold() {
    let sandbox = simulators("sim-idle");
    sandbox.set("idle = 2s");
    borrow(&sandbox);
    let mut early = sandbox.seat("early", "job", "true");
    assert_eq!(early.exit_code(), Some(0), "{}", early.stderr());
    assert!(
        sandbox.shutdowns().is_empty(),
        "{}",
        sandbox.read("tools/calls")
    );

    thread::sleep(Duration::from_secs(3));
    let mut late = sandbox.seat("late", "job", "true");
    assert_eq!(late.exit_code(), Some(0), "{}", late.stderr());
    assert_eq!(sandbox.shutdowns(), [format!("simctl shutdown {SIM}")]);
    assert!(sandbox.lines("tools/booted").is_empty());
    assert!(late.stderr().contains(SIM), "{}", late.stderr());
}

#[test]
fn a_borrowed_simulator_a_seat_holds_is_never_shut_down() {
    let sandbox = simulators("sim-held");
    borrow(&sandbox);
    let mut holder = sandbox.seat_on("holder", SIM, "ios-build", &held("holder"));
    assert!(
        eventually(|| sandbox.started() == ["holder"]),
        "{}",
        holder.stderr()
    );
    sandbox.set("idle = 0s");
    let mut plain = sandbox.seat("plain", "job", "true");
    assert_eq!(plain.exit_code(), Some(0), "{}", plain.stderr());
    let clean = sandbox.cleaner(true).output().expect("run maitred clean");
    assert!(clean.status.success(), "{clean:?}");
    assert!(
        sandbox.shutdowns().is_empty(),
        "{}",
        sandbox.read("tools/calls")
    );
    assert_eq!(uint(&sandbox.report(), "used"), 3 * GIB);

    sandbox.release("holder");
    assert_eq!(holder.exit_code(), Some(0), "{}", holder.stderr());
    let mut next = sandbox.seat("next", "job", "true");
    assert_eq!(next.exit_code(), Some(0), "{}", next.stderr());
    assert_eq!(sandbox.shutdowns(), [format!("simctl shutdown {SIM}")]);
    assert!(sandbox.lines("tools/booted").is_empty());
}

#[test]
fn a_simulator_maitred_did_not_boot_is_never_shut_down() {
    let sandbox = simulators("sim-not-ours");
    sandbox.write("tools/booted", &[SIM, OTHER_SIM]);
    sandbox.set("idle = 0s");
    let mut build = sandbox.seat_on("build", SIM, "ios-build", "true");
    assert_eq!(build.exit_code(), Some(0), "{}", build.stderr());
    let mut plain = sandbox.seat("plain", "job", "true");
    assert_eq!(plain.exit_code(), Some(0), "{}", plain.stderr());
    let clean = sandbox.cleaner(true).output().expect("run maitred clean");
    assert!(clean.status.success(), "{clean:?}");
    assert!(
        sandbox.shutdowns().is_empty(),
        "{}",
        sandbox.read("tools/calls")
    );
    assert_eq!(sandbox.lines("tools/booted"), [SIM, OTHER_SIM]);
}

#[test]
fn two_sweeps_at_once_shut_a_simulator_down_once() {
    let sandbox = simulators("sim-two-sweeps");
    borrow(&sandbox);
    sandbox.set("idle = 0s");
    sandbox.write("tools/slow", &["1"]);
    let sweeps: Vec<Child> = (0..2)
        .map(|_| sandbox.cleaner(true).spawn().expect("run maitred clean"))
        .collect();
    let mut reports = Vec::new();
    for sweep in sweeps {
        let out = sweep.wait_with_output().expect("wait for maitred clean");
        assert!(out.status.success(), "{out:?}");
        reports.push(String::from_utf8(out.stdout).expect("clean output is not UTF-8"));
    }
    assert_eq!(sandbox.shutdowns(), [format!("simctl shutdown {SIM}")]);
    assert!(sandbox.lines("tools/booted").is_empty());
    assert_eq!(
        reports.iter().filter(|out| out.contains(SIM)).count(),
        1,
        "{reports:?}"
    );
}

#[test]
fn a_simulator_that_never_shuts_down_blocks_no_seat_and_counts_until_a_sweep_sees_it_off() {
    let sandbox = simulators("sim-stuck");
    borrow(&sandbox);
    sandbox.set("idle = 0s");
    sandbox.write("tools/stuck", &["1"]);
    let mut user = sandbox.seat_on("user", SIM, "ios-build", "echo start user >> trace");
    assert_eq!(user.exit_code(), Some(0), "{}", user.stderr());
    assert_eq!(sandbox.started(), ["user"]);
    let report = sandbox.report();
    let devices = list(&report, "devices");
    assert_eq!(devices.len(), 1, "{report}");
    assert!(uint(&devices[0], "tries") >= 1, "{report}");
    let status = sandbox.status();
    assert!(status.contains("번 실패"), "{status}");

    let mut warning = String::new();
    let given_up = within(LIMIT, || {
        let out = sandbox.cleaner(true).output().expect("run maitred clean");
        warning = String::from_utf8_lossy(&out.stderr).into_owned();
        warning.contains("더는 관리하지 않습니다")
    });
    assert!(given_up, "{warning}");
    assert!(warning.contains(SIM), "{warning}");
    let tried_three_times = || {
        assert_eq!(
            sandbox.shutdowns().len(),
            3,
            "{}",
            sandbox.read("tools/calls")
        );
    };
    tried_three_times();
    assert_eq!(sandbox.lines("tools/booted"), [SIM]);
    let report = sandbox.report();
    let devices = list(&report, "devices");
    assert_eq!(devices.len(), 1, "{report}");
    assert_eq!(
        field(&devices[0], "managed").to_string(),
        "false",
        "{report}"
    );
    assert_eq!(uint(&devices[0], "tries"), 3, "{report}");
    assert_eq!(uint(&report, "used"), 2 * GIB, "{report}");
    let status = sandbox.status();
    assert!(
        status
            .lines()
            .any(|line| line.contains(SIM) && line.contains("관리 중단, 켜져 있음")),
        "{status}"
    );

    sandbox.set("cost.big = 2G");
    let mut holder = sandbox.seat("holder", "job", &held("holder"));
    assert!(
        eventually(|| sandbox.started() == ["user", "holder"]),
        "{}",
        holder.stderr()
    );
    let mut big = sandbox.seat("big", "big", "echo start big >> trace");
    assert!(
        eventually(|| reason(&big).is_some_and(|wait| wait.contains("예산 부족"))),
        "{}",
        big.stderr()
    );
    assert!(never(|| sandbox.started().len() > 2));
    tried_three_times();

    sandbox.write("tools/booted", &[]);
    assert_eq!(big.exit_code(), Some(0), "{}", big.stderr());
    assert_eq!(sandbox.started(), ["user", "holder", "big"]);
    assert!(list(&sandbox.report(), "devices").is_empty());
    tried_three_times();
    sandbox.release("holder");
    assert_eq!(holder.exit_code(), Some(0), "{}", holder.stderr());
}

fn a_seat_gets_the_simulator_only_once_it_is_off(
    sandbox: &Sandbox,
    limit: Duration,
) -> Vec<String> {
    let script = format!("{}; {}", boot(SIM), held("next"));
    let mut next = sandbox.seat_on("next", SIM, "ios-sim", &script);
    assert!(
        within(SLOW, || reason(&next)
            .is_some_and(|wait| wait.contains("끄는 중"))),
        "{}",
        next.stderr()
    );
    assert!(
        within(limit, || sandbox.started() == ["next"]),
        "{}",
        next.stderr()
    );
    let calls = sandbox.lines("tools/calls");
    let booted = format!("simctl boot {SIM}");
    let handed = calls
        .iter()
        .rposition(|call| *call == booted)
        .expect("next booted the simulator");
    assert!(
        calls[..handed].contains(&format!("off {SIM}")),
        "next got the simulator before it was off:\n{}",
        calls.join("\n")
    );
    let before = calls[..handed].to_vec();

    sandbox.release("next");
    assert_eq!(next.exit_code(), Some(0), "{}", next.stderr());
    let calls = sandbox.lines("tools/calls");
    assert!(
        calls[handed..]
            .iter()
            .all(|call| !call.starts_with("simctl shutdown") && !call.starts_with("off ")),
        "{}",
        calls.join("\n")
    );
    assert_eq!(sandbox.lines("tools/booted"), [SIM]);
    let report = sandbox.report();
    let devices = list(&report, "devices");
    assert_eq!(devices.len(), 1, "{report}");
    assert_eq!(
        field(&devices[0], "managed").to_string(),
        "true",
        "{report}"
    );
    before
}

fn every_shutdown_ended(calls: &[String]) {
    let count = |prefix: &str| calls.iter().filter(|call| call.starts_with(prefix)).count();
    assert_eq!(
        count("simctl shutdown"),
        count("ended simctl shutdown"),
        "a shutdown still ran when next got the simulator:\n{}",
        calls.join("\n")
    );
}

fn a_sweep_dying_mid_shutdown(signal: &str) {
    let sandbox = simulators(&format!("sim-orphan{signal}"));
    borrow(&sandbox);
    sandbox.set("idle = 0s");
    sandbox.write("tools/slow-shutdown", &["3"]);
    let mut sweep = Sweep(sandbox.cleaner(true).spawn().expect("run maitred clean"));
    assert!(
        within(SLOW, || !sandbox.shutdowns().is_empty()),
        "{}",
        sandbox.read("tools/calls")
    );
    assert!(kill(signal, &sweep.0.id().to_string()));
    sweep.0.wait().expect("wait for maitred clean");
    let status = sandbox.status();
    assert!(status.contains("남은 끄기 도구"), "{status}");
    every_shutdown_ended(&a_seat_gets_the_simulator_only_once_it_is_off(
        &sandbox, SLOW,
    ));
}

#[test]
fn a_sweep_terminated_mid_shutdown_hands_the_simulator_over_only_after_its_tool() {
    a_sweep_dying_mid_shutdown("-TERM");
}

#[test]
fn a_sweep_killed_mid_shutdown_hands_the_simulator_over_only_after_its_tool() {
    a_sweep_dying_mid_shutdown("-KILL");
}

#[test]
fn a_mark_left_by_a_dead_sweep_is_settled_by_reading_the_simulator_again() {
    let sandbox = simulators("sim-orphan-read");
    borrow(&sandbox);
    sandbox.set("idle = 0s");
    sandbox.write("tools/slow-shutdown", &["1"]);
    let mut sweep = Sweep(sandbox.cleaner(true).spawn().expect("run maitred clean"));
    assert!(
        within(SLOW, || !sandbox.shutdowns().is_empty()),
        "{}",
        sandbox.read("tools/calls")
    );
    assert!(kill("-KILL", &sweep.0.id().to_string()));
    sweep.0.wait().expect("wait for maitred clean");
    let ended = format!("ended simctl shutdown {SIM}");
    assert!(
        within(SLOW, || sandbox.lines("tools/calls").contains(&ended)),
        "{}",
        sandbox.read("tools/calls")
    );
    let status = sandbox.status();
    assert!(status.contains("상태를 다시 봄"), "{status}");

    let out = sandbox.cleaner(true).output().expect("run maitred clean");
    assert!(out.status.success(), "{out:?}");
    assert!(list(&sandbox.report(), "devices").is_empty());
    assert_eq!(
        sandbox.shutdowns().len(),
        1,
        "{}",
        sandbox.read("tools/calls")
    );
}

#[test]
fn a_build_seat_terminated_mid_shutdown_hands_the_simulator_over_only_after_its_tool() {
    let sandbox = simulators("sim-orphan-seat");
    sandbox.write("tools/slow-shutdown", &["3"]);
    let mut build = sandbox.seat_on("build", SIM, "ios-build", &boot(SIM));
    assert!(
        within(SLOW, || !sandbox.shutdowns().is_empty()),
        "{}",
        build.stderr()
    );
    assert!(kill("-TERM", &build.pid()));
    build.wait(LIMIT).expect("the build seat ends");
    every_shutdown_ended(&a_seat_gets_the_simulator_only_once_it_is_off(
        &sandbox, SLOW,
    ));
}

#[test]
fn a_shutdown_that_outlives_the_tool_timeout_is_read_back_before_a_seat_gets_the_simulator() {
    let sandbox = simulators("sim-timeout");
    borrow(&sandbox);
    sandbox.set("idle = 0s");
    sandbox.write("tools/hang", &["1"]);
    let sweep = sandbox.cleaner(true).spawn().expect("run maitred clean");
    assert!(
        within(SLOW, || !sandbox.shutdowns().is_empty()),
        "{}",
        sandbox.read("tools/calls")
    );
    let script = format!("{}; {}", boot(SIM), held("next"));
    let mut next = sandbox.seat_on("next", SIM, "ios-sim", &script);
    assert!(
        within(SLOW, || reason(&next)
            .is_some_and(|wait| wait.contains("끄는 중"))),
        "{}",
        next.stderr()
    );
    let out = sweep.wait_with_output().expect("wait for maitred clean");
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "{stdout}{stderr}");
    assert!(stdout.contains(&format!("{SIM}를 껐습니다")), "{stdout}");

    assert!(
        within(SLOW, || sandbox.started() == ["next"]),
        "{}",
        next.stderr()
    );
    sandbox.release("next");
    assert_eq!(next.exit_code(), Some(0), "{}", next.stderr());
    assert_eq!(sandbox.lines("tools/booted"), [SIM]);
}

#[test]
fn a_simulator_still_shutting_down_when_the_tool_times_out_is_handed_over_only_once_off() {
    let sandbox = simulators("sim-timeout-shutting");
    borrow(&sandbox);
    sandbox.set("idle = 0s");
    sandbox.write("tools/transit", &["33"]);
    sandbox.write("tools/hang", &["1"]);
    let _sweep = Sweep(sandbox.cleaner(true).spawn().expect("run maitred clean"));
    assert!(
        within(SLOW, || !sandbox.shutdowns().is_empty()),
        "{}",
        sandbox.read("tools/calls")
    );
    a_seat_gets_the_simulator_only_once_it_is_off(&sandbox, Duration::from_secs(45));
}

#[test]
fn a_mark_taken_over_while_the_simulator_is_still_shutting_down_holds_it_until_it_is_off() {
    let sandbox = simulators("sim-orphan-shutting");
    borrow(&sandbox);
    sandbox.set("idle = 0s");
    sandbox.write("tools/slow-shutdown", &["2"]);
    sandbox.write("tools/transit", &["4"]);
    let mut sweep = Sweep(sandbox.cleaner(true).spawn().expect("run maitred clean"));
    assert!(
        within(SLOW, || !sandbox.shutdowns().is_empty()),
        "{}",
        sandbox.read("tools/calls")
    );
    assert!(kill("-KILL", &sweep.0.id().to_string()));
    sweep.0.wait().expect("wait for maitred clean");
    let before = a_seat_gets_the_simulator_only_once_it_is_off(&sandbox, SLOW);
    every_shutdown_ended(&before);
    assert_eq!(
        before
            .iter()
            .filter(|call| call.starts_with("simctl shutdown"))
            .count(),
        1,
        "the sweep that took the mark over shut the simulator down again:\n{}",
        before.join("\n")
    );
}

#[test]
fn a_simulator_still_shutting_down_past_the_deadline_stays_blocked_until_a_later_sweep_sees_it_off()
{
    let sandbox = simulators("sim-unsettled");
    borrow(&sandbox);
    sandbox.set("idle = 0s");
    sandbox.write("tools/transit", &["36"]);
    let out = sandbox.cleaner(true).output().expect("run maitred clean");
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(1), "{stdout}{stderr}");
    assert!(
        stderr.contains(SIM) && stderr.contains("꺼지지 않았습니다"),
        "{stdout}{stderr}"
    );
    let status = sandbox.status();
    assert!(
        status
            .lines()
            .any(|line| line.contains(SIM) && line.contains("꺼지는 중")),
        "{status}"
    );
    let later = Sweep(sandbox.cleaner(true).spawn().expect("run maitred clean"));
    let taken = format!("끄는 중 (pid {})", later.0.id());
    assert!(
        within(SLOW, || sandbox.status().contains(&taken)),
        "{}",
        sandbox.status()
    );
    every_shutdown_ended(&a_seat_gets_the_simulator_only_once_it_is_off(
        &sandbox, SLOW,
    ));
}

fn simctl_lists(sandbox: &Sandbox) -> usize {
    sandbox
        .lines("tools/calls")
        .iter()
        .filter(|call| call.starts_with("simctl list"))
        .count()
}

fn stuck_shutting_down(sandbox: &Sandbox) -> String {
    sandbox.write("tools/transit", &["3600"]);
    let out = sandbox.cleaner(true).output().expect("run maitred clean");
    let stderr = String::from_utf8_lossy(&out.stderr).into_owned();
    assert_eq!(out.status.code(), Some(1), "{stderr}");
    assert!(
        stderr.contains(SIM) && stderr.contains("꺼지지 않았습니다"),
        "{stderr}"
    );
    stderr
}

fn a_seat_without_a_device_starts_at_once(sandbox: &Sandbox) {
    let lists = simctl_lists(sandbox);
    let started = Instant::now();
    let mut job = sandbox.seat("job", "job", "echo start job >> trace");
    assert_eq!(job.exit_code(), Some(0), "{}", job.stderr());
    let took = started.elapsed();
    assert!(took < QUICK, "job took {took:?}:\n{}", job.stderr());
    assert_eq!(sandbox.started(), ["job"]);
    assert_eq!(
        simctl_lists(sandbox),
        lists,
        "job read the stuck simulator:\n{}",
        sandbox.read("tools/calls")
    );
}

fn the_waiter_booted_it_only_once_off(sandbox: &Sandbox, next: &mut Seat) {
    let calls = sandbox.lines("tools/calls");
    let off = calls.iter().position(|call| *call == format!("off {SIM}"));
    let booted = calls
        .iter()
        .rposition(|call| *call == format!("simctl boot {SIM}"));
    assert!(
        off.is_some_and(|off| booted.is_some_and(|booted| off < booted)),
        "next booted the simulator before it was off:\n{}",
        calls.join("\n")
    );
    sandbox.release("next");
    assert_eq!(next.exit_code(), Some(0), "{}", next.stderr());
    assert_eq!(sandbox.lines("tools/booted"), [SIM]);
}

#[test]
fn a_simulator_stuck_shutting_down_delays_no_seat_that_does_not_want_it() {
    let sandbox = simulators("sim-stuck-shutting");
    borrow(&sandbox);
    sandbox.set("idle = 0s");
    stuck_shutting_down(&sandbox);
    a_seat_without_a_device_starts_at_once(&sandbox);

    let script = format!("{}; {}", boot(SIM), held("next"));
    let mut next = sandbox.seat_on("next", SIM, "ios-sim", &script);
    assert!(
        within(SLOW, || reason(&next)
            .is_some_and(|wait| wait.contains("끄는 중"))),
        "{}",
        next.stderr()
    );
    let lists = simctl_lists(&sandbox);
    assert!(
        never(|| simctl_lists(&sandbox) > lists),
        "next read the simulator again within {REREAD:?}:\n{}",
        sandbox.read("tools/calls")
    );
    sandbox.write("tools/shutting", &[&format!("{SIM} 0")]);
    assert!(
        within(REREAD + SLOW, || sandbox.started() == ["job", "next"]),
        "{}",
        next.stderr()
    );
    the_waiter_booted_it_only_once_off(&sandbox, &mut next);
}

#[test]
fn a_given_up_simulator_stuck_shutting_down_blocks_only_its_own_waiters() {
    let sandbox = simulators("sim-given-up-shutting");
    borrow(&sandbox);
    sandbox.set("idle = 0s");
    sandbox.write("tools/stuck", &["1"]);
    for _ in 0..2 {
        let out = sandbox.cleaner(true).output().expect("run maitred clean");
        assert_eq!(out.status.code(), Some(1), "{out:?}");
    }
    fs::remove_file(sandbox.path("tools/stuck")).expect("remove the stuck flag");
    let warning = stuck_shutting_down(&sandbox);
    assert!(warning.contains("더는 관리하지 않습니다"), "{warning}");

    let status = sandbox.status();
    assert!(
        status
            .lines()
            .any(|line| line.contains("꺼지는 중에서 멈춤")
                && line.contains(&format!("xcrun simctl shutdown {SIM}"))),
        "{status}"
    );
    let report = sandbox.report();
    let devices = list(&report, "devices");
    assert_eq!(devices.len(), 1, "{report}");
    assert_eq!(
        field(&devices[0], "closing").to_string(),
        "true",
        "{report}"
    );
    assert_eq!(
        field(&devices[0], "managed").to_string(),
        "true",
        "{report}"
    );
    assert_eq!(uint(&devices[0], "tries"), 3, "{report}");

    thread::sleep(REREAD + Duration::from_secs(1));
    a_seat_without_a_device_starts_at_once(&sandbox);

    let script = format!("{}; {}", boot(SIM), held("next"));
    let mut next = sandbox.seat_on("next", SIM, "ios-sim", &script);
    let taken = format!("끄는 중 (pid {})", next.pid());
    assert!(
        within(SLOW, || sandbox.status().contains(&taken)),
        "{}",
        sandbox.status()
    );
    sandbox.write("tools/shutting", &[&format!("{SIM} 0")]);
    assert!(
        within(SLOW, || sandbox.started() == ["job", "next"]),
        "{}",
        next.stderr()
    );
    the_waiter_booted_it_only_once_off(&sandbox, &mut next);
}

#[test]
fn a_seat_waits_until_a_simulator_someone_is_shutting_down_is_off_before_claiming_it() {
    let sandbox = simulators("sim-claim-shutting");
    sandbox.write("tools/booted", &[SIM]);
    sandbox.write("tools/shutting", &[&format!("{SIM} {}", unix_now() + 3)]);
    let script = format!("{}; {}", boot(SIM), held("next"));
    let mut next = sandbox.seat_on("next", SIM, "ios-sim", &script);
    assert!(
        within(SLOW, || sandbox.started() == ["next"]),
        "{}",
        next.stderr()
    );
    let calls = sandbox.lines("tools/calls");
    let at = |line: String| calls.iter().position(|call| *call == line);
    let off = at(format!("off {SIM}"));
    let booted = at(format!("simctl boot {SIM}"));
    assert!(
        off.is_some_and(|off| booted.is_some_and(|booted| off < booted)),
        "next booted the simulator before it was off:\n{}",
        calls.join("\n")
    );

    sandbox.release("next");
    assert_eq!(next.exit_code(), Some(0), "{}", next.stderr());
    assert_eq!(sandbox.lines("tools/booted"), [SIM]);
    let report = sandbox.report();
    let devices = list(&report, "devices");
    assert_eq!(devices.len(), 1, "{report}");
    assert_eq!(
        field(&devices[0], "managed").to_string(),
        "true",
        "{report}"
    );
}

fn an_emulator_lingering_after_emu_kill(name: &str, how: &str, restart: Option<&str>) {
    let sandbox = Sandbox::new(name, 4, &[("android-emu", 2)]);
    sandbox.connected();
    sandbox.write("tools/avds", &[AVD]);
    let mut lend = sandbox.seat_on("lend", AVD, "android-emu", &start(AVD));
    assert_eq!(lend.exit_code(), Some(0), "{}", lend.stderr());
    sandbox.set("idle = 0s");
    sandbox.write("tools/linger", &[&format!("3 {how}")]);
    if let Some(restart) = restart {
        sandbox.write("tools/restart-on-kill", &[restart]);
    }
    let mut sweep = Sweep(sandbox.cleaner(true).spawn().expect("run maitred clean"));
    assert!(
        within(SLOW, || !sandbox.shutdowns().is_empty()),
        "{}",
        sandbox.read("tools/calls")
    );
    let script = format!("{}; {}", start(AVD), held("next"));
    let mut next = sandbox.seat_on("next", AVD, "android-emu", &script);
    assert!(
        within(SLOW, || sandbox.started() == ["next"]),
        "{}",
        next.stderr()
    );
    assert!(sweep.0.wait().expect("wait for maitred clean").success());
    let calls = sandbox.lines("tools/calls");
    let gone = calls.iter().position(|call| call == "gone emulator-5556");
    let started = calls
        .iter()
        .rposition(|call| *call == format!("-avd {AVD}"));
    assert!(
        gone.is_some_and(|gone| started.is_some_and(|started| gone < started)),
        "next started its emulator before the killed one was gone:\n{}",
        calls.join("\n")
    );

    sandbox.release("next");
    assert_eq!(next.exit_code(), Some(0), "{}", next.stderr());
    assert_eq!(
        sandbox.lines("tools/emulators"),
        [format!("emulator-5556 {AVD}")]
    );
    let report = sandbox.report();
    let devices = list(&report, "devices");
    assert_eq!(devices.len(), 1, "{report}");
    assert_eq!(string(&devices[0], "type"), "emulator");
    assert_eq!(
        field(&devices[0], "managed").to_string(),
        "true",
        "{report}"
    );
}

#[test]
fn an_emulator_still_listed_after_emu_kill_is_handed_over_only_once_gone() {
    an_emulator_lingering_after_emu_kill("emu-linger", "device-console", None);
}

#[test]
fn an_emulator_listed_offline_after_emu_kill_is_handed_over_only_once_gone() {
    an_emulator_lingering_after_emu_kill("emu-offline", "offline", None);
}

#[test]
fn an_emulator_whose_console_closed_after_emu_kill_is_handed_over_only_once_gone() {
    an_emulator_lingering_after_emu_kill("emu-silent", "offline-silent", None);
}

#[test]
fn an_emulator_killed_while_the_adb_server_restarts_is_handed_over_only_once_gone() {
    an_emulator_lingering_after_emu_kill("emu-restart", "device-console", Some("2 started"));
}

#[test]
fn an_emulator_killed_while_adb_cannot_reach_its_server_is_handed_over_only_once_gone() {
    an_emulator_lingering_after_emu_kill("emu-restart-fail", "device-console", Some("2 fail"));
}

#[test]
fn a_simulator_whose_claiming_seat_was_killed_is_shut_down_by_the_next_sweep() {
    let sandbox = simulators("sim-killed");
    let script = format!("{}; {}", boot(SIM), held("killed"));
    let mut killed = sandbox.seat_on("killed", SIM, "ios-build", &script);
    assert!(
        eventually(|| sandbox.started() == ["killed"] && killed.group_recorded()),
        "{}",
        killed.stderr()
    );
    killed.kill();
    killed.kill_group();
    assert!(eventually(|| !killed.group_alive()));
    assert!(
        sandbox.shutdowns().is_empty(),
        "{}",
        sandbox.read("tools/calls")
    );

    let mut next = sandbox.seat("next", "job", "true");
    assert_eq!(next.exit_code(), Some(0), "{}", next.stderr());
    assert_eq!(sandbox.shutdowns(), [format!("simctl shutdown {SIM}")]);
    assert!(sandbox.lines("tools/booted").is_empty());
}

#[test]
fn a_slow_simctl_delays_no_other_seat_or_status() {
    let sandbox = simulators("sim-slow");
    borrow(&sandbox);
    sandbox.set("idle = 0s");
    sandbox.write("tools/slow", &["4"]);
    let before = sandbox.lines("tools/calls").len();
    let mut sweep = Sweep(sandbox.cleaner(true).spawn().expect("run maitred clean"));
    let closing = format!("끄는 중 (pid {})", sweep.0.id());
    let quick = Duration::from_millis(1500);
    for (phase, call) in ["simctl list", "simctl shutdown"].into_iter().enumerate() {
        let inside = within(SLOW, || {
            sandbox.lines("tools/calls")[before..]
                .iter()
                .any(|line| line.starts_with(call))
        });
        assert!(inside, "{}", sandbox.read("tools/calls"));
        let begun = Instant::now();
        let mut plain = sandbox.seat(&format!("plain{phase}"), "job", "true");
        assert_eq!(plain.exit_code(), Some(0), "{}", plain.stderr());
        assert!(
            begun.elapsed() < quick,
            "{call}: seat took {:?}",
            begun.elapsed()
        );
        let begun = Instant::now();
        let status = sandbox.status();
        assert!(
            begun.elapsed() < quick,
            "{call}: status took {:?}",
            begun.elapsed()
        );
        assert!(status.contains(&closing), "{call}: {status}");
        assert_eq!(sandbox.lines("tools/booted"), [SIM], "{call} ended first");
    }

    assert!(sweep.0.wait().expect("wait for maitred clean").success());
    assert_eq!(sandbox.shutdowns(), [format!("simctl shutdown {SIM}")]);
    assert!(sandbox.lines("tools/booted").is_empty());
}

#[test]
fn a_seat_waits_while_a_sweep_shuts_its_device_down() {
    let sandbox = simulators("sim-closing");
    borrow(&sandbox);
    sandbox.set("idle = 0s");
    sandbox.write("tools/slow", &["3"]);
    let lists = || {
        sandbox
            .lines("tools/calls")
            .iter()
            .filter(|call| call.starts_with("simctl list"))
            .count()
    };
    let before = lists();
    let mut sweep = Sweep(sandbox.cleaner(true).spawn().expect("run maitred clean"));
    assert!(within(SLOW, || lists() > before));

    let script = format!("{}; echo start next >> trace", boot(SIM));
    let mut next = sandbox.seat_on("next", SIM, "ios-build", &script);
    assert!(
        within(SLOW, || reason(&next)
            .is_some_and(|wait| wait.contains("끄는 중"))),
        "{}",
        next.stderr()
    );
    fs::remove_file(sandbox.path("tools/slow")).expect("remove the slow marker");
    assert!(sweep.0.wait().expect("wait for maitred clean").success());
    assert_eq!(
        next.wait(SLOW).and_then(|status| status.code()),
        Some(0),
        "{}",
        next.stderr()
    );
    assert_eq!(sandbox.started(), ["next"]);
    let booted = format!("simctl boot {SIM}");
    let shutdown = format!("simctl shutdown {SIM}");
    let calls: Vec<String> = sandbox
        .lines("tools/calls")
        .into_iter()
        .filter(|call| *call == booted || *call == shutdown)
        .collect();
    assert_eq!(calls, [&*booted, &shutdown, &booted, &shutdown]);
}

#[test]
fn clean_previews_the_devices_a_sweep_would_shut_down() {
    let sandbox = simulators("sim-preview");
    borrow(&sandbox);
    let calls = sandbox.read("tools/calls");
    let preview = |expected: &str| {
        let out = sandbox.cleaner(false).output().expect("run maitred clean");
        assert!(out.status.success(), "{out:?}");
        let stdout = String::from_utf8(out.stdout).expect("clean output is not UTF-8");
        assert!(stdout.contains(expected), "{expected} missing:\n{stdout}");
        stdout
    };
    assert!(!preview("끌 기기 없음").contains(SIM));
    sandbox.set("idle = 0s");
    assert!(preview("끌 기기 1개").contains(SIM));
    assert_eq!(sandbox.read("tools/calls"), calls);
    assert_eq!(sandbox.lines("tools/booted"), [SIM]);
}

#[test]
fn a_broken_config_fails_only_the_device_part_of_clean() {
    let sandbox = simulators("sim-broken-config");
    borrow(&sandbox);
    sandbox.set("idle = soon");
    let out = sandbox.cleaner(true).output().expect("run maitred clean");
    assert_eq!(out.status.code(), Some(1), "{out:?}");
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stdout.contains("지울 대상 없음"), "{stdout}");
    assert!(stderr.contains("`soon`"), "{stderr}");
    assert!(
        sandbox.shutdowns().is_empty(),
        "{}",
        sandbox.read("tools/calls")
    );
}

#[test]
fn clean_creates_no_state_dir() {
    let sandbox = Sandbox::bare("clean-no-state");
    let state = sandbox.path("state");
    for delete in [false, true] {
        let out = sandbox
            .cleaner(delete)
            .env("MAITRED_STATE_DIR", &state)
            .output()
            .expect("run maitred clean");
        assert!(out.status.success(), "{out:?}");
    }
    assert!(!state.exists());
}

struct Busy {
    _seats: Vec<Seat>,
    sandbox: Sandbox,
    gone: String,
}

fn busy(name: &str) -> Busy {
    let sandbox = Sandbox::sized(
        name,
        200 * MIB,
        &[
            ("holder", 100 * MIB),
            ("job", 40 * MIB),
            ("gone", 10 * MIB),
            ("big", 64 * MIB),
        ],
    );
    sandbox.connected();
    let mut leftover = sandbox.seat(
        "leftover",
        "job",
        &format!("({DD} | /bin/sleep 60) >/dev/null 2>&1 & /bin/sleep 0.5"),
    );
    assert_eq!(leftover.exit_code(), Some(0), "{}", leftover.stderr());
    let holder = sandbox.seat_on("holder", SERIAL, "holder", &held("holder"));
    let mut gone = sandbox.seat("gone", "gone", &held("gone"));
    assert!(eventually(|| sandbox.started().len() == 2));
    assert!(eventually(
        || holder.group_recorded() && gone.group_recorded()
    ));
    let big = sandbox.seat("big", "big", "echo start big >> trace");
    assert!(eventually(|| reason(&big).is_some()), "{}", big.stderr());
    sandbox.pause(&big);

    gone.kill();
    gone.kill_group();
    assert!(eventually(|| !gone.group_alive()));
    assert!(!gone.record().is_empty(), "the killed seat left no record");
    fs::write(sandbox.path("seats/999999999"), "garbage\n").expect("write a broken seat");
    fs::write(sandbox.path("daemons/999999998"), "garbage\n").expect("write a broken daemon");
    Busy {
        gone: gone.pid(),
        _seats: vec![leftover, holder, gone, big],
        sandbox,
    }
}

#[test]
fn status_with_nothing_seated_shows_the_whole_budget_free_and_creates_nothing() {
    let sandbox = Sandbox::bare("status-empty");
    let usual_apps = memsize() - 3 * GIB;
    fs::write(
        sandbox.path("config"),
        format!("usual_apps = {usual_apps}\nheadroom = 2G\ncost.job = 1G\n"),
    )
    .expect("write config");

    let status = sandbox.status();
    let lines: Vec<&str> = status.lines().collect();
    assert_eq!(
        lines[..2],
        [
            format!(
                "예산 1.0G = 메모리 {} - 평소 앱 {} - 여유 2.0G",
                gib(memsize()),
                gib(usual_apps)
            ),
            "사용 0B, 남음 1.0G, 압력 normal".to_owned(),
        ],
        "{status}"
    );
    assert!(lines.contains(&"앉은 작업 없음"), "{status}");
    assert!(lines.contains(&"대기 없음"), "{status}");

    let report = sandbox.report();
    assert_eq!(uint(&report, "total"), memsize(), "{report}");
    assert_eq!(uint(&report, "usual_apps"), usual_apps, "{report}");
    assert_eq!(uint(&report, "headroom"), 2 * GIB, "{report}");
    assert_eq!(uint(&report, "budget"), GIB, "{report}");
    assert_eq!(uint(&report, "used"), 0, "{report}");
    assert_eq!(uint(&report, "free"), GIB, "{report}");
    for key in ["seated", "waiting", "daemons", "devices", "stale"] {
        assert!(list(&report, key).is_empty(), "{report}");
    }

    assert_eq!(sandbox.queue(), "대기 없음\n");
    let files: Vec<_> = fs::read_dir(&sandbox.dir)
        .expect("read the state dir")
        .map(|entry| entry.expect("state dir entry").file_name())
        .collect();
    assert_eq!(files, ["config"]);
}

#[test]
fn status_shows_the_numbers_admission_uses() {
    let sandbox = Sandbox::sized(
        "status-admit",
        200 * MIB,
        &[("holder", 100 * MIB), ("job", 40 * MIB), ("big", 64 * MIB)],
    );
    sandbox.connected();
    let mut leftover = sandbox.seat(
        "leftover",
        "job",
        &format!("({DD} | /bin/sleep 60) >/dev/null 2>&1 & /bin/sleep 0.5"),
    );
    assert_eq!(leftover.exit_code(), Some(0), "{}", leftover.stderr());
    let mut holder = sandbox.seat_on("holder", SERIAL, "holder", &held("holder"));
    assert!(eventually(|| sandbox.started() == ["holder"]));
    let mut big = sandbox.seat("big", "big", "echo start big >> trace");
    assert!(eventually(|| reason(&big).is_some()), "{}", big.stderr());
    let wait = reason(&big).unwrap_or_default();
    assert!(wait.starts_with("예산 부족"), "{wait}");

    let mut report = sandbox.report();
    let same = eventually(|| {
        report = sandbox.report();
        list(&report, "waiting")
            .first()
            .is_some_and(|waiter| waiter.get("reason").and_then(Json::as_str) == Some(&wait))
    });
    assert!(same, "{wait}\n{report}");
    let waiter = &list(&report, "waiting")[0];
    assert_eq!(string(waiter, "task"), "big");
    assert_eq!(string(waiter, "blocked_by"), "budget");
    assert_eq!(uint(waiter, "position"), 1);

    let seated = list(&report, "seated");
    assert_eq!(seated.len(), 1, "{report}");
    assert_eq!(string(&seated[0], "task"), "holder");
    assert_eq!(string(&seated[0], "device"), SERIAL);
    assert_eq!(uint(&seated[0], "pid").to_string(), holder.pid());
    let devices = list(&report, "devices");
    assert_eq!(devices.len(), 1, "{report}");
    assert_eq!(string(&devices[0], "type"), "physical");
    assert_eq!(string(&devices[0], "id"), SERIAL);
    assert_eq!(string(&devices[0], "task"), "holder");
    assert_eq!(uint(&devices[0], "pid").to_string(), holder.pid());

    let daemons = list(&report, "daemons");
    assert!(!daemons.is_empty(), "{report}");
    assert!(daemons.iter().all(|daemon| string(daemon, "task") == "job"));
    let footprint: u64 = daemons.iter().map(|daemon| uint(daemon, "footprint")).sum();
    let used = uint(&report, "used");
    assert_eq!(used, uint(&seated[0], "memory") + footprint, "{report}");
    assert_eq!(uint(&report, "budget"), 200 * MIB, "{report}");
    assert_eq!(uint(&report, "free"), 200 * MIB - used, "{report}");
    assert!(
        wait.starts_with(&format!("예산 부족 (사용 중 {} + ", mib(used))),
        "{wait}\n{report}"
    );
    assert!(wait.ends_with("> 예산 200.0M)"), "{wait}");

    assert!(
        eventually(|| sandbox
            .status()
            .lines()
            .any(|line| line.starts_with("  1  big  64.0M  ") && line.ends_with(&wait))),
        "{wait}\n{}",
        sandbox.status()
    );
    assert!(
        eventually(|| sandbox.status().contains(&sandbox.queue())),
        "{}\n{}",
        sandbox.queue(),
        sandbox.status()
    );

    sandbox.release("holder");
    for seat in [&mut holder, &mut big] {
        assert_eq!(seat.exit_code(), Some(0), "{}", seat.stderr());
    }
}

#[test]
fn status_json_has_every_documented_field() {
    let busy = busy("status-json");
    let report = busy.sandbox.report();
    shaped(
        &report,
        &[
            ("total", "number"),
            ("usual_apps", "number"),
            ("headroom", "number"),
            ("budget", "number"),
            ("used", "number"),
            ("free", "number"),
            ("pressure", "string"),
            ("seated", "array"),
            ("waiting", "array"),
            ("daemons", "array"),
            ("devices", "array"),
            ("costs", "object"),
            ("stale", "array"),
        ],
    );
    assert_eq!(string(&report, "pressure"), "normal");

    let seated = list(&report, "seated");
    assert!(!seated.is_empty(), "{report}");
    for seat in seated {
        shaped(seat, &SEAT_FIELDS);
    }
    let waiting = list(&report, "waiting");
    assert!(!waiting.is_empty(), "{report}");
    for waiter in waiting {
        shaped(waiter, &SEAT_FIELDS);
        shaped(
            waiter,
            &[
                ("position", "number"),
                ("blocked_by", "string|null"),
                ("reason", "string|null"),
            ],
        );
    }
    assert_eq!(string(&waiting[0], "blocked_by"), "budget");

    let daemons = list(&report, "daemons");
    assert!(!daemons.is_empty(), "{report}");
    for daemon in daemons {
        shaped(
            daemon,
            &[
                ("pid", "number"),
                ("name", "string"),
                ("project", "string"),
                ("task", "string"),
                ("footprint", "number"),
            ],
        );
    }
    let devices = list(&report, "devices");
    assert!(!devices.is_empty(), "{report}");
    for device in devices {
        shaped(
            device,
            &[
                ("type", "string"),
                ("id", "string"),
                ("task", "string"),
                ("pid", "number|null"),
                ("memory", "number"),
                ("managed", "bool"),
                ("closing", "bool"),
                ("idle", "number|null"),
            ],
        );
    }

    let costs = field(&report, "costs");
    shaped(
        costs,
        &[
            ("machine", "string"),
            ("project", "string"),
            ("tasks", "array"),
        ],
    );
    assert_eq!(string(costs, "machine"), machine());
    assert_eq!(string(costs, "project"), canonical(&busy.sandbox.dir));
    let tasks = list(costs, "tasks");
    for row in tasks {
        shaped(
            row,
            &[
                ("task", "string"),
                ("cost", "number|null"),
                ("default", "number|null"),
                ("peak", "number|null"),
                ("peak_at", "number|null"),
                ("peak_age", "number|null"),
            ],
        );
    }
    let row = |task: &str| {
        tasks
            .iter()
            .find(|row| string(row, "task") == task)
            .unwrap_or_else(|| panic!("no `{task}` cost row in {report}"))
    };
    let job = row("job");
    assert_eq!(uint(job, "default"), 40 * MIB);
    assert_eq!(uint(job, "cost"), uint(job, "peak").max(40 * MIB));
    assert!(uint(job, "peak_at") <= unix_now(), "{report}");
    assert_eq!(type_of(field(row("holder"), "peak")), "null", "{report}");

    let stale: Vec<(&str, &str)> = list(&report, "stale")
        .iter()
        .map(|item| {
            shaped(item, &[("path", "string"), ("reason", "string")]);
            (string(item, "path"), string(item, "reason"))
        })
        .collect();
    let gone = format!("seats/{}", busy.gone);
    for expected in [
        (gone.as_str(), "dead"),
        ("seats/999999999", "unreadable"),
        ("daemons/999999998", "unreadable"),
    ] {
        assert!(stale.contains(&expected), "{expected:?} missing: {report}");
    }
}

#[test]
fn status_and_queue_change_nothing_in_the_state_dir() {
    let busy = busy("status-read-only");
    let sandbox = &busy.sandbox;
    let before = snapshot(&sandbox.dir);
    let status = sandbox.status();
    assert!(status.contains("회수할 기록 3개"), "{status}");
    sandbox.report();
    assert_eq!(waiting(&sandbox.queue()), ["big"]);
    assert!(before == snapshot(&sandbox.dir), "the state dir changed");
}

#[test]
fn status_marks_a_dead_seat_and_the_next_seat_reclaims_it() {
    let sandbox = Sandbox::new("status-dead", 1, &[("a", 1), ("b", 1)]);
    let mut a = sandbox.seat("a", "a", &held("a"));
    assert!(eventually(|| sandbox.started() == ["a"]));
    assert!(eventually(|| a.group_recorded()));
    a.kill();
    a.kill_group();
    assert!(eventually(|| !a.group_alive()));

    let report = sandbox.report();
    let stale = list(&report, "stale");
    assert_eq!(stale.len(), 1, "{report}");
    assert_eq!(string(&stale[0], "path"), format!("seats/{}", a.pid()));
    assert_eq!(string(&stale[0], "reason"), "dead");
    assert_eq!(uint(&report, "used"), 0, "{report}");
    assert!(list(&report, "seated").is_empty(), "{report}");
    let status = sandbox.status();
    assert!(
        status.contains(&format!("  seats/{}  죽음", a.pid())),
        "{status}"
    );
    assert!(!a.record().is_empty(), "status removed the dead record");

    let mut b = sandbox.seat("b", "b", "echo start b >> trace");
    assert_eq!(b.exit_code(), Some(0), "{}", b.stderr());
    assert_eq!(sandbox.started(), ["a", "b"]);
    assert!(a.record().is_empty(), "the next seat kept the dead record");
}
