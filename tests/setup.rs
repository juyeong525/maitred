use std::env;
use std::fs::{self, File};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{self, Child, Command, Output, Stdio};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const BIN: &str = env!("CARGO_BIN_EXE_maitred");
const MIB: u64 = 1 << 20;
const GIB: u64 = 1 << 30;
const DAY: u64 = 86_400;
const LIMIT: Duration = Duration::from_secs(5);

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

fn unix_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("clock before 1970")
        .as_secs()
}

fn iso(secs: u64) -> String {
    let out = Command::new("/bin/date")
        .args(["-u", "-r", &secs.to_string(), "+%Y-%m-%dT%H:%M:%SZ"])
        .output()
        .expect("failed to run date");
    String::from_utf8(out.stdout)
        .expect("date output is not UTF-8")
        .trim()
        .to_owned()
}

fn days_ago(days: u64) -> SystemTime {
    SystemTime::now() - Duration::from_secs(days * DAY + 60)
}

fn within(limit: Duration, mut check: impl FnMut() -> bool) -> bool {
    let deadline = Instant::now() + limit;
    while Instant::now() < deadline {
        if check() {
            return true;
        }
        thread::sleep(Duration::from_millis(20));
    }
    false
}

fn text(bytes: Vec<u8>) -> String {
    String::from_utf8(bytes).expect("output is not UTF-8")
}

struct Sandbox {
    dir: PathBuf,
}

impl Sandbox {
    fn new(name: &str) -> Self {
        let dir = env::temp_dir().join(format!("maitred-setup-{}-{name}", process::id()));
        let _ = fs::remove_dir_all(&dir);
        for sub in ["state", "tools", "home", "bin"] {
            fs::create_dir_all(dir.join(sub)).expect("sandbox dir");
        }
        Self { dir }
    }

    fn path(&self, file: &str) -> PathBuf {
        self.dir.join(file)
    }

    fn read(&self, file: &str) -> String {
        fs::read_to_string(self.path(file)).unwrap_or_default()
    }

    fn write(&self, file: &str, text: &str) {
        let path = self.path(file);
        fs::create_dir_all(path.parent().expect("parent")).expect("parent dir");
        fs::write(path, text).expect("write a sandbox file");
    }

    fn script(&self, file: &str, body: &str) {
        self.write(file, &format!("#!/bin/sh\n{body}\n"));
        fs::set_permissions(self.path(file), fs::Permissions::from_mode(0o755))
            .expect("make a fake tool executable");
    }

    fn touched(&self, dir: &str, at: SystemTime) {
        let path = self.path(dir);
        fs::create_dir_all(&path).expect("evidence dir");
        File::open(&path)
            .and_then(|file| file.set_modified(at))
            .expect("set evidence mtime");
    }

    fn command(&self, args: &[&str], used: &str) -> Command {
        let mut command = Command::new(BIN);
        command
            .arg("setup")
            .args(args)
            .current_dir(&self.dir)
            .env_remove("ANDROID_HOME")
            .env("HOME", self.path("home"))
            .env(
                "PATH",
                format!("{}:/usr/bin:/bin", self.path("bin").display()),
            )
            .env("MAITRED_STATE_DIR", self.path("state"))
            .env("MAITRED_DEVICE_TOOLS", self.path("tools"))
            .env("MAITRED_PRESSURE", "normal")
            .env("MAITRED_USED_MEMORY", used)
            .stdin(Stdio::null());
        command
    }

    fn setup(&self, args: &[&str], used: &str) -> Output {
        self.command(args, used)
            .output()
            .expect("failed to run maitred setup")
    }

    fn report(&self, args: &[&str], used: &str) -> String {
        let out = self.setup(args, used);
        assert_eq!(out.status.code(), Some(0), "{}", text(out.stderr));
        text(out.stdout)
    }

    fn project(&self) -> String {
        fs::canonicalize(&self.dir)
            .expect("canonicalize")
            .display()
            .to_string()
    }

    fn seat(&self, script: &str) -> Seat {
        let child = Command::new(BIN)
            .args(["seat", "ios-build", "--", "/bin/sh", "-c", script])
            .current_dir(&self.dir)
            .env("MAITRED_STATE_DIR", self.path("state"))
            .env("MAITRED_PRESSURE", "normal")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("failed to run maitred seat");
        Seat(child)
    }
}

struct Seat(Child);

