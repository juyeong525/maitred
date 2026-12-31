use std::collections::HashMap;
use std::env;
use std::ffi::OsString;
use std::fs::{self, File};
use std::io::{self, ErrorKind};
use std::path::{Path, PathBuf};
use std::str::FromStr;

use super::costs::Costs;
use super::device::{Device, Form};
use crate::memory::ProcessId;

pub struct Held {
    pub device: Device,
    pub memory: u64,
}

pub struct Bundle {
    pub memory: u64,
    pub device: Option<Held>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum State {
    Waiting,
    Seated,
}

#[derive(Clone, PartialEq, Eq)]
pub struct Kind {
    pub project: String,
    pub task: String,
}

pub struct Seat {
    pub id: ProcessId,
    pub ticket: u64,
    pub state: State,
    pub kind: Kind,
    pub bundle: Bundle,
    pub since: u64,
    pub dir: String,
    pub cmd: String,
    pub group: Option<ProcessId>,
}

pub struct Daemon {
    pub id: ProcessId,
    pub name: String,
    pub kind: Kind,
}

pub struct Leftover {
    pub daemon: Daemon,
    pub footprint: u64,
}

#[derive(Clone)]
pub struct Borrowed {
    pub device: Device,
    pub kind: Kind,
    pub memory: u64,
    pub since: u64,
    pub owner: Option<ProcessId>,
    pub mark: Option<Mark>,
    pub tries: u32,
}

#[derive(Clone, PartialEq, Eq)]
pub struct Mark {
    pub closer: Option<ProcessId>,
    pub tool: Option<ProcessId>,
    pub serial: Option<String>,
}

pub struct Records {
    pub seats: Vec<Seat>,
    pub leftover: Vec<Leftover>,
    pub borrowed: Vec<Borrowed>,
}

pub enum Reason {
    Dead,
    Unreadable,
}

pub struct Stale {
    pub path: PathBuf,
    pub reason: Reason,
}

pub struct Scan {
    pub records: Records,
    pub stale: Vec<Stale>,
}

impl Seat {
    fn parse(text: &str) -> Option<Self> {
        let fields = Fields::parse(text)?;
        let state = match fields.get("state")? {
            "waiting" => State::Waiting,
            "seated" => State::Seated,
            _ => return None,
        };
        let device = match fields.get("device") {
            None => None,
            Some(id) => Some(Held {
                device: Device {
                    form: fields
                        .get("device_type")
                        .map_or(Some(Form::Physical), Form::parse)?,
                    id: id.to_owned(),
                },
                memory: fields.optional("device_memory")?.unwrap_or(0),
            }),
        };
        Some(Self {
            id: fields.id("pid", "start")?,
            ticket: fields.number("ticket")?,
            state,
            kind: fields.kind()?,
            bundle: Bundle {
                memory: fields.number("memory")?,
                device,
            },
            since: fields.number("since")?,
            dir: fields.get("dir")?.to_owned(),
            cmd: fields.get("cmd")?.to_owned(),
            group: fields.optional_id("group_pid", "group_start")?,
        })
    }

    fn render(&self) -> String {
        let state = match self.state {
            State::Waiting => "waiting",
            State::Seated => "seated",
        };
        let mut pairs = vec![
            ("pid", self.id.pid.to_string()),
            ("start", self.id.start.to_string()),
            ("ticket", self.ticket.to_string()),
            ("state", state.to_owned()),
            ("project", self.kind.project.clone()),
            ("task", self.kind.task.clone()),
            ("memory", self.bundle.memory.to_string()),
            ("since", self.since.to_string()),
            ("dir", self.dir.clone()),
            ("cmd", self.cmd.clone()),
        ];
        if let Some(held) = &self.bundle.device {
            pairs.push(("device", held.device.id.clone()));
            if held.device.form != Form::Physical {
                pairs.push(("device_type", held.device.form.as_str().to_owned()));
                pairs.push(("device_memory", held.memory.to_string()));
            }
        }
        if let Some(group) = self.group {
            pairs.push(("group_pid", group.pid.to_string()));
            pairs.push(("group_start", group.start.to_string()));
        }
        render(&pairs)
    }

    pub fn device(&self) -> Option<&Device> {
        self.bundle.device.as_ref().map(|held| &held.device)
    }

