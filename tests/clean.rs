use std::env;
use std::fs::{self, File, FileTimes};
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::{Path, PathBuf};
use std::process::{self, Command};
use std::time::{Duration, SystemTime};

struct Sandbox {
    root: PathBuf,
    home: PathBuf,
}

impl Sandbox {
    fn new(name: &str) -> Self {
        let root = env::temp_dir().join(format!("maitred-{}-{name}", process::id()));
        let _ = fs::remove_dir_all(&root);
        let home = root.join("home");
        fs::create_dir_all(&home).unwrap();
        let probe = Command::new("git")
            .env_clear()
            .env("PATH", env::var_os("PATH").expect("PATH is not set"))
            .arg("-C")
            .arg(&root)
            .args(["rev-parse", "--show-toplevel"])
            .output()
            .unwrap();
        assert!(
            !probe.status.success(),
            "sandbox {} is inside a git repository",
            root.display()
        );
        Sandbox { root, home }
    }

    fn path(&self, relative: &str) -> PathBuf {
        self.root.join(relative)
    }

    fn clean(&self) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_maitred"));
        command
            .env_clear()
            .env("HOME", &self.home)
            .env("PATH", env::var_os("PATH").expect("PATH is not set"))
            .arg("clean");
        command
    }

    fn git(&self, args: &[&str]) {
        let out = Command::new("git")
            .env_clear()
            .env("HOME", &self.root)
            .env("PATH", env::var_os("PATH").expect("PATH is not set"))
            .args([
                "-c",
                "user.name=maitred",
                "-c",
                "user.email=maitred@example.com",
            ])
            .args(args)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }

    fn repo(&self, relative: &str) -> PathBuf {
        let main = self.path(relative);
        self.git(&["init", "-q", text(&main)]);
        self.git(&[
            "-C",
            text(&main),
            "commit",
            "-q",
            "--allow-empty",
            "-m",
            "init",
        ]);
        main
    }

    fn worktree(&self, main: &Path, relative: &str) -> PathBuf {
        let worktree = self.path(relative);
        self.git(&[
            "-C",
            text(main),
            "worktree",
            "add",
            "-q",
            "--detach",
            text(&worktree),
        ]);
        worktree
    }

    fn derived_data(&self, name: &str, workspace: &Path) -> PathBuf {
        let dir = self
            .home
            .join("Library/Developer/Xcode/DerivedData")
            .join(name);
        fs::create_dir_all(dir.join("Build")).unwrap();
        fs::write(dir.join("Build/App.o"), "object").unwrap();
        fs::write(dir.join("info.plist"), plist(workspace)).unwrap();
        dir
    }

    fn caches(&self, name: &str, checkout: &Path) -> [PathBuf; 2] {
        put(checkout, &["package.json", "node_modules/pkg/index.js"]);
        [
            self.derived_data(name, &workspace(checkout)),
            checkout.join("node_modules"),
        ]
    }
}

impl Drop for Sandbox {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

fn plist(workspace: &Path) -> String {
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
	<key>WorkspacePath</key>
	<string>{}</string>
</dict>
</plist>
"#,
        workspace.display()
    )
}

fn workspace(dir: &Path) -> PathBuf {
    let workspace = dir.join("App.xcworkspace");
    fs::create_dir_all(&workspace).unwrap();
    workspace
}

fn text(path: &Path) -> &str {
    path.to_str().expect("path is not UTF-8")
}

fn run(command: &mut Command) -> (Option<i32>, String) {
    let out = command.output().expect("failed to run maitred");
    let stdout = String::from_utf8(out.stdout).expect("stdout is not UTF-8");
    (out.status.code(), stdout)
}

fn put(dir: &Path, files: &[&str]) {
    for file in files {
        let path = dir.join(file);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, "content").unwrap();
    }
}

fn gitdir(worktree: &Path) -> PathBuf {
    let link = fs::read_to_string(worktree.join(".git")).unwrap();
    PathBuf::from(link.trim_end().strip_prefix("gitdir: ").unwrap())
}

fn assert_kept(paths: &[PathBuf], stdout: &str) {
    for path in paths {
        assert!(
            path.exists(),
            "{} was deleted\nstdout:\n{stdout}",
            path.display()
        );
    }
}