impl Drop for Seat {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

impl Drop for Sandbox {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}

fn line<'a>(report: &'a str, start: &str) -> &'a str {
    report
        .lines()
        .find(|line| line.starts_with(start))
        .unwrap_or_else(|| panic!("no line starting with {start:?}:\n{report}"))
}

fn bytes(gib: u64) -> String {
    (gib * GIB).to_string()
}

fn reads(values: [u64; 3]) -> String {
    values.map(bytes).join(",")
}

#[test]
fn installed_tools_used_in_the_last_30_days_are_preselected() {
    let sandbox = Sandbox::new("detect");
    let recent = iso(unix_now() - 2 * DAY - 60);
    let tools = sandbox.path("tools").display().to_string();
    sandbox.write(
        "tools/simctl.json",
        &format!(
            r#"{{"devices": {{
  "com.apple.CoreSimulator.SimRuntime.iOS-26-3": [
    {{"udid": "A", "isAvailable": true, "state": "Shutdown", "name": "iPhone", "lastUsedAt": "{recent}"}}
  ],
  "com.apple.CoreSimulator.SimRuntime.iOS-27-2": [
    {{"udid": "B", "isAvailable": true, "state": "Shutdown", "name": "iPad"}},
    {{"udid": "C", "isAvailable": false, "state": "Shutdown", "name": "Old", "lastUsedAt": "{recent}"}}
  ]
}}}}"#
        ),
    );
    sandbox.write(
        "tools/devicectl.json",
        r#"{"result": {"devices": [{"identifier": "X", "hardwareProperties": {"reality": "physical", "udid": "00008150-TEST"}, "connectionProperties": {"tunnelState": "connected"}, "deviceProperties": {"name": "Test iPhone"}}]}}"#,
    );
    sandbox.script(
        "tools/xcrun",
        &format!(
            r#"case "$1 $2" in
"xcodebuild -version") printf 'Xcode 27.2\nBuild version 27B52\n' ;;
"simctl list") /bin/cat '{tools}/simctl.json' ;;
"devicectl list") while [ $# -gt 1 ]; do [ "$1" = --json-output ] && exec /bin/cp '{tools}/devicectl.json' "$2"; shift; done ;;
*) exit 64 ;;
esac"#
        ),
    );
    sandbox.script(
        "tools/adb",
        r#"[ "$*" = "devices -l" ] || exit 64
printf 'List of devices attached\nTESTSERIAL01   device usb:1-1 model:Test_Pixel transport_id:1\n\n'"#,
    );
    sandbox.script(
        "tools/emulator",
        r#"[ "$1" = -list-avds ] && echo Pixel_9_Pro"#,
    );
    sandbox.script("bin/flutter", "exit 0");
    sandbox.touched(
        "home/Library/Developer/Xcode/DerivedData/App-abc",
        days_ago(45),
    );
    sandbox.touched("home/.gradle/daemon/9.3.1", days_ago(3));
    sandbox.touched("home/.android/avd/Pixel_9_Pro.avd", days_ago(60));

    let report = sandbox.report(&[], &reads([8, 8, 8]));
    for expected in [
        "  [ ] ios-build     Xcode 27.2, DerivedData 45일 전",
        "  [x] ios-sim       시뮬레이터 2대 (iOS-26-3, iOS-27-2), 마지막 사용 2일 전",
        "  [x] gradle-build  ~/.gradle, Gradle 데몬 3일 전",
        "  [ ] android-emu   AVD 1개 (Pixel_9_Pro), AVD 폴더 60일 전",
        "연결된 실기기 2대 (예산이 아니라 seat --device로 잠급니다)",
        "  iOS      00008150-TEST  Test iPhone",
        "  Android  TESTSERIAL01  Test_Pixel",
        "2차에서 다룰 도구: flutter",
    ] {
        assert!(
            report.lines().any(|line| line == expected),
            "missing {expected:?}:\n{report}"
        );
    }
    let costs = line(&report, "비용 (");
    let chosen: Vec<&str> = report
        .lines()
        .skip_while(|line| *line != costs)
        .skip(1)
        .take_while(|line| line.starts_with("  "))
        .filter_map(|line| line.split_whitespace().next())
        .collect();
    assert_eq!(chosen, ["ios-sim", "gradle-build"], "{report}");
}