    fn live(&self) -> bool {
        self.id.alive() || self.group.is_some_and(ProcessId::group_alive)
    }
}

impl Daemon {
    fn parse(text: &str) -> Option<Self> {
        let fields = Fields::parse(text)?;
        Some(Self {
            id: fields.id("pid", "start")?,
            name: fields.get("name")?.to_owned(),
            kind: fields.kind()?,
        })
    }

    fn render(&self) -> String {
        render(&[
            ("pid", self.id.pid.to_string()),
            ("start", self.id.start.to_string()),
            ("name", self.name.clone()),
            ("project", self.kind.project.clone()),
            ("task", self.kind.task.clone()),
        ])
    }
}

impl Borrowed {
    fn parse(text: &str) -> Option<Self> {
        let fields = Fields::parse(text)?;
        let form = Form::parse(fields.get("type")?).filter(|form| form.row().is_some())?;
        Some(Self {
            device: Device {
                form,
                id: fields.get("id")?.to_owned(),
            },
            kind: fields.kind()?,
            memory: fields.number("memory")?,
            since: fields.number("since")?,
            owner: fields.optional_id("owner_pid", "owner_start")?,
            mark: match (
                fields.optional_id("closer_pid", "closer_start")?,
                fields.get("unsettled"),
            ) {
                (None, None) => None,
                (closer, _) => Some(Mark {
                    closer,
                    tool: fields.optional_id("tool_pid", "tool_start")?,
                    serial: fields.get("serial").map(str::to_owned),
                }),
            },
            tries: fields.optional("tries")?.unwrap_or(0),
        })
    }

    fn render(&self) -> String {
        let mut pairs = vec![
            ("type", self.device.form.as_str().to_owned()),
            ("id", self.device.id.clone()),
            ("project", self.kind.project.clone()),
            ("task", self.kind.task.clone()),
            ("memory", self.memory.to_string()),
            ("since", self.since.to_string()),
        ];
        if let Some(owner) = self.owner {
            pairs.push(("owner_pid", owner.pid.to_string()));
            pairs.push(("owner_start", owner.start.to_string()));
        }
        if let Some(mark) = &self.mark {
            match mark.closer {
                Some(closer) => {
                    pairs.push(("closer_pid", closer.pid.to_string()));
                    pairs.push(("closer_start", closer.start.to_string()));
                }
                None => pairs.push(("unsettled", "1".to_owned())),
            }
            if let Some(tool) = mark.tool {
                pairs.push(("tool_pid", tool.pid.to_string()));
                pairs.push(("tool_start", tool.start.to_string()));
            }
            if let Some(serial) = &mark.serial {
                pairs.push(("serial", serial.clone()));
            }
        }
        if self.tries > 0 {
            pairs.push(("tries", self.tries.to_string()));
        }
        render(&pairs)
    }
}

impl Mark {
    pub fn live(&self) -> bool {
        self.closer.is_some_and(ProcessId::alive) || self.tool.is_some_and(ProcessId::group_alive)
    }
}

fn borrowed_name(device: &Device) -> String {
    format!("{}-{}", device.form.as_str(), device.id)
}

struct Fields<'a>(HashMap<&'a str, &'a str>);

impl<'a> Fields<'a> {
    fn parse(text: &'a str) -> Option<Self> {
        text.lines()
            .map(|line| line.split_once('='))
            .collect::<Option<_>>()
            .map(Self)
    }

    fn get(&self, key: &str) -> Option<&'a str> {
        self.0.get(key).copied()
    }

    fn number<T: FromStr>(&self, key: &str) -> Option<T> {
        self.get(key)?.parse().ok()
    }

    fn optional<T: FromStr>(&self, key: &str) -> Option<Option<T>> {
        match self.get(key) {
            None => Some(None),
            Some(_) => self.number(key).map(Some),
        }
    }

    fn id(&self, pid: &str, start: &str) -> Option<ProcessId> {
        Some(ProcessId {
            pid: self.number(pid)?,
            start: self.number(start)?,
        })
    }

    fn optional_id(&self, pid: &str, start: &str) -> Option<Option<ProcessId>> {
        match (self.get(pid), self.get(start)) {
            (None, None) => Some(None),
            _ => self.id(pid, start).map(Some),
        }
    }

    fn kind(&self) -> Option<Kind> {
        Some(Kind {
            project: self.get("project")?.to_owned(),
            task: self.get("task")?.to_owned(),
        })
    }
}

