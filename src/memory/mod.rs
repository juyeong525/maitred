mod darwin;

use std::io;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pressure {
    Normal,
    Warning,
    Critical,
}

impl Pressure {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Normal => "normal",
            Self::Warning => "warning",
            Self::Critical => "critical",
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct SystemMemory {
    pub total: u64,
    pub used: u64,
    pub compressed: u64,
    pub swap_used: u64,
    pub swap_total: u64,
    pub pressure: Pressure,
    pub available_percent: u8,
}

impl SystemMemory {
    pub fn read() -> io::Result<Self> {
        darwin::system_memory()
    }
}