#[test]
fn preview_lists_orphan_and_changes_nothing() {
    let sb = Sandbox::new("preview_lists_orphan_and_changes_nothing");
    let orphan = sb.derived_data("Gone", &sb.path("projects/gone/App.xcworkspace"));

    let (code, stdout) = run(&mut sb.clean());

    assert_eq!(code, Some(0));
    assert!(stdout.contains(text(&orphan)), "stdout:\n{stdout}");
    assert!(orphan.join("Build/App.o").exists());
}

#[test]
fn delete_removes_orphans_and_keeps_the_rest() {
    let sb = Sandbox::new("delete_removes_orphans_and_keeps_the_rest");
    let main = sb.repo("projects/main");
    let live = sb.worktree(&main, "projects/live");
    let detached = sb.worktree(&main, "projects/detached");
    fs::remove_dir_all(gitdir(&detached)).unwrap();

    let gone = sb.derived_data("Gone", &sb.path("projects/gone/App.xcworkspace"));
    let detached = sb.derived_data("Detached", &workspace(&detached));
    let repo = sb.derived_data("Repo", &workspace(&main));
    let live = sb.derived_data("Live", &workspace(&live));
    let unmounted = sb.derived_data(
        "Unmounted",
        Path::new("/Volumes/maitred-test-not-mounted/App.xcworkspace"),
    );
    let no_plist = sb.home.join("Library/Developer/Xcode/DerivedData/NoPlist");
    fs::create_dir_all(&no_plist).unwrap();
    let off_volume = sb.path("projects/off-volume");
    fs::create_dir_all(&off_volume).unwrap();
    fs::write(
        off_volume.join(".git"),
        "gitdir: /Volumes/maitred-test-not-mounted/repo/.git/worktrees/off-volume\n",
    )
    .unwrap();
    let off_volume = sb.derived_data("OffVolume", &workspace(&off_volume));

    let (code, stdout) = run(sb.clean().arg("--delete"));

    assert_eq!(code, Some(0));
    assert!(!gone.exists(), "stdout:\n{stdout}");
    assert!(!detached.exists(), "stdout:\n{stdout}");
    for kept in [repo, live, unmounted, no_plist, off_volume] {
        assert!(kept.exists(), "{} was deleted", kept.display());
    }
}

#[test]
fn second_delete_finds_nothing() {
    let sb = Sandbox::new("second_delete_finds_nothing");
    let orphan = sb.derived_data("Gone", &sb.path("projects/gone/App.xcworkspace"));

    let (first, _) = run(sb.clean().arg("--delete"));
    let (second, stdout) = run(sb.clean().arg("--delete"));

    assert_eq!(first, Some(0));
    assert_eq!(second, Some(0));
    assert!(!orphan.exists());
    assert!(!stdout.contains(text(&orphan)), "stdout:\n{stdout}");
}

#[test]
fn missing_home_is_a_runtime_failure() {
    let sb = Sandbox::new("missing_home_is_a_runtime_failure");

    let (code, _) = run(sb.clean().env_remove("HOME"));

    assert_eq!(code, Some(1));
}

#[test]
fn verdict_does_not_depend_on_current_directory() {
    for case in ["outside", "other_repo"] {
        let sb = Sandbox::new(&format!("verdict_does_not_depend_on_cwd_{case}"));
        let main = sb.repo("projects/main");
        let live = sb.worktree(&main, "projects/live");
        let detached = sb.worktree(&main, "projects/detached");
        fs::remove_dir_all(gitdir(&detached)).unwrap();
        let live = sb.derived_data("Live", &workspace(&live));
        let detached = sb.derived_data("Detached", &workspace(&detached));
        let cwd = if case == "outside" {
            let outside = sb.path("outside");
            fs::create_dir_all(&outside).unwrap();
            outside
        } else {
            let other = sb.repo("other/main");
            sb.worktree(&other, "other/worktree");
            other
        };

        let (code, stdout) = run(sb.clean().arg("--delete").current_dir(&cwd));

        assert_eq!(code, Some(0), "{case}");
        assert!(
            live.exists(),
            "{case}: live worktree's DerivedData was deleted"
        );
        assert!(
            !detached.exists(),
            "{case}: detached worktree's DerivedData was kept\nstdout:\n{stdout}"
        );
    }
}

