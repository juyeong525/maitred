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
