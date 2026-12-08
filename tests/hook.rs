#[allow(dead_code)]
#[path = "../src/json.rs"]
mod json;

use std::env;
use std::fs;
use std::io::Write;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::PathBuf;
use std::process::{self, Command, Stdio};

use json::Json;

const BIN: &str = env!("CARGO_BIN_EXE_maitred");
const UDID: &str = "5C1E9A52-1111-2222-3333-444455556666";

#[derive(Clone, Copy, Debug, PartialEq)]
enum Verdict {
    Deny,
    Allow,
}

use Verdict::{Allow, Deny};

const PORTED: &[(Verdict, &str)] = &[
    (
        Deny,
        "xcodebuild test -workspace App.xcworkspace -scheme App",
    ),
    (Deny, "xcrun xcodebuild test -scheme App"),
    (Deny, "xcrun --sdk iphonesimulator xcodebuild build"),
    (Deny, r#"sh -c "xcodebuild test -scheme App""#),
    (Deny, r#"bash -c "cd /x && xcodebuild build""#),
    (Deny, "exec xcodebuild build"),
    (Deny, "nohup xcodebuild build &"),
    (Deny, "timeout 600 xcodebuild build"),
    (Deny, "time xcodebuild build"),
    (Deny, "env FOO=1 xcodebuild build"),
    (
        Deny,
        r#"DEVELOPER_DIR="/Applications/Xcode 26.app/Contents/Developer" xcodebuild build"#,
    ),
    (Deny, "MAITRED_SEATED=1 xcodebuild test -scheme App"),
    (
        Deny,
        "xcodebuild test -derivedDataPath /tmp/xcb-dd -scheme App",
    ),
    (Deny, "( xcodebuild build )"),
    (Deny, "{ xcodebuild build; }"),
    (Deny, "if true; then xcodebuild build; fi"),
    (
        Deny,
        "maitred seat ios-build -- xcodebuild test -scheme App && xcodebuild build",
    ),
    (
        Deny,
        "maitred seat ios-build -- xcodebuild build; xcodebuild build",
    ),
    (Deny, "echo start | xcodebuild build"),
    (Deny, "out=$(xcodebuild build)"),
    (Deny, "caffeinate -i xcodebuild build"),
    (
        Deny,
        "/Applications/Xcode.app/Contents/Developer/usr/bin/xcodebuild build",
    ),
    (Deny, "mise exec -- tuist generate"),
    (Deny, "tuist generate"),
    (Deny, "tuist graph"),
    (Deny, "tuist run App"),
    (Deny, "mise exec -- tuist install"),
    (
        Deny,
        "xcodebuild -workspace App.xcworkspace -scheme App test -only-testing:AppTests",
    ),
    (
        Allow,
        "maitred seat ios-build -- xcodebuild test -scheme App",
    ),
    (Allow, "maitred seat ios-build -- tuist graph"),
    (Allow, "maitred status"),
    (Allow, r#"ps aux | grep -E "lockf|xcodebuild|maitred""#),
    (
        Allow,
        r#"git commit -m "fix: xcodebuild 를 직접 부르면 겹친다""#,
    ),
    (
        Allow,
        "git commit -m \"fix: lock\n\nxcodebuild 를 직접 부르면 겹친다\"",
    ),
    (Allow, r#"echo "mise exec -- tuist generate 를 먼저""#),
    (Allow, "grep -n xcodebuild docs/BUILD.md"),
    (Allow, r#"grep -rn "tuist generate" docs"#),
    (Allow, "cat scripts/xcodebuild-notes.md"),
    (Allow, "bash scripts/tuist-generate.sh"),
    (Allow, "xcodebuild -version"),
    (Allow, "xcodebuild -list -workspace App.xcworkspace"),
    (Allow, "xcodebuild -showsdks"),
    (Allow, "tuist version"),
    (Allow, "tuist --help"),
    (Allow, "ls"),
    (
        Allow,
        "cat > x.md <<'EOF'\nxcodebuild test -scheme App\nEOF",
    ),
    (Allow, r#"echo "xcodebuild" && ls"#),
];

const NEW: &[(Verdict, &str)] = &[
    (Deny, "xcodebuild build"),
    (Allow, "xcodebuild -showBuildSettings -scheme App"),
    (Allow, "xcodebuild -showdestinations -scheme App"),
    (Allow, "xcodebuild -showTestPlans -scheme App"),
    (Allow, "xcodebuild -help"),
    (Allow, "xcodebuild -usage"),
    (Allow, "xcodebuild -checkFirstLaunchStatus"),
    (Deny, "tuist build App"),
    (Deny, "tuist cache"),
    (Deny, "tuist clean"),
    (Deny, "tuist fetch"),
    (Deny, "tuist install"),
    (Deny, "tuist scaffold feature"),
    (Deny, "tuist test App"),
    (Deny, "tuist xcodebuild build"),
    (Allow, "tuist"),
    (Allow, "tuist edit"),
    (Deny, "./gradlew assembleDebug"),
    (Deny, "./gradlew"),
    (Deny, "cd android && ./gradlew :app:testDebugUnitTest"),
    (Deny, "JAVA_HOME=/x ./gradlew build"),
    (Deny, "gradle build"),
    (Allow, "./gradlew --version"),
    (Allow, "./gradlew -v"),
    (Allow, "./gradlew --help"),
    (Allow, "./gradlew -h"),
    (Allow, "./gradlew -?"),
    (Allow, "./gradlew --stop"),
    (Allow, "./gradlew --status"),
    (Deny, "emulator -avd Pixel_9_Pro -no-window &"),
    (Deny, "$ANDROID_HOME/emulator/emulator @Pixel_9_Pro"),
    (
        Deny,
        "nohup ~/Library/Android/sdk/emulator/emulator -avd Pixel_9_Pro > /tmp/emu.log 2>&1 &",
    ),
    (Allow, "emulator -list-avds"),
    (Allow, "emulator -version"),
    (Allow, "emulator -help"),
    (
        Deny,
        "xcrun simctl boot 5C1E9A52-1111-2222-3333-444455556666",
    ),
    (Allow, "xcrun simctl list devices"),
    (
        Allow,
        "xcrun simctl shutdown 5C1E9A52-1111-2222-3333-444455556666",
    ),
    (Allow, "xcrun simctl boot"),
    (
        Deny,
        "xcrun simctl bootstatus 5C1E9A52-1111-2222-3333-444455556666 -b",
    ),
    (
        Allow,
        "xcrun simctl bootstatus 5C1E9A52-1111-2222-3333-444455556666",
    ),
    (Deny, "sh gradlew build"),
    (Deny, "bash ./gradlew assembleDebug"),
    (Deny, "bash -x ./gradlew assembleDebug"),
    (Allow, "sh gradlew --version"),
    (Allow, "sh"),
    (
        Allow,
        "maitred seat --device 5C1E9A52-1111-2222-3333-444455556666 ios-build -- \
         xcodebuild test -destination id=5C1E9A52-1111-2222-3333-444455556666",
    ),
    (
        Allow,
        "env FOO=1 maitred seat ios-build -- xcodebuild build",
    ),
    (
        Allow,
        "maitred setup --measure ios-build -- xcodebuild build",
    ),
    (
        Allow,
        r#"maitred seat ios-build -- sh -c "xcodebuild build && xcodebuild test""#,
    ),
    (
        Allow,
        "git commit -m \"$(cat <<'EOF'\nfix: xcodebuild 를 막는다\n\n1) xcodebuild build 대신\n\
         2) ./gradlew build 대신 seat를 쓴다\nEOF\n)\"",
    ),
    (Deny, r#"git commit -m "fix: $(xcodebuild build)""#),
    (Allow, "echo 'xcodebuild build'"),
    (Allow, "ls # xcodebuild build"),
    (Deny, "cat <<EOF\n$(xcodebuild build)\nEOF"),
    (Allow, "cat <<'EOF'\n$(xcodebuild build)\nEOF"),
    (Deny, "xcodebuild \\\n  -scheme App build"),
    (Allow, r#"echo "unterminated; xcodebuild build"#),
    (Deny, "xcodebuild build\necho \"unterminated"),
    (Deny, "2>/dev/null xcodebuild build"),
    (Deny, "xcodebuild build 2>&1 | tee log"),
    (Deny, "xcodebuild build |& tee log"),
    (Deny, "sudo -u me xcodebuild build"),
    (Deny, "sudo -E xcodebuild build"),
    (Deny, "nice -n 10 xcodebuild build"),
    (Deny, "timeout -s KILL 600 xcodebuild build"),
    (Deny, "env -i PATH=/usr/bin xcodebuild build"),
    (Deny, "time -p xcodebuild build"),
    (Deny, "! xcodebuild build"),
    (Deny, "while true; do xcodebuild build; done"),
    (Deny, "xargs -I {} xcodebuild -scheme {} build"),
    (Deny, "script -q /dev/null xcodebuild build"),
    (Deny, r#"bash -lc "xcodebuild build""#),
    (Deny, "zsh -c 'cd ios; tuist generate'"),
    (Deny, "true && `xcodebuild build`"),
    (Allow, "xcrun -f xcodebuild"),
    (Allow, "command -v xcodebuild"),
    (Allow, "which xcodebuild"),
    (Allow, "env"),
    (Deny, "command xcodebuild build"),
    (Deny, "/usr/bin/time -l xcodebuild build"),
    (Deny, "arch -arm64 xcodebuild build"),
    (Deny, "mise x -- ./gradlew assembleDebug"),
    (Allow, "mise exec tuist generate"),
    (Allow, "bash -o pipefail scripts/build.sh"),
    (Deny, "cat > $(xcodebuild -scheme App build) < /dev/null"),
    (Deny, "echo $((1 + (2 * 3))) && xcodebuild build"),
    (Deny, "echo ${HOME:-/x} && xcodebuild build"),
    (Deny, "echo $'it\\'s' && xcodebuild build"),
    (Deny, "cat <<-EOF\n\tbody\n\tEOF\nxcodebuild build"),
    (Deny, "cat <<A <<'B'\n$(xcodebuild build)\nA\nB\n"),
    (Allow, "cat <<A <<'B'\nA\n$(xcodebuild build)\nB\n"),
    (Deny, "echo \"$(echo ')' ; xcodebuild build)\""),
];

fn text(bytes: Vec<u8>) -> String {
    String::from_utf8(bytes).expect("output is not UTF-8")
}

fn hook(input: &[u8]) -> String {
    let mut child = Command::new(BIN)
        .arg("hook")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("failed to run maitred hook");
    child
        .stdin
        .take()
        .expect("hook stdin")
        .write_all(input)
        .expect("write hook input");
    let out = child.wait_with_output().expect("wait for maitred hook");
    let shown = String::from_utf8_lossy(input);
    assert_eq!(out.status.code(), Some(0), "hook exit for {shown}");
    let stdout = text(out.stdout);
    assert!(
        !stdout.contains("\"allow\""),
        "hook said allow for {shown}:\n{stdout}"
    );
    stdout
}

fn bash(command: &str) -> String {
    let input = Json::from(vec![
        ("tool_name", "Bash".into()),
        ("tool_input", Json::from(vec![("command", command.into())])),
    ]);
    hook(input.to_string().as_bytes())
}

fn reason(out: &str) -> String {
    Json::parse(out)
        .unwrap_or_else(|| panic!("hook output is not JSON: {out}"))
        .get("hookSpecificOutput")
        .and_then(|output| output.get("permissionDecisionReason"))
        .and_then(Json::as_str)
        .unwrap_or_else(|| panic!("no permissionDecisionReason: {out}"))
        .to_owned()
}

fn seated(command: &str) -> Option<String> {
    let out = bash(command);
    if out.is_empty() {
        return None;
    }
    let reason = reason(&out);
    let (_, rest) = reason
        .split_once("\n\n")
        .unwrap_or_else(|| panic!("reason has no command: {reason}"));
    let (seated, _) = rest
        .rsplit_once("\n\n")
        .unwrap_or_else(|| panic!("reason has no command: {reason}"));
    Some(seated.to_owned())
}

fn verdict(command: &str) -> Verdict {
    if seated(command).is_some() {
        Deny
    } else {
        Allow
    }
}

fn mismatches(cases: &[(Verdict, &str)]) -> Vec<String> {
    cases
        .iter()
        .filter_map(|(expect, command)| {
            let got = verdict(command);
            (got != *expect).then(|| format!("expected {expect:?}, got {got:?}: {command:?}"))
        })
        .collect()
}

fn keys(json: &Json) -> Vec<&str> {
    match json {
        Json::Object(pairs) => pairs.iter().map(|(key, _)| key.as_str()).collect(),
        _ => Vec::new(),
    }
}

#[test]
fn ported_cases_keep_their_verdict() {
    let wrong = mismatches(PORTED);
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

#[test]
fn new_cases_keep_their_verdict() {
    let wrong = mismatches(NEW);
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

#[test]
fn every_suggested_command_passes_its_own_hook() {
    let denied = PORTED
        .iter()
        .chain(NEW)
        .filter(|(expect, _)| *expect == Deny);
    let mut wrong = Vec::new();
    for (_, command) in denied {
        let Some(suggested) = seated(command) else {
            wrong.push(format!("not denied: {command:?}"));
            continue;
        };
        if let Some(again) = seated(&suggested) {
            wrong.push(format!("{command:?} -> {suggested:?} -> {again:?}"));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

#[test]
fn suggested_command_inserts_seat_and_keeps_the_rest_byte_for_byte() {
    let cases: &[(&str, &str)] = &[
        (
            "cd ios && xcodebuild test -scheme App | xcpretty",
            "cd ios && maitred seat ios-build -- xcodebuild test -scheme App | xcpretty",
        ),
        (
            "xcodebuild test -scheme App -destination 'platform=iOS Simulator,id=5C1E9A52-1111-2222-3333-444455556666'",
            "maitred seat --device 5C1E9A52-1111-2222-3333-444455556666 ios-build -- xcodebuild test -scheme App -destination 'platform=iOS Simulator,id=5C1E9A52-1111-2222-3333-444455556666'",
        ),
        (
            "xcodebuild test -destination id=5C1E9A52-1111-2222-3333-444455556666",
            "maitred seat --device 5C1E9A52-1111-2222-3333-444455556666 ios-build -- xcodebuild test -destination id=5C1E9A52-1111-2222-3333-444455556666",
        ),
        (
            "xcodebuild test -destination 'platform=iOS,id=00008110-000A1C2E3F4A801E'",
            "maitred seat --device 00008110-000A1C2E3F4A801E ios-build -- xcodebuild test -destination 'platform=iOS,id=00008110-000A1C2E3F4A801E'",
        ),
        (
            "xcodebuild test -destination 'platform=iOS Simulator,name=iPhone 16'",
            "maitred seat ios-build -- xcodebuild test -destination 'platform=iOS Simulator,name=iPhone 16'",
        ),
        (
            "xcodebuild build -destination generic/platform=iOS",
            "maitred seat ios-build -- xcodebuild build -destination generic/platform=iOS",
        ),
        ("tuist generate", "maitred seat ios-build -- tuist generate"),
        (
            "./gradlew assembleDebug",
            "maitred seat gradle-build -- ./gradlew assembleDebug",
        ),
        (
            "JAVA_HOME=/x ./gradlew build",
            "JAVA_HOME=/x maitred seat gradle-build -- ./gradlew build",
        ),
        (
            "emulator -avd Pixel_9_Pro -no-window &",
            "maitred seat --device Pixel_9_Pro android-emu -- emulator -avd Pixel_9_Pro -no-window &",
        ),
        (
            "$ANDROID_HOME/emulator/emulator @Pixel_9_Pro",
            "maitred seat --device Pixel_9_Pro android-emu -- $ANDROID_HOME/emulator/emulator @Pixel_9_Pro",
        ),
        (
            r#"emulator -avd "my avd""#,
            r#"maitred seat --device 'my avd' android-emu -- emulator -avd "my avd""#,
        ),
        (
            r#"emulator -avd "it's""#,
            r#"maitred seat --device 'it'\''s' android-emu -- emulator -avd "it's""#,
        ),
        (
            "xcrun simctl boot 5C1E9A52-1111-2222-3333-444455556666",
            "maitred seat --device 5C1E9A52-1111-2222-3333-444455556666 ios-sim -- xcrun simctl boot 5C1E9A52-1111-2222-3333-444455556666",
        ),
        (
            "xcrun simctl bootstatus 5C1E9A52-1111-2222-3333-444455556666 -b",
            "maitred seat --device 5C1E9A52-1111-2222-3333-444455556666 ios-sim -- xcrun simctl bootstatus 5C1E9A52-1111-2222-3333-444455556666 -b",
        ),
        (
            "xcodebuild test -destination 'platform=iOS Simulator,name=iPhone 16' -destination 'platform=iOS Simulator,id=5C1E9A52-1111-2222-3333-444455556666'",
            "maitred seat --device 5C1E9A52-1111-2222-3333-444455556666 ios-build -- xcodebuild test -destination 'platform=iOS Simulator,name=iPhone 16' -destination 'platform=iOS Simulator,id=5C1E9A52-1111-2222-3333-444455556666'",
        ),
        (
            "cd android && sh gradlew build",
            "cd android && maitred seat gradle-build -- sh gradlew build",
        ),
        (
            "time xcodebuild build",
            "time maitred seat ios-build -- xcodebuild build",
        ),
        (
            "exec xcodebuild build",
            "exec maitred seat ios-build -- xcodebuild build",
        ),
        (
            "command xcodebuild build",
            "command maitred seat ios-build -- xcodebuild build",
        ),
        (
            r#"DEVELOPER_DIR="/Applications/Xcode 26.app/Contents/Developer" xcodebuild build"#,
            r#"DEVELOPER_DIR="/Applications/Xcode 26.app/Contents/Developer" maitred seat ios-build -- xcodebuild build"#,
        ),
        (
            "sudo xcodebuild build",
            "maitred seat ios-build -- sudo xcodebuild build",
        ),
        (
            "mise exec -- tuist generate",
            "maitred seat ios-build -- mise exec -- tuist generate",
        ),
        (
            r#"sh -c "xcodebuild build""#,
            r#"maitred seat ios-build -- sh -c "xcodebuild build""#,
        ),
        (
            "out=$(xcodebuild build)",
            "out=$(maitred seat ios-build -- xcodebuild build)",
        ),
        (
            "xcodebuild build && ./gradlew assembleDebug",
            "maitred seat ios-build -- xcodebuild build && maitred seat gradle-build -- ./gradlew assembleDebug",
        ),
        (
            "xcodebuild \\\n  -scheme App build",
            "maitred seat ios-build -- xcodebuild \\\n  -scheme App build",
        ),
    ];
    let mut wrong = Vec::new();
    for (command, expected) in cases {
        let got = seated(command);
        if got.as_deref() != Some(*expected) {
            wrong.push(format!(
                "{command:?}\n  expected {expected:?}\n  got      {got:?}"
            ));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

#[test]
fn reason_names_each_blocked_program_once_in_order() {
    let both = reason(&bash(
        "xcodebuild build && ./gradlew assembleDebug && xcodebuild test",
    ));
    assert!(
        both.starts_with("maitred: ") && both.contains("(막은 명령: xcodebuild, gradlew)"),
        "{both}"
    );
    let boot = reason(&bash(&format!("xcrun simctl boot {UDID}")));
    assert!(boot.contains("(막은 명령: simctl boot)"), "{boot}");
}

#[test]
fn deny_is_one_pretooluse_object_with_the_command_and_how_to_wait() {
    let out = bash("xcodebuild build");
    assert_eq!(out.lines().count(), 1, "{out}");
    let json = Json::parse(&out).unwrap_or_else(|| panic!("not JSON: {out}"));
    assert_eq!(keys(&json), ["hookSpecificOutput"], "{out}");
    let output = json.get("hookSpecificOutput").expect("hookSpecificOutput");
    assert_eq!(
        output.get("hookEventName").and_then(Json::as_str),
        Some("PreToolUse")
    );
    assert_eq!(
        output.get("permissionDecision").and_then(Json::as_str),
        Some("deny")
    );
    let reason = reason(&out);
    assert!(
        reason.contains("\n\nmaitred seat ios-build -- xcodebuild build\n\n"),
        "{reason}"
    );
    assert!(
        reason.contains("run_in_background") && reason.contains("maitred queue"),
        "{reason}"
    );
}

#[test]
fn input_without_tool_name_is_judged_as_bash() {
    let out = hook(br#"{"tool_input":{"command":"xcodebuild build"}}"#);
    let decision = Json::parse(&out).and_then(|json| {
        json.get("hookSpecificOutput")?
            .get("permissionDecision")?
            .as_str()
            .map(str::to_owned)
    });
    assert_eq!(decision.as_deref(), Some("deny"), "{out}");
}

#[test]
fn allowed_command_prints_nothing() {
    for command in [
        "ls",
        "xcodebuild -version",
        "maitred seat ios-build -- tuist generate",
    ] {
        assert_eq!(bash(command), "", "{command}");
    }
}

#[test]
fn other_tools_are_not_judged() {
    for input in [
        r#"{"tool_name":"Write","tool_input":{"file_path":"build.sh","content":"xcodebuild build","command":"xcodebuild build"}}"#,
        r#"{"tool_name":"Read","tool_input":{"command":"xcodebuild build"}}"#,
        r#"{"tool_name":1,"tool_input":{"command":"xcodebuild build"}}"#,
    ] {
        assert_eq!(hook(input.as_bytes()), "", "{input}");
    }
}

#[test]
fn missing_command_prints_nothing() {
    for input in [
        r#"{}"#,
        r#"{"tool_name":"Bash"}"#,
        r#"{"tool_name":"Bash","tool_input":{}}"#,
        r#"{"tool_name":"Bash","tool_input":"xcodebuild build"}"#,
        r#"{"tool_name":"Bash","tool_input":{"command":["xcodebuild","build"]}}"#,
        r#"{"tool_name":"Bash","tool_input":{"command":null}}"#,
    ] {
        assert_eq!(hook(input.as_bytes()), "", "{input}");
    }
}

#[test]
fn unreadable_input_prints_a_system_message_and_does_not_block() {
    for input in [
        &b""[..],
        b"not json",
        b"[1]",
        br#""xcodebuild build""#,
        br#"{"tool_name":"Bash","tool_input":{"command":"xcodebuild build"}"#,
        b"\xff\xfe{}",
    ] {
        let out = hook(input);
        let shown = String::from_utf8_lossy(input);
        let json = Json::parse(&out).unwrap_or_else(|| panic!("{shown}: not JSON: {out}"));
        assert_eq!(keys(&json), ["systemMessage"], "{shown}: {out}");
        assert!(
            json.get("systemMessage")
                .and_then(Json::as_str)
                .is_some_and(|message| message.contains("maitred")),
            "{shown}: {out}"
        );
    }
}

const AVD: &str = "Test_AVD";

struct Stage {
    dir: PathBuf,
}

impl Stage {
    fn new() -> Self {
        let dir = env::temp_dir().join(format!("maitred-hook-{}", process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("tools")).expect("tools dir");
        fs::create_dir_all(dir.join("home")).expect("home dir");
        let stage = Self { dir };
        fs::write(
            stage.dir.join("config"),
            "headroom = 0\nusual_apps = 0\ncost.ios-build = 1M\ncost.ios-sim = 1M\n\
             cost.android-emu = 1M\ncost.gradle-build = 1M\n",
        )
        .expect("write config");
        let sims = format!(
            r#"{{"devices":{{"com.apple.CoreSimulator.SimRuntime.iOS-18-0":[{{"udid":"{UDID}","isAvailable":true,"state":"Shutdown","name":"Test Sim"}}]}}}}"#
        );
        stage.tool(
            "xcrun",
            &format!(
                r#"case "$1 $2" in
"devicectl list")
    while [ $# -gt 1 ]; do
        [ "$1" = --json-output ] && echo '{{"result":{{"devices":[]}}}}' > "$2"
        shift
    done ;;
"simctl list") echo '{sims}' ;;
esac"#
            ),
        );
        stage.tool("adb", "echo 'List of devices attached'");
        stage.tool(
            "emulator",
            &format!("[ \"$1\" != -list-avds ] || echo {AVD}"),
        );
        stage.tool("xcodebuild", "");
        stage.tool("udid", &format!("echo {UDID}"));
        fs::write(
            stage.dir.join("gradlew"),
            format!(
                "echo \"gradlew $*\" >> '{}'\n",
                stage.dir.join("calls").display()
            ),
        )
        .expect("write a gradlew that is not executable");
        symlink(BIN, stage.dir.join("tools/maitred")).expect("link maitred");
        stage
    }

    fn tool(&self, name: &str, body: &str) {
        let path = self.dir.join("tools").join(name);
        let calls = self.dir.join("calls");
        fs::write(
            &path,
            format!(
                "#!/bin/sh\necho \"{name} $*\" >> '{}'\n{body}\n",
                calls.display()
            ),
        )
        .expect("write a fake tool");
        fs::set_permissions(&path, fs::Permissions::from_mode(0o755))
            .expect("make a fake tool executable");
    }

    fn run(&self, command: &str) -> (Option<i32>, String, Vec<String>) {
        let _ = fs::remove_file(self.dir.join("calls"));
        let tools = self.dir.join("tools");
        let out = Command::new("/bin/bash")
            .arg("-c")
            .arg(command)
            .current_dir(&self.dir)
            .env_clear()
            .env("HOME", self.dir.join("home"))
            .env("PATH", format!("{}:/usr/bin:/bin", tools.display()))
            .env("MAITRED_STATE_DIR", &self.dir)
            .env("MAITRED_DEVICE_TOOLS", &tools)
            .env("MAITRED_PRESSURE", "normal")
            .env("UDID", UDID)
            .env("AVD", AVD)
            .stdin(Stdio::null())
            .output()
            .expect("failed to run the suggested command");
        let calls = fs::read_to_string(self.dir.join("calls")).unwrap_or_default();
        (
            out.status.code(),
            text(out.stderr),
            calls
                .lines()
                .filter(|call| !call.contains("list") && !call.starts_with("adb "))
                .map(str::to_owned)
                .collect(),
        )
    }
}

impl Drop for Stage {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}

fn runs_through_seat(stage: &Stage, command: &str, ran: &[&str]) -> Option<String> {
    let Some(suggested) = seated(command) else {
        return Some(format!("not denied: {command:?}"));
    };
    let (code, stderr, calls) = stage.run(&suggested);
    let ran: Vec<String> = ran
        .iter()
        .map(|call| call.replace("@UDID@", UDID).replace("@AVD@", AVD))
        .collect();
    (code != Some(0) || calls != ran).then(|| {
        format!(
            "{command:?}\n  suggested {suggested:?}\n  exit {code:?}, ran {calls:?}, expected {ran:?}\n  {stderr}"
        )
    })
}

#[test]
fn suggested_command_runs_through_seat_when_the_device_is_a_shell_expansion() {
    let stage = Stage::new();
    let cases: &[(&str, &[&str])] = &[
        (
            r#"xcodebuild test -destination "platform=iOS Simulator,id=$UDID""#,
            &["xcodebuild test -destination platform=iOS Simulator,id=@UDID@"],
        ),
        (
            r#"xcodebuild test -destination "platform=iOS Simulator,id=${UDID}""#,
            &["xcodebuild test -destination platform=iOS Simulator,id=@UDID@"],
        ),
        (
            "xcodebuild test -destination id=$UDID",
            &["xcodebuild test -destination id=@UDID@"],
        ),
        (
            r#"xcodebuild test -destination 'name=iPhone 16' -destination "id=$UDID""#,
            &["xcodebuild test -destination name=iPhone 16 -destination id=@UDID@"],
        ),
        (
            r#"xcrun simctl boot "$UDID""#,
            &["xcrun simctl boot @UDID@"],
        ),
        (
            r#"xcrun simctl bootstatus "$UDID" -b"#,
            &["xcrun simctl bootstatus @UDID@ -b"],
        ),
        (r#"emulator -avd "$AVD""#, &["emulator -avd @AVD@"]),
        ("emulator @$AVD -no-window", &["emulator @@AVD@ -no-window"]),
        (
            r#"xcodebuild test -destination "platform=iOS Simulator,id=$(udid)""#,
            &[
                "udid ",
                "xcodebuild test -destination platform=iOS Simulator,id=@UDID@",
            ],
        ),
        (
            "xcodebuild test -destination \"id=`udid`\"",
            &["udid ", "xcodebuild test -destination id=@UDID@"],
        ),
        ("sh gradlew build", &["gradlew build"]),
        ("bash ./gradlew assembleDebug", &["gradlew assembleDebug"]),
    ];
    let wrong: Vec<String> = cases
        .iter()
        .filter_map(|(command, ran)| runs_through_seat(&stage, command, ran))
        .collect();
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

#[test]
fn suggested_command_keeps_a_live_device_in_seat() {
    for command in [
        r#"xcodebuild test -destination "platform=iOS Simulator,id=$UDID""#,
        r#"xcrun simctl boot "$UDID""#,
        r#"emulator -avd "$AVD""#,
    ] {
        let suggested = seated(command).unwrap_or_default();
        assert!(
            suggested.contains(" --device "),
            "{command:?} -> {suggested:?}"
        );
    }
}
