use std::collections::BTreeMap;
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use crate::size;

const DEFAULTS: &str = include_str!("defaults.conf");

pub struct Config {
    path: PathBuf,
    pub usual_apps: u64,
    pub headroom: u64,
    pub idle: u64,
    costs: BTreeMap<String, u64>,
}

impl Config {
    pub fn load(path: PathBuf) -> Result<Self, String> {
        let text = match fs::read_to_string(&path) {
            Ok(text) => text,
            Err(err) if err.kind() == ErrorKind::NotFound => String::new(),
            Err(err) => return Err(format!("{}: {err}", path.display())),
        };
        let mut config = Self {
            path: PathBuf::new(),
            usual_apps: 0,
            headroom: 0,
            idle: 0,
            costs: BTreeMap::new(),
        };
        config.read(DEFAULTS, Path::new("defaults.conf"))?;
        config.read(&text, &path)?;
        Ok(Self { path, ..config })
    }

    fn read(&mut self, text: &str, origin: &Path) -> Result<(), String> {
        for (index, line) in text.lines().enumerate() {
            let line = line.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            self.set(line)
                .map_err(|err| format!("{}:{}: {err}", origin.display(), index + 1))?;
        }
        Ok(())
    }

    fn set(&mut self, line: &str) -> Result<(), String> {
        let (key, value) = line.split_once('=').ok_or("`키 = 값` 꼴이어야 합니다")?;
        let (key, value) = (key.trim(), value.trim());
        let bytes = || {
            size::parse(value).ok_or_else(|| format!("잘못된 크기 `{value}` (예: 512K, 300M, 2G)"))
        };
        match key {
            "usual_apps" => self.usual_apps = bytes()?,
            "headroom" => self.headroom = bytes()?,
            "idle" => {
                self.idle = seconds(value)
                    .ok_or_else(|| format!("잘못된 시간 `{value}` (예: 90s, 30m, 2h)"))?;
            }
            _ => {
                let task = key
                    .strip_prefix("cost.")
                    .filter(|task| !task.is_empty())
                    .ok_or_else(|| format!("모르는 키 `{key}`"))?;
                let cost = bytes()?;
                if cost == 0 {
                    return Err(format!("`{key}`는 0보다 커야 합니다"));
                }
                self.costs.insert(task.to_owned(), cost);
            }
        }
        Ok(())
    }

    pub fn budget(&self, total: u64) -> u64 {
        total
            .saturating_sub(self.usual_apps)
            .saturating_sub(self.headroom)
    }

    pub fn tasks(&self) -> impl Iterator<Item = (&str, u64)> {
        self.costs.iter().map(|(task, &cost)| (task.as_str(), cost))
    }

    pub fn cost(&self, task: &str) -> Result<u64, String> {
        self.costs.get(task).copied().ok_or_else(|| {
            let known: Vec<&str> = self.costs.keys().map(String::as_str).collect();
            format!(
                "모르는 작업 `{task}` (알려진 작업: {}). {}에 `cost.{task} = 4G` 줄을 넣으면 추가됩니다",
                known.join(", "),
                self.path.display()
            )
        })
    }
}

pub fn with_usual_apps(text: &str, bytes: u64) -> String {
    let setting = format!("usual_apps = {}M", bytes.div_ceil(1 << 20));
    let mut found = false;
    let mut updated = String::with_capacity(text.len() + setting.len());
    for line in text.split_inclusive('\n') {
        let body = line.trim_end_matches(['\r', '\n']);
        if key(body) == Some("usual_apps") {
            found = true;
            updated.push_str(&setting);
            updated.push_str(&line[body.len()..]);
        } else {
            updated.push_str(line);
        }
    }
    if !found {
        let newline = if text.contains("\r\n") { "\r\n" } else { "\n" };
        if !updated.is_empty() && !updated.ends_with('\n') {
            updated.push_str(newline);
        }
        updated.push_str(&setting);
        updated.push_str(newline);
    }
    updated
}

fn key(line: &str) -> Option<&str> {
    let line = line.trim();
    if line.starts_with('#') {
        return None;
    }
    line.split_once('=').map(|(key, _)| key.trim())
}

fn seconds(value: &str) -> Option<u64> {
    [("s", 1), ("m", 60), ("h", 3600)]
        .into_iter()
        .find_map(|(unit, scale)| {
            value
                .strip_suffix(unit)?
                .parse::<u64>()
                .ok()?
                .checked_mul(scale)
        })
}