#[test]
fn nothing_installed_selects_nothing_and_still_sets_the_budget() {
    let sandbox = Sandbox::new("empty");
    let report = sandbox.report(&[], &reads([8, 8, 8]));
    for task in ["ios-build", "ios-sim", "gradle-build", "android-emu"] {
        let row = format!("  [ ] {task:<12}  설치 안 됨");
        assert!(report.lines().any(|line| line == row), "{row:?}:\n{report}");
    }
    assert_eq!(line(&report, "이 맥: "), "이 맥: 고른 작업 없음");
    assert!(!report.contains("예산보다 큰 작업"), "{report}");
    assert_eq!(sandbox.read("state/config"), "usual_apps = 8192M\n");
}

#[test]
fn use_replaces_the_preselection_without_asking() {
    let sandbox = Sandbox::new("use");
    sandbox.write("state/config", "cost.kn-link = 3G\n");
    sandbox.touched("home/.gradle/daemon/9.3.1", days_ago(1));
    let report = sandbox.report(&["--use", "ios-build,kn-link"], &reads([8, 8, 8]));
    for expected in [
        "  [x] ios-build     설치 안 됨",
        "  [ ] gradle-build  ~/.gradle, Gradle 데몬 1일 전",
        "  [x] kn-link       config의 작업",
    ] {
        assert!(
            report.lines().any(|line| line == expected),
            "missing {expected:?}:\n{report}"
        );
    }
    assert!(
        line(&report, "이 맥: ").contains(", 또는 kn-link 동시 "),
        "{report}"
    );
}

#[test]
fn an_unknown_task_fails_before_measuring_or_writing() {
    let sandbox = Sandbox::new("unknown");
    for args in [
        &["--use", "ios-build,ios-buld"][..],
        &["--measure", "ios-buld", "--", "/usr/bin/true"],
    ] {
        let out = sandbox.setup(args, &reads([8, 8, 8]));
        assert_eq!(out.status.code(), Some(1), "{args:?}");
        let stderr = text(out.stderr);
        assert!(stderr.contains("모르는 작업 `ios-buld`"), "{stderr}");
        assert!(!stderr.contains("읽습니다"), "{stderr}");
        assert!(!sandbox.path("state/config").exists(), "{args:?}");
    }
}

#[test]
fn dry_run_reports_without_writing_anything() {
    let sandbox = Sandbox::new("dry-run");
    let report = sandbox.report(&["--dry-run"], &reads([9, 9, 9]));
    assert_eq!(
        line(&report, "--dry-run"),
        format!(
            "--dry-run이라 config에 쓰지 않았습니다: usual_apps = 9216M ({}/config)",
            sandbox.path("state").display()
        )
    );
    assert_eq!(
        fs::read_dir(sandbox.path("state"))
            .expect("state dir")
            .count(),
        0
    );
}

#[test]
fn usual_apps_is_the_largest_of_three_reads() {
    for values in [[11, 9, 10], [9, 11, 10], [9, 10, 11]] {
        let sandbox = Sandbox::new(&format!("max-{}", values.map(|v| v.to_string()).join("")));
        let report = sandbox.report(&["--use", "ios-build"], &reads(values));
        let shown = values.map(|v| format!("{v}.0G")).join(", ");
        assert_eq!(
            line(&report, "평소 앱 몫 "),
            format!(
                "평소 앱 몫 11.0G = 사용 중 메모리를 5초 간격으로 3번 읽은 값 {shown}의 최댓값"
            ),
            "{values:?}"
        );
        assert_eq!(
            sandbox.read("state/config"),
            "usual_apps = 11264M\n",
            "{values:?}"
        );
    }
}

#[test]
fn usual_apps_leaves_out_devices_seats_already_count() {
    let sandbox = Sandbox::new("counted");
    sandbox.write(
        "state/borrowed/simulator-A",
        &format!(
            "type=simulator\nid=A\nproject={}\ntask=ios-sim\nmemory={}\nsince={}\n",
            sandbox.project(),
            2 * GIB,
            unix_now()
        ),
    );
    let report = sandbox.report(&["--use", "ios-build"], &reads([10, 12, 11]));
    assert_eq!(
        line(&report, "평소 앱 몫 "),
        "평소 앱 몫 10.0G = 사용 중 메모리를 5초 간격으로 3번 읽은 값 8.0G, 10.0G, 9.0G의 최댓값 (maitred가 이미 세는 남은 데몬과 켜 둔 기기 2.0G를 뺌)"
    );
    assert_eq!(sandbox.read("state/config"), "usual_apps = 10240M\n");
}