fn render(pairs: &[(&str, String)]) -> String {
    pairs
        .iter()
        .map(|(key, value)| format!("{key}={}\n", value.replace(['\n', '\r'], " ")))
        .collect()
}

pub struct StateDir {
    root: PathBuf,
    prefix: &'static str,
    pub overridden: bool,
}

impl StateDir {
    pub fn locate(prefix: &'static str) -> Result<Self, String> {
        if let Some(root) = env::var_os("MAITRED_STATE_DIR").filter(|root| !root.is_empty()) {
            return Ok(Self {
                root: root.into(),
                prefix,
                overridden: true,
            });
        }
        let home = env::var_os("HOME")
            .map(PathBuf::from)
            .filter(|home| home.is_absolute())
            .ok_or("HOME이 설정되지 않았습니다")?;
        Ok(Self {
            root: home.join("Library/Application Support/maitred"),
            prefix,
            overridden: false,
        })
    }

    pub fn config(&self) -> PathBuf {
        self.root.join("config")
    }

    pub fn save_config(&self, text: &str) -> Result<(), String> {
        fs::create_dir_all(&self.root).map_err(context(&self.root))?;
        let link = self.config();
        let path = match fs::canonicalize(&link) {
            Ok(path) => path,
            Err(err) if err.kind() == ErrorKind::NotFound => link,
            Err(err) => return Err(context(&link)(err)),
        };
        let permissions = match fs::metadata(&path) {
            Ok(meta) if meta.permissions().readonly() => {
                return Err(format!(
                    "{}: 쓰기 권한이 없어 config를 바꾸지 않았습니다. 권한을 주고 다시 실행하거나 --dry-run으로 숫자만 보세요",
                    path.display()
                ));
            }
            Ok(meta) => Some(meta.permissions()),
            Err(err) if err.kind() == ErrorKind::NotFound => None,
            Err(err) => return Err(context(&path)(err)),
        };
        let mut name = OsString::from(".");
        name.push(path.file_name().unwrap_or_default());
        let temp = path.with_file_name(name);
        fs::write(&temp, text)
            .and_then(|()| permissions.map_or(Ok(()), |mode| fs::set_permissions(&temp, mode)))
            .and_then(|()| fs::rename(&temp, &path))
            .map_err(context(&path))
    }

    fn costs(&self) -> PathBuf {
        self.root.join("costs")
    }

    fn seats(&self) -> PathBuf {
        self.root.join("seats")
    }

    fn daemons(&self) -> PathBuf {
        self.root.join("daemons")
    }

    fn borrowed(&self) -> PathBuf {
        self.root.join("borrowed")
    }

    pub fn lock(&self) -> Result<Locked<'_>, String> {
        for dir in [self.seats(), self.daemons(), self.borrowed()] {
            fs::create_dir_all(&dir).map_err(context(&dir))?;
        }
        let path = self.root.join("lock");
        let file = File::options()
            .create(true)
            .truncate(false)
            .write(true)
            .open(&path)
            .map_err(context(&path))?;
        file.lock().map_err(context(&path))?;
        Ok(Locked {
            dir: self,
            _file: file,
        })
    }

    pub fn read(&self) -> Result<Reader<'_>, String> {
        let path = self.root.join("lock");
        let file = match File::open(&path) {
            Ok(file) => {
                file.lock_shared().map_err(context(&path))?;
                Some(file)
            }
            Err(err) if err.kind() == ErrorKind::NotFound => None,
            Err(err) => return Err(context(&path)(err)),
        };
        Ok(Reader {
            dir: self,
            _file: file,
        })
    }
}

pub struct Reader<'a> {
    dir: &'a StateDir,
    _file: Option<File>,
}

impl Reader<'_> {
    pub fn scan(&self) -> Result<Scan, String> {
        scan(self.dir)
    }

    pub fn costs(&self) -> Result<Costs, String> {
        Costs::load(&self.dir.costs())
    }
}

pub struct Locked<'a> {
    dir: &'a StateDir,
    _file: File,
}

