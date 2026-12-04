use std::process::{Command, Output};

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

#[test]
fn snapshot_reports_system_memory() {
    let out = maitred(&["measure"]);
    assert_eq!(out.status.code(), Some(0), "stderr: {}", text(out.stderr));
    let stdout = text(out.stdout);

    let sysctl = Command::new("/usr/sbin/sysctl")
        .args(["-n", "hw.memsize"])
        .output()
        .expect("failed to run sysctl");
    let memsize: u64 = text(sysctl.stdout).trim().parse().expect("hw.memsize");
    let total = number(&stdout, "", "total_bytes");
    assert_eq!(total, memsize);

    let pressure = values(&stdout, "", "pressure");
    assert!(
        matches!(pressure.as_slice(), ["normal" | "warning" | "critical"]),
        "pressure: {pressure:?}"
    );
    let used = number(&stdout, "", "used_bytes");
    assert!(used <= total, "used {used} > total {total}");
    assert!(number(&stdout, "", "compressed_bytes") <= used);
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

#[test]
fn exit_status_is_forwarded() {
    let out = measure("exit 3", &[]);
    assert_eq!(out.status.code(), Some(3));
    assert_eq!(values(&text(out.stderr), SUMMARY, "exit"), ["3"]);

    let out = measure("kill -TERM $$", &[]);
    assert_eq!(out.status.code(), Some(143));
    assert_eq!(values(&text(out.stderr), SUMMARY, "exit"), ["signal:15"]);

    let out = maitred(&["measure", "--", "/nonexistent/maitred-test"]);
    assert_eq!(out.status.code(), Some(1));
    assert!(text(out.stderr).starts_with(SUMMARY));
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
