use std::process::{Command, Output, Stdio};
use std::thread;
use std::time::{Duration, Instant};

fn maitred(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_maitred"))
        .args(args)
        .output()
        .expect("failed to run maitred")
}

fn text(bytes: Vec<u8>) -> String {
    String::from_utf8(bytes).expect("output is not UTF-8")
}

fn values<'a>(text: &'a str, prefix: &str, key: &str) -> Vec<&'a str> {
    text.lines()
        .filter_map(|line| {
            line.strip_prefix(prefix)?
                .strip_prefix(key)?
                .strip_prefix('=')
        })
        .collect()
}

fn number(text: &str, prefix: &str, key: &str) -> u64 {
    match values(text, prefix, key).as_slice() {
        [value] => value
            .parse()
            .unwrap_or_else(|_| panic!("`{key}` is not a number: {value}")),
        found => panic!("expected one `{key}` line, found {}:\n{text}", found.len()),
    }
}

fn sysctl(name: &str) -> u64 {
    let out = Command::new("/usr/sbin/sysctl")
        .args(["-n", name])
        .output()
        .expect("failed to run sysctl");
    text(out.stdout)
        .trim()
        .parse()
        .unwrap_or_else(|_| panic!("{name} is not a number"))
}

struct VmStat {
    used: u64,
    compressed: u64,
}

fn vm_stat() -> VmStat {
    let out = Command::new("/usr/bin/vm_stat")
        .output()
        .expect("failed to run vm_stat");
    let stdout = text(out.stdout);
    let pages = |name: &str| -> u64 {
        stdout
            .lines()
            .find_map(|line| {
                line.strip_prefix(name)?
                    .strip_prefix(':')?
                    .trim()
                    .strip_suffix('.')?
                    .parse()
                    .ok()
            })
            .unwrap_or_else(|| panic!("`{name}` missing from vm_stat:\n{stdout}"))
    };
    let page = sysctl("hw.pagesize");
    let compressor = pages("Pages occupied by compressor");
    let app = pages("Anonymous pages") - pages("Pages purgeable");
    VmStat {
        used: (app + pages("Pages wired down") + compressor) * page,
        compressed: compressor * page,
    }
}

#[test]
fn snapshot_reports_system_memory() {
    let before = vm_stat();
    let out = maitred(&["measure"]);
    let after = vm_stat();
    assert_eq!(out.status.code(), Some(0), "stderr: {}", text(out.stderr));
    let stdout = text(out.stdout);

    assert_eq!(number(&stdout, "", "total_bytes"), sysctl("hw.memsize"));
    let pressure = values(&stdout, "", "pressure");
    assert!(
        matches!(pressure.as_slice(), ["normal" | "warning" | "critical"]),
        "pressure: {pressure:?}"
    );
    let slack = 256 * MIB;
    for (key, before, after) in [
        ("used_bytes", before.used, after.used),
        ("compressed_bytes", before.compressed, after.compressed),
    ] {
        let value = number(&stdout, "", key);
        let low = before.min(after).saturating_sub(slack);
        let high = before.max(after) + slack;
        assert!(
            (low..=high).contains(&value),
            "{key}={value}, vm_stat gives {before} before and {after} after"
        );
    }
    assert!(number(&stdout, "", "swap_used_bytes") <= number(&stdout, "", "swap_total_bytes"));
    assert!(number(&stdout, "", "available_percent") <= 100);
}

const SUMMARY: &str = "maitred measure: ";
const MIB: u64 = 1 << 20;
const DD: &str = "/bin/dd if=/dev/zero bs=64m count=1 2>/dev/null";

fn measure(script: &str, extra: &[&str]) -> Output {
    let mut args = vec!["measure", "--interval-ms", "20"];
    args.extend_from_slice(extra);
    args.extend(["--", "/bin/sh", "-c", script]);
    maitred(&args)
}

#[test]
fn interval_must_be_positive() {
    let out = maitred(&["measure", "--interval-ms", "0", "--", "/usr/bin/true"]);
    assert_eq!(out.status.code(), Some(2));
}

#[test]
fn peak_sums_all_descendants() {
    let out = measure(
        &format!("{DD} | /bin/sleep 1 & {DD} | /bin/sleep 1 & wait"),
        &[],
    );
    assert_eq!(out.status.code(), Some(0));
    let stderr = text(out.stderr);
    let peak = number(&stderr, SUMMARY, "peak_footprint_bytes");
    assert!(
        (128 * MIB..160 * MIB).contains(&peak),
        "peak {peak}:\n{stderr}"
    );
    let groups = values(&stderr, SUMMARY, "peak_group");
    assert!(
        groups.iter().any(|group| group.starts_with("dd count=2 ")),
        "{stderr}"
    );
}

