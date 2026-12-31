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

#[test]
fn help_lists_all_five_commands() {
    let out = maitred(&["--help"]);
    assert_eq!(out.status.code(), Some(0));
    let help = text(out.stdout);
    for name in ["seat", "queue", "status", "setup", "clean"] {
        assert!(
            help.lines()
                .any(|line| line.split_whitespace().next() == Some(name)),
            "`{name}` missing from help:\n{help}"
        );
    }
}

#[test]
fn unimplemented_commands_report_it_and_fail() {
    let cases: [(&str, &[&str]); 2] = [("status", &["status"]), ("setup", &["setup"])];
    for (name, args) in cases {
        let out = maitred(args);
        assert_eq!(out.status.code(), Some(1), "exit code of `{name}`");
        let stderr = text(out.stderr);
        assert!(
            stderr.contains(&format!("maitred {name}: 아직 구현되지 않았습니다")),
            "stderr of `{name}`: {stderr}"
        );
    }
}

#[test]
fn seat_without_command_is_a_usage_error() {
    let out = maitred(&["seat", "ios-build"]);
    assert_eq!(out.status.code(), Some(2));
}

#[test]
fn version_prints_name_and_version() {
    let out = maitred(&["--version"]);
    assert_eq!(out.status.code(), Some(0));
    assert_eq!(text(out.stdout).trim_end(), "maitred 0.1.0");
}

#[test]
fn clean_costs_cannot_be_combined_with_root_or_cap() {
    for extra in [["--root", "/"], ["--cap", "gradle=1G"]] {
        let mut args = vec!["clean", "--costs"];
        args.extend(extra);
        assert_eq!(maitred(&args).status.code(), Some(2), "{args:?}");
    }
}