impl Locked<'_> {
    pub fn load(&self) -> Result<Records, String> {
        let Scan { records, stale } = scan(self.dir)?;
        for Stale { path, reason } in stale {
            let path = self.dir.root.join(path);
            if let Reason::Unreadable = reason {
                eprintln!(
                    "{} 읽을 수 없는 기록을 지웁니다: {}",
                    self.dir.prefix,
                    path.display()
                );
            }
            remove(&path);
        }
        Ok(records)
    }

    pub fn write_seat(&self, seat: &Seat) -> Result<(), String> {
        write(&self.dir.seats(), &seat.id.pid.to_string(), &seat.render())
    }

    pub fn write_daemon(&self, daemon: &Daemon) -> Result<(), String> {
        write(
            &self.dir.daemons(),
            &daemon.id.pid.to_string(),
            &daemon.render(),
        )
    }

    pub fn costs(&self) -> Result<Costs, String> {
        Costs::load(&self.dir.costs())
    }

    pub fn save_costs(&self, costs: &Costs) -> Result<(), String> {
        write(&self.dir.root, "costs", &costs.render())
    }

    pub fn write_borrowed(&self, borrowed: &Borrowed) -> Result<(), String> {
        write(
            &self.dir.borrowed(),
            &borrowed_name(&borrowed.device),
            &borrowed.render(),
        )
    }

    pub fn remove_seat(&self, pid: u32) -> Result<(), String> {
        delete(&self.dir.seats().join(pid.to_string()))
    }

    pub fn remove_borrowed(&self, device: &Device) -> Result<(), String> {
        delete(&self.dir.borrowed().join(borrowed_name(device)))
    }
}

fn scan(dir: &StateDir) -> Result<Scan, String> {
    let mut seats = Vec::new();
    let mut leftover = Vec::new();
    let mut stale = Vec::new();
    let mut mark = |path, reason| stale.push(Stale { path, reason });
    for path in entries(&dir.root, "seats")? {
        match read(&dir.root.join(&path), Seat::parse) {
            Some(seat) if seat.live() => seats.push(seat),
            Some(_) => mark(path, Reason::Dead),
            None => mark(path, Reason::Unreadable),
        }
    }
    for path in entries(&dir.root, "daemons")? {
        match read(&dir.root.join(&path), Daemon::parse) {
            Some(daemon) => match daemon.id.footprint() {
                Some(footprint) => leftover.push(Leftover { daemon, footprint }),
                None => mark(path, Reason::Dead),
            },
            None => mark(path, Reason::Unreadable),
        }
    }
    let mut borrowed = Vec::new();
    for path in entries(&dir.root, "borrowed")? {
        match read(&dir.root.join(&path), Borrowed::parse) {
            Some(record) => borrowed.push(record),
            None => mark(path, Reason::Unreadable),
        }
    }
    seats.sort_by_key(|seat| seat.ticket);
    leftover.sort_by_key(|leftover| leftover.daemon.id.pid);
    borrowed.sort_by_key(|record| borrowed_name(&record.device));
    stale.sort_by(|a, b| a.path.cmp(&b.path));
    Ok(Scan {
        records: Records {
            seats,
            leftover,
            borrowed,
        },
        stale,
    })
}

fn read<T>(path: &Path, parse: fn(&str) -> Option<T>) -> Option<T> {
    fs::read_to_string(path).ok().and_then(|text| parse(&text))
}

fn entries(root: &Path, name: &str) -> Result<Vec<PathBuf>, String> {
    let dir = root.join(name);
    let list = match fs::read_dir(&dir) {
        Ok(list) => list,
        Err(err) if err.kind() == ErrorKind::NotFound => return Ok(Vec::new()),
        Err(err) => return Err(context(&dir)(err)),
    };
    let mut paths = Vec::new();
    for entry in list {
        let entry = entry.map_err(context(&dir))?;
        let file = entry.file_name();
        if !file.as_encoded_bytes().starts_with(b".") {
            paths.push(Path::new(name).join(file));
        }
    }
    Ok(paths)
}

fn write(dir: &Path, name: &str, text: &str) -> Result<(), String> {
    let path = dir.join(name);
    let temp = dir.join(format!(".{name}"));
    fs::write(&temp, text)
        .and_then(|()| fs::rename(&temp, &path))
        .map_err(context(&path))
}

fn remove(path: &Path) {
    let _ = fs::remove_file(path);
}

fn delete(path: &Path) -> Result<(), String> {
    match fs::remove_file(path) {
        Err(err) if err.kind() != ErrorKind::NotFound => Err(context(path)(err)),
        _ => Ok(()),
    }
}

fn context(path: &Path) -> impl Fn(io::Error) -> String + '_ {
    move |err| format!("{}: {err}", path.display())
}