#[test]
fn budget_and_concurrency_come_from_config_and_recorded_costs() {
    let sandbox = Sandbox::new("budget");
    sandbox.write(
        "state/config",
        "headroom = 1G\ncost.ios-build = 1G\ncost.ios-sim = 1G\n",
    );
    sandbox.write(
        "state/costs",
        &format!(
            "device = {}\nproject = {}\npeak.ios-sim = {}\npeak_at.ios-sim = {}\n",
            machine(),
            sandbox.project(),
            3 * GIB / 2,
            unix_now()
        ),
    );
    let used = (memsize() - 5 * GIB).to_string();
    let report = sandbox.report(
        &["--use", "ios-build,ios-sim,gradle-build"],
        &[used.as_str(); 3].join(","),
    );
    let budget = line(&report, "예산 ");
    assert!(
        budget.starts_with("예산 4.0G = 메모리 ") && budget.ends_with(" - 여유 1.0G"),
        "{report}"
    );
    for expected in [
        "  ios-build       1.0G  기본값  혼자 동시 4개",
        "  ios-sim         1.5G  기록  혼자 동시 2대",
        "  gradle-build   10.0G  기본값  혼자 동시 1개",
        "예산보다 큰 작업: gradle-build (앉은 작업이 없을 때만 혼자 들어갑니다)",
        "이 맥: iOS 빌드 동시 2개 + 시뮬레이터 1대, 또는 Gradle 빌드 동시 1개",
    ] {
        assert!(
            report.lines().any(|line| line == expected),
            "missing {expected:?}:\n{report}"
        );
    }
}

#[test]
fn rerunning_changes_only_usual_apps_and_keeps_hand_edits() {
    let sandbox = Sandbox::new("rerun");
    let hand = "# 이 맥의 예산\nheadroom = 1G\n\nusual_apps = 6G\ncost.kn-link = 3G\n  # 들여쓴 주석\nidle = 45m\n";
    sandbox.write("state/config", hand);
    let first = sandbox.report(&["--use", "ios-build"], &reads([9, 9, 9]));
    let expected = hand.replace("usual_apps = 6G", "usual_apps = 9216M");
    assert_eq!(sandbox.read("state/config"), expected);
    assert!(
        line(&first, "config에 썼습니다: usual_apps = 9216M").ends_with("/config)"),
        "{first}"
    );

    let config = sandbox.path("state/config");
    let past = days_ago(1);
    File::options()
        .write(true)
        .open(&config)
        .and_then(|file| file.set_modified(past))
        .expect("age the config");
    let second = sandbox.report(&["--use", "ios-build"], &reads([9, 9, 9]));
    assert_eq!(sandbox.read("state/config"), expected);
    assert_eq!(
        fs::metadata(&config)
            .and_then(|meta| meta.modified())
            .expect("config mtime"),
        past
    );
    assert!(
        second
            .lines()
            .any(|line| line.starts_with("config에 이미 있습니다: usual_apps = 9216M")),
        "{second}"
    );
}

#[test]
fn a_missing_usual_apps_line_is_added_after_the_hand_written_lines() {
    let sandbox = Sandbox::new("append");
    sandbox.write("state/config", "# 손으로 쓴 줄\nidle = 10m");
    sandbox.report(&["--use", "ios-build"], &reads([9, 9, 9]));
    assert_eq!(
        sandbox.read("state/config"),
        "# 손으로 쓴 줄\nidle = 10m\nusual_apps = 9216M\n"
    );
}

fn age(path: &Path) -> SystemTime {
    let past = days_ago(1);
    File::options()
        .write(true)
        .open(path)
        .and_then(|file| file.set_modified(past))
        .expect("age the config");
    past
}

fn modified(path: &Path) -> SystemTime {
    fs::metadata(path)
        .and_then(|meta| meta.modified())
        .expect("config mtime")
}

fn mode(path: &Path) -> u32 {
    fs::metadata(path)
        .expect("config mode")
        .permissions()
        .mode()
        & 0o777
}