#[test]
fn leaked_git_dir_does_not_change_the_verdict() {
    let sb = Sandbox::new("leaked_git_dir_does_not_change_the_verdict");
    let main = sb.repo("projects/main");
    let live = sb.worktree(&main, "projects/live");
    let other = sb.repo("other");
    let live = sb.derived_data("Live", &workspace(&live));

    let (code, _) = run(sb
        .clean()
        .arg("--delete")
        .env("GIT_DIR", other.join(".git")));

    assert_eq!(code, Some(0));
    assert!(live.exists());
}

#[test]
fn project_in_subfolder_of_live_worktree_is_kept() {
    let sb = Sandbox::new("project_in_subfolder_of_live_worktree_is_kept");
    let main = sb.repo("projects/main");
    let live = sb.worktree(&main, "projects/live");
    let ios = sb.derived_data("Ios", &workspace(&live.join("ios")));

    let (code, _) = run(sb.clean().arg("--delete"));

    assert_eq!(code, Some(0));
    assert!(ios.exists());
}

#[test]
fn missing_generated_project_in_live_worktree_is_kept() {
    let sb = Sandbox::new("missing_generated_project_in_live_worktree_is_kept");
    let main = sb.repo("projects/main");
    let live = sb.worktree(&main, "projects/live");
    let kept = [
        sb.derived_data("Workspace", &live.join("App.xcworkspace")),
        sb.derived_data("Project", &live.join("App.xcodeproj")),
    ];

    let (code, stdout) = run(sb.clean().arg("--delete"));

    assert_eq!(code, Some(0));
    assert_kept(&kept, &stdout);
}

#[test]
fn workspace_path_through_symlink_is_kept() {
    let sb = Sandbox::new("workspace_path_through_symlink_is_kept");
    let main = sb.repo("projects/main");
    let live = sb.worktree(&main, "projects/live");
    workspace(&live);
    symlink(sb.path("projects"), sb.path("link")).unwrap();
    let linked = sb.derived_data("Linked", &sb.path("link/live/App.xcworkspace"));

    let (code, _) = run(sb.clean().arg("--delete"));

    assert_eq!(code, Some(0));
    assert!(linked.exists());
}

#[test]
fn unregistered_checkouts_are_removed() {
    let sb = Sandbox::new("unregistered_checkouts_are_removed");
    let main = sb.repo("projects/main");
    let live = sb.worktree(&main, "projects/live");

    let gitdir_gone = sb.worktree(&main, "projects/gitdir-gone");
    fs::remove_dir_all(gitdir(&gitdir_gone)).unwrap();

    let pruned = sb.worktree(&main, "projects/pruned");
    let away = sb.path("projects/pruned-away");
    fs::rename(&pruned, &away).unwrap();
    sb.git(&["-C", text(&main), "worktree", "prune"]);
    fs::rename(&away, &pruned).unwrap();

    let live = sb.derived_data("Live", &workspace(&live));
    let removed = [
        sb.derived_data("GitdirGone", &workspace(&gitdir_gone)),
        sb.derived_data("Pruned", &workspace(&pruned)),
    ];

    let (code, stdout) = run(sb.clean().arg("--delete"));

    assert_eq!(code, Some(0));
    assert!(live.exists());
    for dir in removed {
        assert!(
            !dir.exists(),
            "{} was kept\nstdout:\n{stdout}",
            dir.display()
        );
    }
}

#[test]
fn submodule_is_kept() {
    let sb = Sandbox::new("submodule_is_kept");
    let lib = sb.repo("upstream/lib");
    let main = sb.repo("projects/main");
    sb.git(&[
        "-c",
        "protocol.file.allow=always",
        "-C",
        text(&main),
        "submodule",
        "add",
        "-q",
        text(&lib),
        "Vendor/Lib",
    ]);
    let kept = sb.caches("Submodule", &main.join("Vendor/Lib"));

    let (code, stdout) = run(sb
        .clean()
        .arg("--delete")
        .arg("--root")
        .arg(main.join("Vendor")));

    assert_eq!(code, Some(0));
    assert_kept(&kept, &stdout);
}

