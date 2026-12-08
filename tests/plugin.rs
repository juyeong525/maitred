#[path = "../src/json.rs"]
mod json;

use std::env;
use std::fs;
use std::io::Write;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{self, Command, Stdio};

use json::Json;

const BIN: &str = env!("CARGO_BIN_EXE_maitred");
const BUILDS: [&str; 5] = [
    "xcodebuild build",
    "tuist generate",
    "./gradlew assembleDebug",
    "emulator -avd Pixel_9_Pro -no-window &",
    "xcrun simctl boot 5C1E9A52-1111-2222-3333-444455556666",
];
const OTHERS: [&str; 3] = ["ls -la", "git status", "cargo test --locked"];

fn repo(path: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join(path)
}

fn load(path: &str) -> Json {
    let text = fs::read_to_string(repo(path)).unwrap_or_else(|err| panic!("{path}: {err}"));
    Json::parse(&text).unwrap_or_else(|| panic!("{path} is not JSON"))
}

fn text<'a>(json: &'a Json, path: &[&str]) -> &'a str {
    path.iter()
        .try_fold(json, |json, key| json.get(key))
        .and_then(Json::as_str)
        .unwrap_or_else(|| panic!("no string at {path:?}"))
}

fn hook_input(command: &str) -> String {
    Json::from(vec![
        ("hook_event_name", Json::from("PreToolUse")),
        ("tool_name", Json::from("Bash")),
        (
            "tool_input",
            Json::from(vec![("command", Json::from(command))]),
        ),
    ])
    .to_string()
}

struct Bin {
    dir: PathBuf,
}

impl Bin {
    fn new(name: &str) -> Self {
        let dir = env::temp_dir().join(format!("maitred-plugin-{}-{name}", process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("temp dir");
        Self { dir }
    }

    fn with_maitred(name: &str) -> Self {
        let bin = Self::new(name);
        std::os::unix::fs::symlink(BIN, bin.dir.join("maitred")).expect("link maitred");
        bin
    }

    fn with_failing_maitred(name: &str, code: u8) -> Self {
        let bin = Self::new(name);
        let path = bin.dir.join("maitred");
        fs::write(&path, format!("#!/bin/sh\ncat >/dev/null\nexit {code}\n"))
            .expect("fake maitred");
        fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).expect("chmod");
        bin
    }

    fn path(&self) -> String {
        format!("{}:/usr/bin:/bin", self.dir.display())
    }
}

impl Drop for Bin {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}

fn run_hook(path: &str, command: &str) -> String {
    let mut child = Command::new("/bin/sh")
        .arg(repo("plugin/hooks/pre-tool-use.sh"))
        .env_clear()
        .env("PATH", path)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("failed to run the plugin hook");
    child
        .stdin
        .take()
        .expect("stdin")
        .write_all(hook_input(command).as_bytes())
        .expect("write hook input");
    let out = child.wait_with_output().expect("wait for the plugin hook");
    assert_eq!(out.status.code(), Some(0), "{command}: {out:?}");
    String::from_utf8(out.stdout).expect("hook output is not UTF-8")
}

fn maitred_hook(command: &str) -> String {
    let mut child = Command::new(BIN)
        .arg("hook")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .expect("failed to run maitred hook");
    child
        .stdin
        .take()
        .expect("stdin")
        .write_all(hook_input(command).as_bytes())
        .expect("write hook input");
    let out = child.wait_with_output().expect("wait for maitred hook");
    String::from_utf8(out.stdout).expect("maitred hook output is not UTF-8")
}

fn assert_warns(output: &str, command: &str) {
    let json = Json::parse(output).unwrap_or_else(|| panic!("{command}: not JSON: {output}"));
    let message = text(&json, &["systemMessage"]);
    assert!(message.contains("maitred"), "{command}: {message}");
    assert_eq!(
        text(&json, &["hookSpecificOutput", "additionalContext"]),
        message,
        "{command}"
    );
    assert_eq!(
        text(&json, &["hookSpecificOutput", "hookEventName"]),
        "PreToolUse"
    );
    assert!(
        json.get("hookSpecificOutput")
            .and_then(|out| out.get("permissionDecision"))
            .is_none(),
        "{command}: a warning must not decide: {output}"
    );
}

#[test]
fn marketplace_plugin_and_hooks_files_agree() {
    let marketplace = load(".claude-plugin/marketplace.json");
    let plugin = load("plugin/.claude-plugin/plugin.json");
    let hooks = load("plugin/hooks/hooks.json");

    let listed = marketplace
        .get("plugins")
        .and_then(Json::as_array)
        .and_then(|plugins| plugins.first())
        .expect("marketplace lists a plugin");
    assert_eq!(text(listed, &["name"]), text(&plugin, &["name"]));
    assert_eq!(text(listed, &["source"]), "./plugin");
    assert_eq!(text(&plugin, &["version"]), env!("CARGO_PKG_VERSION"));

    let entry = hooks
        .get("hooks")
        .and_then(|hooks| hooks.get("PreToolUse"))
        .and_then(Json::as_array)
        .and_then(|entries| entries.first())
        .expect("a PreToolUse entry");
    assert_eq!(text(entry, &["matcher"]), "Bash");
    let handler = entry
        .get("hooks")
        .and_then(Json::as_array)
        .and_then(|handlers| handlers.first())
        .expect("a hook handler");
    assert_eq!(text(handler, &["type"]), "command");
    assert_eq!(
        text(handler, &["command"]),
        "sh \"${CLAUDE_PLUGIN_ROOT}/hooks/pre-tool-use.sh\""
    );
    assert!(repo("plugin/hooks/pre-tool-use.sh").is_file());
}

#[test]
fn setup_skill_runs_a_dry_run_first() {
    let skill = fs::read_to_string(repo("plugin/skills/setup/SKILL.md")).expect("SKILL.md");
    let front = skill
        .strip_prefix("---\n")
        .and_then(|rest| rest.split_once("\n---\n"))
        .map(|(front, _)| front)
        .expect("frontmatter");
    assert!(front.lines().any(|line| line == "name: setup"), "{front}");
    assert!(
        front.lines().any(|line| line.starts_with("description: ")),
        "{front}"
    );
    assert!(skill.contains("maitred setup --dry-run"));
}

#[test]
fn with_maitred_on_path_the_plugin_hook_answers_like_maitred_hook() {
    let bin = Bin::with_maitred("present");
    for command in BUILDS {
        let output = run_hook(&bin.path(), command);
        assert!(output.contains("\"deny\""), "{command}: {output}");
        assert_eq!(
            output.trim_end(),
            maitred_hook(command).trim_end(),
            "{command}"
        );
    }
    for command in OTHERS {
        assert_eq!(run_hook(&bin.path(), command), "", "{command}");
    }
}

#[test]
fn without_maitred_the_plugin_hook_lets_builds_run_and_warns() {
    for command in BUILDS {
        assert_warns(&run_hook("/usr/bin:/bin", command), command);
    }
    for command in OTHERS {
        assert_eq!(run_hook("/usr/bin:/bin", command), "", "{command}");
    }
}

#[test]
fn a_failing_maitred_never_blocks_and_warns_on_builds() {
    for code in [1, 2, 101] {
        let bin = Bin::with_failing_maitred(&format!("fails-{code}"), code);
        for command in BUILDS {
            assert_warns(&run_hook(&bin.path(), command), command);
        }
        for command in OTHERS {
            assert_eq!(run_hook(&bin.path(), command), "", "{command}");
        }
    }
}