#[test]
fn orphans_stay_members_and_show_as_leftover() {
    let out = measure(
        &format!("({DD} | /bin/sleep 2) >/dev/null 2>&1 & /bin/sleep 0.5"),
        &[],
    );
    assert_eq!(out.status.code(), Some(0));
    let stderr = text(out.stderr);
    let dd = values(&stderr, SUMMARY, "leftover")
        .into_iter()
        .filter_map(|line| {
            let (rest, bytes) = line.rsplit_once(' ')?;
            let (_, name) = rest.split_once(' ')?;
            (name == "dd").then(|| bytes.parse::<u64>().ok())?
        })
        .max();
    assert!(dd.is_some_and(|bytes| bytes >= 64 * MIB), "{stderr}");
}

#[test]
fn orphans_whose_parent_exits_between_samples_are_counted() {
    let out = maitred(&[
        "measure",
        "--interval-ms",
        "300",
        "--",
        "/bin/sh",
        "-c",
        &format!("({DD} | /bin/sleep 2 &) >/dev/null 2>&1; /bin/sleep 1"),
    ]);
    assert_eq!(out.status.code(), Some(0));
    let stderr = text(out.stderr);
    let peak = number(&stderr, SUMMARY, "peak_footprint_bytes");
    assert!(peak >= 64 * MIB, "peak {peak}:\n{stderr}");
}

fn eventually(mut check: impl FnMut() -> bool) -> bool {
    let deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < deadline {
        if check() {
            return true;
        }
        thread::sleep(Duration::from_millis(20));
    }
    false
}

fn kill(signal: &str, pid: &str) -> bool {
    Command::new("/bin/kill")
        .args([signal, pid])
        .stderr(Stdio::null())
        .status()
        .expect("failed to run kill")
        .success()
}