#[test]
fn separate_git_dir_checkout_is_kept() {
    let sb = Sandbox::new("separate_git_dir_checkout_is_kept");
    let checkout = sb.path("projects/app");
    sb.git(&[
        "init",
        "-q",
        "--separate-git-dir",
        text(&sb.path("app.git")),
        text(&checkout),
    ]);
    let kept = sb.caches("Separate", &checkout);

    let (code, stdout) = run(sb
        .clean()
        .arg("--delete")
        .arg("--root")
        .arg(sb.path("projects")));

    assert_eq!(code, Some(0));
    assert_kept(&kept, &stdout);
}

#[test]
fn moved_worktree_is_kept() {
    let sb = Sandbox::new("moved_worktree_is_kept");
    let main = sb.repo("projects/main");
    let moved = sb.path("projects/moved");
    fs::rename(sb.worktree(&main, "projects/moved-from"), &moved).unwrap();
    let kept = sb.caches("Moved", &moved);

    let (code, stdout) = run(sb
        .clean()
        .arg("--delete")
        .arg("--root")
        .arg(sb.path("projects")));

    assert_eq!(code, Some(0));
    assert_kept(&kept, &stdout);
}

#[test]
fn swift_package_is_judged_by_its_own_folder() {
    let sb = Sandbox::new("swift_package_is_judged_by_its_own_folder");
    let package = sb.repo("git/MyPkg");
    put(&package, &["Package.swift"]);
    let main = sb.repo("projects/main");
    let detached = sb.worktree(&main, "projects/detached");
    fs::remove_dir_all(gitdir(&detached)).unwrap();
    let nested = sb.worktree(&package, "projects/detached/.claude/worktrees/pkg");
    let kept = [
        sb.derived_data("MyPkg", &package),
        sb.derived_data("Nested", &nested),
    ];
    let gone = sb.derived_data("Gone", &sb.path("git/GonePkg"));

    let (code, stdout) = run(sb.clean().arg("--delete"));

    assert_eq!(code, Some(0));
    assert_kept(&kept, &stdout);
    assert!(!gone.exists(), "stdout:\n{stdout}");
}

#[test]
fn non_git_project_is_kept() {
    let sb = Sandbox::new("non_git_project_is_kept");
    let plain = sb.derived_data("Plain", &workspace(&sb.path("projects/plain")));

    let (code, stdout) = run(sb.clean().arg("--delete"));

    assert_eq!(code, Some(0));
    assert_kept(&[plain], &stdout);
}

#[test]
fn verdict_does_not_depend_on_git_error_wording() {
    let sb = Sandbox::new("verdict_does_not_depend_on_git_error_wording");
    let main = sb.repo("projects/main");
    let live = sb.worktree(&main, "projects/live");
    let residue = sb.worktree(&main, "projects/residue");
    sb.git(&["-C", text(&main), "worktree", "remove", text(&residue)]);
    let gitdir_gone = sb.worktree(&main, "projects/gitdir-gone");
    fs::remove_dir_all(gitdir(&gitdir_gone)).unwrap();
    let corrupt = sb.path("projects/corrupt");
    put(&corrupt, &[".git"]);

    let kept = [
        sb.derived_data("Live", &workspace(&live)),
        sb.derived_data("Corrupt", &workspace(&corrupt)),
        sb.derived_data("Residue", &workspace(&residue)),
    ];
    let gitdir_gone = sb.derived_data("GitdirGone", &workspace(&gitdir_gone));
    let bin = sb.path("unfamiliar-git");
    put(&bin, &["git"]);
    fs::write(
        bin.join("git"),
        "#!/bin/sh\necho 'fatal: wording from another git' >&2\nexit 128\n",
    )
    .unwrap();
    fs::set_permissions(bin.join("git"), fs::Permissions::from_mode(0o755)).unwrap();

    let (code, stdout) = run(sb.clean().arg("--delete").env("PATH", &bin));

    assert_eq!(code, Some(0));
    assert_kept(&kept, &stdout);
    assert!(!gitdir_gone.exists(), "stdout:\n{stdout}");
}