#[test]
fn line_endings_and_the_final_newline_are_kept_as_written() {
    let sandbox = Sandbox::new("endings");
    let config = sandbox.path("state/config");
    for hand in [
        "# 예산\r\nheadroom = 1G\r\nusual_apps = 9216M\r\nidle = 45m\r\n",
        "headroom = 1G\nusual_apps = 9216M",
    ] {
        sandbox.write("state/config", hand);
        let past = age(&config);
        let same = sandbox.report(&["--use", "ios-build"], &reads([9, 9, 9]));
        assert!(
            same.lines()
                .any(|line| line.starts_with("config에 이미 있습니다: usual_apps = 9216M")),
            "{same}"
        );
        assert_eq!(sandbox.read("state/config"), hand);
        assert_eq!(modified(&config), past);

        sandbox.report(&["--use", "ios-build"], &reads([10, 10, 10]));
        assert_eq!(
            sandbox.read("state/config"),
            hand.replace("9216M", "10240M")
        );
    }

    sandbox.write("state/config", "headroom = 1G\r\n");
    sandbox.report(&["--use", "ios-build"], &reads([9, 9, 9]));
    assert_eq!(
        sandbox.read("state/config"),
        "headroom = 1G\r\nusual_apps = 9216M\r\n"
    );
}

#[test]
fn a_symlinked_config_stays_a_symlink_and_its_target_changes() {
    let sandbox = Sandbox::new("symlink");
    sandbox.write("home/dotfiles/maitred.conf", "usual_apps = 6G\n");
    std::os::unix::fs::symlink(
        sandbox.path("home/dotfiles/maitred.conf"),
        sandbox.path("state/config"),
    )
    .expect("link the config");
    sandbox.report(&["--use", "ios-build"], &reads([9, 9, 9]));
    assert!(
        fs::symlink_metadata(sandbox.path("state/config"))
            .expect("config link")
            .file_type()
            .is_symlink()
    );
    assert_eq!(
        sandbox.read("home/dotfiles/maitred.conf"),
        "usual_apps = 9216M\n"
    );
    assert_eq!(
        fs::read_dir(sandbox.path("home/dotfiles"))
            .expect("dotfiles dir")
            .count(),
        1
    );
}

#[test]
fn a_private_config_keeps_its_mode() {
    let sandbox = Sandbox::new("private");
    let config = sandbox.path("state/config");
    sandbox.write("state/config", "usual_apps = 6G\n");
    fs::set_permissions(&config, fs::Permissions::from_mode(0o600)).expect("chmod 600");
    sandbox.report(&["--use", "ios-build"], &reads([9, 9, 9]));
    assert_eq!(sandbox.read("state/config"), "usual_apps = 9216M\n");
    assert_eq!(mode(&config), 0o600);
}

#[test]
fn a_read_only_config_is_refused_and_left_alone() {
    let sandbox = Sandbox::new("read-only");
    let config = sandbox.path("state/config");
    sandbox.write("state/config", "usual_apps = 6G\n");
    fs::set_permissions(&config, fs::Permissions::from_mode(0o444)).expect("chmod 444");
    let out = sandbox.setup(&["--use", "ios-build"], &reads([9, 9, 9]));
    assert_eq!(out.status.code(), Some(1), "{}", text(out.stdout));
    assert!(text(out.stderr).contains("쓰기 권한이 없어"));
    assert_eq!(sandbox.read("state/config"), "usual_apps = 6G\n");
    assert_eq!(mode(&config), 0o444);

    sandbox.report(&["--use", "ios-build", "--dry-run"], &reads([9, 9, 9]));
}

#[test]
fn setup_refuses_to_measure_while_a_seat_runs() {
    let sandbox = Sandbox::new("busy");
    sandbox.write("state/config", "idle = 10m\n");
    let release = sandbox.path("release");
    let mut seat = sandbox.seat(&format!(
        "until [ -e '{}' ]; do /bin/sleep 0.05; done",
        release.display()
    ));
    let seated = within(LIMIT, || {
        fs::read_dir(sandbox.path("state/seats"))
            .into_iter()
            .flatten()
            .flatten()
            .any(|entry| {
                fs::read_to_string(entry.path()).is_ok_and(|record| record.contains("state=seated"))
            })
    });
    assert!(seated, "the seat never sat down");

    let out = sandbox.setup(&["--use", "ios-build"], &reads([9, 9, 9]));
    assert_eq!(out.status.code(), Some(1));
    let stderr = text(out.stderr);
    assert!(
        stderr.contains("seat 1개가 돌거나 기다리는 동안에는 평소 앱 몫을 잴 수 없습니다"),
        "{stderr}"
    );
    assert_eq!(sandbox.read("state/config"), "idle = 10m\n");

    File::create(&release).expect("release the seat");
    let ended = within(LIMIT, || {
        seat.0.try_wait().expect("wait for seat").is_some()
    });
    assert!(ended, "the seat did not end");
    sandbox.report(&["--use", "ios-build"], &reads([9, 9, 9]));
    assert_eq!(
        sandbox.read("state/config"),
        "idle = 10m\nusual_apps = 9216M\n"
    );
}