#[test]
fn terminating_maitred_ends_the_command_and_keeps_the_report() {
    let dir = std::env::temp_dir().join(format!("maitred-term-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("temp dir");
    let trace = dir.join("trace.csv");
    let pid_file = dir.join("pid");
    let maitred = Command::new(env!("CARGO_BIN_EXE_maitred"))
        .args([
            "measure",
            "--interval-ms",
            "20",
            "--trace",
            trace.to_str().expect("temp path is UTF-8"),
            "--",
            "/bin/sh",
            "-c",
            &format!(
                "exec >/dev/null 2>&1; /bin/sleep 30 & echo $! > {}; wait",
                pid_file.display()
            ),
        ])
        .stderr(Stdio::piped())
        .spawn()
        .expect("failed to run maitred");
    let mut sleep = String::new();
    assert!(eventually(|| {
        sleep = std::fs::read_to_string(&pid_file).unwrap_or_default();
        sleep.ends_with('\n')
    }));
    let sleep = sleep.trim();

    assert!(kill("-TERM", &maitred.id().to_string()));
    let out = maitred.wait_with_output().expect("wait for maitred");
    let sleep_ended = eventually(|| !kill("-0", sleep));
    if !sleep_ended {
        kill("-KILL", sleep);
    }
    let csv = std::fs::read_to_string(&trace).expect("trace file");
    std::fs::remove_dir_all(&dir).expect("remove temp dir");

    assert!(sleep_ended, "command outlived maitred");
    assert_eq!(out.status.code(), Some(143));
    let stderr = text(out.stderr);
    assert_eq!(values(&stderr, SUMMARY, "exit"), ["signal:15"], "{stderr}");
    let rows = csv.lines().skip(1).count() as u64;
    assert_eq!(rows, number(&stderr, SUMMARY, "samples"), "{csv}");
}

#[test]
fn command_ignoring_the_signal_is_killed_ten_seconds_later() {
    let dir = std::env::temp_dir().join(format!("maitred-kill-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("temp dir");
    let pid_file = dir.join("pid");
    let maitred = Command::new(env!("CARGO_BIN_EXE_maitred"))
        .args([
            "measure",
            "--interval-ms",
            "20",
            "--",
            "/bin/sh",
            "-c",
            &format!(
                "trap '' TERM; exec >/dev/null 2>&1; /bin/sleep 30 & echo $! > {}; wait",
                pid_file.display()
            ),
        ])
        .stderr(Stdio::piped())
        .spawn()
        .expect("failed to run maitred");
    let mut sleep = String::new();
    assert!(eventually(|| {
        sleep = std::fs::read_to_string(&pid_file).unwrap_or_default();
        sleep.ends_with('\n')
    }));
    let sleep = sleep.trim();

    assert!(kill("-TERM", &maitred.id().to_string()));
    let termed = Instant::now();
    let out = maitred.wait_with_output().expect("wait for maitred");
    let waited = termed.elapsed();
    let sleep_ended = eventually(|| !kill("-0", sleep));
    if !sleep_ended {
        kill("-KILL", sleep);
    }
    std::fs::remove_dir_all(&dir).expect("remove temp dir");

    assert!(sleep_ended, "command outlived maitred");
    assert_eq!(out.status.code(), Some(137));
    let stderr = text(out.stderr);
    assert_eq!(values(&stderr, SUMMARY, "exit"), ["signal:9"], "{stderr}");
    assert!(
        (Duration::from_secs(10)..Duration::from_secs(20)).contains(&waited),
        "maitred exited {waited:?} after TERM"
    );
}

#[test]
fn exit_status_is_forwarded() {
    let out = measure("exit 3", &[]);
    assert_eq!(out.status.code(), Some(3));
    assert_eq!(values(&text(out.stderr), SUMMARY, "exit"), ["3"]);

    let out = measure("kill -TERM $$", &[]);
    assert_eq!(out.status.code(), Some(143));
    assert_eq!(values(&text(out.stderr), SUMMARY, "exit"), ["signal:15"]);

    let out = maitred(&["measure", "--", "/nonexistent/maitred-test"]);
    assert_eq!(out.status.code(), Some(127));
    assert!(text(out.stderr).starts_with(SUMMARY));

    let dir = std::env::temp_dir();
    let out = maitred(&["measure", "--", dir.to_str().expect("temp path is UTF-8")]);
    assert_eq!(out.status.code(), Some(126));
    assert!(text(out.stderr).starts_with(SUMMARY));
}

#[test]
fn trace_failure_warns_once_and_keeps_the_exit_code() {
    let mut maitred = Command::new(env!("CARGO_BIN_EXE_maitred"))
        .args([
            "measure",
            "--interval-ms",
            "1",
            "--trace",
            "/dev/stdout",
            "--",
            "/bin/sh",
            "-c",
            "/bin/sleep 0.3",
        ])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("failed to run maitred");
    drop(maitred.stdout.take());
    let out = maitred.wait_with_output().expect("wait for maitred");
    let stderr = text(out.stderr);
    assert_eq!(out.status.code(), Some(0), "{stderr}");
    let warnings = stderr
        .lines()
        .filter(|line| line.contains("/dev/stdout"))
        .count();
    assert_eq!(warnings, 1, "{stderr}");
}

#[test]
fn trace_has_one_row_per_sample_and_matches_peak() {
    let path = std::env::temp_dir().join(format!("maitred-trace-{}.csv", std::process::id()));
    let out = measure(
        &format!("{DD} | /bin/sleep 0.3"),
        &["--trace", path.to_str().expect("temp path is UTF-8")],
    );
    let csv = std::fs::read_to_string(&path).expect("trace file");
    std::fs::remove_file(&path).expect("remove trace file");
    assert_eq!(out.status.code(), Some(0));
    let stderr = text(out.stderr);

    let mut lines = csv.lines();
    assert_eq!(
        lines.next(),
        Some(
            "ms,processes,footprint,lifetime_max,resident,pressure,available_percent,used,compressed,swap_used"
        )
    );
    let rows: Vec<Vec<&str>> = lines.map(|line| line.split(',').collect()).collect();
    assert!(rows.iter().all(|row| row.len() == 10), "{csv}");
    assert_eq!(rows.len() as u64, number(&stderr, SUMMARY, "samples"));
    let max = rows
        .iter()
        .map(|row| row[2].parse::<u64>().expect("footprint column"))
        .max();
    assert_eq!(max, Some(number(&stderr, SUMMARY, "peak_footprint_bytes")));
}

#[test]
fn wide_trees_are_not_truncated() {
    let out = measure(
        "i=0; while [ $i -lt 100 ]; do /bin/sleep 1 & i=$((i+1)); done; wait",
        &[],
    );
    assert_eq!(out.status.code(), Some(0));
    assert!(number(&text(out.stderr), SUMMARY, "seen") >= 101);
}