#[test]
fn without_git_only_missing_folders_are_removed() {
    let sb = Sandbox::new("without_git_only_missing_folders_are_removed");
    let main = sb.repo("projects/main");
    let live = sb.worktree(&main, "projects/live");
    let live = sb.derived_data("Live", &workspace(&live));
    let gone = sb.derived_data("Gone", &sb.path("projects/gone/App.xcworkspace"));
    let no_git = sb.path("no-git-bin");
    fs::create_dir_all(&no_git).unwrap();

    let (code, _) = run(sb.clean().arg("--delete").env("PATH", &no_git));

    assert_eq!(code, Some(0));
    assert!(live.exists());
    assert!(!gone.exists());
}

#[test]
fn root_removes_build_caches_of_unregistered_worktrees_only() {
    let sb = Sandbox::new("root_removes_build_caches_of_unregistered_worktrees_only");
    let main = sb.repo("ws/main");
    let live = sb.worktree(&main, "ws/live");
    let gone = sb.worktree(&main, "ws/gone");
    fs::remove_dir_all(gitdir(&gone)).unwrap();
    let nested = sb.worktree(&main, "ws/gone/.claude/worktrees/nested");
    let residue = sb.path("ws/residue");
    put(
        &gone,
        &[
            "package.json",
            "node_modules/pkg/index.js",
            "app/build.gradle",
            "app/build/out.bin",
            "Podfile",
            "Pods/Lib/lib.m",
            "tools/build/run.js",
            "src/main.swift",
        ],
    );
    for dir in [&main, &live, &nested, &residue] {
        put(dir, &["package.json", "node_modules/pkg/index.js"]);
    }

    let (code, stdout) = run(sb.clean().arg("--delete").arg("--root").arg(sb.path("ws")));

    assert_eq!(code, Some(0));
    for removed in ["node_modules", "app/build", "Pods"] {
        assert!(
            !gone.join(removed).exists(),
            "{removed} was kept\nstdout:\n{stdout}"
        );
    }
    let kept = [
        gone.join("package.json"),
        gone.join("app/build.gradle"),
        gone.join("Podfile"),
        gone.join("tools/build/run.js"),
        gone.join("src/main.swift"),
        main.join("node_modules/pkg/index.js"),
        live.join("node_modules/pkg/index.js"),
        nested.join("node_modules/pkg/index.js"),
        residue.join("node_modules/pkg/index.js"),
    ];
    for path in kept {
        assert!(path.exists(), "{} was deleted", path.display());
    }
}

#[test]
fn missing_root_is_a_usage_error() {
    let sb = Sandbox::new("missing_root_is_a_usage_error");

    let (code, _) = run(sb.clean().arg("--root").arg(sb.path("no-such-dir")));

    assert_eq!(code, Some(2));
}

#[test]
fn overlapping_roots_count_each_target_once() {
    let sb = Sandbox::new("overlapping_roots_count_each_target_once");
    let main = sb.repo("ws/main");
    let gone = sb.worktree(&main, "ws/gone");
    fs::remove_dir_all(gitdir(&gone)).unwrap();
    put(&gone, &["package.json", "node_modules/pkg/index.js"]);
    symlink(sb.path("ws"), sb.path("link")).unwrap();
    let roots = [sb.path("ws"), sb.path("ws"), sb.path("link"), gone.clone()];
    let mut preview = sb.clean();
    let mut delete = sb.clean();
    delete.arg("--delete");
    for root in &roots {
        preview.arg("--root").arg(root);
        delete.arg("--root").arg(root);
    }

    let (_, preview) = run(&mut preview);
    let (code, deleted) = run(&mut delete);

    assert!(preview.starts_with("지울 대상 1개 "), "{preview}");
    assert_eq!(code, Some(0));
    assert!(
        deleted
            .lines()
            .any(|line| line.starts_with("1개를 지웠습니다")),
        "{deleted}"
    );
    assert!(!gone.join("node_modules").exists());
}

fn mebibyte(path: &Path) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, vec![7u8; 1 << 20]).unwrap();
}

fn backdate(path: &Path) {
    let past = SystemTime::now() - Duration::from_secs(30 * 86_400);
    File::options()
        .write(true)
        .open(path)
        .unwrap()
        .set_times(FileTimes::new().set_accessed(past).set_modified(past))
        .unwrap();
}