#[test]
fn measure_runs_the_command_as_a_seat_and_records_its_peak() {
    let sandbox = Sandbox::new("measure");
    let report = sandbox.report(
        &[
            "--use",
            "ios-build",
            "--measure",
            "ios-build",
            "--",
            "/bin/sh",
            "-c",
            "/bin/dd if=/dev/zero bs=64m count=1 2>/dev/null | /bin/sleep 0.5",
        ],
        &reads([9, 9, 9]),
    );
    let costs = sandbox.read("state/costs");
    let keys: Vec<&str> = costs
        .lines()
        .filter_map(|line| line.split_once(" = ").map(|(key, _)| key))
        .collect();
    assert_eq!(
        keys,
        ["device", "project", "peak.ios-build", "peak_at.ios-build"],
        "{costs}"
    );
    let value = |key: &str| {
        costs
            .lines()
            .find_map(|line| line.strip_prefix(&format!("{key} = ")))
            .unwrap_or_else(|| panic!("no {key}:\n{costs}"))
    };
    assert_eq!(value("device"), machine());
    assert_eq!(value("project"), sandbox.project());
    let peak: u64 = value("peak.ios-build").parse().expect("peak is a number");
    assert!(peak >= 64 * MIB, "{peak}");
    assert!(
        line(&report, "  ios-build").starts_with("  ios-build       4.0G  기본값  혼자 동시 "),
        "{report}"
    );
}

#[test]
fn a_failed_measure_reports_and_exits_with_the_command_code() {
    let sandbox = Sandbox::new("measure-fail");
    let out = sandbox.setup(
        &["--measure", "ios-build", "--", "/bin/sh", "-c", "exit 3"],
        &reads([9, 9, 9]),
    );
    assert_eq!(out.status.code(), Some(3), "{}", text(out.stderr));
    let report = text(out.stdout);
    assert!(
        report
            .lines()
            .any(|line| line == "  [x] ios-build     설치 안 됨"),
        "{report}"
    );
    assert_eq!(sandbox.read("state/config"), "usual_apps = 9216M\n");
}

#[test]
fn the_memory_override_is_ignored_in_the_default_state_dir() {
    let sandbox = Sandbox::new("override");
    let out = sandbox
        .command(&["--dry-run", "--use", "ios-build"], &reads([1, 1, 1]))
        .env_remove("MAITRED_STATE_DIR")
        .env("PATH", sandbox.path("bin"))
        .output()
        .expect("failed to run maitred setup");
    assert_eq!(out.status.code(), Some(0), "{}", text(out.stderr));
    let report = text(out.stdout);
    let usual = line(&report, "평소 앱 몫 ");
    assert!(!usual.contains("1.0G, 1.0G, 1.0G"), "{usual}");
    assert!(
        !sandbox
            .path("home/Library/Application Support/maitred")
            .exists()
    );
}

#[test]
fn a_measurement_that_leaves_no_room_warns_to_rerun_when_idle() {
    let sandbox = Sandbox::new("doubt");
    let total = memsize();
    let run = |cost: u64, used: u64| {
        sandbox.write("state/config", &format!("cost.ios-build = {cost}\n"));
        let used = used.to_string();
        let out = sandbox.setup(
            &["--dry-run", "--use", "ios-build"],
            &[used.as_str(); 3].join(","),
        );
        assert_eq!(out.status.code(), Some(0), "{}", text(out.stderr));
        text(out.stderr)
    };
    let advice = "다른 빌드나 에이전트가 도는 동안 잰 값일 수 있습니다. 빌드와 에이전트가 모두 쉴 때 다시 실행하세요. --dry-run은 config에 쓰지 않고 숫자만 보여 줍니다";

    let crowded = run(GIB, total / 5 * 3);
    assert!(crowded.contains("의 절반을 넘습니다."), "{crowded}");
    assert!(crowded.contains(advice), "{crowded}");

    let starved = run(total, GIB);
    assert!(
        starved.contains("에 고른 작업이 하나도 들어가지 않습니다."),
        "{starved}"
    );
    assert!(!starved.contains("절반"), "{starved}");
    assert!(starved.contains(advice), "{starved}");

    let calm = run(GIB, GIB);
    assert!(!calm.contains("주의"), "{calm}");
}
