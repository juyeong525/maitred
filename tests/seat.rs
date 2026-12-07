use std::env;
use std::fs::{self, File};
use std::path::PathBuf;
use std::process::{self, Child, Command, ExitStatus, Stdio};
use std::thread;
use std::time::{Duration, Instant};

const BIN: &str = env!("CARGO_BIN_EXE_maitred");
const GIB: u64 = 1 << 30;
const LIMIT: Duration = Duration::from_secs(5);
const THREE_POLLS: Duration = Duration::from_millis(600);
const TICK: Duration = Duration::from_millis(20);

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

fn memsize() -> u64 {
    let out = Command::new("/usr/sbin/sysctl")
        .args(["-n", "hw.memsize"])
        .output()
        .expect("failed to run sysctl");
    String::from_utf8(out.stdout)
        .expect("sysctl output is not UTF-8")
        .trim()
        .parse()
        .expect("hw.memsize is not a number")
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
        let sandbox = Self::bare(name);
        let mut config = format!("headroom = 0\nusual_apps = {}\n", memsize() - budget * GIB);
        for (task, cost) in costs {
            config += &format!("cost.{task} = {cost}G\n");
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
        let stderr = File::create(self.dir.join(format!("{name}.err"))).expect("stderr file");
        let mut command = Command::new(BIN);
        command
            .args(["seat", task, "--", "/bin/sh", "-c"])
            .arg(format!("echo $$ > {name}.group; {script}"))
            .current_dir(&self.dir)
            .env("MAITRED_STATE_DIR", &self.dir)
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

    fn queue(&self) -> String {
        let out = Command::new(BIN)
            .arg("queue")
            .env("MAITRED_STATE_DIR", &self.dir)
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