#[test]
fn over_cap_drops_least_recently_used_unit() {
    let sb = Sandbox::new("over_cap_drops_least_recently_used_unit");
    let old = sb.home.join(".gradle/caches/old");
    let new = sb.home.join(".gradle/caches/new");
    mebibyte(&old.join("blob"));
    mebibyte(&new.join("blob"));
    backdate(&old.join("blob"));

    let (default_code, default_stdout) = run(&mut sb.clean());
    let (capped_code, capped_stdout) = run(sb.clean().args(["--cap", "gradle=1536K"]));
    let (delete_code, _) = run(sb.clean().args(["--cap", "gradle=1536K", "--delete"]));

    assert_eq!(default_code, Some(0));
    assert!(!default_stdout.contains(text(&old)), "{default_stdout}");
    assert_eq!(capped_code, Some(0));
    assert!(capped_stdout.contains(text(&old)), "{capped_stdout}");
    assert!(!capped_stdout.contains(text(&new)), "{capped_stdout}");
    assert_eq!(delete_code, Some(0));
    assert!(!old.exists());
    assert!(new.join("blob").exists());
}

#[test]
fn file_units_count_toward_the_cap() {
    let sb = Sandbox::new("file_units_count_toward_the_cap");
    let artifacts = sb.home.join("Library/Caches/org.swift.swiftpm/artifacts");
    let old = artifacts.join("old_xcframework_zip");
    let new = artifacts.join("new_xcframework_zip");
    mebibyte(&old);
    mebibyte(&new);
    backdate(&old);

    let (code, _) = run(sb.clean().args(["--cap", "swiftpm=1536K", "--delete"]));

    assert_eq!(code, Some(0));
    assert!(!old.exists());
    assert!(new.exists());
}

#[test]
fn bad_cap_is_a_usage_error() {
    let sb = Sandbox::new("bad_cap_is_a_usage_error");

    for cap in ["nope=1G", "gradle=abc"] {
        let (code, _) = run(sb.clean().args(["--cap", cap]));
        assert_eq!(code, Some(2), "--cap {cap}");
    }
}

#[test]
fn shared_caches_over_cap_are_reported_not_deleted() {
    let sb = Sandbox::new("shared_caches_over_cap_are_reported_not_deleted");
    let store = sb.home.join("Library/pnpm/store/v3/files/00/blob");
    let modules = sb.home.join(".gradle/caches/modules-2/files-2.1/a.jar");
    mebibyte(&store);
    mebibyte(&modules);

    let (code, stdout) =
        run(sb
            .clean()
            .args(["--delete", "--cap", "gradle=1K", "--cap", "pnpm=1K"]));

    assert_eq!(code, Some(0));
    assert!(store.exists(), "{stdout}");
    assert!(modules.exists(), "{stdout}");
    for cache in ["gradle", "pnpm"] {
        assert!(
            stdout
                .lines()
                .any(|line| line.trim_start().starts_with(cache) && line.ends_with("상한 초과")),
            "{cache} is not reported over cap\n{stdout}"
        );
    }
    assert!(
        stdout
            .lines()
            .any(|line| line.trim_start().starts_with("tuist") && !line.contains("상한 초과")),
        "{stdout}"
    );
}

#[test]
fn simulators_and_module_cache_are_untouched() {
    let sb = Sandbox::new("simulators_and_module_cache_are_untouched");
    let simulator = "Library/Developer/CoreSimulator/Devices/D/data/app.db";
    let module_cache = "Library/Developer/Xcode/DerivedData/ModuleCache.noindex/Foundation.pcm";
    let gradle_unit = ".gradle/caches/modules-2";
    put(
        &sb.home,
        &[
            simulator,
            module_cache,
            &format!("{gradle_unit}/files/a.jar"),
        ],
    );

    let (code, _) = run(sb.clean().args([
        "--delete",
        "--cap",
        "gradle=1K",
        "--cap",
        "swiftpm=1K",
        "--cap",
        "tuist=1K",
        "--cap",
        "pnpm=1K",
    ]));

    assert_eq!(code, Some(0));
    assert!(!sb.home.join(gradle_unit).exists());
    assert!(sb.home.join(simulator).exists());
    assert!(sb.home.join(module_cache).exists());
}
