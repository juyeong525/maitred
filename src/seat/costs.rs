use std::collections::BTreeMap;
use std::fs;
use std::io::ErrorKind;
use std::path::Path;

use super::state::Kind;

pub struct Peak {
    pub bytes: u64,
    pub at: u64,
}

pub struct Block {
    device: String,
    project: String,
    pub peaks: BTreeMap<String, Peak>,
}

pub struct Costs {
    blocks: Vec<Block>,
}

impl Costs {
    pub fn load(path: &Path) -> Result<Self, String> {
        let text = match fs::read_to_string(path) {
            Ok(text) => text,
            Err(err) if err.kind() == ErrorKind::NotFound => String::new(),
            Err(err) => return Err(format!("{}: {err}", path.display())),
        };
        let blocks =
            parse(&text).map_err(|(line, err)| format!("{}:{line}: {err}", path.display()))?;
        Ok(Self { blocks })
    }

    pub fn render(&self) -> String {
        self.blocks
            .iter()
            .map(Block::render)
            .collect::<Vec<_>>()
            .join("\n")
    }

    pub fn peak(&self, device: &str, kind: &Kind) -> Option<&Peak> {
        let index = self.position(device, &kind.project)?;
        self.blocks[index].peaks.get(&kind.task)
    }

    pub fn peaks(&self, device: &str, project: &str) -> impl Iterator<Item = (&str, &Peak)> {
        self.position(device, project)
            .into_iter()
            .flat_map(|index| &self.blocks[index].peaks)
            .map(|(task, peak)| (task.as_str(), peak))
    }

    pub fn raise(&mut self, device: &str, kind: &Kind, bytes: u64, at: u64) -> bool {
        let index = self.position(device, &kind.project).unwrap_or_else(|| {
            self.blocks.push(Block {
                device: device.to_owned(),
                project: kind.project.clone(),
                peaks: BTreeMap::new(),
            });
            self.blocks.len() - 1
        });
        let peaks = &mut self.blocks[index].peaks;
        if peaks
            .get(&kind.task)
            .is_some_and(|peak| peak.bytes >= bytes)
        {
            return false;
        }
        peaks.insert(kind.task.clone(), Peak { bytes, at });
        true
    }

    pub fn forget(&mut self, device: &str, project: &str) -> Option<Block> {
        let index = self.position(device, project)?;
        Some(self.blocks.remove(index))
    }

    fn position(&self, device: &str, project: &str) -> Option<usize> {
        self.blocks
            .iter()
            .position(|block| block.device == device && block.project == project)
    }
}

impl Block {
    fn render(&self) -> String {
        let mut text = format!(
            "device = {}\nproject = {}\n",
            one_line(&self.device),
            one_line(&self.project)
        );
        for (task, peak) in &self.peaks {
            text += &format!(
                "peak.{task} = {}\npeak_at.{task} = {}\n",
                peak.bytes, peak.at
            );
        }
        text
    }
}

fn one_line(value: &str) -> String {
    value.replace(['\n', '\r'], " ")
}

struct Draft {
    line: usize,
    device: String,
    project: Option<String>,
    bytes: BTreeMap<String, u64>,
    at: BTreeMap<String, u64>,
}

fn parse(text: &str) -> Result<Vec<Block>, (usize, String)> {
    let mut blocks = Vec::new();
    let mut draft: Option<Draft> = None;
    for (index, line) in text.lines().enumerate() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let number = index + 1;
        let (key, value) = line
            .split_once('=')
            .ok_or((number, "`키 = 값` 꼴이어야 합니다".to_owned()))?;
        let (key, value) = (key.trim(), value.trim());
        if key == "device" {
            blocks.extend(draft.take().map(Draft::finish).transpose()?);
            draft = Some(Draft {
                line: number,
                device: value.to_owned(),
                project: None,
                bytes: BTreeMap::new(),
                at: BTreeMap::new(),
            });
            continue;
        }
        draft
            .as_mut()
            .ok_or_else(|| format!("`{key}` 줄이 `device` 줄보다 먼저 나왔습니다"))
            .and_then(|draft| draft.set(key, value))
            .map_err(|err| (number, err))?;
    }
    blocks.extend(draft.map(Draft::finish).transpose()?);
    Ok(blocks)
}

impl Draft {
    fn set(&mut self, key: &str, value: &str) -> Result<(), String> {
        if key == "project" {
            if self.project.replace(value.to_owned()).is_some() {
                return Err("`project` 줄이 두 번 나왔습니다".to_owned());
            }
            return Ok(());
        }
        let unknown = || format!("모르는 키 `{key}`");
        let (column, task) = key.split_once('.').ok_or_else(unknown)?;
        let column = match column {
            "peak" => &mut self.bytes,
            "peak_at" => &mut self.at,
            _ => return Err(unknown()),
        };
        if task.is_empty() {
            return Err(unknown());
        }
        let number = value
            .parse()
            .map_err(|_| format!("잘못된 숫자 `{value}`"))?;
        if column.insert(task.to_owned(), number).is_some() {
            return Err(format!("`{key}` 줄이 두 번 나왔습니다"));
        }
        Ok(())
    }

    fn finish(self) -> Result<Block, (usize, String)> {
        let line = self.line;
        let project = self
            .project
            .ok_or((line, "`project` 줄이 없습니다".to_owned()))?;
        let mut at = self.at;
        let mut peaks = BTreeMap::new();
        for (task, bytes) in self.bytes {
            let at = at
                .remove(&task)
                .ok_or_else(|| (line, format!("`peak_at.{task}` 줄이 없습니다")))?;
            peaks.insert(task, Peak { bytes, at });
        }
        if let Some(task) = at.keys().next() {
            return Err((line, format!("`peak.{task}` 줄이 없습니다")));
        }
        Ok(Block {
            device: self.device,
            project,
            peaks,
        })
    }
}
